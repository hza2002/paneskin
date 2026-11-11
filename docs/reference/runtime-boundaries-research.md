# 运行时、PTY、输出仲裁与 tmux 边界调研

日期：2026-11-01。用途：v2 架构评审输入；不是实现授权。
本报告不修改产品契约；事实、工程建议和待决约束分别标注。

## 推荐结构

**工程建议：一个非阻塞会话 reactor，配一个有界缓存读取 worker。**
reactor 拥有 PTY/用户终端 I/O 状态、协议发送游标、查询账本、会话状态，调用纯
core 完成策略计算；不在该线程做缓存哈希扫描、磁盘读、主题执行或日志落盘。
worker 只读取已经校验的帧范围，返回带会话/场景 generation 的结果；队列只保存
每层最新未开始的请求，旧结果丢弃，空闲时睡眠。无需每层线程或每帧 task。

推荐 `polling` + `signal-hook` self-pipe。V1 只有本地文件描述符、少量计时器和
每会话一次子进程生命周期，显式 reactor 更易审查每次可执行的工作量。Tokio
`AsyncFd` 是有效替代，但并不自动解决 FD 非阻塞、取消安全、部分写入或协议事务；
当前没有引入完整 async 任务拓扑的必要证据。

建议四 crate 的单向依赖成立：

```text
                CLI/runtime（组合根与事件循环）
                   /                 \
              core                  platform
                   \                 /
                       model
```

- `model`：稳定数据和边界类型，不含服务定位器、通用事件总线或全局状态。
- `core`：会话/场景/播放策略与状态转换，只依赖 model；以纯数据返回意图。
- `platform`：PTY、OS、缓存文件、tmux、KGP 编码及终端写入，只依赖 model；
  不回调 core，不持有 core 对象。
- 组合根把平台观察转为 core 输入，再执行 core 意图。事件在运行期双向流动不等于
  编译依赖成环；无需为了“依赖倒置”给每个小函数加 trait。

## PTY 与 OS 边界

### 事实

WezTerm 的 portable-pty 暴露 reader、一次性 writer、resize、子进程 wait/kill。
Unix 实现创建 session/controlling tty、重置信号、关闭不需要的 FD。它并不提供
开箱即用的非阻塞事件循环。其公开 `ExitStatus` 将 Unix 信号变为字符串，常规
`exit_code()` 对 signal 情况回退成 1，不能用它直接证明保留原程序退出语义。

Alacritty 的 Unix 实现使用 `rustix-openpty`、`std::process::Command`、
`polling` 和 signal-hook self-pipe；事件循环记录部分写入位置，遇到 WouldBlock
保留状态，按需监听 writable，对一次读取/解析设置工作量边界。

来源：[portable-pty lib.rs](https://github.com/wezterm/wezterm/blob/main/pty/src/lib.rs)、
[Unix 实现](https://github.com/wezterm/wezterm/blob/main/pty/src/unix.rs)、
[Alacritty Unix PTY](https://github.com/alacritty/alacritty/blob/master/alacritty_terminal/src/tty/unix.rs)、
[Alacritty event loop](https://github.com/alacritty/alacritty/blob/master/alacritty_terminal/src/event_loop.rs)。

### 推荐

V1 macOS 平台适配优先采用 Alacritty 同类依赖组合：`rustix-openpty` + 标准库
Child + rustix/必要 Unix 调用，保留数值 wait status。只实现必需的 spawn/
controlling-tty/termios/resize 胶水，不复制 Alacritty 源码或其完整终端。
portable-pty 保留为后续跨平台候选，不依赖其当前返回类型可 downcast 成 std Child
这种内部细节，也不为绕过状态损失而同时使用两个 reaper。

具体规则：

1. 独立打开控制终端的 OwnedFd；不要无意改变调用 shell 共享 FD 的 O_NONBLOCK。
2. 用户终端采用 raw 转发；Ctrl-C 等输入字节交给子应用 PTY 的行规程处理，不能
   同时转发字节又自行重复发送同一信号。
3. 显式外部 SIGTERM/SIGHUP、窗口 resize、停止/恢复分别处理；信号 handler 只
   设置标志并唤醒 reactor，复杂工作在正常上下文完成。
4. 子进程只有一个 wait owner。退出时先处理可读尾部输出、清理已拥有资源、恢复
   termios，再返回退出状态；信号退出保留信号语义。日志/主题失败不覆盖它。
5. `pre_exec` 中仅允许 async-signal-safe 的系统操作；终端 guard 只保证正常展开
   路径，SIGKILL/OOM/代理硬崩溃不在“透明继续交互”的保证范围。

来源：[标准库 ExitStatusExt](https://doc.rust-lang.org/std/os/unix/process/trait.ExitStatusExt.html)、
[signal-hook self-pipe](https://docs.rs/signal-hook/latest/signal_hook/low_level/pipe/index.html)。
依赖版本和许可证仍须在实现前锁定；此处是选择方向，不是完成的依赖审计。

## 输出仲裁：有序字节与可丢帧必须分开

### 规范事实

KGP 直接传输的 base64 payload 每块不超过 4096 字节。单图所有块完成之前，
不得发送其他 graphics escape code；最终块接收时的光标位置用于相关显示。
这不是“每块都能穿插任何内容”的协议承诺。普通应用字节本身也可能是 graphics
或尚未结束的 CSI/OSC/DCS/UTF-8，不能只按 `read()` 边界决定插入点。

来源：[KGP 传输规范](https://sw.kovidgoyal.net/kitty/graphics-protocol/#remote-client)。

### 必须处理的跨会话问题

**事实**：tmux 收到完整 DCS ST 后才将 passthrough rawstring 加入客户端输出；
其 `input.c` 有输入序列大小上限，当前 master 的默认值在 `tmux.h` 为 1048576。
`screen-write.c`/`tty.c` 对一次 rawstring 整体入队。

**推断**：多个 pane 各自把每个 KGP chunk 单独包装成 DCS，会使两个会话的上传
块在同一外层终端相交。每进程一个 writer 不足以保证全终端图形事务有序。

**推荐**：在 tmux 路径，每次完整图像/动画槽更新的全部 KGP chunks 包装在一个
有明确大小上限的 DCS envelope；tmux 收完整后整体转发。嵌套 ESC 按 passthrough
规则转义。这样本项目多个 pane 的完整传输不会被 tmux 在 chunk 间交叉。
这是源码推断，必须对目标 fork 实测 DCS 上限、多个可见 pane 同时上传和延迟。

代价是 envelope 未完成期间不能在其中插入应用输出。使用分块写入仍可服务另一
方向的键盘→PTY，但不能因此声称子应用输出不等待。外部未协作应用若正进行分块
KGP 传输，依然需要共存限制；不能承诺和任意其他图形程序无条件同时运行。

来源：[tmux input.c](https://github.com/tmux/tmux/blob/master/input.c)、
[screen-write.c](https://github.com/tmux/tmux/blob/master/screen-write.c)、
[tty.c](https://github.com/tmux/tmux/blob/master/tty.c)、
[tmux.h](https://github.com/tmux/tmux/blob/master/tmux.h)。

### 仲裁规则建议

- 先处理终端输入并尽快写子 PTY，然后处理子应用输出，再执行装饰工作。
- 应用字节使用保序有界缓冲；满时停止读取对应源，让 OS 反压，绝不丢应用字节。
- 图像队列只保存最新的未开始帧；开始后保留明确的写入游标，遇到 WouldBlock
  返回 reactor，不能阻塞整个循环；不要在一般 `write_all` 中等待终端。
- 应用输出 parser 不在 Ground、UTF-8 未完成、应用同步更新中或应用图形传输中，
  不开始主题事务。应用数据可流式转发，不需要为了 parser 完整缓冲整个 OSC。
- 每次事务开始前再次检查场景 generation、安全区域、可见性、应用积压和
  传输预算；过期帧可丢，但撤下/删除等控制操作不能按动画丢弃。
- 文件读取/校验、base64 大批构造、日志写盘不能占住转发循环；base64 可以流式
  生成，但完整 envelope 的长度和最大占用必须事先计算。
- 隐藏/resize 发生在部分传输期间时，完成合法事务后隐藏；不能任意截断序列。
  不要对未知 parser 状态发送 CAN/强制 reset，避免改变原应用终端语义。

候选初始容量（工程起点，非产品资源保证）：输入→PTY 64 KiB、PTY→终端 256 KiB，
单次主题 envelope 不超过 256 KiB，每次 reactor 写调用不超过 16 KiB，每轮普通
工作量不超过 2 ms。只有本机压力测试证明后才能采用；跨 SSH 必须使用独立保守
档位。超出传输容量的主题资产按能力不满足处理，不自动降低画质/fps。

## 放置时的光标与坐标也是平台 gate

KGP `C=1` 只要求放置后不要推进光标；它不消除“先移动到放置起点”的副作用。
传统 ESC 7/8 或 CSI s/u 会使用终端的保存槽，不能默认该槽属于 PaneSkin：
原应用可能已保存位置、稍后才恢复。普通 CUP 再 CUP 也不能证明恢复 pending-wrap、
origin mode、margins、字符集/SGR 和 saved-cursor 状态。

推荐平台把放置封装为受验证的 `PlacementTransaction`，输入含明确的观察快照/
generation 和外层坐标变换，输出含事务边界；纯 core 只提交目标矩形。没有足够
终端状态恢复证据时，不执行光标移动式放置。不能通过污染应用保存槽实现“看起来
光标回去了”，也不能引入任意文本重绘补偿并声称透明转发。

这一 gate 需要目标 Ghostty 具体保存槽/模式语义和跨控制序列回归证明。若不能
在已选最小 VT 模型内保留完整相关状态，必须改放置机制或缩小可注入状态集合；
不能在设计文档中先宣称普遍安全。同步更新只避免中间画面曝光，不恢复终端状态。

tmux passthrough 绕过 pane 本地坐标变换，绝对 CUP 坐标面对外层客户端屏幕。
必须使用 pane 原点、client viewport/window offset、状态栏位置、cell 像素等
经验证的变换；pane-local (0,0) 不等于外层 (0,0)。多 client 的几何/字体/视口
不同时，一个广播 passthrough 字节串通常不能表达不同的放置位置；V1 保守暂停
这种拓扑的装饰并报告。目标模型先以一个显示 client、可验证几何、无 copy-mode
的状态为 gate，多客户端扩展不能只用“任一 client 可见”判定替代坐标能力。

来源：[KGP 布局](https://sw.kovidgoyal.net/kitty/graphics-protocol/#controlling-displayed-image-layout)、
[tmux passthrough 与 client viewport 手册](https://man.openbsd.org/tmux.1)。

## 查询隔离规则

**推荐**：只自动发带可关联 ID 的有限 KGP 查询；一个 bounded pending 表记录
request kind、ID、期限与 generation。只消费与自己请求匹配的 KGP 回复，其余
输入原样转发。保留过期请求的固定 ID tombstone，处理迟到回复；启动探测次数
有限，不在每帧产生新的无限账本。

不要在应用运行中自动发送 DA/DSR/光标位置等不可带唯一 token 的查询；与应用
并发查询相同报告时，原始字节流没有可靠归属信息。能力不足时禁用装饰，应用继续。
不在超时后“吞掉所有类似 CSI 回复”，不剥离应用自己的查询响应。

KGP 图像 ID 也不能无条件视为全局空闲；规范提供 image number 请求终端分配 ID。
tmux 目标路径能否返回带 ID 的回复必须实测（旧原型经 tmux 没有回复）。基础 query
成功也不能单独证明 a=f/a=a、双槽编辑和清理都支持。动态 probe、已验证版本/路径
与实测质量要分开记录；未知路径进入 no-art，而不是从终端名字猜测能力。

通用输入识别应限制候选缓冲长度和时间；bracketed paste 原样旁路，避免把粘贴内容
当作终端回复。输入完全模拟真实回复时无法从字节认证来源，此限制必须写入故障模型。

来源：[KGP 查询及 ID](https://sw.kovidgoyal.net/kitty/graphics-protocol/#querying-support-and-available-transmission-mediums)、
[请求图像 ID](https://sw.kovidgoyal.net/kitty/graphics-protocol/#requesting-image-ids-from-the-terminal)。

## tmux 可见性与清理

### 事实

- `allow-passthrough=on` 只允许可见 pane；`all` 才允许隐藏 pane。
- `window_active`/`pane_active` 是选中关系，不能当作所有 client 的像素可见状态。
- `window_visible_layout` 尊重 zoom；window 可被链接到不同 session。
- control-mode 的 format subscription 通知最多每秒一次；另有 window/layout/
  session/client 通知，不应把 subscription 当作即时安全栅栏。
- control-mode client 会影响 attached client 拓扑；可用 read-only/ignore-size/
  no-output 限制副作用，但仍不能当作普通终端 client 参与可见性计数。

来源：[tmux 手册](https://man.openbsd.org/tmux.1)。

### 推荐

组合根维护三态 `Visible / Hidden / Unknown`。只在完整新快照证明没有任何真实
显示 client 需要该 pane 时进入 Hidden；有任何 client 可能显示就不能按失焦清理。
新建/丢失 client、布局变化或观察失联使状态失效；先停止新增上传，刷新快照。

V1 用只读 tmux 命令采样完整拓扑（真实 client→session/window→可见布局、pane
mode/copy-mode、zoom），后台助手合并请求，避免在每帧 fork `tmux`。第一版可用
250 ms 可见时/1 s 隐藏时的候选采样间隔；这是轮询延迟，不承诺瞬时识别。
如果压力测试证明每会话 fork/轮询过高，再引入只读 control-mode 观察连接；
不先引入全局守护进程，也不安装/改写用户 hooks。

`on` 下后台删除不可达：先暂停并标记 `CleanupPending`，下次可见且注入仍安全时
定向清理、重建；`all` 路径可立即定向删除。都不自动修改用户配置。
最后 client detach 后不依赖终端保留图像；attach 后重建资源 epoch 并重新上传。
多个 client 对同 pane 的位置/像素/能力不同，统一 passthrough 的可移植放置未获
证据；这种拓扑先暂停 art 并报告原因，直到可以证明所有显示 client 都正确。

## 需要产品/验收明确的冲突

1. **共享链路绝对零延迟**：正在发送的字节、tmux 已排队 envelope 和终端解码不能
   被优先级队列撤回。推荐将目标落实为“主题不阻塞输入转发；应用输出在合法边界
   优先；无无界主题积压”，并用附加延迟界限验收。候选本地对照指标：p95 附加
   输入回显 ≤2 ms、p99 ≤10 ms、有效短测试最大附加 ≤25 ms；必须同负载基线配对，
   不是承诺测得结果。不同意这些候选值时应产品决定，不能默改原绝对措辞。
2. **后台立即释放 vs on 路径**：不改 tmux 配置时，无法保证隐藏后删除到达终端。
   推荐 on 仍可运行，但明确报告延后清理和后台资源保证较弱；要求严格后台回收的
   用户由 doctor 提示自行选择 all。若产品坚持统一严格保证，则 on 必须静态/无图。
3. **多 client**：默认保守隐藏该 pane 的装饰会影响用户可见行为，应由主设计列为
   V1 明确边界，而不是宣称已支持所有 tmux attach 拓扑。

## 最小验证集

| 边界 | 验证 |
|---|---|
| 原应用生命周期 | UTF-8/二进制输入、Ctrl-C、SIGTERM/SIGHUP、子进程信号退出、Ctrl-Z/fg、最终输出 drain、异常退出终端恢复 |
| 非阻塞正确性 | 注入 partial write/EINTR/WouldBlock；双方向饱和；应用字节逐字节一致；进程不忙轮询 |
| 协议事务 | CSI/OSC/DCS/UTF-8 跨 read；tmux 大小上限；四可见 pane 并发上传；应用自身 KGP 与装饰竞争 |
| 放置透明性 | 原应用先 DECSC、装饰放置、应用 DECRC；SGR/字符集/origin/margins/pending-wrap/宽字；pane offset、状态栏、client viewport、不同 cell 像素、多 client 几何不一致 |
| 查询 | 一字节分片、无回复、迟到/重复/错误 ID、应用同时 DA/DSR、bracketed paste 含回复文本；不吞用户/应用数据 |
| 可见性 | 分屏非焦点仍可见、zoom、copy-mode、window 链接、多 session/client、detach/attach、on/all、观察失联 |
| 预算/调度 | 本地 60fps + 固定 PTY 输出/输入负载，与无主题基线配对；报告传输字节、队列最高值和延迟分布；120fps 另测 |
| 故障隔离 | cache-reader 慢/失败、日志队列满/磁盘满、能力丢失、图层失败、主题数据错误；应用转发继续 |

本轮仅阅读文档和源码，未实施或运行新原型。源码引用截至 2026-11-01，分支链接
不是版本锁；实现前固定 commit/crate version。关键协议/可见性推断不能代替目标
Ghostty/tmux fork 上的实测。
