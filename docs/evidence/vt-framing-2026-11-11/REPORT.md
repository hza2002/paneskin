# TerminalObservation 私有工程探针

日期：2026-11-11。全部材料位于本目录；没有修改 PaneSkin 仓库、用户终端、应用或 Agent Bloom。数据是无头合成字节与堆分配计数，不是 Ghostty 等价性或真实应用验收。

## 结论

有足够证据引入 **vt100 0.18.1（default-features=false）作为实验性屏幕状态底层**，并用 **vtparse 0.7.0（default-features=false, features=["no_std"]）作为完整性/语法监视器候选**。不要把这等同生产授权、安全区域或 damage 实现完成。vt100 不支持的 DECAWM off、1047/1048、resize reflow 和未知图形必须明确使观察失信；若真实 Claude/Codex fixture 因这些模式经常不可用，比较 avt，而不是增加自制网格/仿真器。

vtparse 的 `is_ground()` 已包含 UTF-8 partial 和 CSI/OSC/APC/DCS/PM/SOS 未结束状态，可以避免自行实现完整 streaming framer。默认 std 版会无界缓存 APC/OSC；固定内存版本不会保留 APC，也不发 APC dispatch，仍保留完整性状态。应用图形的及时失信与 damage 分类需要窄监视策略，不应假装仅凭 `is_ground` 得到了协议语义。

## 官方版本、许可证与接口

| 包 | 许可证/成本 | 关键接口与限制 |
|---|---|---|
| vt100 0.18.1 | MIT，MSRV1.85；vte/itoa/unicode-width | Parser::process/set_size/screen/callbacks；维护网格，不写终端、不回答查询 |
| vte 0.15.0 | Apache-2.0 OR MIT，MSRV1.62.1；arrayvec/memchr | Perform print/execute/csi/osc/esc/DCS hook/put/unhook；parser state private，无 is_ground，无 APC start/payload callback |
| vtparse 0.7.0 | MIT；默认仅 utf8parse，固定内存模式另加 heapless（含hash32/byteorder/stable_deref_trait） | VTParser::parse_byte/parse/is_ground；VTActor CSI/OSC/ESC/DCS，std/alloc模式有APC完整dispatch；未提供APC start回调 |

官方来源（实际发布源码已在 Cargo cache 核对，哈希见 source-sha256.json）：

- https://docs.rs/vt100/0.18.1/vt100/ 与 https://docs.rs/crate/vt100/0.18.1/source/src/parser.rs
- https://docs.rs/crate/vt100/0.18.1/source/src/callbacks.rs
- https://docs.rs/crate/vt100/0.18.1/source/src/perform.rs
- https://docs.rs/crate/vt100/0.18.1/source/src/screen.rs
- https://docs.rs/crate/vt100/0.18.1/source/src/cell.rs
- https://docs.rs/vte/0.15.0/vte/trait.Perform.html 与 https://docs.rs/crate/vte/0.15.0/source/src/lib.rs
- https://docs.rs/vtparse/0.7.0/vtparse/struct.VTParser.html
- https://docs.rs/vtparse/0.7.0/vtparse/trait.VTActor.html
- https://docs.rs/crate/vtparse/0.7.0/source/src/lib.rs

## 实验与实测

`src/main.rs` 是可复现 harness。每个短用例比较每个可能的二段切块边界，另外打印部分状态；所有输入都是代码内合成，不含真实 TUI 或会话。

| 项目 | 结果与边界 |
|---|---|
| split UTF8/CJK/emoji/combining | vt100 与 vte 在普通合成文本中所有切点一致；没有证明字符宽度与 Ghostty/用户字体一致 |
| split CSI/OSC BEL或ST/APC/DCS/CAN取消 | 结果跨切点一致；vt100 在APC/DCS里不产生内容，并缺少起始/负载callback；结束ST可能成为unhandled ESC反斜杠 |
| 47/1049 | 切换备用屏幕，1049返回主屏并恢复cursor；只验证这组语义，没有广泛嵌套/交错矩阵 |
| 1047/1048 | vt100均落unhandled CSI，不切屏/不保存恢复该模式cursor |
| 2026 | vt100落unhandled，内部文字立即更新，不为同步更新持帧；监视器须额外维护sync-active，直到合法结束之前不得授权 |
| DECAWM ?7h/?7l | vt100均unhandled；?7l后仍换行，不能当成关闭自动换行的正确模型 |
| origin/margins | 合成 DECSTBM + DECOM 的cursor/滚动产生稳定可观察结果；没有真实终端对照，不宣称全模式一致 |
| resize 8列→4列→8列 | ABCDEFGH行被截为ABCD，恢复宽度不恢复EFGH；官方明确非终端reflow；resize后失信 |
| damage X→Y→X | 最终screen/cursor均相同，vt100无写入damage callback；最终diff无法证明期间没碰过区域 |
| vte/vt100 C1 | UTF8编码CSI（C2 9B）没有被解释成CSI，后续数字成为文字；完整块走unhandled_control(155)，切C2后走unhandled_char(U+009B)。两种callback均须监听；不能仅监听一种 |
| vtparse C1 | 同一UTF8编码C1稳定识别CSI，说明两parser语义有差异；遇C1应显式失信，不能假设monitor与grid一致 |
| vtparse is_ground | bare ESC、split UTF8、未结束CSI/OSC/APC/DCS/PM/SOS均false；结束/取消后true；所有短片段切点一致 |

完整stdout见 `results-bounded.txt`、`results-std.txt`；stderr应为空。VTE C1差异作为观察保留，没有被改成“通过等价性”。

## 内存检查

全局分配器包装System，输入先分配再记录操作期live/peak差值。它测本进程请求的堆分配量，不是RSS、物理footprint或严格OS峰值。正常观测不得采用本探针的Vec<String>事件收集器。

- vt100 Cell 固定32B，其中内容字节数组22B；源码 append 在剩余不足时直接忽略字符。
- A后输入1,000,000个U+0301：保留19B内容（A+9个combining marks），操作期新增/峰值堆分配均0B。不存在每cell无界String，但存在静默截断语义风险。不能把截断快照当完整原文复用。普通单元内字形宽度一致性仍待真实fixture。
- 400×500=200,000 cells：主屏已分配堆6,412,800B，首次切备用后主+备用12,825,600B。主屏初建即分配，备用初次进入才分配；两个原始/显示模型都进入备用后约25,651,200B（约24.46MiB），再加监视/索引/allocator开销。不能把“两份viewport共400k cells”误称底层仅存400k cells。
- vt100 default-features=false：4MiB未闭合OSC处理期新增堆0B；闭合后title callback只收到1023B，截断未单独发出错误。
- vt100 std：同一OSC额外保留8MiB Vec容量。
- vtparse no_std：4MiB未闭合OSC和APC新增堆均0B；OSC闭合仅收到1023B内容；APC丢弃payload但is_ground在闭合前false。
- vtparse std：相同OSC/APC分别保留8MiB/4MiB堆。

建议依赖声明 default-features=false 并在CI审查cargo tree -e features，避免后续依赖feature unification重新启用std/alloc。固定OSC缓冲仍需长度监视：超长序列失信，不能依据截断的title/OSC参数继续识别目标。viewport尺寸在构造/resize前先checked乘积限制，scrollback=0，两个模型的主/备用和resize瞬时分配另行计入预算。

## 最小观察子集与窄监视方案

1. 复用vt100完整网格，支持其已有普通UTF8文本、SGR、cursor/erase/insert/delete/scroll等经过fixture覆盖的操作；不自己写网格，不从snapshot重新生成应用输出。
2. 复用vtparse::is_ground作为不完整序列/UTF8的writer准入门，parse原字节但不改写。没有必要自造完整VT framer。暂不引入termwiz/完整终端依赖。
3. 窄监视器只做协议/信任元数据：同步更新flag、字符串长度计数、未知mode与图形协议标记、damage事件并集。APC no_std不发dispatch时，可通过受支持7bit ESC introducer的极小起始识别使未知图形失信；解析状态与终止/UTF8完整性仍由vtparse负责。C1/不确定路径直接Untrusted，不能暗中按7bit猜。若这类信号无法在写入前可靠得到，应优先向成熟parser增加/请求start通知，而不是扩成自制解析器。
4. damage不能仅用批次最终diff。下一探针可以利用vtparse动作事件＋vt100处理前后cursor/必要行信息建立保守damage。普通print只标影响行，erase/scroll复杂场景可保守标viewport；未知动作失信。精确的cursor-wrap/margins映射还没有实现/验证，不能声称D48并发授权已可启用。若需要每byte全屏diff才安全则不接受该性能方案。
5. 1047/1048/DECAWM-off、未知charset、应用图形、C1差异、resize未重建、观察流丢失/上限超出时，撤销授权并保留原始转发。1024B字符串截断、22B单cell内容截断等也限制可安全读取/复用的结构化源内容；不能给任意文本完整性保证。
6. 若将来候选状态库glyph变为无界String，应在feed前依赖成熟parser print事件的保守输入预算，超限丢弃/禁用模型、保留framing与原始转发，而不是事后截snapshot；当前vt100固定cell无需为不存在的无界增长自造预算，但语义损失仍须管理。

## 可以引入依赖与仍需的门槛

可以：以非默认feature引入有界实验性TerminalObservation，暴露有限screen/cursor/screen-kind与trust信息；以vtparse做成熟边界门。此时不签发生产RegionLease，不声明真实应用识别完成。

仍需：目标应用脱敏synthetic fixture与Ghostty差分、真正的damage映射（尤其pending wrap、区域滚动、反复重写）、控制字符串开始时的及时撤销、两个模型总内存/resize峰值、解析CPU与Session公平性、未处理mode恢复信任条件。如果1047/1048/DECAWM-off使真实目标常常失信，应转评avt（已有支持这些模式）而非持续扩写vt100仿真。

## 复现

```sh
cargo run --quiet --manifest-path <本目录>/Cargo.toml > results-bounded.txt
cargo run --quiet --features std-parser --manifest-path <本目录>/Cargo.toml > results-std.txt
cargo tree --manifest-path <本目录>/Cargo.toml -e features > dependencies-bounded.txt
```

Cargo.lock固定本探针版本。代码/依赖无终端写入或外部应用调用。所有结果只是synthetic工程证据。
