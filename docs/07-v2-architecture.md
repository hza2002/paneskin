> 2026-11-11状态更新：总体架构已接受并授权分阶段开发，见[开发计划](10-development-plan.md)。
> 下文未测能力和格式细节仍需工程验证；历史“未授权实施”措辞由本状态更新取代。

# PaneSkin 总体架构与分层接口评审稿

2026-11-11收敛。**整合提案，尚未批准实施。** 产品契约为
[已确认决策 D1–D57](02-confirmed-decisions.md)；本文替代此前按追加修订组织的架构稿。
模块与接口为推荐，性能数字为候选预算，旧实验为观察，未决项集中在第13节。

## 1. 产品模型与设计取舍

PaneSkin包裹现有TUI，提供受限图标/文字替换、原内容复用和区域装饰。用户统一
表达“目标 → 内容＋可选布局”。主题包含共享素材和应用专属绑定；Claude/Codex
首版同时支持。适配器识别目标，主题选择内容，通用核心不包含应用特化分支。
原内容是结构化来源，不是任意ANSI回放。复用保留源；移动另外要求源消除权限和
恢复证据，不扩展成任意TUI重排版。应用输入及未授权目标输出保持原样。

按APOSD的信息隐藏原则比较两种设计：

| 方案 | 优点 | 主要代价 |
|---|---|---|
| 旧稿：纯core、platform、共享model，由入口编排每一步 | 纯逻辑易隔离 | 入口要理解匹配缓冲、租约、槽状态和写入时序；共享model扩散内部类型 |
| 推荐：会话、呈现、资源库三个深模块，外接应用适配器 | 每个模块封装完整责任，入口只配置并运行 | 会话内部复杂，必须用不变量与故障测试约束；不能用“深”掩盖无边界的大对象 |

最小方案是单个代理循环嵌入识别/替换/播放；需要复制状态和错误恢复知识，不能
满足两应用与独立主题的维护要求。推荐按隐藏的知识分模块，不按执行步骤分层。
逻辑模块先于crate拆分；不为每个动作创建服务/trait，不引入全局事件总线。

依据：[Ousterhout关于信息隐藏、深模块与两种设计比较的课程资料](https://web.stanford.edu/~ouster/cgi-bin/cs190-spring15/lecture.php?topic=complexity)。
以下为本项目推导，并非这些资料已证明终端实现安全。终端/PTY/缓存证据见
[运行边界](reference/runtime-boundaries-research.md)、[终端安全](reference/terminal-safety-research.md)、
[缓存播放](reference/cache-playback-research.md)、[旧替换定向核查](reference/replacement-research.md)。
专项报告中的旧crate划分由本稿取代，其协议证据继续适用。

## 2. 模块、所有权与接口

### 2.1 隐藏什么复杂性

| 模块 | 独占的知识/可变状态 | 提供的完整能力 | 不泄漏给调用方 |
|---|---|---|---|
| Session 会话 | PTY生命周期、原始/显示预测、匹配暂存、授权代次、输出顺序、查询归属、实际图像资源 | 运行应用并应用合法呈现，失效时保全原应用；返回退出结果和诊断 | termios、半序列、cursor保存、KGP槽和撤销顺序 |
| Presentation 呈现 | 有效绑定、布局、素材变体、逻辑播放时间与期望画面 | 根据目标/内容/能力/时间生成通用呈现计划或不可呈现原因 | 布局档位细节、帧索引选择、组件依赖及暂停计算 |
| Assets 资源库 | 主题解析、缓存身份/索引/验证、读取worker、lease、发布/GC | 打开可用主题，提供有界已验证素材；显式构建/检查/回收 | 路径、offset、hash、锁顺序、临时目录及Python启动细节 |
| 应用适配器 | 启动模式识别、应用特有输出/布局知识、识别过程状态 | 从只读原始观察中提供目标、原内容和有界替换证据 | Claude/Codex匹配规则；不读取主题、不写终端 |
| CLI | 用户配置与命令意图 | 选择候选适配器、组装运行选项、调用会话或资源工具、显示结果 | 不持逐帧状态、不逐字节协调上述模块 |

Session内部的TerminalState、OutputTransaction和图形backend可有独立私有模块，
但观察、授权撤销与实际写入的正确性归Session统一负责。Presentation决定“希望
显示什么”；Session决定“现在能否安全提交”，各自只有一份权威状态。Assets只
报告读取完成/失败，不能推进播放时钟。共享进程不意味着共享可变所有权。

### 2.2 分层与编译依赖

推荐首版两个crate：`paneskin-runtime`库与`paneskin`可执行入口。前者是应用无关
核心，包含上述三个深模块；后者包含CLI和内置应用适配器。核心提供通用观察、
几何与安全校验，不自行发现应用语义目标。首版只支持Claude Code CLI与Codex CLI；
未来应用通过相同适配器契约接入，外置加载机制另审。

```mermaid
graph TD
  CLI[paneskin: CLI] --> Session[runtime: Session]
  CLI --> Adapter[内置 Claude / Codex 适配器]
  CLI --> Assets[runtime: Assets]
  Adapter --> Contract[runtime: adapter 契约]
  Session --> Contract
  Session --> Presentation[runtime: Presentation]
  Session --> Assets
  Session --> Backend[私有终端状态 / writer / backend]
```

箭头为代码依赖，不是事件先后。Session通过注入的适配器契约调用识别，不依赖
Claude/Codex实现；这是特化依赖通用契约，不形成runtime→CLI的反向依赖。
Presentation只接收已验证内容描述/句柄，不打开缓存；Session协调异步完成并
交回领域结果。内部类型归所属模块，公共API仅暴露真正边界类型；不建全能model
crate。主题schema与缓存schema分别归资源库的格式模块，通过导出文件供Python
共用，不将运行期状态机自动变成永久公开格式。

拆包依据是独立发布、复用或编译隔离的实际需求。未来可抽出adapter契约crate；
现在不承诺Rust动态ABI，不强加IPC/Wasm，也不靠trait覆盖所有内部函数。

### 2.3 最小层间契约（语义，不是最终代码签名）

| 契约 | 产生→消费 | 必须包含/保证 |
|---|---|---|
| ObservationView | Session→适配器 | 原始应用观察的只读有界视图、流范围、模式、damage、screen/geometry代次；不暴露终端句柄 |
| TargetUpdate | 适配器→Session | 当前完整目标候选快照，包含观察代次、稳定语义ID、实例/修订、来源范围、布局约束、可读/可替换能力和证据；明确缺席/不确定/识别不可用，Session才签发有效授权 |
| OriginalContent | Session确认的适配器结果→Presentation | 支持的文字/样式/字符图案快照与来源token；不含任意控制序列，来源不得指向主题输出 |
| ResolvedTheme | Assets＋用户覆盖→Presentation | 按适配器契约选出的绑定、通用内容树、素材描述；不暴露缓存锁和磁盘offset |
| PresentationPlan | Presentation→Session | 有效代次、来源/目的地授权要求、文字效果和图层期望、恢复所需证据；一次绑定的源修改与目的地呈现作为整体校验 |
| CommitOutcome | Session→Presentation | 已发送/过期/能力不足/失败及影响范围；发送完成不等于屏幕已呈现，不用boolean掩盖部分完成 |
| VerifiedAsset | Assets→Session | 有界且已验证的PNG字节/尺寸或不可变内容句柄；生命周期内部维持lease，调用者不管理锁步骤 |

公开内容为文字、图像、动画；组合是布局容器。原内容引用是一种来源而非第四种
渲染后端。目标契约区分原内容读取、源替换与目的区域使用权限；读到不等于可擦除。
契约具体字段留给schema设计；这里已规定责任、前置条件和失败结果，避免一个
通用execute接口隐藏完全不同的副作用。

适配器边界采用声明与识别两项职责，详见
[适配器契约§2.1](reference/target-binding-contract.md#21-内部识别接口的工程方案)。
完整快照描述结果，不要求完整重扫或重绘；Session计算差异，重复意图不重启
播放或重复分配资源。失效授权先按damage撤销，不能依赖适配器及时发送删除事件。
异步素材完成只是资源就绪通知，不自动提交显示：Session仍需检查当前意图与授权。

### 2.4 三条完整路径检验

**文字替换**：适配器识别原header，返回来源证据；Presentation求值主题文字；
Session确认原字节仍在有界暂存、字符占用与终端状态效果可保持后替换并转发。
不确定/超时/超限则原字节只释放一次。纯文字不经过图像缓存或KGP。若识别完成时
原字节已经发出，不能回头“替换流”；只能使用单独通过验证的覆盖机制或保留原文。

**原内容复用**：适配器提供结构化源快照，主题把它绑定到另一个已授权目标；
Presentation生成文字/字符图案计划，Session验证来源与目的地代次后呈现。
源更新生成新修订；源失效撤销引用，不继续显示陈旧快照。复用默认保留源位置。
需要移动时，先验证源抑制与失败恢复，再将两端纳入同一提交；不能恢复的机制
不准入移动能力，保留复用。V1不搬运任意输入控件，不映射新的交互语义。

**动画装饰**：适配器提供区域；主题绑定clip；Presentation根据有效时间和布局
选择现有variant/帧，Session向Assets请求素材，再以同一授权复检并提交。Session
拥有KGP两槽和写入游标，Presentation只拥有逻辑播放位置。用户输入持续优先处理，
原应用更新与动画在预算内并行。目标失效时Session先撤销显示再转发冲突内容。

这三条路径都使用目标绑定，却不要求文字调用帧播放器，也不要求适配器管理writer。
新增TUI只增加识别实现和fixture；若新增需求需改变通用能力，应单独说明原因。

## 3. 会话生命周期、主题选择与线程

可执行程序及参数选择适配器候选；help/version/机器输出默认直接运行，歧义支持
显式适配器指定。实际目标识别仍是修改前提。主题候选取用户范围、适配器契约和
所需缓存有效性的交集；指定主题不偷偷替换，随机每会话仅一次，空集合运行原应用
并诊断。未知缓存先异步检查，启动不扫描全部pack；逐帧验证仍可能在后来发现损坏。
空间不足或目标未出现不淘汰主题；resize/恢复/后续能力失败不重新抽选。

主题可以支持一个或多个已支持应用，共享素材、分别布局；首版不提供generic绑定。
用户覆盖 > 主题默认 > 适配器默认布局；安全约束独立校验。主题完整发布、素材在
bundle内复用，不先做跨主题全局增量编译。字段详见[绑定契约草案](reference/target-binding-contract.md)。

实现收敛：每会话使用一个私有monitor持有子PTY的会话首进程身份，应用运行在其
独立前台进程组，避免孤立进程组忽略Ctrl-Z。monitor随本次会话结束，不是daemon；
通过固定大小控制消息报告应用停止/退出并统一发送信号，应用字节仍由Session
直接代理。此进程与日志worker计入后续资源实测。见
[作业控制证据](reference/job-control-research.md)。

Session生命周期：创建PTY并启动应用 → 持续转发与观察 → 条件满足时启用绑定 →
独立暂停/撤销/恢复 → 子应用退出、drain尾部输出、有限清理、恢复终端、返回结果。
缓存、完整健康检查、Python和探测不阻塞应用启动；初始目标未获授权。

单个`polling` reactor在Session内部独占可变运行状态；Assets使用有界读取worker，
日志使用成熟异步writer。无事件时等待I/O/最近deadline，不空转。CLI只运行Session，
不接收每一帧/锁完成事件。采用rustix-openpty/rustix/std Child与signal-hook方向，
保留argv、环境、工作目录、窗口尺寸、退出码/信号；不拼接shell命令执行。

tmux拓扑查询在有超时、可合并请求的后台工作中完成，不在reactor阻塞执行，也
不每帧fork。各会话独立，共享磁盘缓存；无全局daemon。暂停可释放帧buffer和
终端资源，逻辑位置保留。临时缓存lease由Assets句柄管理。

退出先停止新增呈现，处理子PTY尾部；主题清理不能无限等回复。终端不可写时
尽力恢复本地termios并记录未清理资源，不能声称外层终端已恢复。信号handler只
通知reactor，不执行复杂操作；SIGKILL/OOM/代理硬崩溃不承诺应用透明继续运行。

## 4. I/O、查询与公平性

依照 D48，应用持续更新与动画可以并行呈现。应用活动本身不是暂停条件；采用
有界公平调度，在响应预算内给予动画发送机会，不能因应用持续输出而无限饿死
动画。短暂拥塞丢弃过期帧；区域失效撤下装饰，持续能力不足按 D35 暂停并诊断。
应用优先与有界附加延迟方向已按D61确认，阈值仍待实测。D63规定持续性能不足
暂停当前会话的受影响动画，不自动重试或降质；正常生命周期暂停仍自动续播。
内部保留独立暂停原因，resize/目标恢复只能清除对应原因，不能清除性能故障暂停。

- 应用输入与非替换目标输出保存原字节顺序；授权替换遵守第2节，不从屏幕模型
  重建整份应用输出。
- 每轮优先处理输入；read/parse/write 均限制单次字节与工作量，不能持续 drain
  一个就绪 FD。工程起点为每次 write≤16KiB、普通工作每轮≤2ms，再用压力测试
  调整。适配器识别调用同样限制每次输入与CPU工作量，不做文件/网络/子进程I/O；
  内置实现以可中断的有界批次处理，不能靠调用后计时假装能抢占阻塞函数。观察
  超预算先撤销装饰信任，原始转发仍有公平调度。
- writer 保存部分写入 offset，WouldBlock 时等待 writable，不阻塞 reactor。
- 应用数据不可因主题预算被丢弃。应用队列达到上限时对对应源使用正常 I/O
  背压；暂停全部主题入队。输出终端自身阻塞时不能承诺应用输出无限前进。
- 主题只保留每层最新意图；过期且尚未发送的帧直接替换。一个会话只允许一个
  图像传输在途，控制清理不与新的主题帧竞争。
- 未完成 ESC/CSI/OSC/DCS/APC 内禁止插入装饰；framer 有长度/状态限制，超限
  不缓存整段应用字符串，而是继续转发并撤销装饰信任。
- 一次 KGP 分块传输完成前不能插入其他 graphics escape。tmux 多 pane 还会
  共享外层终端流：需要验证完整传输封装和原子转发边界，不能把 4KiB chunk
  当作全终端可抢占边界。每个 transport 独立限制编码后 envelope 长度，写入前
  校验；4MiB 资产上限不代表 tmux 能传4MiB。候选 envelope≤256KiB，目标fork
  的上限及延迟实测后确定；超限资产在该路径不准入。具体门槛见第13节。
- 用户输入转发不等待主题上传完成；应用输出只能在合法协议边界优先。已写入
  内核/终端的字节不可撤回，不将“最高优先级”宣传为零附加延迟证明。

查询所有权由显式 pending-query 表管理：只消费能关联到 PaneSkin 查询的响应；
应用自身请求的响应继续送回应用。优先使用带自有 ID 的探测。无法区分的无标记
查询不在应用运行中抢发，使用显式 doctor 测量或已有可信信息；绝不吞掉所有
“像终端回复”的用户输入。超时/分片/晚到回复/伪造相似输入均需要测试。

## 5. 终端观察、安全区域与适配器

Session封装两种视图：原始应用观察供识别和原内容引用；已提交显示预测供目的
区域安全判断，包含我们实际写出的文字，图像另有覆盖账本。推荐先用成熟库的
两份状态实例作正确性基线，分别计入内存预算，不做自制增量屏幕优化。原始观察
可领先writer；已提交预测只能随实际写出推进。准备态另行记录，部分写入不能
提前承认整个事务完成；screen-present未知时不把预测称为真实屏幕。

适配器只得到窄只读视图，不依赖VT库类型；Session把来源范围存为不透明授权，
Presentation不需要字节offset。源快照包含实例、revision、screen/geometry代次。
空白检测只能辅助适配器判断，不能独立签发应用源内容抑制授权。

第一候选为 `vt100` 屏幕状态库加独立 TrustMonitor，不自己实现字符网格。
它不拥有 PTY、不回答终端查询、不写终端。resize/reflow、未知屏幕操作等超出
模型可信范围时立即失信；若目标录制样本经常无法重建，改评估 `avt`，不向 vt100
不断补自制 reflow。最终选择以 fixture differential replay 为门槛。

观察可信度：Untrusted → Tracking → Stable。等待时间只能证明已知区域稳定，
不能把错误状态变正确。初始格子不是已知空白；resize 后补出的空白不能授权。
已知完整清屏/重绘或经过验收的适配器边界才可重新建立可信状态。

区域授权 `RegionLease` 包含 session、screen/geometry epoch、region、保护区、
policy identity 与撤销 token。相关输出、滚动、cursor 进入、菜单、屏幕切换、
未知图形和可见性变化都可撤销。writer 开始提交前再验 token；旧帧读完不能恢复
已撤销场景。无关区域输出不必导致整个主题闪烁。damage 使用解析期间触碰/
擦除/滚动的事件并集，不能只看 batch 最终 grid diff。

冲突应用字节转发前，必须在合法协议边界先撤下覆盖该区域的旧 placement。上传
期间租约失效时，完成不可截断传输后再次复检，禁止 select/place；每次可见提交
前都复检，部分提交失效则撤销已放置层。撤下所需的不可抢占延迟计入第13节，
不能以 token 已失效代替屏幕上旧图已消失。

Claude/Codex 适配器首版内置、版本化，读取只读观察视图，以多个锚点+相对几何+
模式识别保护区与装饰槽。命令名只用于选择候选，正文里的品牌词不构成授权。
识别失败撤销旧匹配；主题不得提供可执行 adapter 或自行扩展安全区域。

按D60，首版不提供generic空白回退。空白、damage与保护区检查是供适配器使用的
通用底层能力，不代表未知应用的语义授权。无适配器或识别失败时保留原应用显示。
未来新增应用以适配器提供目标契约，继续复用同一呈现、缓存和终端后端。

原内容移动必须在源修改前备好目的地资源与恢复计划；源抑制限定为已验证的
状态等价操作。提交前失败原文直通；源已抑制后目的地失败，只有源位置仍属本
事务且代次有效时才恢复结构化原内容。源已被应用重写/滚动/切屏时不得回放旧
快照覆盖新内容，停止后续抑制并撤下自有目标。任何不能满足fail-open的机制
不启用移动能力，保留不抑制源的复用；不能以“尽力恢复”代替验收。

## 6. 场景协议、几何与 resize

场景是内部数据协议，不是主题发送终端命令的 API。`ScenePlan` 包含 scene epoch、
lease token、逻辑 canvas、layout tier、layers 和预构建 fallback 引用。

每层包含稳定 `layer_id`、component/clip、variant、完整可见 source 边界、目标矩形、
z、visible、priority。内部几何用不同类型区分 CellRect、PixelRect、LogicalRect；
同一值不能在三个单位间隐式转换。所有计算整数/有理数化，边界校验使用 checked
arithmetic。source bbox 保留 clip 全运动并集的固定原点，不能逐帧裁剪漂移。

- V1 z 是宿主分配的非负图层顺序，按 `(z, layer_id)` 稳定排序；应用保护区始终
  优先于任何 z。validator 为可重叠层分配唯一 backend z，不以发送顺序保证同z
  叠放。允许装饰层之间显式重叠，不以透明度绕过安全区。
- 使用 PNG 自身 alpha；不增加运行时 opacity/filter/blend shader。
- 目标矩形必须完整位于租约中。正常 contain 不裁切素材；安全区域缩小时重新
  布局或隐藏，不裁掉主图来强行塞入。后端 clipping 是防越界保护，不替代布局。
- 布局档位由主题列出最小空间、组件集合与优先级；分辨率变体独立选择。升级
  分辨率/布局需要跨过阈值并稳定，降到不安全空间立即隐藏；不让迟滞覆盖内容。
- 宿主原生文字走同样授权和 writer；主题文本禁止控制字符/任意转义。光标移动、
  pending-wrap、origin/margins 和应用保存的 cursor slot 必须保持。不能以 ESC7/8
  覆盖应用自己的保存状态；此 gate 同样约束移动光标定位的图像 placement，
  `C=1` 不消除先前 CUP 的副作用。未验证模式下禁止相应放置。
- native copy 默认与图像矩形分离；文字 footprint 也需授权和撤销。在冲突应用
  输出前撤销自有文字，应用已重写后禁止盲目擦空；无法证明安全则禁用该文字模式。

Resize：Invalidate → Withdraw → AwaitTrustedLayout → Prepare → Commit。
收到 resize 立即推进 epoch、暂停时间线、取消旧待发意图；尽早 resize 子 PTY，
不等主题稳定。撤下旧 placement 后等待可信重绘和约 200ms 几何稳定候选窗口，
选择已有布局/分辨率与暂停帧，然后完整校验新场景。

Prepare 先预检全场元数据，再逐帧有界读取、验证并上传无 placement 资源，不
要求全部 PNG 同时驻留。先收回旧资源；准备中与显示中的资源合计也不得超预算。
Commit 前所需终端帧已准备好；全部 placement 使用同一有效 epoch。支持且不与
应用同步更新冲突时，使用同步更新包住一次 scene commit；否则保持隐藏并串行
重放。协议没有跨图层 ACID 保证，需视觉验收；失败则撤下本次部分提交，使用预构建
组合 fallback 或隐藏。应用自己的同步更新期间不嵌套/强行结束其事务。

## 7. 主题与 Python→Rust 缓存契约

公开字段以版本化 schema 为准，不把内部 crate 类型直接公开为永久 API。
Assets格式模块通过 schemars 导出提交的 JSON Schema；Python 使用同一 schema。
跨字段规则用双方共享有效/无效 fixtures 验证，避免只做 JSON 形状验证。

作者声明与生成缓存索引分别成格式，不将下表所有字段都要求作者手写。
文字替换、组合动画和原内容引用的最小语义实例见
[绑定契约§8](reference/target-binding-contract.md#8-主题作者视角的最小实例评审提案)。
这些实例用于公开格式评审，不是已发布配置；纯文字绑定不需要图像缓存或Python。

| 对象 | 必需信息与规则 |
|---|---|
| theme | format version、theme id、适配器契约兼容范围、每应用bindings、共享内容/素材、layout tiers、fallback；可选可信 build 入口 |
| component | id、逻辑边界、最小可读尺寸、缩放规则、priority、clip 引用 |
| clip | id、static/intro/idle、整数微秒 duration、native/recommended fps、公共帧时间线、loop 规则 |
| variant | id、width/height、source bbox/origin、对同一时间线的 frame references；不同档位不能改变片长/相位 |
| frame | offset、length、SHA-256、duration/时间线引用；PNG dimensions 必须与声明匹配 |
| cache manifest | schema/builder 版本、输入依赖摘要、bundle 文件长度/哈希、components/clips/layout 引用与预算摘要 |

布局/时间线引用无环；offset/length 不越界、不重叠到非法段；时长正值、累计不溢出；
所有 source 路径限制在 theme root，拒绝隐式网络输入和路径穿越。主题 build.py
仍是已确认的可信代码边界，并不宣称被 sandbox；只有显式 build 才执行。

缓存采用 `objects/<artifact-id>/{manifest.json,frames.bin}`；artifact-id 为最终
manifest 原始字节 SHA-256，manifest 含 frames.bin 哈希。build-input key 与
artifact-id 分离，通过小 ref 文件连接；避免要求 Python/Rust 各自实现 JSON
canonicalization 得出相同字节。所有构建相关素材、参数、builder/schema/编码器
身份参与 build key。V1 以完整主题为发布单元，包含组合 fallback；pack 内可复用
相同 PNG，不先引入跨 bundle 的组件依赖图或增量编译器。

同 key 构建锁只保护该构建；临时目录与目标同文件系统。完整生成、校验、flush/
必要 fsync 后 rename 发布 immutable object，最后原子更新 ref。失败保留旧 ref，
不发布半缓存。播放持共享 lease；GC 仅 try-exclusive 删除未使用对象，不等待正在
使用的缓存释放。构建不持旧 artifact 排他锁，不能阻塞旧会话。
读者在短时 catalog 共享锁内解析 ref 并取得 artifact lease，随后释放 catalog；
发布/GC 使用 catalog 独占锁，GC 对 lease 只尝试不等待，避免打开与删除的竞态。

run 只读并校验；manifest 与首次使用帧的校验不在 reactor 做，不在启动时扫描
整个 pack。完整 pack 校验属于 doctor/build；所需帧验证完成前不显示相应层。
正常启动不修复；doctor 检查但不执行主题代码。同 artifact-id 的损坏对象不能
直接覆盖非空目录：显式 build 在 catalog 排他锁内 try-exclusive 旧 lease，忙则
报告占用；空闲才隔离旧对象、发布已验证对象并切 ref，禁止让两个 lease inode
同时代表同一对象。正常发布不同 artifact-id 不等待旧读者。
frame PNG 哈希、尺寸和预算在发往终端前验证；原始 PNG 字节只做 base64 传输，
运行时不解码为全帧像素、不重新编码。

## 8. 时间线与严格双槽生命周期

有效播放时间来自单调时钟减去隐藏/暂停时长，不来自发送帧数量。依据整数时间线
选择当前帧；漏过 deadline 直接选当前时间对应帧，不追赶播放所有过期帧。
intro 播一次后进入 idle；隐藏/resize 暂停，恢复先呈现暂停位置，再推进时钟。
clip samples 是时长唯一权威，variant 共用 sample 数/时长/相位；fps 用正有理数。
目标身份与位置分离，遵循D58：同一目标暂时消失时保留绑定并暂停关联动画，
可靠重现后使用新授权继续；适配器负责逻辑连续性判断，Session拒绝旧位置提交。
静止段按下一内容变化唤醒，不维持空转 tick。

按D59，独立绑定分别保存播放进度，同一绑定内组合组件共享有效时间；组合intro取
最长时长，较短组件保持末帧后共同进入idle，各idle按自身周期取模。整会话隐藏/
resize暂停所有相关进度。不增加公开时钟或跨目标同步配置。共享时间不扩大故障
范围：可选组件失败可单独隐藏，必要组件缺失导致组合不成立时按D42隐藏组合。

每动画层状态：Unallocated → Priming → Ready(A/B) → Uploading(other) →
Select(other) → Ready(other)。上传完整成功/后端允许提交后才选择非当前槽。
失败不展示半帧：保留当前完整帧或隐藏该层。不能追加第三帧，不能不断新增 frame。

Idle 的静止段是同一 clip 中的长时长帧：进入静止时将该 PNG 写入非当前槽并选择，
随后不重复上传；下一运动从另一槽继续。无第三静态槽。真正独立的静态组件才有
自己的单帧 layer/image ID，且计入静态资源预算。

初始不可见会话不上传。可靠确认隐藏后暂停、清空待发主题帧并尽快释放拥有的
图像，保留逻辑进度与缓存引用；恢复重新验证 lease 和几何后按需上传。
无可靠不可见信号时不以失焦猜测。多 client 情况按“任一 client 仍可见”判断；
图像副本存在于各终端，不能把同一 tmux pane 的一个 image ID 当成唯一全局副本。

## 9. 资源预算与能力政策

以下是**提交评审的默认工程预算，不是已测保证**。不把 PNG 字节、像素账本、
进程 RSS 和终端 footprint 混为一谈；最终资源承诺需新运行时验收。

| 资源 | 建议默认上限 / 行为 |
|---|---|
| 场景 | 8 层，其中最多 2 动画层；所有可见层合计预算 |
| 单 source | RGBA 展开不超过 16 MiB；单 PNG payload 不超过 4 MiB |
| 终端像素账本 | `4 × (2Σ动画源面积 + Σ静态源面积)` ≤32 MiB/会话；不含终端纹理/池，不声称 footprint ≤32 MiB |
| 主机主题 buffers | 合计 16 MiB，包含活跃/待发 PNG 与编码暂存；按字节 admission，不能每队列各自16 MiB |
| 主题请求 | 每层1个最新 desired frame；全会话1个正在上传事务；过期请求可替换 |
| 应用转发 | 每方向256 KiB有界暂存，遇下游阻塞停止对应源读取；不丢应用字节、不让主题占此预算 |
| 观察状态 | 每份viewport最多200,000 cells，两份合计最多400,000；不存scrollback；超限撤销变换并继续转发 |
| 元数据 | 单manifest≤8 MiB、单bundle≤100,000帧；解析前限长，计数限制优先于分配 |
| 共享磁盘缓存 | 1 GiB目标；使用中对象不可淘汰，显式build空间不足报错，不删in-use缓存 |
| 日志 | 有界异步队列、每会话轮转与总留存上限；丢日志计数+内存故障摘要；不阻塞PTY |

分配器池和共享页使实际内存不等于账本；本机按需10会话、1可见的双帧实验约
14–15 MB（十进制）终端增量，非Rust总内存保证。1848素材约54–59 MB，使用后
池可能保留。多可见pane按同时可见资源增长；后台释放的收益必须按真实路径测量。

帧率优先级：显式用户配置 > clip recommended > intro60/idle30 默认；native 是
硬上限。effective = min(requested,native,display/terminal,host/transport)。
请求超过已验证能力：本地暂停受影响动画并记录诊断，不静默降帧；SSH 使用已通知
的保守profile（建议默认static）。偶发过期帧丢弃是调度行为，不冒充稳定达标。

能力记录包含 supported/unsupported/unknown、证据来源和环境 fingerprint。
未知不等于支持。终端名称不证明刷新率；吞吐测试不证明显示帧率。120fps 必须
目标环境测得稳定；60fps 也须通过第一切片的显示与输入响应测试。能力探测和诊断
不阻塞应用启动；缺少可信能力时保持装饰隐藏/合法静态回退，退出后说明原因。

## 10. tmux / SSH / 终端回退

- 直接Ghostty与tmux passthrough分别验证，不以TERM推断动画动作支持。
- `allow-passthrough=all` 可使后台清理到达外层；`on` 只允许可见pane，不能承诺
  隐藏后立即释放。不给用户自动改配置；按第13节选择明确回退并记日志。
- tmux native 只发送已验证静态子集，绝不把 a=f/a=a 等 passthrough-only 动作
  发到native parser。无稳定静态能力则无装饰。
- 位置是 pane-local、client terminal 与 source pixels 三种坐标；passthrough
  不自动替我们转换。不同client几何/图像副本及cursor状态要单独验证；不可可靠
  寻址时暂停装饰，不能破坏另一个pane。
- SSH 通过明确配置和SSH相关环境证据选择保守profile；不主动测速塞满链路。
  profile改变写入诊断，应用退出后显示。用户请求动画仍需满足实际能力预算。
- 进入/退出备用屏幕、detach/attach可能使终端资源丢失；资源账本要失效并在可见
  时重新上传，不用旧ID状态盲目续播。

## 11. 故障、诊断与 CLI

| 故障 | 处理 |
|---|---|
| 单帧/图层损坏、超预算 | 不发送/隐藏该层，诊断一次；其他层继续，整场景不再有效时才回退 |
| 场景、布局、可信区域失效 | 撤销scene、保留应用转发；正常无安全空间不反复报警 |
| 缓存缺失/版本不兼容 | 无主题；提示显式build；run从不启动builder |
| 协议能力不符、传输异常 | 停止主题新写入，合法边界清理自己资源；回退需已验证 |
| 观察器超限/无法解释 | Untrusted，禁止新装饰，原字节继续转发 |
| 日志队列满/磁盘不可写 | 计数和内存摘要，不等待日志；恢复终端后报告日志故障 |
| 子应用退出 | 停止装饰、清理、恢复终端、明确摘要、保留子应用退出结果 |

Fail-open 覆盖主题/资源/能力可处理错误，不声称代理进程硬崩溃、SIGKILL或OS/OOM
之后仍能透明接管PTY。Rust实现避免装饰路径panic；不引入未经需要验证的热备进程。

建议CLI：`paneskin run [--theme ID] -- PROGRAM ARGS...`、`paneskin build THEME`、
`paneskin doctor [--theme ID] [--json]`、`paneskin logs --last [--json]`、
`paneskin cache gc`。本地主题安装/更新调用同一个显式build入口，不在V1增加在线
市场/包管理服务。准确注册与分发命名属于公开格式评审。

clap负责help/参数；人类错误到stderr，机器结果到stdout，JSON模式不混ANSI。
run不占用应用stdout，运行中不注入诊断；恢复终端后显示 `[PaneSkin 警告]`、
稳定错误码、影响、下一步命令和会话日志位置。独立命令直接报告错误；默认日志
只保留诊断元数据，不收集应用文本/输入/完整环境。请求更详细录制需显式选择。

## 12. 验收与第一纵向切片

完整映射见 [08-validation-plan.md](08-validation-plan.md)。先验收无装饰转发，
然后交付一个闭环切片：同一可用CLI包裹目标TUI，加载本地预构建主题，1动画层+
1静态层、图标/标题替换、原内容引用、intro→idle、两档source、布局降级、严格双槽、resize/后台释放/恢复、
损坏缓存诊断与doctor/build/logs。Claude Code CLI与Codex CLI首版同时验收；真实
目标环境以60fps通过，120fps独立证据门槛。预构建组合fallback也在该切片中验证。

无装饰CLI是可独立合并使用的阶段；完整主题切片通过后再增加主题/适配器覆盖，
不能用后续里程碑补救已知输入损坏。第一切片不是缩减V1范围，也不是直接发布授权。

高风险工作集中在协议共存、可信观察、tmux寻址；缓存、CLI和日志尽量复用标准
机制。代码实现前必须把第13节的产品边界定清；工程门槛在相应特性启用前验证，
未通过就不能把该特性列为支持。

## 13. 未决选择、推荐与决定所需证据

| 项目 | 推荐 / 谁决定 | 需要的证据或明确选择 |
|---|---|---|
| 附加延迟验收阈值 | D61已确认应用优先与有界延迟，工程实测后收敛阈值 | 同路径PTY基线/有主题测试，候选门槛p95附加≤5ms、p99≤16ms；传输不可抢占段明确，结果不满足则该profile不得动画 |
| tmux on与多client几何 | D62已确认配置不满足动画要求时采用已验证静态或隐藏，不自动改配置；具体支持矩阵待测 | on/all隐藏清理与重连、不同client尺寸、全传输DCS上限与交错、cursor保存状态实测；实测确定各组合的动画准入条件 |
| 默认资源承诺与层数 | 工程负责人按第9节候选预算实测收敛；改变用户资源承诺才升级产品评审 | 代表性主题在预算内；Rust真实RSS/footprint、双槽idle、1/4可见+10会话、日志/缓存压力 |
| VT库最终选择 | 工程负责人按vt100优先、avt备选验收 | Claude/Codex脱敏fixture对照Ghostty；resize、DECAWM/1047/1048等模式；持续失信导致主功能不可用则更换成熟库，不以长期隐藏冒充通过 |
| 图像发送完整性与cursor不变 | Session/backend负责人，特性启用门槛 | 多pane同时上传、应用自身KGP、部分序列、origin/margins/pending-wrap/保存cursor、同步更新；失败不靠强行重置终端修复 |
| 源内容结构与移动事务 | 推荐结构化文字/字符图标；源抑制与恢复成对验收，失败保留原应用 | 所有分片位置、宽字/组合字符、来源已发出、抑制后目的地失败、源更新/滚动/resize；不可恢复机制不得启用移动 |
| 公开主题/cache schema | 工程负责人完成字段、默认值与跨语言规范；作者整体体验作为设计评审材料 | 跨语言fixtures、版本升级/降级、原子发布/GC竞态、档位切换时间线一致 |
| 发行许可证与最终名称 | 产品负责人；不阻塞内部设计但阻塞发布 | 明确许可证、依赖审计、名称检查；本轮不替用户选择法律/品牌方案 |

这些不是“实现时随便决定”的占位符：产品项必须评审，工程项有明确验收门槛和
失败行为。核心假设是目标终端路径允许安全撤销、定位和完整图像传输；若该假设
不成立，装饰能力应缩小/禁用并重新评审，而不是用更多隐藏重试掩盖。
