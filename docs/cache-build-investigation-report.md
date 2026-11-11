# Agent Bloom 缓存构建调查（PaneSkin 决策证据）

测量时间：2026-10-31 21:18–21:32 +0800。被测项目：`/Users/ghot/repo/own/agent-bloom`，HEAD `554cf8b441d93cf9b6580df4751664ae6dbe454a`，工作区有 173 项改动/未跟踪文件。`agent_theme/runtime/` 与 `examples/themes/huawei/` 在测量时均为未跟踪目录，因此 HEAD 不能单独标识被测代码；逐文件 SHA-256 见 `evidence/cache-build-investigation/raw/environment.json`。

本报告只回答“缺少缓存时能否在启动阶段自动构建、需要构建几次、成本与启动竞争如何”，不实施 PaneSkin，也不决定可接受的等待时间。旧项目的现有行为不作为 PaneSkin 的自动设计需求。

## 1. 决策摘要

- **单实例、同设备、同主题、同一有效布局：首次 1 次冷构建；之后原样启动 0 次 clip 构建。** 暖启动没有调用 clip 帧渲染回调，也没有重新编码 clip 帧；校验/索引耗时 7–19 ms（89–354 帧）。在本次测量的正常表面路径中，每个新进程仍会重新合成静态主图并做一次静态 PNG 编码（约 60–100 ms）。
- **当前主题实际是 30 fps、89 帧（2.95 s）。** 冷构建 clip：924×814 为 1.52 s，1848×1628 为 3.80 s；完整 worker 端到端为 1.95 s / 4.51 s。worker 暖启动端到端为 0.46 s / 0.49 s。
- **60/120 fps 是模拟结果，不是当前主题的内置帧率。** 用同一渲染器和同一 `PreparedClipCache` 路径请求更多帧；端到端另用只改 `FRAME_US` 的主题副本验证。120 fps：924×814 为 5.88 s clip / 5.96 s total；1848×1628 为 15.09 s / 15.20 s；worker 端到端为 6.39 s / 16.02 s。60 fps 约为其一半。
- **旧记录的“约 8 秒 / 20 秒”与 `prototypes/high-ref-animation/README.md` 的 144 fps 估算（8.0 s / 20.4 s）一致，不是当前 30 fps 的实测值。** 当前 144 fps 按逐帧成本估计约 7.3 s / 18.2 s；当前 30 fps 的 clip 构建实际为 1.5 s / 3.8 s（worker 端到端 1.95 s / 4.51 s）。
- **主要重建触发：** 有效的（source/material/layout/recipe/scheme/word/intro/frame-times）组合变化；resize 到新的 canvas；素材或生成代码变化；缓存损坏或格式版本不符。位置变化不触发；降低 fps 不复用高帧率缓存；只改 `theme.json`、manifest 版本或 badge 素材可能不触发（见 §3.4）。
- **典型计数：** 单 pane、单配色、单主题版本 = 1 次冷构建，之后 0 次；每个新的有效布局 +1，每个新配色 +1，每个新 fps 条目 +1。默认 256 MiB 预算约容纳 8 个 2×120 fps 条目（每个 28.89 MiB）；超过后 LRU 淘汰，重新访问会再次构建。
- **建议方向（不是产品决定）：** 安装/更新阶段在独立 Python 预构建中生成 master 分辨率、native fps 的 intro 与 idle clip，并随安装包或安装缓存分发；启动时只做廉价校验。缓存缺失/失效时，先启动应用，再由独立进程后台构建，主题静态或隐藏等待。不要在启动路径同步构建；不要按窗口尺寸生成；降低播放帧率应选帧而不是重建。是否接受等待由产品负责人决定，本报告不给阈值。
- **证据边界：** 全部为 macOS、M1 Max、无头 Python 测量；没有 Rust 运行时、真实终端/KGP 输出、真实 agent 或 PaneSkin 端到端。PTY 测试只是资源竞争代理，不能证明未来单写入队列或真实应用无延迟。

## 2. 环境与复现入口

| 项 | 值 |
| --- | --- |
| 日期 | 2026-10-31 21:18–21:32 +0800 |
| OS | macOS 26.7.1，Darwin 25.6.0 |
| CPU / 核心 / 内存 | Apple M1 Max / 10 / 32 GiB |
| 电源 | AC，电池 100% |
| Python / Pillow | 3.14.7 / 13.0.0 |
| 终端 / tmux | 未使用（无头；PTY 代理除外） |
| 测量期系统负载 | load average 约 3.5–7；WindowServer、输入法、Claude、node、WeChat 等有活动 |
| 源项目 | `agent-bloom` HEAD `554cf8b4`，工作区 dirty（173 项） |
| 被测主题 | `examples/themes/huawei`，主题 ID `huawei-pixels` |
| 原始数据 | `evidence/cache-build-investigation/raw/` |
| 脚本 | `evidence/cache-build-investigation/scripts/` |
| 临时缓存 | `/tmp/paneskin-cache-investigation/`，文件总计约 636 MiB（`du` 磁盘占用约 661 MiB），未提交 |

关键文件内容哈希（完整表见 `raw/environment.json`）：

| 文件 | SHA-256（前 16 位） | 字节 |
| --- | --- | ---: |
| `examples/themes/huawei/theme.py` | `27c2e99b719509a2` | 34,638 |
| `examples/themes/huawei/theme.json` | `8434d6de58e7318d` | 4,506 |
| `examples/themes/huawei/assets/logo-master.png` | `bd0b86930036b26d` | 156,955 |
| `examples/themes/huawei/assets/wordmark-master.png` | `ddd465d5be4b14bd` | 5,246 |
| `examples/themes/huawei/assets/motion.json` | `e48652f469c5dd28` | 28,610 |
| `agent_theme/runtime/clip_cache.py` | `3dc60137787a3454` | 11,955 |
| `agent_theme/runtime/prepared.py` | `1d29f7788837fe4d` | 2,129 |
| `agent_theme/runtime/sdk.py` | `7c63d2af5055dde3` | 10,802 |
| `agent_theme/runtime/cache_warm.py` | `8f1f8bb282f0755d` | 3,721 |
| `agent_theme/runtime/controller.py` | `7206b7d4d2798594` | 36,634 |
| `agent_theme/runtime/session.py` | `90579d8ea3953b0e` | 26,095 |
| `agent_theme/launcher.py` | `dd6e7490f00fe101` | 27,954 |

复现命令（在 Agent Bloom 工作区执行，使用其 `.venv`）：

```sh
cd /Users/ghot/repo/own/agent-bloom
env -u TMUX -u TERM_PROGRAM -u AGENT_THEME_DEBUG -u AGENT_THEME_GLYPHS \
    -u AGENT_THEME_PALETTE -u AGENT_THEME_CELL_RATIO \
    .venv/bin/python /Users/ghot/repo/own/paneskin/docs/evidence/cache-build-investigation/scripts/run_matrix.py
```

其余入口：`run_clip.py`、`run_worker.py`、`run_static.py`、`run_components.py`、`run_idle.py`、`run_pack.py`、`run_invalidation.py`、`run_concurrent.py`、`run_pty.py`。脚本只写 `/tmp/paneskin-cache-investigation/` 和证据目录；不修改原项目源文件、主题、配置或用户缓存（导入 Python 可能更新已有 `__pycache__`，不属于源文件/主题/缓存内容）。

实际 CLI 入口也已验证（使用隔离的 XDG 目录，不读取用户配置/缓存）：

```sh
XDG_CACHE_HOME=/tmp/paneskin-cache-investigation/cli-cache2 \
XDG_CONFIG_HOME=/tmp/paneskin-cache-investigation/cli-config2 \
XDG_DATA_HOME=/tmp/paneskin-cache-investigation/cli-data2 \
XDG_STATE_HOME=/tmp/paneskin-cache-investigation/cli-state2 \
env -u TMUX -u TERM_PROGRAM .venv/bin/python -m agent_theme.cli cache warm \
  --theme ./examples/themes/huawei --cols 77 --rows 33 \
  --cell-width 12 --cell-height 25 --timeout 120
```

冷启动输出 `elapsed_seconds=1.251`；暖启动 `elapsed_seconds=0.248`。CLI 的 `--cols/--rows` 是宿主文案保留前的可用区域；本次 77×33 输入实际得到 77×26 格、924×650 像素（宿主文案占用了行）。矩阵中的 924×814 / 1848×1628 使用 `warm_theme` 直接传入显式 surface，以精确匹配参考尺寸；原始输出见 [`raw/cli-warm-cold.json`](evidence/cache-build-investigation/raw/cli-warm-cold.json) 和 [`raw/cli-warm-warm.json`](evidence/cache-build-investigation/raw/cli-warm-warm.json)。

## 3. 构建链路与缓存失效

### 3.1 输入是什么

实际存在的素材路径：

- **高参考静态 PNG**：`assets/logo-master.png`（1600×1272）、`assets/wordmark-master.png`（1520×256）、`assets/badge-master.png`（presentation badge，独立于 hero）。主题通过 `prepare_asset` 读取。
- **几何数据**：`assets/motion.json`，花瓣轮廓/运动包络。
- **程序生成动画**：Huawei intro/idle 由 `theme.py` 的 Pillow 绘制路径逐帧生成；没有生成视频或 GIF 解码路径。
- **已有完整 PNG 帧**：项目里有资产型 `examples/themes/frames`（静态 PNG + 宿主 frame set）和 DeepSeek 的离线烘焙帧；它们不是本次 Huawei 缓存的输入。
- **视频**：`deepseek-theme/video/*.mp4` 只作为离线研究/烘焙输入（`tools/process_deepseek_video.py`、`tools/build_deepseek_video_asset.py`），运行时不读取视频/GIF。

因此，本报告测到的是“静态 PNG 素材 + 程序生成帧 + 磁盘 clip 缓存”，不是“视频/GIF 运行时解码”。旧内置主题仍走 `agent_theme/animation.py` 的逐帧绘制路径，没有本报告讨论的 clip 缓存；它们不在本次测量范围，也不作为 PaneSkin 的缓存基线。

### 3.2 构建阶段

以 Huawei 外部主题为例：

1. **worker 启动/握手**：宿主启动 Python worker，hello/ready，`initialize` 创建主题并读取素材。默认 `startup_timeout_ms=5000`、`initialize_timeout_ms=15000`（`agent_theme/runtime/session.py:20-22`）。实测 worker 启动加收尾约 0.20 s。
2. **主题初始化**：读取 `theme.py`、`motion.json`、两个 master，计算 `source_digest`（`examples/themes/huawei/theme.py:79-82`）。
3. **静态主图准备**：根据 surface 计算 canvas、采样配方；`prepare_asset` 对 master 做 `pixelate-v1` 处理（有独立 style 缓存）；合成静态 RGBA；做一次静态 PNG 编码；注册为资源（`theme.py:249-343`；编码在 `theme.py:322-327`）。
4. **intro clip 准备**：复制冻结渲染器，按 `range(0, 2_950_000, 33_334)` 生成 89 帧；每帧 `image.save(..., compress_level=3)`；写入临时 `.bin`；写 manifest；原子 rename 发布（`theme.py:599-621`，`agent_theme/runtime/clip_cache.py:191-267`）。现有默认是单个生成线程、顺序逐帧编码（`sdk.py:59`），本次测量没有调整压缩级别或并发数。没有 fsync；依赖 rename 的原子性。
5. **暖缓存加载**：读取 manifest，检查 version/尺寸/偏移/长度；打开 `.bin`，对每一帧 `read` + SHA-256 校验；touch manifest mtime 用于 LRU；不调用渲染回调（`clip_cache.py:116-150`）。
6. **idle**：不缓存。主题在 intro 后 8 s 开始 2 s 的待机扫光，每帧实时 `render` + PNG 编码（`theme.py:669-682`）。它没有 clip 条目，也不在磁盘缓存中。

### 3.3 缓存键实际包含什么

| 组成 | 内容 | 不包含 |
| --- | --- | --- |
| `source_digest` | `theme.py` + `motion.json` + `logo-master.png` + `wordmark-master.png` 的字节 | `theme.json`、`config.schema.json`、badge 素材、运行时 `clip_cache.py`/SDK、Pillow 版本 |
| `material_digest` | 合成后的静态 PNG 字节哈希 | 源素材字节（由 `source_digest` 补足） |
| `layout_key` | colour scheme、canvas 宽高、logo/word 目标矩形、解析后的 recipe JSON、`word_visible`、`intro_enabled` | 主题配置原文、窗口位置、主题版本号、宿主 fps 策略 |
| 其他 | `code_cell`、`word_visible` | — |
| 帧时刻 | `PreparedClipCache` 自动把 `frame_times` 加入最终 digest（`clip_cache.py:197`） | 播放帧率策略、丢帧策略 |
| 命名空间 | `cache/themes/<sha256(theme-id)>/clips/v1`；metadata version 1 | 构建器版本、格式 schema 版本（目录只有 v1） |

相关代码：`theme.py:260-263`（静态 layout key）、`theme.py:601-602`（clip key）、`clip_cache.py:84-86,197`。Style 缓存另有一套身份：recipe + `PROCESSOR_REVISION` + Pillow 版本 + 素材字节（`agent_theme/runtime/styles.py:149-157`）。

结论：旧项目会按尺寸、fps 和配色重复构建；版本只覆盖“素材/主题源码”的一部分，不覆盖 manifest、运行时构建器或 Pillow。

### 3.4 失效表：旧项目实际行为 vs PaneSkin 应有行为

下表的“旧项目实际”来自隔离副本实测或代码阅读；“实测”与“代码分析”在行内标注。“PaneSkin 应有”按 `03-architecture-constraints.md` 的已确认约束推导，不是旧项目现状。

| 操作 | 旧项目实际行为 | PaneSkin 按已确认约束应有行为 |
| --- | --- | --- |
| 首次准备主题 | 冷构建 1 次；89 帧 @30 fps 或模拟的 177/354 帧 | 安装/更新预构建，或后台构建；不应阻塞应用 |
| 原样重复启动 | clip 命中；0 帧渲染；clip 校验 7–19 ms；静态主图仍合成/编码一次 | 直接复用；启动只做校验 |
| 改变 pane 尺寸 | canvas/rect/recipe 变化 → 新 clip；每出现一个新有效布局构建 1 次 | 只改布局/放置/缩放；不按尺寸生成，复用 master clip |
| 同 120 fps 缓存播放 60/30 fps | 帧时刻在 key 中；无低帧率条目时重建（实测 120→60 重建 177 帧；120→60→30 三次都重建） | 选择更少帧，不重建 |
| 切换深/浅色 | scheme 与 wordmark 染色进入 key/material → 重建 89 帧 | 组件/图层或预构建变体；运行时不编码 |
| 修改一个组件素材 | `logo-master.png` 字节变化 → `source_digest` 变化 → 全量重建 89 帧 | 只重建受影响组件/clip，或按内容寻址复用未变组件 |
| 修改生成代码 | `theme.py` 字节变化 → 全量重建 89 帧 | 构建器/版本变化使受影响输出失效 |
| 只改 badge 素材 | hero clip key 不包含 badge → hero 不重建；badge 走独立 style 缓存（代码分析） | 由组件依赖图决定 |
| 只改 `theme.json` / manifest 版本 | 不在 `source_digest`；若未改变 material/layout，clip 仍命中（代码分析） | 主题/格式/构建器版本应进入缓存身份 |
| 缓存缺失 | 重建全量 clip | 后台构建或预构建 |
| 缓存损坏 | `_open` 逐帧校验失败 → 重建；实测旧 `.bin` 成为孤儿（3.50→6.96 MiB） | 校验失败重建，并清理孤儿 |
| 格式/构建器版本变化 | metadata version 1；目录 `v1`；运行时/Pillow 版本不在 clip key。manifest version 改 2 会重建（实测），但构建器代码变化不一定（代码分析） | 显式 schema/builder version；不兼容变化换目录或版本 |
| 同时两个首次启动 | 两个进程都渲染 89 帧；1 个条目发布；总 178 次渲染，重复 89 帧；无损坏 | 单写入队列/单预构建任务，避免重复工作 |
| 缓存空间不足 | 总预算 256 MiB；按 manifest mtime LRU 淘汰完整条目（代码分析） | 有界预算；避免按尺寸产生大量条目 |
| 位置变化（不改变尺寸） | key 不含位置 → clip 命中；宿主只改 placement（代码分析） | 复用；与约束一致 |

补充说明：

- **resize 是否一定重建**取决于有效 canvas/rect/recipe 是否变化。主题测试 `test_warm_start_reuses_final_layout_clip_during_taller_startup_layout` 显示：较高的启动布局如果最终仍容纳同一构图，可以复用最终布局的 clip；真正的尺寸约束变化会产生新 clip。旧项目不是“任何 SIGWINCH 都重建”，但也不具备 PaneSkin 的“只缩放、不生成”。
- **位置变化不重建**是代码事实：key 没有 surface 位置；宿主 placement 使用同一个完整 canvas。未单独跑位置实验，按代码分析标记。
- **降 fps 不重建**只在同一帧时刻集合已存在时命中；如果只有 120 fps 条目，60/30 fps 会各自新建条目。实测 `fps-only-120 → 60 → 30` 三次都是 miss。
- **并发重复构建**来自 `PreparedClipCache` 的设计：检查与发布各持锁，但渲染在锁外；docstring 明确允许重复计算、不允许发布不完整条目（`clip_cache.py:74-75`）。

### 3.5 与 PaneSkin 约束的主要差异

| PaneSkin 约束 | 旧项目现状 | 影响 |
| --- | --- | --- |
| 运行时不执行主题代码 | 主题在独立 Python worker 中执行；宿主不执行 | 已有进程隔离，但仍是 Python 运行时 |
| 运行时不渲染像素/不编码 PNG | 暖 clip 不渲染/不编码；但 idle 实时渲染+编码，静态主图每进程编码，旧宿主回退也实时编码 | 直接冲突；PaneSkin 需要预构建 idle 和静态资源 |
| 不按窗口尺寸生成 | 每个有效布局一个 clip；resize 可触发新条目 | 直接冲突；应固定 master + contain 缩放 |
| 降低 fps 复用帧序列 | 帧时刻进入 key；无低帧率条目时重建 | 直接冲突；应保存 native/recommended fps 并选帧 |
| 应用优先、主题失败不妨碍应用 | worker 失败会禁用主题；应用继续；但缺少独立预构建进程和单写入队列 | 方向一致，需补独立预构建与优先级 |
| 有界资源 | clip 256 MiB LRU；单帧 16 MiB；图像 4096；宿主 60 updates/s | 基本具备，但孤儿和按尺寸条目会破坏预算 |
| 缓存内容寻址/版本化 | 有内容寻址，但构建器/Pillow/manifest 版本缺口 | 需要补全缓存身份 |

PaneSkin 约束中的类型默认是 intro 60 fps、idle 30 fps；旧 Huawei 主题 authored 30 fps。本报告把 60/120 fps 作为“新主题可能采用的原生帧率”模拟，不把旧主题的 30 fps 当成 PaneSkin 的目标帧率，也不把旧主题的 30 fps 缓存成本直接当成 60 fps 方案的成本。

## 4. 逐组测量

### 4.1 方法

- 每组冷构建使用新的实验缓存目录；这是“应用缓存未命中”，**不是操作系统文件缓存冷启动**。没有清系统缓存，也没有要求管理员权限。
- 每个关键组 3 次冷构建 + 3 次暖加载，独立进程；报告每次原始值和汇总中位数/范围。
- `clip` 时间 = `prepare_clip` 调用到 `job.ready`（含 render、PNG 编码、写 `.bin`、发布）；`total` = 静态准备 + clip；`render` = 渲染回调累计；`encode+pack` = clip 总时间减 render（含 PNG 编码、写盘、发布、线程开销）。
- 暖加载使用禁止渲染的回调：若命中，回调不会被调用；若 miss，会直接报错。因此 `render_calls=0` 是“未调用渲染”的直接证据。
- 峰值 RSS 用 `resource.getrusage`；macOS 的 `ru_maxrss` 单位是字节，表中换算为 MiB。CPU 为用户+系统时间；矩阵中的“冷 CPU”是整次进程（含导入和静态准备），不是单 clip 的 CPU。矩阵的 CPU/RSS 是单进程、不含子进程；worker 表分别列父进程 wall 和 worker 子进程的 CPU/RSS。
- 所有测量在系统负载约 3.5–7 下完成；wall 时间偏保守，CPU 时间更稳定。原始值见 `raw/clip/clip-summary.json`。

### 4.2 clip 冷构建 / 暖加载矩阵

单位：秒；括号为 3 次范围；RSS 为 MiB；条目为压缩 PNG `.bin` 大小。

| 组 | 帧数 | 冷 clip | 冷 total | render | encode+pack | 冷 CPU（进程） | 暖 clip | 暖 total | 冷/暖峰值 RSS | 条目 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 924×814 @30 | 89 | 1.521 (1.500–1.527) | 1.604 | 0.902 | 0.615 | 1.75 | 0.007 | 0.074 | 111.5 / 84.6 | 3.46 MiB |
| 924×814 @60 | 177 | 3.005 (3.001–3.006) | 3.086 | 1.779 | 1.227 | 3.26 | 0.007 | 0.076 | 112.0 / 84.9 | 7.01 MiB |
| 924×814 @120 | 354 | 5.876 (5.782–5.978) | 5.957 | 3.457 | 2.419 | 6.17 | 0.012 | 0.074 | 110.6 / 85.2 | 14.13 MiB |
| 1848×1628 @30 | 89 | 3.804 (3.792–3.915) | 3.913 | 1.724 | 2.084 | 4.06 | 0.007 | 0.108 | 217.7 / 140.6 | 7.11 MiB |
| 1848×1628 @60 | 177 | 7.618 (7.567–7.781) | 7.731 | 3.457 | 4.161 | 7.93 | 0.012 | 0.108 | 219.3 / 138.9 | 14.36 MiB |
| 1848×1628 @120 | 354 | 15.091 (15.044–15.159) | 15.203 | 6.804 | 8.287 | 15.46 | 0.019 | 0.116 | 219.7 / 138.9 | 28.89 MiB |

逐次原始值（秒；顺序与表中 3 次重复一致，完整记录见 `raw/clip/clip-summary.json`）：

| 组 | 冷 clip 1/2/3 | 冷 total 1/2/3 | 暖 clip 1/2/3 | 暖 total 1/2/3 |
| --- | --- | --- | --- | --- |
| 924×814 @30 | 1.521 / 1.527 / 1.500 | 1.604 / 1.607 / 1.583 | 0.0070 / 0.0069 / 0.0072 | 0.0744 / 0.0728 / 0.0737 |
| 924×814 @60 | 3.005 / 3.001 / 3.006 | 3.086 / 3.084 / 3.088 | 0.0073 / 0.0071 / 0.0098 | 0.0762 / 0.0749 / 0.0762 |
| 924×814 @120 | 5.978 / 5.876 / 5.782 | 6.058 / 5.957 / 5.859 | 0.0118 / 0.0117 / 0.0116 | 0.0745 / 0.0742 / 0.0741 |
| 1848×1628 @30 | 3.792 / 3.804 / 3.915 | 3.904 / 3.913 / 4.023 | 0.0073 / 0.0068 / 0.0071 | 0.1091 / 0.1081 / 0.1079 |
| 1848×1628 @60 | 7.781 / 7.618 / 7.567 | 7.897 / 7.731 / 7.677 | 0.0119 / 0.0119 / 0.0119 | 0.1074 / 0.1079 / 0.1083 |
| 1848×1628 @120 | 15.091 / 15.159 / 15.044 | 15.203 / 15.268 / 15.154 | 0.0193 / 0.0192 / 0.0193 | 0.1166 / 0.1158 / 0.1133 |

读法：

- 当前主题实际只有 30 fps。60/120 fps 是按同一渲染器请求更多帧的模拟；它们证明“如果主题 authored 120 fps，构建成本大约是多少”，不是当前主题每天的行为。
- 逐帧成本：924×814 约 17.1 ms/帧（30 fps，render+encode），1848×1628 约 42.7 ms/帧；120 fps 时分别为约 16.6 / 42.6 ms/帧。与原型 `prototypes/high-ref-animation/README.md` 的 18.9 / 47.9 ms/帧同量级。
- 暖加载只做 manifest/逐帧 SHA-256 校验；89 帧 7 ms，354 帧 12–19 ms。暖 total 还包括静态主图准备（约 60–100 ms），所以不是“整个启动 7 ms”。
- 峰值 RSS 随 master 尺寸上升；89–354 帧的顺序编码不会把所有帧常驻内存。`PreparedClipCache` 的顺序写盘 + 单帧编码使峰值保持在约 110–220 MiB。

### 4.3 worker 协议端到端

`warm_theme` 启动真实 worker，等待主题返回非 `preparing` 的完整 frame；`wall` 包含 worker 启动、initialize、set_surface、静态准备、clip 构建/校验、close/dispose；`elapsed` 是 `set_surface` 到 ready，不含 worker 启动/收尾。

| 组 | wall | elapsed | 子进程 CPU | 子进程峰值 RSS | 缓存 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 924×814 @30 冷 | 1.950 (1.947–2.086) | 1.753 (1.746–1.898) | 1.72 | 111.8 MiB | 3.50 MiB |
| 924×814 @30 暖 | 0.457 (0.456–0.457) | 0.258 | 0.21 | 84.7 MiB | 3.50 MiB |
| 1848×1628 @30 冷 | 4.506 (4.409–4.576) | 4.301 (4.203–4.327) | 4.17 | 218.4 MiB | 7.15 MiB |
| 1848×1628 @30 暖 | 0.493 (0.490–0.498) | 0.293 | 0.24 | 138.4 MiB | 7.15 MiB |

逐次原始值（wall / elapsed，秒）：924×814 冷 2.086/1.898、1.947/1.746、1.950/1.753；暖 0.457/0.258、0.456/0.257、0.457/0.258。1848×1628 冷 4.506/4.301、4.576/4.327、4.409/4.203；暖 0.498/0.293、0.490/0.292、0.493/0.293。

60/120 fps 端到端验证（单轮，不是 3 次中位；主题副本只改 `FRAME_US`）：

| 组 | wall | elapsed | 帧数 | 缓存 |
| --- | ---: | ---: | ---: | ---: |
| 924×814 @60 冷 / 暖 | 3.437 / 0.456 | 3.239 / 0.258 | 177 | 7.06 MiB |
| 924×814 @120 冷 / 暖 | 6.394 / 0.462 | 6.194 / 0.261 | 354 | 14.20 MiB |
| 1848×1628 @60 冷 / 暖 | 8.211 / 0.497 | 8.011 / 0.298 | 177 | 14.42 MiB |
| 1848×1628 @120 冷 / 暖 | 16.016 / 0.494 | 15.817 / 0.292 | 354 | 28.96 MiB |

worker 启动/收尾约 0.20 s；暖启动即使 clip 命中，仍要花约 0.26–0.29 s 在 `set_surface` 到 ready（静态准备 + clip 校验），加上启动/收尾约 0.46–0.50 s 总 wall。

### 4.4 静态、idle、已有 PNG 帧

**静态主图**（每进程都会重新合成并编码；style 派生有独立缓存）：

| 组 | 冷准备 | 暖准备 | 同一进程重复 prepare | style 缓存 |
| --- | ---: | ---: | ---: | ---: |
| 924×814 | 0.0754 s（0.0754/0.0754/0.0755） | 0.0626 s（0.0626/0.0618/0.0667） | 0.0001 s | 33.9 KiB，2 文件 |
| 1848×1628 | 0.1127 s（0.1127/0.1126/0.1130） | 0.0963 s（0.0978/0.0963/0.0944） | 0.0001 s | 33.9 KiB，2 文件 |

静态组件单独预处理（`pixelate-v1`，924×814 布局）：logo 冷 37–43 ms / 暖 23–24 ms，输出 29,720 字节；wordmark 冷 5.3–5.7 ms / 暖 2.9–3.2 ms，输出 4,187 字节。两者合计约 42–48 ms 冷、26–27 ms 暖；其余静态准备时间用于合成、静态 PNG 编码和资源注册。原始值见 [`raw/components/`](evidence/cache-build-investigation/raw/components/)。

**idle**（60 帧 = 2 s，30 fps；不做 clip 缓存，实时渲染 + `compress_level=3` 编码）：

| 指标 | 3 次结果 |
| --- | --- |
| 单帧 render 中位 | 2.7 ms（3 次：2.71/2.62/2.74） |
| 单帧 encode 中位 | 4.8 ms（3 次：4.75/4.82/4.84） |
| 单帧 encode p95 | 11.0 ms（3 次：10.99/10.93/11.19） |
| 60 帧总 | 0.597 / 0.588 / 0.599 s |
| 每 2 s 通过 PNG 字节 | 1.99 MiB |

主题活跃且未隐藏时，idle 每 8 s 重复一次，因此每个 8 s 周期消耗约 0.6 s CPU（单核、短突发，约 7.5% 单核占用）。这不是“空闲无成本”：它在 worker 中实时渲染和编码。如果 PaneSkin 把 idle 也预构建，924×814 的 60 帧生成成本约等于本次实测的 0.6 s（render+encode，不含打包/校验）；2× master 未单独测 idle，按逐帧成本会更高。

**已有完整 PNG 帧 → 索引/打包 → 校验**（PaneSkin-like 模拟，不是旧项目现有缓存格式）：

| 组 | 帧数 | 生成（render+encode+写 PNG） | 打包（读+哈希+写 `.bin`+manifest） | 校验（读+哈希） | 打包字节 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 924×814 @30 | 89 | 1.426 s（1.426/1.418/1.462） | 0.0051 s（0.0051/0.0053/0.0051） | 0.0021 s（0.0022/0.0021/0.0021） | 3.46 MiB |
| 924×814 @120 | 354 | 5.688 s（5.688/5.725/5.669） | 0.0184 s（0.0177/0.0297/0.0184） | 0.0086 s（0.0083/0.0086/0.0086） | 14.13 MiB |

结论：如果 PNG 帧已经存在，索引/打包/校验只需约 7 ms（89 帧）到 27 ms（354 帧），相对生成成本可忽略；真正的成本在“渲染 + PNG 编码”。这与 PaneSkin 的“预构建一次、运行时只校验/播放”方向一致。

### 4.5 失效与并发

共享缓存中的命中/未命中（每次新 Session；`render_calls` 是帧渲染次数）：

| 操作 | 结果 | 渲染帧 | clip 时间 | 缓存总量 |
| --- | --- | ---: | ---: | ---: |
| 首次 dark 30 | miss | 89 | 1.435 s | 3.50 MiB |
| 原样重复 | hit | 0 | 0.003 s | 3.50 MiB |
| resize 600×528 | miss | 89 | 0.958 s | 5.83 MiB |
| 回到 924×814 | hit | 0 | 0.005 s | 5.83 MiB |
| 120 fps（已有 30） | miss | 354 | 5.691 s | 20.00 MiB |
| 60 fps（已有 120） | miss | 177 | 2.865 s | 27.03 MiB |
| 120 fps 再次 | hit | 0 | 0.010 s | 27.03 MiB |
| 浅色 30 | miss | 89 | 1.443 s | 30.49 MiB |
| 回到深色 | hit | 0 | 0.005 s | 30.49 MiB |
| 改 `theme.py` | miss | 89 | 1.446 s | 33.96 MiB |
| 回到原主题 | hit | 0 | 0.006 s | 33.96 MiB |
| 改 `logo-master.png` | miss | 89 | 1.437 s | 37.46 MiB |
| 回到原素材 | hit | 0 | 0.005 s | 37.46 MiB |

独立 fps 缓存（无低帧率条目）：120 → 60 → 30 三次都是 miss（354 / 177 / 89 帧），120 再次 hit。

损坏/版本/缺失（每个案例使用独立缓存）：

| 案例 | 结果 | 渲染帧 | clip 时间 | 缓存变化 |
| --- | --- | ---: | ---: | --- |
| 翻转 `.bin` 一个字节 | miss，重建 | 89 | 1.522 s | 3.50 → 6.96 MiB；旧 `.bin` 成为孤儿 |
| manifest `version=2` | miss，重建 | 89 | 1.510 s | 3.50 → 6.96 MiB；旧 `.bin` 成为孤儿 |
| 删除 manifest + `.bin` | miss，重建 | 89 | 1.514 s | 3.50 MiB；无孤儿 |

并发首次启动（3 轮，两个进程同时冷启动，同一空缓存）：

| 轮 | 每进程渲染 | 总渲染 | 发布条目 | wall | 缓存 |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 | 89 / 89 | 178 | 1 | 1.856 s | 3.50 MiB |
| 2 | 89 / 89 | 178 | 1 | 1.797 s | 3.50 MiB（最终目录） |
| 3 | 89 / 89 | 178 | 1 | 1.795 s | 3.50 MiB（最终目录） |

两个进程都做了完整渲染，只有一个条目发布；没有损坏，但重复了 89 帧工作。若两个 agent 同时启动，这会放大 CPU/磁盘临时写入。第 2/3 轮的进程内 `cache_stats` 在另一个进程的临时 `.preparing-` 文件仍存在时采样，所以 `raw/concurrent/concurrent-summary.json` 中显示约 6.9–7.0 MiB；最终目录只有一个 `.bin`，为 3.50 MiB。

## 5. 并行构建的响应性

方法：用 PTY 子进程每 20 ms 输出一行、回显输入；父进程每 100 ms 发一个带时间戳的 ping，记录回显往返和输出到达间隔。每轮 10 s、约 98 个 ping、约 500 行输出；3 轮。构建在 t=2 s 启动，为 924×814 @120 冷构建。三种条件：

- `baseline`：无构建。
- `separate-build`：独立 `run_clip.py` 子进程构建。
- `in-process-thread`：父进程内 Python 线程构建（模拟“启动器同进程后台构建”，不是当前产品设计）。

| 条件 | 输入回显中位（3 轮） | p95（3 轮） | 最大值（3 轮） | 输出间隔 p95 | >40 ms 停顿 | 构建耗时 |
| --- | --- | --- | --- | --- | --- | --- |
| baseline | 0.107 / 0.129 / 0.141 ms | 0.361 / 0.429 / 0.481 ms | 18.5 / 21.2 / 36.9 ms | 23.4–23.9 ms | 0 | — |
| separate-build | 0.061 / 0.052 / 0.045 ms | 0.206 / 0.219 / 0.267 ms | 43.4 / 34.4 / 17.0 ms | 23.2–23.8 ms | 0 / 1 / 0（一次 46.6 ms） | 8.00 s |
| in-process-thread | 0.100 / 0.110 / 0.098 ms | 2.36 / 3.96 / 3.69 ms | 30.6 / 34.6 / 40.7 ms | 23.9–24.3 ms | 0 | 5.87–6.31 s |

解释与边界：

- 三种条件的中位回显都低于 0.15 ms；**独立进程构建没有显示出一致的输入回显恶化**（p95 与基线同量级，甚至略低；这是噪声，不应解读为改善）。
- **同进程线程**把 p95 从约 0.36–0.48 ms 提高到约 2.4–4.0 ms（约 5–11 倍），说明 Python GIL/调度竞争是真实风险；如果启动器把构建放在宿主同进程，需要额外的隔离或把构建放到独立进程。
- 最大值受系统调度噪声影响很大；基线本身也可达 18–37 ms，因此不能从单次 max 得出响应性结论。
- 输出间隔中位约 20 ms、p95 约 23–24 ms；只有独立进程第 2 轮出现一次 46.6 ms 的 >40 ms 停顿。没有系统性输出停顿。
- 独立进程构建耗时 8.00 s，而同进程线程 5.87–6.31 s；两者都低于/接近无 PTY 时的 6.0 s 量级。差异包含进程启动、调度和系统负载，不能归因于单一因素。
- 构建窗口不完全对齐：独立进程构建覆盖 t=2–10 s 的整个测量窗口；同进程构建在 t≈8–8.3 s 结束，最后约 1.7–2.1 s 已无构建。即使把这段无构建时间计入，同进程的 p95 仍更高；因此竞争主要发生在构建期间，但两条件的窗口长度不是严格相等。
- **这不是 PaneSkin 端到端响应性验证。** 没有真实 TUI、单写入队列、KGP 上传、tmux、真实 agent 或 Rust 运行时。它只能说明“在这个轻量代理中，独立进程构建没有造成明显回显延迟；同进程线程有 p95 风险”。

## 6. 启动策略比较

| 策略 | 应用可交互时间 | 主题出现时间 | 资源竞争 | 失败行为 | 用户操作成本 | 与 PaneSkin 约束 |
| --- | --- | --- | --- | --- | --- | --- |
| 同步构建后启动应用 | 被冷构建阻塞：实测 clip 1.5–15.2 s，worker 1.95–16.0 s（30–120 fps，target–2× master）；暖启动若仍执行主题校验约 0.46–0.49 s | 构建完成后立即可播完整 intro | 构建时应用未运行，无竞争 | 构建失败可回退启动应用；但不能让失败阻塞应用 | 首次/升级后首次启动等待；需要廉价命中检查避免每次等 0.5 s | 与“应用优先”冲突；仅适合安装/更新阶段，不适合每次启动 |
| 立即启动应用 + 后台构建 | 立即 | 冷构建后（1.5–15.2 s）出现完整 intro；主题可在 `preparing` 帧返回静态主图，是否显示由宿主策略决定；暖缓存约 0.46–0.49 s | 独立进程单核 CPU + 110–220 MiB；PTY 代理未见一致回显恶化；同进程线程 p95 有风险 | 主题失败禁用/回退，应用继续；未完成构建取消，已完成缓存保留 | 无启动阻塞；首次/升级后图案延迟；resize 可能触发新构建 | 方向最接近“应用优先 + 主题失败不妨碍应用”；需要独立预构建进程、单写入队列和优先级 |
| 安装/更新阶段预构建 | 立即 | 立即（若静态资源也已预构建；否则仍有约 60–100 ms 静态准备） | 构建发生在安装/更新，不在工作时段 | 安装失败可报错并保留回退；启动校验失败可后台重建 | 安装时间/磁盘：master 120 fps 约 29 MiB、target 120 fps 约 14 MiB；本机 2×120 构建约 16 s，target 120 约 6.4 s | 最符合“预构建/运行时分离”和“不按尺寸生成”；需要独立 Python 预构建或随包产物 |

**推荐方向：安装/更新预构建 + 启动后台回退。** 具体含义：

1. 每个主题版本、配色方案和 native fps 只预构建一份 master 分辨率 clip（intro + idle），不按窗口尺寸生成；resize 只做布局/缩放，降低 fps 只选帧。
2. 启动路径只做廉价校验（manifest、尺寸、hash、builder/theme 版本），不执行主题 Python；校验失败再走后台预构建。
3. 缓存缺失时立即启动应用；独立预构建进程在后台生成，主题先显示静态主图或保持隐藏，完成后从冻结逻辑时刻开始 intro。不能阻塞 PTY 输入。
4. 单写入/单预构建队列，避免两个实例重复渲染；缓存条目包含 builder/theme/Pillow/格式版本，校验失败或版本不符时重建并清理孤儿。
5. 这些是方向建议，不是“允许 Rust 播放运行时生成帧”。生成仍属于独立预构建/安装阶段；Rust 运行时只校验和播放。

可接受等待时间：本报告不设阈值。证据只显示同步构建的代价在 1.5–16.0 s（取决于分辨率/帧率），暖启动约 0.46–0.49 s；是否可接受由产品负责人决定。

## 7. 事实 / 观察 / 推断 / 未决项

**推荐方向（详见 §6）：** 安装/更新阶段预构建 master 分辨率、native fps 的 intro + idle clip；启动只做廉价校验；缺失时先启动应用、独立进程后台构建；不同步构建，不按窗口尺寸生成，降低播放帧率时选帧而不是重建。本节以下内容用于说明该推荐的证据与边界。

### 事实（代码或实测直接支持）

- 当前 Huawei 主题的 intro 是 30 fps、89 帧（`theme.py:13,16,17`），时长 2.95 s；idle 是实时渲染，不做 clip 缓存（`theme.py:669-682`）。
- clip 帧使用 Pillow PNG `compress_level=3`（`clip_cache.py:226`）；静态主图使用默认压缩级别（`theme.py:323`）。
- clip 缓存位于 `cache/themes/<theme-id-hash>/clips/v1`，metadata version 1，逐帧 SHA-256 校验，损坏条目重建（`clip_cache.py:84,116-150`）。
- 默认 clip 总预算 256 MiB、单帧 16 MiB、图像维度 4096；宿主默认 `max_updates_per_second=60`（`session.py:17-22`，`clip_cache.py:19,77-79`）。
- 启动握手预算 5 s / initialize 15 s / 单次 update 1 s；clip 准备通过 `preparing` + 50 ms 轮询异步进行，不占 update 预算（`session.py:20-22`，`lifecycle.py:106`）。
- 启动器只给 worker 握手 20 ms 的 head start，不等待 clip 构建完成（`launcher.py:209`，`controller.py:137-155`）。
- 没有安装/更新预构建入口；`cache warm` 是显式 CLI，只有 `cache_commands.py` 调用 `warm_theme`（`cache_commands.py:66-99`，`cache_warm.py:32`）。
- 实测冷构建：924×814 @30 1.52 s，@120 5.88 s；1848×1628 @30 3.80 s，@120 15.09 s（clip，3 次中位）。
- 实测暖 clip 校验：89 帧 7 ms，354 帧 12–19 ms；0 次渲染回调。
- 实测静态准备：924×814 冷 75 ms / 暖 63 ms；1848×1628 冷 113 ms / 暖 96 ms。
- 实测 idle：60 帧 0.597 s，PNG 1.99 MiB/2 s。
- 实测已有 PNG 帧的打包/校验：89 帧约 7 ms；354 帧约 27 ms。
- 并发两个首次启动：两次都渲染 89 帧，只发布 1 个条目。
- 损坏或 manifest version 不符后重建会留下旧 `.bin` 孤儿（3.50→6.96 MiB）。
- 60/120 fps 是通过额外帧时刻和主题副本模拟的；当前主题没有 authored 60/120 fps。

### 观察（实测现象，但受环境/代理限制）

- 暖启动的 clip 部分很快，但“整个启动”仍有约 0.46–0.49 s wall，主要来自 worker 启动/收尾和静态主图准备；静态主图每个进程仍要合成和 PNG 编码。
- 独立进程构建在 PTY 代理中没有一致的回显延迟恶化；同进程线程把 p95 从约 0.36–0.48 ms 提高到约 2.4–4.0 ms。
- 系统负载 3.5–7 下的 wall 时间偏保守；120 fps 2× master 的 15–16 s 是本次设备/负载下的观测，不是跨设备保证。
- 旧文档的 4.95 s 冷准备 / 0.28 s 热启动是 142 帧、1513×1369 的旧记录；当前代码是 89 帧，尺寸/帧数不同，不能直接比较。旧 8 s/20 s 是 144 fps 外推，与本次 120 fps 实测 5.9 s/15.1 s 按比例一致。

### 推断（基于代码/测量，但未直接端到端验证）

- resize 到新的有效布局会产生新 clip；位置变化不会。PaneSkin 的 master + contain 方案可以消除 resize 重建。
- 降低 fps 不会复用高帧率 clip，因为帧时刻进入 key；PaneSkin 需要显式“选帧”而不是“重建”。
- 只改 `theme.json`、manifest 版本或 badge 素材可能不会使 hero clip 失效；当前 key 存在版本/配置身份缺口。
- 运行时 `clip_cache.py`、SDK 或 Pillow 版本变化不在 clip key 中；构建器语义变化可能复用旧输出。Style 缓存则包含 Pillow 版本和 `PROCESSOR_REVISION`。
- 安装/更新预构建可以避免首次启动等待；但需要解决预构建环境、主题更新失效、配色变体和缓存分发/校验。
- 两个实例并发首次启动会重复渲染；单写入/单预构建队列可以避免。

### 未决项

- PaneSkin Rust 运行时的实际启动、单写入队列、KGP 播放和输入延迟；本报告没有实现或验证。
- 真实终端（Ghostty/tmux）下的上传/解码/显示；本次没有 KGP 输出。
- 其他硬件（Intel Mac、Apple Silicon 低端、Linux、Windows）、不同 SSD/文件系统、OS 文件缓存冷启动。
- 安装/更新预构建的实际分发方式、构建环境、签名/校验、磁盘预算和升级清理。
- PaneSkin 的 idle 是否也预构建、是否有多套配色/组件变体、idle 的 native/recommended fps。
- 4K/更高 master、极端帧率、多个主题同时安装、缓存淘汰压力下的实际用户体验。
- 真实应用在独立预构建进程并行时的输入/输出延迟；本次 PTY 只是代理。
- 构建失败/磁盘满时的用户提示与重试策略；旧项目是禁用主题/回退，未做 UX 验证。
- 用户对“图案延迟出现”与“启动等待”的接受度；这是产品决策，不是测量结论。

### 哪些新证据会改变推荐

- 如果目标设备上 2× master、120 fps 的冷构建能稳定低于 1 s，且真实应用输入延迟不受影响，同步构建的吸引力会上升。
- 如果安装/更新阶段无法运行 Python/Pillow 预构建，或无法分发预构建产物，安装预构建方案不可行，只能后台构建或降低 master/fps。
- 如果真实 PaneSkin 端到端测试显示独立预构建进程会造成可感知的输入/输出延迟，需要更强优先级/CPU 隔离或更小的构建批次。
- 如果 PaneSkin 的 master + contain 方案在真实终端上出现不可接受的缩放/代码纹理问题（旧原型已发现 800 ms 代码凝聚帧对分辨率敏感），可能需要按显示密度生成或改变内容，而不是简单 master 复用。
- 如果主题更新/配置变化的失效边界无法可靠定义，可能需要更保守的全量重建或更强的版本化。

## 附：原始数据入口

- 环境与哈希：[`raw/environment.json`](evidence/cache-build-investigation/raw/environment.json)
- 聚合摘要：[`raw/summary.json`](evidence/cache-build-investigation/raw/summary.json)
- clip 矩阵：[`raw/clip/clip-summary.json`](evidence/cache-build-investigation/raw/clip/clip-summary.json)
- worker 端到端：[`raw/worker/`](evidence/cache-build-investigation/raw/worker/)、[`raw/worker-variant/variant-summary.json`](evidence/cache-build-investigation/raw/worker-variant/variant-summary.json)
- 静态/idle/打包：[`raw/static/`](evidence/cache-build-investigation/raw/static/)、[`raw/components/`](evidence/cache-build-investigation/raw/components/)、[`raw/idle/`](evidence/cache-build-investigation/raw/idle/)、[`raw/pack/`](evidence/cache-build-investigation/raw/pack/)
- 失效/并发：[`raw/invalidation.json`](evidence/cache-build-investigation/raw/invalidation.json)、[`raw/concurrent/`](evidence/cache-build-investigation/raw/concurrent/)
- PTY 竞争：[`raw/pty/pty-summary.json`](evidence/cache-build-investigation/raw/pty/pty-summary.json)
- 驱动日志：[`logs/`](evidence/cache-build-investigation/logs/)
- 复现脚本与说明：[`evidence/cache-build-investigation/README.md`](evidence/cache-build-investigation/README.md)
