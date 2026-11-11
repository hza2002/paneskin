# 工具链与依赖选型建议

2026-11-07整合：crate映射以主架构为准；其余选型依据为2026-11-01调研。设计提案，不代表依赖已安装、锁版本或完成许可证审计。
原则：直接复用通用机制，只为 PaneSkin 的状态所有权、安全授权和协议组合写代码。

## Rust 工具链

| 职责 | 推荐 | 边界 |
|---|---|---|
| 构建与包管理 | Cargo workspace、Edition 2024、rustup stable | 实施时将验证过的具体 toolchain 写入 rust-toolchain.toml，提交 Cargo.lock；CI 不跟随浮动 stable |
| 格式与静态检查 | rustfmt、Clippy | CI 检查；不自建格式器或大套风格规则 |
| 测试运行 | cargo-nextest；cargo test --doc | PTY/终端测试标为独立串行组，不能默认与用户终端共享 |
| 依赖审核 | cargo-deny | 检查 advisories/licenses/bans/sources；不默认放行 GPL/LGPL/未知许可证 |
| 不变量测试 | proptest | 用于协议分块、缓存边界和状态序列；普通例子仍用 Rust 内建测试 |
| 性能回归 | Criterion + 独立 PTY/终端测量 | microbenchmark 不能证明端到端显示或响应性能 |
| 依赖方向 | cargo metadata 的 workspace 边检查 | 按主架构的两个 crate 及模块所有权检查依赖；禁止引入 service locator 绕过边界 |

不默认引入自定义 task runner、构建服务、插件加载框架或庞大 async 栈。
必要命令收敛为 Cargo/uv 标准入口；需要代码生成时使用一个明确的 schema 导出入口。

官方依据：
[Cargo fmt](https://doc.rust-lang.org/cargo/commands/cargo-fmt.html)、
[Clippy](https://doc.rust-lang.org/clippy/usage.html)、
[nextest](https://nexte.st/)、
[cargo-deny](https://embarkstudios.github.io/cargo-deny/checks/index.html)。

## Rust 运行时依赖

| 职责 | 推荐方向 | 不由库替我们保证的事 |
|---|---|---|
| CLI | clap derive | 命令语义、退出码、stderr/stdout 协议由项目定义 |
| 结构化数据 | serde、serde_json、toml（仅用户配置） | 数值预算、引用完整性、缓存可信度仍需语义校验 |
| JSON Schema | schemars，代码生成用途 | 生成产物提交并与 Python 共用；跨字段规则通过双语言 fixtures 检查 |
| 错误类型 | thiserror | 业务层保留可匹配错误类型，不用字符串分支 |
| CLI 诊断 | miette（入口层） | 不将其漂亮终端输出带入被包裹 TUI；错误码稳定 |
| 日志 | tracing、tracing-subscriber；std有界队列与受控worker | tracing-appender饱和关闭路径可能写stdout，不适用本项目；只自管队列/预算/关闭，不自制格式化框架 |
| PTY/Unix | rustix-openpty + rustix + std::process | 需极薄 Unix spawn/termios 适配；这是 portable-pty 信号退出语义评估后的候选，不自写 PTY syscall 库 |
| I/O readiness | polling | one-shot 重新订阅、部分写入、事件公平性与发送预算由 runtime 控制 |
| Unix 信号 | signal-hook 的 self-pipe 路径 | signal handler 内只做安全操作；SIGWINCH/CHLD/TERM 交回 reactor |
| 终端观察 | vt100 + 有界 framing/安全监测，见专项研究 | parser/屏幕库不会证明安全区域；未知语义必须撤销信任 |
| 哈希/编码 | sha2、base64 | 只对缓存/传输使用；不引入运行期图像渲染 |
| 路径与发布 | directories、tempfile、fs4 候选 | 锁顺序、文件系统同卷 rename、使用中缓存 lease 是项目契约 |
| 临时缓冲/消息 | Vec/VecDeque、std 同步原语优先 | 预算包括实际在途字节，不能只限制消息数量 |

选择上述 PTY 方向不是立即实施授权。若专项验证证明候选无法保留会话/信号/退出
语义，应在设计中替换该适配，不通过依赖内部类型下转型获得隐藏能力。

官方依据：
[clap](https://docs.rs/clap/latest/clap/)、
[schemars](https://docs.rs/schemars/latest/schemars/)、
[polling](https://docs.rs/polling/latest/polling/)、
[tracing](https://docs.rs/tracing/latest/tracing/)、
[tracing-appender](https://docs.rs/tracing-appender/latest/tracing_appender/)、
[miette](https://docs.rs/miette/latest/miette/)。
PTY、VT 库的源码适用性与许可证以同目录专项研究为依据；本表不是完整 SBOM。

## Python 预构建

- uv 管理项目环境与 lock；Ruff 格式/lint；pytest 验证构建、语义和跨语言样本。
- 标准 argparse 足以承担独立 builder CLI；不因为 Rust 用 clap 就再引入一套
  Python 命令框架。builder 不提供终端交互 UI。
- Pillow 负责离线像素处理与 PNG；jsonschema 校验提交的 JSON Schema；hashlib
  计算内容哈希，标准库文件 API 发布产物。
- Rust `build` 命令是显式调用 builder 的前端，`run` 从不启动 Python。
- 视频/GIF 导入不成为播放端依赖。若 V1 实际主题需要视频导入，再作为可选离线
  工具核实；不默认安装 FFmpeg 等重型组件。

官方依据：[uv 项目管理](https://docs.astral.sh/uv/concepts/projects/)、
[Ruff](https://docs.astral.sh/ruff/)。Python 锁文件只属于预构建工具，播放分发包不带
Python 环境。

## CI 和验证命令（实现后的计划，不是本轮执行记录）

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo nextest run --workspace`，PTY 组按配置串行；真实终端组独立显式运行。
- `cargo test --workspace --doc`
- `cargo deny check`
- `uv run --project tools/prebuild ruff check .`
- `uv run --project tools/prebuild ruff format --check .`
- `uv run --project tools/prebuild pytest`

CI 同时校验 schema 导出无漂移、workspace 依赖边、Python/Rust 的有效/无效缓存
fixtures。Linux 只承担纯逻辑和可移植 PTY 测试，不据此承诺 V1 Linux 终端支持。

## 选型完成条件

进入实现前记录实际版本、license、MSRV、feature 集和直接/传递依赖；用目标平台
编译与协议样本证明适用性。性能瓶颈用测量定位，不因为某框架常用就引入，也不
为了减少一两个依赖重写成熟的解析、锁、日志或 CLI 机制。

## 2026-11-11实现检查点

锁定依赖见Cargo.lock。本机使用已验证官方SHA-256的cargo-nextest0.9.151与
cargo-deny0.20.2（临时工具目录，不修改全局配置）执行检查。advisories/sources
检查通过；RustSec数据版本与最终快照结果记录在11-implementation-status.md。
新增目录依赖传递引入option-ext0.2.0（MPL-2.0）；发布前核对其分发义务与项目
许可证。临时精确例外用于评估，不代表已经批准永久许可证策略；r-efi可选择
MIT/Apache分支，无需LGPL。两个工作区crate继续publish=false。

日志使用tracing-subscriber JSON格式化。tracing-appender0.2.5的WorkerGuard
饱和关闭路径可能输出stdout，违反应用流隔离要求，因此使用std sync_channel
非阻塞入队和有界关闭worker。存储锁使用已锁定Rust工具链的File锁API，不另加fs4。
来源：[tracing-appender关闭实现](https://docs.rs/tracing-appender/0.2.5/src/tracing_appender/non_blocking.rs.html)。
