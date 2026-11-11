> Historical research: generic fallback references reflect the earlier D2 scope.
> D60 now limits V1 to Claude Code CLI and Codex CLI adapters.

# VT 状态、安全区域与适配器边界研究

日期：2026-11-01。状态：供 v2 架构评审使用的工程建议；未实施、未改变产品契约。
本轮只读本项目文档和公开官方资料，没有读取或修改 Agent Bloom 源码。

## 1. 推荐结论

推荐第一纵向切片采用 **`vt100` 屏幕状态库 + 独立的观测可信度监视器**，放在一个
窄的 `TerminalObservation` 边界后面。复用成熟状态模型，不从 `vte` 开始重写字符
网格。该推荐有明确限制：`vt100` 的 resize 不等同真实终端 reflow，因此 resize
后撤销全部区域授权，等待可识别的重绘重新建立可信状态；不能把库新补出的空白
当作真实终端空白。

`avt` 是有价值的替代候选，尤其适合需要主屏 reflow 和 dirty-row observer 的情形。
如果 Claude/Codex 录制样本表明“不发生完整重绘的主屏 resize”是常见场景，优先
比较 `avt`，而不是逐步给 `vt100` 添加自制 reflow。当前没有目标应用录制样本和
Ghostty 对照测试，故这是一项可被证据替换的依赖推荐，不是库选型验收通过。

最关键的原则：**屏幕模型告诉我们“推断的内容是什么”，可信度监视器决定
“这些推断能否用于装饰授权”。** 二者都不能代替应用适配器对功能区域的语义识别。

## 2. 官方源码核实的事实

本轮读取 crates.io 发布包 `vte 0.15.0`、`vt100 0.18.1`、`avt 0.19.0` 的 Cargo.toml
和 Rust 源码；临时只读副本位于 `/tmp/paneskin-vt-research/`。没有安装依赖或编译。
版本号用于明确本次研究对象，最终锁版本时应重新核查。

| 候选 | 许可证 / MSRV（发布包声明） | 已有能力 | 对 PaneSkin 的缺口 |
|---|---|---|---|
| `vte 0.15.0` | Apache-2.0 OR MIT / 1.62.1 | ANSI 流解析；print、execute、CSI/OSC/ESC、DCS hook/put/unhook 回调；解析中保留分片状态 | 只有语法解析，没有字符网格、滚动、主/备用屏幕语义；直接选它意味着自行实现大量终端状态 |
| `vt100 0.18.1` | MIT / 1.85 | 基于 vte；字符/样式/宽字符网格、cursor、擦除、滚动、主/备用屏幕；未处理 CSI/OSC/ESC callbacks | 宽度 resize 逐行截断或补空白，源码明确不符合多数终端；当前处理 47/1049，未处理 1047/1048；未实现 2026；DCS/APC 不暴露完整未处理回调 |
| `avt 0.19.0` | Apache-2.0 / 1.86.0 | 独立 parser 与 Terminal，可组合 observer；dirty rows、主/备用屏幕、主屏 reflow、1047/1048/1049、锚点 | 不能把所有不支持序列变成显式“不可信”：DEC mode 白名单外被过滤，DCS/APC 类流可被忽略；2026 未见实现；需要额外监视器 |

官方资料：

- [vte 文档](https://docs.rs/vte/0.15.0/vte/)；[Perform 源码](https://docs.rs/crate/vte/0.15.0/source/src/lib.rs)；[清单](https://docs.rs/crate/vte/0.15.0/source/Cargo.toml)。
- [vt100 文档](https://docs.rs/vt100/0.18.1/vt100/)；[parser.rs（含 resize 行为说明）](https://docs.rs/crate/vt100/0.18.1/source/src/parser.rs)；[callbacks.rs](https://docs.rs/crate/vt100/0.18.1/source/src/callbacks.rs)；[perform.rs](https://docs.rs/crate/vt100/0.18.1/source/src/perform.rs)；[screen.rs](https://docs.rs/crate/vt100/0.18.1/source/src/screen.rs)；[清单](https://docs.rs/crate/vt100/0.18.1/source/Cargo.toml)。
- [avt 文档](https://docs.rs/avt/0.19.0/avt/)；[parser.rs](https://docs.rs/crate/avt/0.19.0/source/src/parser.rs)；[engine.rs](https://docs.rs/crate/avt/0.19.0/source/src/engine.rs)；[清单](https://docs.rs/crate/avt/0.19.0/source/Cargo.toml)。

这些是发布源码观察，不代表与 Ghostty 的语义一致性或性能已测量。`vt100` 与
`avt` 都是嵌入式状态模型；采用其中一个不要求接入图形终端、PTY、渲染器或 TUI
框架。`wezterm-term` / `alacritty_terminal` 的完整终端模型不作为首选依赖：在当前
需求下尚没有证据证明其更大状态/依赖面是必需的。

## 3. 单向依赖与所有权建议

```text
会话原始字节流
   └─► TerminalObservation（私有使用 vt100 + 可信度监视器）
           └─► 只读 GridSnapshot / Damage / Trust / Epoch
                   └─► RegionPolicy（generic + 内置应用适配器）
                           └─► RegionLease
                                   └─► Scene planner / scene validator
```

- 原始应用字节继续由会话转发，禁止使用状态库的 `contents_formatted` 重构输出。
- 状态库不拥有 PTY、不执行 capability queries、不响应查询、不写终端。
- `RegionPolicy` 不接触库的可变对象；依赖 PaneSkin 自己的小型只读视图，避免
  上层与某个解析库公开 API 绑定。只抽象实际需要的 cell、cursor、screen kind、
  行/区域损伤、trust 和 epoch；不创建通用终端插件框架。
- Scene 不反向修改安全区域；布局结果始终是租约的子区域。
- Theme 提供组件、最小显示尺寸与布局档位，不能通过 manifest 宣告区域安全。
- KGP/backend 不参与文本识别，不知道 Claude/Codex 名称。

监视器复用运行时为了序列完整性而必需的 streaming framing 结果，覆盖 CSI、
OSC、DCS、APC 的起止和不完整状态。不能只依赖 `vt100::Callbacks`，也不能对
任意原始字节块做正则查找 ESC 字符串；分片与字符串内转义会导致误判。监视器只
分类影响信任的控制序列，不另写第二套字符网格。若 runtime framer 尚未提供这种
事件，必须把它列入会话层接口设计，而不是假装 parser callbacks 已覆盖全部协议。

## 4. 可信度状态与 fail-open

建议使用三类状态，终端状态、观测状态和授权分别存放：

| 状态 | 含义 | 装饰行为 |
|---|---|---|
| Untrusted | 刚启动、状态缺失、无法建模的屏幕操作、resize/reflow 未重建、观察流丢失 | 不授予区域；撤销现有租约；原始转发继续 |
| Tracking | 已知尺寸和屏幕状态正在更新，或同步更新事务未结束 | 跟踪但不新放置；会影响现有租约的输出先触发撤销 |
| Stable | 当前输出已解析完整、同步更新已结束、候选区域通过稳定条件 | 可以授予带世代的短期有效租约 |

以下情况至少撤销区域：进入/退出备用屏幕、scroll/erase 影响区域或其坐标、
cursor 进入保护边界、未知屏幕修改序列、应用图像协议、尺寸/像元几何变化、输出
观察丢失/超限、能力/可见性路径失效。已知 title/clipboard 等非显示操作可以白名单
为不破坏文本信任，但原应用字节仍按原顺序转发，不能因为监视器不执行而吞掉。

`CSI ? 2026 h/l` 作为同步更新边界由监视器识别。未结束时不以中间空白授予区域；
超时只能让宿主继续转发并隐藏装饰，不能替应用插入结束序列或自行认定它已提交。

恢复信任需要可解释的证据：已知完整清屏/重置加可追踪重绘，或已验证适配器的
重绘边界；单纯等待 N 毫秒不修复错误字符网格。主屏 resize 后如果没有能建立
一致状态的重绘，保持隐藏是正确结果。不能向应用发送额外 Ctrl-L 来强制重绘。

初始屏幕格子也应是 Unknown，不因状态库初始化为 blank 就认为真实屏幕为空。
可以根据应用从启动起完整受控的屏幕初始化操作逐步标记 Known；不读取终端旧
scrollback，不清用户屏幕来让模型成立。

## 5. Generic 稳定空白检测：可实现范围

**推断**：`generic` 的职责是发现“当前已知模型里的稳定、可撤销空白”，不能
证明空白不是 prompt padding 或菜单背景，也不能预测应用下一次重绘。因此不能
以“空白持续一段时间”为依据声称获得了任意 TUI 的语义装饰槽。

建议保守规则：

1. 只在 Known、Stable 的当前可见 viewport 搜索；不使用 scrollback 或 reflow
   后推测出的空白。不在未完成控制序列、同步更新或 resize 事务中授予。
2. 空白要求 glyph 为空/普通空格，无宽字续格、结合符内容、inverse/underline
   等可见装饰；排除非默认或不一致背景、未知超链接状态、未知图形覆盖。
3. 排除 cursor 所在行及周边 guard、最近活动输入区域；已知适配器的保护区域
   优先扣除。guard 与稳定时长是需样本调优的工程参数，不能将固定数字当安全证明。
4. 找到轴对齐矩形后，要求区域及 guard 在连续输出观察间保持一致；只有经过
   真实时间与输出事件检验才能稳定，单一空闲快照不足。计时只影响候选变稳定，
   不能延迟原应用转发。
5. 每次新输出先更新观察结果；若会写入/滚动到授权区，撤销租约，再在合法终端
   序列边界撤下装饰，随后保持原应用字节顺序。不能等下一帧动画 tick 才发现覆盖。
6. 没有可靠区域时不显示主题；候选很小则按 D42 隐藏组件/整个主题。

单写入调度需要在转发应用输出与撤销 placement 之间定义协议安全顺序；这与
严格“主题永不增加任何延迟”的措辞有物理共享通道冲突，不能由区域策略自行
解决。对任意未来写入实现绝对零覆盖与绝对零等待不能仅由这些启发式规则证明。

**必须保留的产品边界**：D2 要求 generic fallback，D3 要求保护功能区域。
V1 可以提供上述保守 fallback 并对已验证应用录制测试给出证据；“所有任意 TUI
的空白都可安全覆盖”不是现有范围。若产品要严格保护包括无文字的语义区域，则
必须有应用适配器/显式 slot 契约；不能静默把 generic 描述成等价保证。

## 6. Claude/Codex 适配器职责

建议首版适配器为**内置、版本化的宿主策略**，使用可声明的数据表，但暂不开放
可执行第三方 adapter。公开 adapter 包格式属于新接口，应另行设计而非由主题夹带。

适配器输入：只读屏幕视图、近期 Damage、应用启动身份/可选版本、终端模式、
几何世代、当前状态可信度。启动命令用于选择候选，不是安全授权证据。

适配器输出：

- 已匹配的应用界面状态与证据等级；无法识别就返回无匹配。
- 功能保护区（prompt/input/status/error/menu），其优先级高于装饰区。
- 声明的装饰槽候选、有效条件和布局意图；最终仍经安全区域验证。
- 明确的“此屏幕禁止装饰”状态及原因码。

匹配必须组合多个稳定锚点、相对几何和模式，不使用单条可出现在用户正文中的
品牌字符串。适配器不能修改输入、删除/替换应用文本、绕过全局裁剪，不能在失败
后复用旧匹配。应用界面版本变化或菜单出现应撤销旧授权，不盲猜新坐标。

测试录制使用脱敏合成 fixture，覆盖已验证 Claude/Codex 版本。用户实录必须显式
选择且先脱敏；默认日志不保留屏幕文字。适配器发现的错误只写结构化原因和计数，
不向运行 TUI 打印，也不自动读取会话历史。

## 7. RegionLease 与 resize/scene 世代

建议租约包含：session identity、geometry epoch、screen epoch、observation
revision、adapter/policy identity、批准矩形、保护区摘要和撤销 token。

- 观察 revision 每次相关输出推进；普通无关更新不必全场景重建，但相关 damage
  必须撤销 token。
- resize/cell-pixel change、屏幕切换、reflow 不可信、可见性终端副本变化推进
  epoch；旧租约、旧布局和待发放置一律失效。
- writer 在真正开始 graphics 提交前验证 epoch/token，不能只在布局计算时验证。
- resize 事务：撤销 → 在协议合法边界删除/撤下所拥有 placement → 更新尺寸与
  状态 → 等待可信重绘和 settle → 选布局/素材档位 → 校验完整场景 → 重放。
- 再次 resize 取消旧事务；只有最新世代可提交。动画保留暂停逻辑时间，不能把
  缓存读取完成或旧上传完成当作自动可见许可。
- 同步更新可增强视觉提交，但不是终端提供的跨图层 ACID 事务；未支持时整个
  resize 期间保持隐藏，不能逐层即时重放来假装原子性。

## 8. 最小验收矩阵与证据

| 检验 | 必须证明的结果 |
|---|---|
| 分片、UTF-8、超长/不完整 CSI/OSC/DCS/APC | 任意切块产生相同观察或显式 Untrusted；原始输出字节不变；不无限累积字符串 |
| cursor/erase/insert/delete/scroll region/wrap | 与受支持 Ghostty 路径的 fixture 结果一致；影响授权区时及时撤销 |
| CJK/emoji/结合符/宽字边界 | 不把续格当 blank；宽度不一致时失败隐藏，不靠字符串长度计算列 |
| 47/1047/1049 与主/备用屏幕往返 | 模型支持或明确失信；旧租约绝不跨 screen epoch 复用 |
| primary reflow/alternate resize/连续 SIGWINCH | 未知期隐藏；不把补出的空白授予；只有最新尺寸重绘后整体重放 |
| 2026 分片开始/结束/缺结束/超时 | 中间帧不授予；超时不篡改应用控制流；装饰隐藏 |
| 应用 KGP/Sixel/其他未知显示协议 | 不把未记录的图像覆盖误认为 blank；失信后转发继续 |
| generic 空白/彩色空格/光标/菜单/状态栏 | 只在满足条件时显示；输入与菜单出现触发撤销；无空间则正常无装饰 |
| adapter 正向/误锚点/应用版本变化 | 用户正文里的锚点不能授权；无法确认时回到保守无匹配 |
| stale scene/缓存完成/resize 与输出交错 | token 失效后无新放置；旧 epoch 不能恢复图层 |
| 观测处理异常/资源预算耗尽 | 降为无装饰继续转发；日志有明确原因；不终止应用 |
| 录制差分与真实终端视觉 | 合成目标应用录制验证状态与保护区；真实 Ghostty/tmux 验证撤销顺序和残影 |

不需要在设计阶段实现这些测试，但最终库选型必须用这套目标样本做 differential
replay。单纯跑第三方库自己的单元测试不能替代 PaneSkin 的终端矩阵。

## 9. 未决项及决定所需证据

- **状态库最终选择（工程负责人）**：收集目标 Claude/Codex 的脱敏输出 fixture，
  比较 vt100 与 avt 的 grid/cursor/alt/resize 行为及固定内存成本；若 reflow 差异
  不能由保守重新授权覆盖，选 avt 或更匹配的成熟状态库，不扩写自制 emulator。
- **通用模式的语义保证（产品/架构负责人）**：若要求无文字功能区域也有绝对
  保护，需要显式 slot 或应用 adapter；稳定空白只能给有界保守策略与实测范围。
- **输入区排除规则与稳定阈值（工程负责人）**：使用菜单、输入框、状态区和
  快速局部重绘 fixture 调优；先确认可观测性，再确定数值。
- **协议交错与撤销延迟（会话负责人）**：KGP/tmux 实测合法让出点和延迟上限；
  是安全区域撤销成立的必要条件，不能由 VT 库解决。
- **第三方 adapter 格式（公开接口设计）**：V1 先内置策略；如果开放格式改变
  已确认范围或主题公共格式，明确提交产品评审，不自动加可执行插件系统。
