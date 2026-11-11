# 主题、缓存与播放边界研究

日期：2026-11-01。状态：提交架构评审的建议，不是公开格式已获批准，也不授权实施。
依据：`../02-confirmed-decisions.md` D9–D28、D35–D47，及两轮本地缓存/内存报告。

## 1. 结论与证据边界

**建议**：主题是声明式组件、时间线和有限布局档位；预构建把它编译为不可变
PNG bundle。Rust 运行期只读取、校验、选帧与发协议，不解码/重采样图片。
每层只一个双槽 KGP image，静止段复用当前槽；不加第三槽。

**已有观察**：补测支持同终端按需上传、立即释放后跨 image ID 复用分配器池。
10 会话、仅一个可见时，924 档约增 14–15 MB（约 13.4–14.3 MiB）；1848 档
约增 54–59 MB（约 51.5–56.3 MiB）。这是特定 Ghostty/tmux 的增量，非 Rust
宿主内存保证。终端可能保留已释放的池；源像素量比 PNG 压缩字节更能解释内存。

**不能直接采纳的旧实验**：idle 在同一 image 内使用第三帧槽，违反双槽契约；
“三帧静态层”不能改名成独立静态层。其 CPU 数字是原型参考，不是本方案验收。
输入实验只有注入至宿主 read/write 的代理时延，未测完整应用回显往返。

## 2. 单向依赖与数据所有权

推荐纯模型与策略保持无文件系统/终端依赖：

```text
CLI / runtime composition
  ├─ core：场景准入、布局、选档、时间线、播放状态机
  └─ platform：cache 文件/锁、frame 读取、KGP/transport
        core 与 platform 都依赖 model；彼此不反向引用
Python prebuild ── checked-in JSON Schema + fixtures ── model 契约
```

`model` 定义 ID、几何、时间、schema 与纯语义校验；`core` 返回 `FrameRequest`
等领域结果；runtime 组合实际读取与写入，并将完成/失败事件送回 core。没有
cache 对 PTY 的调用，也没有 theme 对 transport 的调用。图像/placement ID 是
运行期宿主资源，绝不进入公开主题或磁盘缓存。

Rust `serde` 类型生成并提交 JSON Schema（建议 `schemars`）；独立 Python
用 `jsonschema` 校验该 schema。结构校验不代替语义校验：两种语言共享合法与
非法 fixtures，覆盖整数范围、重复 ID、offset 溢出、时间线与变体帧数不一致。
schema 生成器更新不能无声改变公开格式；CI 比较 checked-in schema。

## 3. 建议的最小公开主题格式

这是字段草案，需随主设计评审。只支持本地 PNG 输入及受信任的可选 Python
builder；视频/GIF 解码留在独立预构建工具，不能因此成为运行期依赖。

| 字段 | 明确语义 |
|---|---|
| `schema_version`、`id`、`version` | 格式版本与主题身份；内容哈希不由版本号代替 |
| `components[]` | 稳定 ID、`priority`、`required`、逻辑画布大小、清晰度规则 |
| 组件 `static` / `intro` / `idle` | 静态源与各 phase 的 clip；允许组件只有静态 |
| clip `native_fps` / `recommended_fps` | 正有理数 `{num,den}`；推荐值不得超过原生上限 |
| clip `samples[]` | 有序 `{source, duration_us}`；duration 为正整数，不用浮点时间 |
| `resolution_variants[]` | 预构建有限 source 像素尺寸；与布局档位分离 |
| `layouts[]` | 稳定 ID、最小安全区域、组件 logical rect/z/可见性；按优先级退让 |
| `fallbacks[]` | 各布局允许的预构建组合 clip/static；没有可用结果则隐藏 |
| `copy[]` | 宿主原生文本、锚点和样式；不接收任意 ANSI/终端指令 |
| 可选 `build` | 构建入口、构建参数及声明输入；只显式 install/update/build 执行 |

推荐 V1 避免布局脚本、表达式语言、可任意调用的 semantic hooks。布局档位内
只做声明式锚点和 contain；第三方主题没有“安全区域授权”字段。

ID 仅为短 ASCII 标识，路径必须为包内相对路径，拒绝越界/绝对路径与源树外的
符号链接。静态图层与动画图层都允许 PNG 自带 alpha；V1 不增加运行期 opacity
乘法或混合模式。重叠只允许在同一已授权区域内，以显式 z 决定；等 z 由主设计按 layer_id 排序并分配唯一 backend z，
避免依赖终端的同 z 叠放顺序。是否允许 overlap 最终由 scene 设计统一约束。

所有 variants 共用相同逻辑画布、sample 数、sample durations、phase 与循环边界。
每变体 `pixel_canvas` 和覆盖整段运动的固定 `content_rect_px` 描述裁边映射；
不可逐帧改变原点。运行期只把它映射到目标矩形，不计算新像素。

## 4. 编译产物与身份

最小发布单元是一份完整主题 bundle；V1 不先引入组件依赖图编译器。相同 PNG
可在 pack 内通过相同 offset 被多次引用，但跨 bundle 去重不是第一切片前提。

```text
cache/
  catalog.lock
  refs/<build_key>.json             # 指向 artifact_id，原子更新
  objects/<artifact_id>/
    manifest.json
    frames.bin                     # 原样串接 lossless PNG，不再外层压缩
    lease.lock
  build-locks/<build_key>.lock
  staging/<unique-build-id>/
```

`build_key` 是构建输入身份：相对路径排序的全部主题源文件字节哈希、主题 schema
版本、构建器协议/实现版本、影响输出的库版本、构建参数与请求的变体集。忽略
cache/临时文件。输入清单用长度分隔的字段序列编码后 SHA-256；不依赖两种语言
恰好输出相同 JSON 排序。V1 全源树身份比不完整依赖图更保守，可接受源码变更
触发完整 bundle 重建。窗口尺寸、播放降帧率、当前终端名不进入 build_key。

`artifact_id = SHA256(manifest.json 原始 UTF-8 字节)`，manifest 不含自己的 ID。
manifest 包含 `frames.bin` 字节数/整体 hash，以及每 PNG 的 offset/length/hash，
所以身份绑定输出内容。Rust 验证原字节，不重新序列化后比较 hash。Python 为
可复现性固定字段序和编码；数据结构仍以共享 schema 为准。

cache manifest 至少包括：`cache_schema_version`、主题身份、`build_key`、builder
身份、所用 PNG profile、完整静态/clip/timeline/variant/layout/fallback 数据，
`pack {bytes,sha256}`，`blobs[] {offset,length,sha256,width,height}`。clip variants
以 `frame_blob_indices[]` 对齐同一条时间线。所有字节偏移为 checked u64；frame
尺寸必须与变体一致，PNG IHDR 应由成熟 PNG 库读取/检查，不执行像素解码。

格式版本：V1 使用独立 major/minor。未知 major 或未知 required feature 拒绝；
minor 只有新增明确可忽略的可选 metadata 才兼容。未知枚举不能默认为已有行为。
不要运行时自动迁移或重建缓存。

启动先启动原应用；装饰异步读取 bounded manifest、验证 ID/schema/offset/预算。
首次使用某 PNG 前完整读取并核对该帧 hash，再允许协议发送；此后复用当前会话的
验证结果。`doctor` 可做整个 pack 的完整校验，启动不能扫描所有帧拖住应用。
manifest 损坏禁用主题；独立帧损坏只禁用引用它的层，结构无法可靠隔离时禁用主题。

## 5. 原子发布、并发与淘汰

**建议锁协议**：使用成熟 advisory file locking（Rust 优先核实当前 std 文件锁 API；
不满足工具链时采用 `fs4` sync；Python V1 macOS 使用 `fcntl.flock`）。锁文件不是
锁是否有效的依据，进程持有的 OS 锁才是；禁止 PID 文件自造过期锁协议。

1. 显式 build 取得该 build_key 独占构建锁；再次检查 ref，已有有效产物直接复用。
2. 在 cache 同文件系统 staging 内生成、校验全部 PNG 与 schema，写 frames.bin、
   manifest 并 fsync。构建期间不持 catalog 锁、不等待旧 bundle 的 reader lease。
3. 取得短时 catalog 独占锁，发布完整 artifact 目录；相同 ID 已存在时验证并复用。
   原子替换 ref，fsync 父目录后释放 catalog 锁。旧 ref 在成功前一直有效。
4. runtime 在短时 catalog 共享锁下解析 ref、打开 bundle 并取得其共享 lease，
   然后立即释放 catalog 锁。lease 持续到会话停止使用 bundle；lease 不阻塞新版本发布。
5. GC 在 catalog 独占锁下只尝试取得候选 bundle 的独占 lease；busy 就跳过，不
   等待活跃会话。已安装当前 ref 指向的 bundle 视为 pinned，旧版本按最近使用时间
   淘汰。只有无 reader 且无 ref 才删目录和 lease 文件，避免锁 inode 被重建的竞态。

构建锁与 reader lease 不可共用：否则新主题更新会等待所有老会话退出。后台
不可见时可关闭 pack fd/释放 lease；只保留 artifact_id 和逻辑时间，恢复时重新
获取并校验。若期间被显式清理则隐藏主题并给修复诊断，不触发构建。

构建失败/磁盘满保留旧 ref；staging 永不被 runtime 枚举为可用。安装新 ref、
旧会话继续旧 bundle，是明确的一致性边界，运行中不热切主题版本。目录 rename
只解决原子可见性，fsync 与异常恢复另有测试；不能把它直接称为断电持久性保证。

共享 cache 容量不足时，只清理可回收旧 bundle；pinned/leased 占满则显式 build
失败并报告所需空间，不能删除正在使用的数据或让应用启动自动修复。GC/锁等待
仅出现在显式工具中；播放的冷文件读取/争锁不得阻塞 PTY 转发。

## 6. 时间线、静止与严格双槽

时间使用单调时钟和整数微秒。记录 `phase_origin`、`accumulated_active_us` 与
暂停开始时刻，隐藏/安全区失效不推进有效播放时间。所有图层基于同一 scene
有效时间，避免多层漂移；intro 时长是各 intro clip 的最大值，短 clip 保持末帧，
全场进入 idle 时重置 idle phase origin。idle clip 各自按声明周期取模。

`frame_at(t)` 在 cumulative durations 上二分查询；降低 fps 只限制提交频率，
内容位置始终由时间决定。过期未发送请求被最新请求替换；不补发错过的帧。
在静止段，如果期望 blob hash 未变且 placement generation 未变，不上传也不
发送 select，更不维持 30fps 空转 tick；下一次唤醒是下一个内容变化时间。

**idle 不需要第三槽**：把静止 PNG 作为长 duration sample 放进同一时间线。
例如 8 秒周期为一个 6 秒静止 sample + 2 秒的 30fps 运动 samples；运动结束时
把静止 PNG 写入非当前槽，选中后保持。每周期只多一次回到静态的上传，不持有
第三帧；静态 PNG 本来已在磁盘缓存中。后续可在不改变语义的前提下复用恰好已有
的静态槽，但不是验收所需优化。

两槽状态：

```text
Absent → Priming → Ready(current=A, other=B)
Ready → Uploading(other,target_frame,generation) → SelectPending → Ready
任意资源态 → Retiring → Absent
任意层错误 → Retiring → Failed（其他层继续）
```

首次上传 root A，建立 B，停止 terminal 自动播放；后续只改非当前槽并显式 select。
上传/选择完成定义为 writer 按顺序完成对应命令，不声称屏幕已经呈现。该帧完整
命令发出前不能更新账本的 current；失败后不猜测终端槽状态，撤销这个 image 并
隐藏该层。正在传输的事务不能在任意字节截断；合法取消点由 transport 研究确定。

恢复 intro 先直接提交保存时间对应的帧，再恢复时钟，避免原型的 next_index+1。
resize 撤销 scene generation、冻结时间、收回 placements；稳定后重新选择布局/
variant，旧代请求与迟到读取结果丢弃。在换 source 尺寸时，先删除旧 image 再建立
新双槽，不为避免短空白而同时保留两套双槽。允许隐藏期间重建终端资源，不生成像素。

## 7. 资源预算草案（需主设计/实测验收）

以下是产品资源 proposal，不是 Rust 已测保证；尺寸/层数限制对主题格式有影响，
应与完整设计一起确认。预算只控制 PaneSkin 可计量资源，不保证 Ghostty footprint。

| 项目 | 建议初始上限 | 依据/处理 |
|---|---:|---|
| 可见层 / 动画层 | 8 / 2 | 支持独立主图与小动效；额外层安装/布局校验报错 |
| 单 source decoded RGBA | 16 MiB | 容纳现有 1848×1628（约11.5MiB）；限制异常大图 |
| 场景终端像素账本 | 32 MiB | `2Σ动画sourceRGBA + Σ静态sourceRGBA`；纹理/池另测 |
| 单 PNG payload | 4 MiB | 完整核 hash 后才发送，拒绝压缩字节异常帧 |
| 全会话主题 frame I/O 暂存 | 16 MiB | 包括读取和待发送 PNG；base64 分块编码，不保留完整副本 |
| 待调度动画请求 | 每层1个 latest；全会话1个在传输 | request 只是索引/代次，不预取每层多帧 |
| manifest / frame记录 | 8 MiB / 100,000 | 解析前检查 manifest 文件大小；避免无界元数据 |
| 共享磁盘 cache | 1 GiB 目标 | 仅显式 build/维护时 GC；pinned/leased 不强删，空间不足报错 |

预算准入先选符合清晰度的最小 source variant，再计算整个 scene。若不满足预算，
按已声明且用户接受的布局 tier 隐藏低优先级组件；仍不满足则隐藏受影响主题并
诊断。不能把超预算解释为许可静默降低用户要求的分辨率/fps。终端像素账本与
整机 RAM 是不同指标，`doctor` 和日志必须用准确名称。

## 8. 验证与未决选择

第一切片应采用一个静态层 + 一个 intro/idle 动画层、至少两个 resolution variants、
正常与紧凑布局，以及一个预构建组合 fallback；同时验证坏帧只禁用自己的层。
严格双槽 idle 应重新测 CPU/footprint，不引用三槽原型通过验收。

关键测试：跨语言 fixtures 一致；时间线不被降fps/拥塞/暂停拉长；边界切换无反复
选档；两构建进程只生成一次；新版本发布不等旧 reader；GC 跳过 lease；构建失败
保留旧 ref；kill builder 不出现半成品；坏 manifest/hash/offset/尺寸/预算 fail-open；
静止段无上传；隐藏恢复不重建；换档的终端帧数始终不超过两帧；日志清楚区分
host-sent、protocol-ack 与 screen-present。

**未决/需证据**：

- 具体分辨率与整数像素风缩放阈值：主图、文字、小组件视觉验收后确定。
- 预算数值：以上是可评审 proposal，须在 Rust 切片中测 host 峰值及 terminal 增量。
- 两槽运动→静态切换的实际显示稳定性：目标 Ghostty/tmux 录制验证。
- JSON author/cache 格式字段为建议，公开发布前与整个 scene/adapter 契约一起评审。
- 自动可见性、协议合法交错与应用响应界限：由运行时/终端研究统一，不由 cache 模块猜测。

## 9. 外部一手资料

- [Schemars](https://docs.rs/schemars/latest/schemars/)：从 Rust 类型生成 JSON Schema；
  生成结果兼容性仍需快照和 fixture 控制。
- [Python jsonschema](https://python-jsonschema.readthedocs.io/en/stable/validate/)：独立
  Python 可用固定 Draft202012Validator 验证 checked-in schema。
- [serde_json](https://docs.rs/serde_json/latest/serde_json/)：强类型 JSON 读取；不自行写 parser。
- [RustCrypto sha2](https://docs.rs/sha2/latest/sha2/)：纯 Rust SHA-256，Python 标准库可对齐。
- [fs4](https://docs.rs/fs4/latest/fs4/)：同步文件锁的成熟候选；选择工具链后优先检查 std 能否满足。
- [Python os.replace](https://docs.python.org/3/library/os.html#os.replace)：同文件系统
  原子替换语义；不代替持久性和目录发布竞态验证。
- [KGP animation/deletion](https://sw.kovidgoyal.net/kitty/graphics-protocol/)：槽编辑、
  选择和数据删除语义；目标 Ghostty/tmux 行为以本地实测为准。

依赖只采用所需功能并锁版本；本次查阅当前官方文档，未安装依赖或完成许可证全审计。
