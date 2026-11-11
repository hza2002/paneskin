# PaneSkin 多会话内存专项调查报告

测量时间：2026-10-31 22:36–2026-11-01 00:44 +0800。22:50–22:55 与 23:22–23:42 两次锁屏；23:42 解锁后完成补充实验（3 轮核心重复、5 分钟播放、隐藏-only 5 分钟、直连 q=0、多层 full/tight、detach 与双 client）。被测代码：`/Users/ghot/repo/own/agent-bloom`，HEAD `554cf8b441d93cf9b6580df4751664ae6dbe454a`，工作区 dirty（173 项）。原项目只读，未修改源码、主题、用户 tmux 配置或用户缓存。

单位约定：内存为 MiB（2^20 字节，`ps` 的 KB/1024、`footprint` 字节/2^20）；PNG 传输量为 MB（10^6 字节）。RSS 不是整机独占物理内存；`footprint` 的 `phys_footprint` 是本报告的主要终端进程物理内存指标。所有终端结论只针对 Ghostty `1.4.0-HEAD+422e5221a` + tmux `3.8-fork+392782ae02ac`，不外推到其他版本或 kitty。

## 1. 一页决策摘要

- **10 个 924×814 会话的真实终端增量：约 62–100 MiB footprint，取决于后台会话是否曾经可见。** 代表性主题为 1 个全画布双帧主图 + wordmark/徽标/小动效。补充 3 轮：1 个可见、9 个后台隐藏且仅保留数据（无 placement）时，Ghostty 相对空 10 会话基线增加 **65.8 MiB**（3 轮均为 65.8；60 秒后仍 65.8，旧单轮的 +77.2 未复现）。全部 10 个会话都曾可见、9 个隐藏后仍保留时，增加 **90.6–100.0 MiB**（旧单轮 90.6；补充两轮 95.4、100.0），其中 IOAccelerator（GPU 纹理）增加 33.8 MiB。全部曾可见后释放 9 个隐藏会话，增加 **62.0–70.0 MiB**（旧 62.0；补充两轮 62.9、70.0）。终端空基线约 200–202 MiB footprint；10 个 Python host 另占约 257 MiB RSS（原型，含共享页），tmux 约 10 MiB。
- **释放 9 个隐藏会话的数据，实测只立即省下 GPU 纹理约 30 MiB 的活动资源，不省下 CPU 图像数据。** 全部曾可见的场景：IOAccelerator 140.8→110.4 MiB（−30.4 MiB）；footprint 旧单轮 291.8→263.2（−28.6 MiB），补充 295.6→263.2（−32.4 MiB）与 311→281（−30.0 MiB），释放后总增量 **+62.0–70.0 MiB**。CPU 侧 57.5 MiB 从 `MALLOC_LARGE` active 变成 empty，总量没有下降。对从未显示过的隐藏会话，补充 3 轮删除数据后 footprint **完全不变**（267.0/268.0/266.1 MiB），只在分配器内部从 active 变成 empty。
- **隐藏-only 5 分钟释放不归还 footprint。** 5 个隐藏 924 双帧图像：基线 211 MB、加载 246 MB（+35）、释放 5 秒 246 MB、300 秒 243 MB；`MALLOC_LARGE` active 28.8→empty 43.1 MiB；IOAccel 始终 107.0 MiB；5 分钟内没有把约 29 MiB 的 CPU 图像数据还给 OS。
- **client detach 与双 client 的边界。** 最后一个 tmux client detach 时终端已经清掉 KGP 图像（IOAccel 110.1→107.0，active→empty）；此后的无 client 删除是 no-op，重新 attach 也不自动恢复，必须重新上传/放置。双 client 时每个终端各存一份；detach 一个 client 后另一个仍持有图像，删除使剩余 client 的 IOAccel 下降 3.1 MiB。
- **单会话活动存储比旧公式大。** 1848×1628、双帧：首次加载 footprint +55.3 MiB；当前帧 GPU 纹理 +11.9 MiB；CPU 侧双帧约 +23.0 MiB；其余约 20 MiB 是首次分配/池。旧公式 `1848×1628×4×2 ≈ 23 MiB` 只对应 CPU 侧的双帧，未包含当前帧 GPU 纹理和分配器池。924×814 双帧：首次 +13.4 MiB，GPU 纹理 +3.1 MiB，CPU 双帧约 5.8 MiB。补充 3 轮重复：924 双帧 3 轮均为 +14.3 MiB footprint、删除 −2.9 MiB；1848 双帧 3 轮均为 +55.3 MiB，删除中位 −11.4 MiB（一轮 −15.3 MiB 离群），静态层 +11.4 MiB。
- **只撤 placement 不等于释放。** `d=i`（带 placement id）只撤下显示；内存、GPU 纹理、图像数据都保留。`d=I` 才释放图像数据：GPU 纹理立即归还（924 −3.1 MiB，1848 −11.9 MiB），CPU 数据进入分配器 empty 池，footprint 只下降纹理那部分。
- **后台 pane 的删除指令可以到达终端。** 在 `allow-passthrough all` 且有客户端连接时，从隐藏 pane 发送 `d=I` 后 IOAccelerator 下降 3.1 MiB、`MALLOC_LARGE` active 下降 5.7 MiB；旧单轮 footprint 下降约 2.9 MiB，补充两轮 footprint 不总有同量下降（其他分配抵消），但 IOAccelerator 两轮都下降 3.1 MiB。完全 detach 已测：最后一个 client 退出时终端已清掉 KGP 图像；不同 session/多 client 的可见性判定仍未测。
- **恢复代价（只测到宿主命令往返，不是屏幕可见延迟）：** 924 双帧 retain（只重新 placement）中位 10.3 ms（30 次快速切换）、6.4 ms（3 次 5 秒后台）、4.0 ms（3 次 30 秒后台）；release（重新上传双帧 + placement）为 12.6 / 11.5 / 13.1 ms。重新上传约 80 KB PNG。补充直连 Ghostty q=0：上传根帧、追加帧和 placement 有 `OK` 回复（placement 回复约在写入后 0.5–5 ms），但 `a=a` 和 `d=i/d=I` 没有回复；tmux 路径没有回复。仍不能把上述数字写成“恢复可见”。
- **播放稳定，内存不随帧数增长。** 924 @30 fps 60 秒：1800 帧、0 丢帧、72.7 MB PNG、宿主最大迟到 14.8 ms；终端 CPU 中位 22.8%、峰值 33.7%；footprint 稳定在 +20 MiB 左右，删除后仍保留约 +17 MiB 池。924 @60 fps 60 秒：3600 帧、0 丢帧、150 MB、CPU 中位 35.2%/峰值 48.3%。1848 @30 fps 60 秒：1799 帧、1 丢帧、149.5 MB、CPU 中位 41.4%/峰值 70.5%；该轮系统 compressor 增加约 0.95 GB，可能混入用户活动/系统负载，因此没有重复 1848 60 秒组。补充 5 分钟 924@30：9000 帧、0 丢帧、366 MB，终端 CPU 中位 27.9%/峰值 37.2%，footprint 平台 +16.2–20.0 MiB，隐藏释放会话帧更新为 0，系统 compressor 下降约 17 MB。
- **推荐方向（证据有限）：** 后台会话默认不要只撤 placement；若内存/GPU 压力是目标，用 `d=I` 释放隐藏会话图像数据，接受“footprint 不立即下降、CPU 数据留在分配器池”的事实；若恢复速度更重要，可短时保留（retain），但不要根据本报告把 5 秒定为默认值；retain/release 只适用于仍有 client 连接的后台 pane，client detach 后必须从缓存重新上传，双 client 的终端图像存储按每个终端分别计费。10 个 924 会话的终端图像预算按约 62–100 MiB（1 可见/9 隐藏保留 65.8；全部曾可见保留 90.6–100.0；释放 62.0–70.0）规划，另加终端基线约 200–202 MiB、tmux 约 10 MiB；多层 full 画布实测 +31.5 MiB，而紧致组件 +4.8 MiB（约 6.6×），应优先使用紧致边界。1848 10 会话未实测，按 CPU 约 230 MiB + GPU 约 115 MiB 外推，必须单独验收。Rust 宿主基线未测，不能用 Python 宿主约 257 MiB/10 个进程替代。
- **置信度：** 924 生命周期与 10 会话为中高（storage 与 10 会话 retain/release 各 3 轮；all-seen 为旧 1 轮 + 补充 2 轮；5 分钟 924 播放；循环仍为单轮）；1848 为中（storage 3 轮；长播放 1 轮 60 秒 + 1 轮 15 秒，且有系统压力异常）；视觉/“屏幕已显示”为低（Screen Recording 权限缺失，无截图）；detach/双 client 已做初步测量（最后一个 client detach 会清图像；仍有 client 时删除可达）；视觉、Rust、10×1848、120 fps、30/50 会话、SSH、idle 单独验收仍未完成。

## 2. 环境、拓扑与方法

### 2.1 环境

| 项 | 值 |
| --- | --- |
| 日期 | 2026-10-31 22:36–2026-11-01 00:44 +0800（补充段 23:45–00:44） |
| OS / 内核 | macOS 26.7.1 / Darwin 25.6.0，arm64 |
| 硬件 | Apple M1 Max，10 CPU 核，32 GiB，32 GPU 核 |
| 显示 | 3840×2160，UI 1920×1080 @120 Hz，主屏，backing scale 2 |
| Ghostty | `1.4.0-HEAD+422e5221a`（`/Applications/Ghostty.app`） |
| tmux | `3.8-fork+392782ae02ac`（`/Users/ghot/.local/bin/tmux`） |
| Ghostty 图像限制 | `image-storage-limit = 640000000` 字节（约 610 MiB）；`scrollback-limit-bytes = 100000000` |
| Python / Pillow | 3.14.7 / 13.0.0（仅离线帧准备；宿主为 stdlib） |
| 源项目 | agent-bloom HEAD `554cf8b4`，dirty 173 项；哈希见 `environment.json` |
| 屏幕状态 | 22:50:10 锁定、22:55:15 解锁、23:22:49 再次锁定、23:42:38 解锁；补充实验在解锁状态完成 |
| 截图 | 失败：`could not create image from display/rect/window`；未取得任何屏幕证据 |

完整环境、文件 SHA-256、临时目录大小见 [`environment.json`](evidence/session-memory-investigation/environment.json)。

### 2.2 拓扑

```text
专用 Ghostty 进程（1 个窗口）
  └─ tmux client（1 个）
       └─ 专用 tmux server（-L paneskin_mem_*，allow-passthrough=all，status off）
            ├─ window 0 / pane 0 → Python KGP 宿主（可见）
            └─ window 1..9 / pane 0 → Python KGP 宿主（后台；10 会话场景）
```

- 单会话实验：1 个 Ghostty 进程 + 1 个 tmux server + 1 个 host。
- 10 会话实验：1 个 Ghostty 进程 + 1 个 tmux server + 10 个 window/pane/host；只有 1 个 tmux window 可见。**这不是 10 个独立终端进程**，也不是 10 个真实 agent；它是同一终端、同一 server 下的 10 个 pane。
- 用户默认 tmux server 未被修改、未注入图像。测试 server 使用独立 socket；`allow-passthrough=all` 仅写入测试配置。
- 测试窗口由 yabai/窗口管理器平铺，几何在 111×56 或 54×27 格之间变化；实验按实际 pane 尺寸选择 placement，源图像仍按源分辨率解码（1848 源在 50×22 格 placement 下仍产生约 11.9 MiB 纹理）。

### 2.3 指标与采样

- **Ghostty RSS**：`ps -o rss`（KB→MiB），0.2 秒采样。包含共享页，不能当作独占物理内存。
- **Ghostty 物理 footprint**：`footprint -p <pid>` 的 `phys_footprint` / `phys_footprint_peak`，只在关键快照运行（约 0.1–0.3 秒开销）。本文表格中的 footprint 都是**当前** `phys_footprint`；`phys_footprint_peak` 单独保存在 raw footprint 事件中，包含启动/字体/窗口峰值，未用于证明释放后内存下降。
- **vmmap 区域**：`IOAccelerator (graphics)` resident、`IOSurface`、`MALLOC_LARGE` active/empty、`MALLOC_SMALL (empty)`；只在关键快照保存。IOAccelerator 是 Ghostty 图像纹理的主要可见区域；GPU 总量没有可靠独立指标，未做跨进程归因。
- **tmux server / client / host**：`ps` RSS；host 总 RSS 是多进程相加，包含共享 Python 页，不能称为独占。
- **系统**：`vm_stat`（compressor、Swapins/Swapouts）和 `sysctl vm.swapusage`，约 1 秒采样；系统 swap 已用 1356.12 MB，实验期间未见新增 swap 使用。
- **工具权限**：`ps`、`footprint`、`vmmap`、`vm_stat` 均以当前用户权限运行，未使用 sudo；没有 root-only 指标。GPU/共享纹理总量没有可靠的独立工具，因此只报告 IOAccelerator/IOSurface 区域，不把它们相加成 GPU 总量。
- **动作标记**：控制器与 host 使用同一台机器的 `time.monotonic_ns()`；原始 JSONL 同时保留时间序列和动作标记。
- **基线/回放**：原始 runs 先空闲 5–7 秒；补充 storage/10-session 使用约 10 秒基线并做 3 轮重复；快照在动作后等待 3–5 秒（未统一等到 30 秒平台；释放有 60 秒点）；补充 5 分钟 924 播放/后台释放；补充直连 q=0 和多层各 1 轮；隐藏/恢复 30 次循环仍是原始单轮。
- **“可见”的边界**：本报告不声称屏幕已经显示。tmux 内所有 KGP 使用 `q=2`，宿主 ack 只表示字节写完/命令处理返回，不表示终端解码或屏幕可见。只有部分运行通过 `NSRunningApplication.activate` 确认测试窗口在正常窗口层最前；没有像素回读。

### 2.4 复现入口

- 脚本：`evidence/session-memory-investigation/scripts/`。核心为 `kgp_host.py`（KGP host）、`lab.py`（隔离 Ghostty/tmux/sampler）、`run_storage.py`、`run_background.py`、`run_ten.py`、`run_ten_seen.py`、`run_play.py`、`run_cycles.py`、`prepare_frames.py`、`analyze.py`。
- 帧准备（离线，只读原项目/旧缓存）：`prepare_frames.py`；大帧在 `/tmp/paneskin-session-memory/frames`（35 MiB，89+177 帧 × 2 档 + 组件），未写入证据仓库。
- 原始时序：`evidence/session-memory-investigation/raw/<run>/events.jsonl.gz`、`host-*.jsonl.gz`、`vmmap-*.txt`；汇总表：`summary/summary.md`、`summary/summary.json`。
- 本轮没有真实 agent、没有 PaneSkin Rust 运行时；host 是 Python 原型，因此所有 host 内存/CPU 只作为相对开销，不是 Rust 空闲会话保证。

## 3. 测量表

### 3.1 单会话：静态、双帧、释放

原始数据：[`raw/storage-924-1793458757`](evidence/session-memory-investigation/raw/storage-924-1793458757/)、[`raw/storage-1848-1793458822`](evidence/session-memory-investigation/raw/storage-1848-1793458822/)；补充 3 轮见 [`raw/storage-924-1793461659`](evidence/session-memory-investigation/raw/storage-924-1793461659/) / [1736](evidence/session-memory-investigation/raw/storage-924-1793461736/) / [1807](evidence/session-memory-investigation/raw/storage-924-1793461807/) 和 [`raw/storage-1848-1793461879`](evidence/session-memory-investigation/raw/storage-1848-1793461879/) / [1950](evidence/session-memory-investigation/raw/storage-1848-1793461950/) / [2021](evidence/session-memory-investigation/raw/storage-1848-1793462021/)；汇总见 [`summary/summary.md`](evidence/session-memory-investigation/summary/summary.md) 与 [`summary/supplementary.md`](evidence/session-memory-investigation/summary/supplementary.md)。

| 场景 | Ghostty RSS 变化 | footprint 变化 | IOAccelerator | MALLOC_LARGE active/empty | 说明 |
| --- | ---: | ---: | ---: | ---: | --- |
| 924 双帧 2 slots | +14.8 MiB | +13.4 MiB | +3.1 MiB | 5.8 / 7.2 MiB | 首次加载，含池 |
| 924 切换 frame 1↔2 | 0 | 0 | 0 | 不变 | `a=a` 选择不增加存储 |
| 924 撤 placement | 0 | 0 | 0 | 不变 | 数据与纹理都保留 |
| 924 恢复 placement | 0 | 0 | 0 | 不变 | 无重新上传 |
| 924 `d=I` 删除 | −3.1 MiB | −2.8 MiB | −3.1 MiB | active→empty | footprint 仍比基线 +10.5 MiB |
| 924 之后上传静态 | +3.1 MiB | +2.8 MiB | +3.1 MiB | 复用池 | 静态只新增当前帧纹理 |
| 1848 双帧 2 slots | +58.1 MiB | +55.3 MiB | +11.9 MiB | 23.0 / 28.7 MiB | 首次加载，含池 |
| 1848 切换 frame 1↔2 | 0 | 0 | 0 | 不变 | 同上 |
| 1848 撤 placement / 恢复 | 0 | 0 | 0 | 不变 | 同上 |
| 1848 `d=I` 删除 | −11.9 MiB | −11.4 MiB | −11.9 MiB | active→empty | footprint 仍比基线 +43.9 MiB |
| 1848 之后上传静态 | +11.9 MiB | +11.4 MiB | +11.9 MiB | 复用池 | 静态只新增当前帧纹理 |

解释（由 vmmap 区域和源尺寸缩放推断的模型；Ghostty 不暴露内部帧数账本）：测量结果与“每个图像保存 CPU 侧帧（双帧约 2×RGBA），当前选中帧另有一份 GPU 纹理（约 1×RGBA），首次加载还分配可复用 `MALLOC_LARGE` 池”一致。因此 1848 双帧的活动数据约为 `3×11.48 ≈ 34.4 MiB`（2 CPU + 1 GPU），首次 footprint 约 55 MiB；旧公式的 23 MiB 只是 2 CPU 帧。924 双帧活动数据约 `3×2.87 ≈ 8.6 MiB`，首次 footprint 约 13 MiB。帧数不能通过终端查询，以上不是终端内部账本。

灵敏度对照（补充运行）：64×64 图像在 footprint 上没有可测变化（低于约 0.1 MiB 的分配粒度），而 924/1848 的纹理增量 3.1/11.9 MiB 可测；方法对目标尺寸灵敏，但不解析更小的分配。

补充 3 轮重复：924 双帧 3 轮 footprint 均 +14.3 MiB，删除均 −2.9 MiB，静态层均 +2.9 MiB；1848 双帧 3 轮均 +55.3 MiB，删除中位 −11.4 MiB（一轮 −15.3 MiB 离群），静态层均 +11.4 MiB。补充 runs 的测试窗口 `front=false`（与用户窗口并排），但内存曲线自洽，没有出现 drawable 释放；`front` 不等于遮挡。

### 3.2 后台隐藏：仅上传、无 placement

原始数据：[`raw/background-924-1793458900`](evidence/session-memory-investigation/raw/background-924-1793458900/)、[`raw/background-1848-1793458972`](evidence/session-memory-investigation/raw/background-1848-1793458972/)。

| 场景 | footprint 变化 | IOAccelerator | 说明 |
| --- | ---: | ---: | --- |
| 924 双帧 upload-only | +11.4 MiB | 0 | CPU 帧进入分配器；未分配纹理 |
| 924 再 placement | +2.9 MiB | +3.1 MiB | 只有可见时才分配当前帧纹理 |
| 924 再撤 placement | 0 | 0 | 纹理不因撤 placement 释放 |
| 924 删除 upload-only 图像 | 0 | 0 | CPU 数据 active→empty；footprint 不降 |
| 924 再上传 5 个隐藏双帧 | +33.4 MiB 总计 | 0 | 后续每个约 +5.5–5.8 MiB |
| 924 删除这 5 个 | 0 | 0 | empty 池保留，`MALLOC_LARGE` empty 43.1 MiB |
| 1848 双帧 upload-only | +43.9 MiB | 0 | CPU 帧约 23 MiB + 池 |
| 1848 再 placement | +10.5 MiB | +11.9 MiB | 当前帧纹理 |
| 1848 删除 upload-only 图像 | 0 | 0 | active→empty；footprint 仍 +43.9 MiB |
| 1848 再上传 5 个隐藏双帧 | +131.6 MiB 总计 | 0 | 后续每个约 +22 MiB |

这组数据回答“后台保留双槽”的真实成本：隐藏会话不显示时没有 GPU 纹理，但有 CPU 侧双帧；924 每会话约 5.7 MiB，1848 每会话约 22–23 MiB。placement 只有在该会话可见时才新增约 3.1 / 11.9 MiB 纹理，且撤 placement 后纹理继续驻留。

### 3.3 10 会话

原始数据：[`raw/ten-retain-1793459105`](evidence/session-memory-investigation/raw/ten-retain-1793459105/)、[`raw/ten-release-1793459209`](evidence/session-memory-investigation/raw/ten-release-1793459209/)、[`raw/ten-seen-retain-1793459744`](evidence/session-memory-investigation/raw/ten-seen-retain-1793459744/)、[`raw/ten-seen-release-1793459846`](evidence/session-memory-investigation/raw/ten-seen-release-1793459846/)。

| 场景 | Ghostty footprint（相对空 10 会话） | Ghostty RSS | IOAccelerator | MALLOC_LARGE active/empty | 备注 |
| --- | ---: | ---: | ---: | ---: | --- |
| 空 10 会话 | 193.6–201.2 MiB 基线 | 134–137 MiB | 107.0 MiB | — | 10 个 Python host 合计约 257 MiB RSS；tmux 约 5 MiB |
| 1 可见 + 9 隐藏 upload-only，保留 | +65.8 MiB（补充 3 轮；旧单轮 259.4 MiB） | +69.5 MiB | +3.4 MiB | 57.5 / 7.2 MiB | 9 个隐藏未显示，无纹理；补充 60 秒后仍 +65.8 MiB；旧单轮 +77.2 MiB 未复现 |
| 1 可见 + 9 隐藏 upload-only，删除 | +65.8 MiB（补充 3 轮；旧单轮 261.3 MiB） | +68.8 MiB | +3.4 MiB | 5.8 / 71.9 MiB（补充） | 删除后立即与 60 秒后 footprint 完全相同；GPU 纹理不涉及 |
| 10 个都曾可见，9 隐藏保留 | +90.6–100.0 MiB（旧 291.8；补充 295.6/306.0 MiB） | +99.8–100.0 MiB | +33.8 MiB | 57.5 / 7.2 MiB | 每个可见会话约 +8.6–10.0 MiB footprint；60 秒不变 |
| 10 个都曾可见，9 隐藏删除 | +62.0–70.0 MiB（263.2–281.0 MiB） | +69.5 MiB | −30.4 MiB | 5.8 / 71.9 MiB（补充） | 释放 9 个纹理；CPU 数据仍在 empty 池；60 秒不变 |
| 隐藏 pane 上删除一个已显示会话的主图 | 旧单轮 footprint −2.9 MiB；补充两轮 footprint 不总有同量下降；IOAccel 两轮均 −3.1 MiB | −3.1 MiB | 113.3→110.2 MiB | active 57.5→51.8，empty 5.9→11.5 | 隐藏 pane 的 `d=I` 到达终端并释放纹理 |

读法：
- “1 可见 + 9 隐藏”中，如果 9 个隐藏会话从未显示过，终端只有 9 份 CPU 双帧，没有 9 份纹理；补充 3 轮均增加 65.8 MiB。若它们都曾经显示过，保留策略会留下 9 份纹理，增加 90.6–100.0 MiB。
- 释放 9 个曾显示会话的纹理后，IOAccelerator 下降 30.4 MiB（约 9×3.38 MiB），footprint 下降 28.6–32.4 MiB；CPU 约 57.5 MiB 从 active 移到 empty，总量不降。
- 这组是同一 Ghostty/tmux 进程下的 10 个 window/pane，不是 10 个独立终端进程。10 个 host 是 Python 原型，合计约 257 MiB RSS，不能算进 PaneSkin 的 Rust 预算。
- 后台会话只完成加载，没有 `play` 调度；10 会话快照期间 Ghostty CPU 中位约 0.4–0.5%，加载瞬间峰值约 20–30%，host CPU 中位约 0%，host 日志没有后台 `frame` 更新。后台的“动画工作量”在本原型里为 0，但这是由控制器不发送 `play` 实现的，不是终端自动暂停。
- `ten-seen` 为旧 1 轮 + 补充 2 轮；测试窗口与用户窗口并排（`window_order.front=false`），但 IOAccelerator 持续驻留、无遮挡释放，数据内部一致；这不等同于“屏幕可见”的像素证据。

### 3.4 播放：双槽非当前帧写入后选择

原始数据：[`raw/play-924-30fps-60s-1793459334`](evidence/session-memory-investigation/raw/play-924-30fps-60s-1793459334/)、[`raw/play-924-60fps-60s-1793459579`](evidence/session-memory-investigation/raw/play-924-60fps-60s-1793459579/)、[`raw/play-1848-30fps-60s-1793459433`](evidence/session-memory-investigation/raw/play-1848-30fps-60s-1793459433/)、[`raw/play-1848-60fps-15s-1793459682`](evidence/session-memory-investigation/raw/play-1848-60fps-15s-1793459682/)、[`raw/play5-1793463330`](evidence/session-memory-investigation/raw/play5-1793463330/)。

| 组 | 时长 | 发送/丢帧 | PNG 传输 | 宿主最大迟到 | Ghostty CPU 中位/峰值 | footprint：加载/播放/结束后删除 |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| 924 @30 | 60 s | 1800 / 0 | 72.7 MB | 14.8 ms | 22.8% / 33.7% | +14.3 / +20.0 / +17.2 MiB |
| 924 @60 | 60 s | 3600 / 0 | 150.0 MB | 4.2 ms | 35.2% / 48.3% | +14.3 / +20.0 / +17.2 MiB |
| 1848 @30 | 60 s | 1799 / 1 | 149.5 MB | 38.3 ms | 41.4% / 70.5% | +56.3 / +84.9~85.8 / +46.7 MiB |
| 1848 @60 | 15 s | 900 / 0 | 75.5 MB | 4.0 ms | 峰值约 107%（约一个 CPU 核满载） | +55.3 / +77.2~83.9 / +65.8 MiB |
| 924 @30（补充 5 分钟） | 300 s | 9000 / 0 | 366.2 MB | 22.8 ms | 27.9% / 37.2% | +20.0 / +16.2~19.1 / +13.4 MiB |

- 924 两组 60 秒内存曲线平台稳定，没有随 1800/3600 次更新增长；IOAccelerator 始终约 110 MiB（一个主图纹理 + 小层），删除后回到 106.9–107.0 MiB。
- 1848 @30 60 秒 CPU 明显更高，终端内存曲线在播放中上升约 29 MiB（分配到 empty 池），结束后回落约 27 MiB；删除后仍比基线 +46.7 MiB。该轮系统 compressor 从约 11.35 GB 升到 12.30 GB（+约 0.95 GB），swap 已用量不变；补充 5 分钟 924 播放时 compressor 反而下降约 17 MB，因此该异常可能混入用户活动/系统负载，不能单独归因给主题。按停止规则，未做 1848 @60 的 60 秒重复，也未做 120 fps。
- 1848 @60 15 秒仅证明短时吞吐：900 帧 0 丢帧，CPU 峰值 107%（一个核），不能当作 60 秒稳定结论。
- 宿主 CPU 中位约 1.8%（924@30）、3.4%（924@60）、2.7%（1848@30）、0%（1848@60 15 秒的采样含大量空闲）；tmux server RSS 约 4.6–5.2 MiB，播放期间没有明显增长。
- 补充 5 分钟 924@30（`play5`）：9000 帧、0 丢帧、366.2 MB、最大迟到 22.8 ms；footprint 从加载 +20.0 MiB 到播放平台 +16.2–19.1 MiB，删除后 +13.4 MiB；同终端内一个隐藏会话上传后立即释放，其 host `frame` 计数为 0；系统 compressor 从 10278.8 降到 10261.6 MB（约 −17 MB），swap 已用量不变。这是“可见播放 + 后台释放”合并的 5 分钟观察，不是隐藏-only 隔离实验。

### 3.5 隐藏/恢复循环

原始数据：[`raw/cycles-retain-1793459975`](evidence/session-memory-investigation/raw/cycles-retain-1793459975/)、[`raw/cycles-release-1793460116`](evidence/session-memory-investigation/raw/cycles-release-1793460116/)；每次循环原始值在 `cycles.json`。

| 策略 | 组 | 次数 | 恢复命令中位 | 恢复命令范围 | 内存 |
| --- | --- | ---: | ---: | ---: | --- |
| retain（只撤/重放 placement） | 快速（0.3 s 后台） | 30 | 10.3 ms | 4.7–11.1 ms | 30 次后 footprint 仍 +13.4 MiB，IOAccel 110.1 MiB |
| retain | 5 s 后台 | 3 | 6.4 ms | 5.4–10.4 ms | +13.4 MiB |
| retain | 30 s 后台 | 3 | 4.0 ms | 1.5–10.5 ms | +13.4 MiB |
| release（删数据、重传双帧） | 快速（0.3 s 后台） | 30 | 12.6 ms | 5.8–28.0 ms | 30 次后 +14.3 MiB，IOAccel 110.1 MiB |
| release | 5 s 后台 | 3 | 11.5 ms | 9.8–13.9 ms | +14.3 MiB |
| release | 30 s 后台 | 3 | 13.1 ms | 5.6–14.7 ms | **内存点无效**：屏幕在 23:22:49 锁定，窗口 drawable/纹理被释放，footprint 从 216.5 降到 65.8 MiB；只保留延迟数据 |

恢复命令延迟是“控制器发送命令 → host ack”的往返，减去后台停留时间；包含 host 写 stdout、tmux 处理和 socket 调度。它**不包含**终端解码、合成和屏幕刷新；tmux 内没有 KGP 回复证据。retain 与 release 的差别只有约 2–3 ms（快速组），不能用它证明用户可见恢复速度。30 次快速循环没有 ID/placement 增长或内存持续增长；release 的重复上传被分配器池复用。

### 3.6 补充实验（2026-11-01 00:00–00:29 +0800）

23:42 解锁后补跑，使用约 10 秒基线、同一专用 Ghostty/tmux 拓扑。原始数据与逐时序列见 [`summary/supplementary.md`](evidence/session-memory-investigation/summary/supplementary.md)。

**核心 3 轮重复（footprint MiB）**

| 组 | 第 1 轮 | 第 2 轮 | 第 3 轮 | 中位/范围 |
| --- | ---: | ---: | ---: | --- |
| 924 双帧首次加载 | +14.3 | +14.3 | +14.3 | 14.3（3 轮一致） |
| 924 `d=I` 删除 | −2.9 | −2.9 | −2.9 | −2.9 |
| 924 之后静态层 | +2.9 | +2.9 | +2.9 | +2.9 |
| 1848 双帧首次加载 | +55.3 | +55.3 | +55.3 | 55.3（3 轮一致） |
| 1848 `d=I` 删除 | −11.4 | −11.4 | −15.3 | −11.4（一轮离群） |
| 1848 之后静态层 | +11.4 | +11.4 | +11.4 | 11.4 |

**10 会话（相对空 10 会话）**

| 场景 | 补充值 | 旧单轮 | 说明 |
| --- | ---: | ---: | --- |
| 1 可见 + 9 隐藏 upload-only，保留 | +65.8 ×3；60 秒仍 +65.8 | +65.8；60 秒 +77.2 | 旧 60 秒漂移未复现 |
| 1 可见 + 9 隐藏 upload-only，删除 | +65.8 ×3；60 秒不变 | +65.8 | `MALLOC_LARGE` active→empty，footprint 不变 |
| 10 都曾可见，9 隐藏保留 | +95.4 / +100.0（补充 2 轮） | +90.6 | IOAccel +33.8；旧+新范围 90.6–100.0 |
| 10 都曾可见，9 隐藏删除 | +62.9 / +70.0（补充 2 轮） | +62.0 | IOAccel −30.4；footprint −28.6～−32.4 |
| 隐藏 pane 删除一个已显示主图 | IOAccel −3.1（2 个有效轮） | footprint −2.9 | 新轮 footprint 不总有同量下降 |

**直连 Ghostty q=0（1 轮）**：`a=t` 根帧、`a=f,r=2` 追加帧、`a=p` placement 都收到 `OK` 回复；placement 回复约在写入后 0.5–5 ms。`a=a` 选择、`d=i` 撤 placement、`d=I` 删除没有回复。直连内存与 tmux 接近：924 双帧 +14.3 MiB footprint，删除 −2.8～−2.9 MiB。回复只证明终端处理，不证明屏幕显示。

**多层 full vs tight（各 1 轮）**：同一主图/wordmark/徽标内容；full 三层均 924×814，tight 为 600×457 / 375×64 / 160×126 并按 bbox 映射。full footprint +31.5 MiB、IOAccel +9.3 MiB、`MALLOC_LARGE` active 11.5 MiB；tight footprint +4.8 MiB、IOAccel +1.5 MiB。full/tight footprint 约 6.6×，IOAccel 约 6.2×。没有截图，视觉对齐未像素验收。

**5 分钟 924@30 + 隐藏释放（1 轮）**：9000 帧、0 丢帧、366.2 MB；footprint 加载 +20.0、播放平台 +16.2～19.1、删除后 +13.4 MiB；终端 CPU 中位 27.9%、峰值 37.2%；隐藏会话 host `frame` 计数 0；系统 compressor 下降约 17 MB，swap 已用量不变。这是可见播放与后台释放的合并观察，不是隐藏-only 隔离实验。

补充 runs 的 `window_order.front=false`（测试窗口与用户窗口并排），但各轮内存曲线自洽，没有出现 drawable 释放；3 轮重复和 5 分钟平台比单轮更可靠。`front` 只是 z-order 标志，不等于遮挡或可见。

### 3.7 进一步补充：隐藏-only 5 分钟、detach、双客户端（2026-11-01 00:30–00:44）

**隐藏-only 5 分钟释放**（[`raw/hidden5-1793464583`](evidence/session-memory-investigation/raw/hidden5-1793464583/)）：5 个隐藏 924 双帧图像、无 placement。基线 footprint 211 MB；加载 246 MB（+35），`MALLOC_LARGE` active 28.8 MiB；释放 5 秒后 246 MB、300 秒后 243 MB；active→empty 43.1 MiB；IOAccelerator 始终 107.0 MiB；所有 host `frame` 计数 0。5 分钟后 CPU 图像数据没有归还 OS，243 与 246 的 3 MiB 差异不是约 29 MiB 的图像数据。

**detach 单 client**（[`raw/detach-1793464927`](evidence/session-memory-investigation/raw/detach-1793464927/)）：加载 924 双帧后 footprint 212→227 MB、IOAccel 107.0→110.1 MiB。detach 唯一的 tmux client 后：footprint 224 MB、IOAccel 107.0 MiB、`MALLOC_LARGE` active→empty——终端在最后一个 client 退出时已清掉 KGP 图像。随后无 client 的 `d=I` 没有改变任何指标；重新 attach 也没有恢复图像。这个拓扑无法隔离“无 client 删除是否到达”，因为图像已经不存在；PaneSkin 在重新 attach 时必须重新上传/放置。

**双 client**（[`raw/twoclient-1793464980`](evidence/session-memory-investigation/raw/twoclient-1793464980/)）：两个专用 client 连接同一测试 server/session；client 2 接入后重新上传图像。client 2 的 IOAccel 58.8→61.9 MiB（+3.1 纹理；随后窗口到前台时为 107.6）。detach client 1 后 client 2 仍持有图像；删除使 client 2 IOAccel 107.6→104.5 MiB（−3.1）。两个终端各自保存一份图像存储；client 1 在运行中曾被遮挡，因此不使用其精确基线。删除在“仍有另一个 client”时到达并释放纹理。

## 4. 生命周期证据

### 4.1 隐藏、撤 placement、删除数据是三件事

- **撤 placement（`a=d,d=i,i=<id>,p=<placement>`）**：图像仍驻留；924/1848 的 RSS、footprint、IOAccelerator 均不变。隐藏会话如果只撤 placement，GPU 纹理和 CPU 双帧都保留。
- **删除数据（`a=d,d=I,i=<id>`）**：GPU 当前帧纹理立即释放（924 −3.1 MiB，1848 −11.9 MiB）；CPU 双帧从 `MALLOC_LARGE` active 移到 empty；footprint 只下降纹理部分（924 −2.8 MiB，1848 −11.4 MiB）。对未显示的隐藏会话没有纹理可释放，footprint 不下降。
- **全局删除**：实验只对本实验拥有的 image id 发送删除，没有使用 `d=a`/裸删除，也没有触碰用户 server 或用户图像。host 在退出时也只清理自己的 id。

### 4.2 后台指令可达性

- 测试 server 设置 `allow-passthrough=all`；tmux 手册说明 `all` 允许不可见 pane 的 passthrough。实测从隐藏 pane 删除一个曾在可见时放置的主图：IOAccelerator 113.3→110.2 MiB（−3.1），`MALLOC_LARGE` active 57.5→51.8（−5.7），footprint 268.0→265.1 MiB（−2.9）。**删除到达了终端，GPU 纹理释放，CPU 数据回到池。**
- 已测：最后一个 client detach 时终端已经清掉 KGP 图像；此后的无 client 删除没有活动资源可释放，重新 attach 也不恢复，必须重新上传/放置。双 client 时每个终端各存一份；detach 一个 client 后剩余 client 仍持有图像，删除使其 IOAccel −3.1 MiB。
- 仍未测：pane zoom、不同 session/多 client 的“被另一 client 看到”判定、detach/attach 后宿主恢复策略的端到端时间；这些仍决定 PaneSkin 的可见性实现，不能只靠本轮 host 控制器。
- 可见性信息本身没有在 host 内实现。tmux 提供 `list-clients`、`window_active`、`pane_active`、`window_visible_layout` 等格式；多客户端/多 session 的判定仍需专门原型。本轮由控制器直接切换 window/决定谁放置，不是 PaneSkin 的可见性实现。

### 4.3 回收、复用与“泄漏”区分

- `MALLOC_LARGE` 的 active→empty 是 Ghostty 分配器保留，不是活动图像数据。释放后 60 秒 footprint 未下降；30 次 release 循环也没有持续增长，说明是可复用的池，不是按次泄漏。
- 10 会话 release 后 60 秒 footprint 与 5 秒时完全相同；5 个隐藏 1848 图像删除后 60 秒仍为 +131.6 MiB。**“发出删除”在本环境下不能写成“物理内存已归还”。**
- 没有观察到终端把动画帧写到磁盘：`~/Library/Caches/com.mitchellh.ghostty` 只有 sentry 文件；`lsof` 未发现帧缓存文件；也没有 kitty 规范中的“额外帧存磁盘”证据。本报告不假设 Ghostty 使用 kitty 的磁盘帧配额。
- 10 会话 924 的活动图像总量（CPU 57.5 MiB + GPU 33.8 MiB ≈ 91 MiB）远低于 Ghostty 的 640 MB `image-storage-limit`；没有触发/验证淘汰策略。10×1848 未测，不能保证不触发。

### 4.4 intro 暂停/续播

未完成端到端终端验证。host 原型已支持 `start_index` 和 pause 时返回 `next_index`，可在恢复时从暂停位置继续；但没有在真实终端上取得“暂停期间无上传、恢复后从原帧继续且屏幕可见”的证据。tmux 内无 KGP 回复，不能把 host 时间线写成终端显示连续性。

### 4.5 遮挡/锁屏的干扰（重要）

- 早期一次测试窗口被其他窗口遮挡时，Ghostty footprint 从约 146 MiB 降到 71 MiB，IOAccelerator 从 56.5 降到 4.0 MiB，IOSurface 从 22.7 MiB 降到 0.13 MiB；这不是 `d=I` 的效果，而是窗口 drawable 被系统释放。随后激活窗口并重新测量，才得到 3.1 MiB 图像纹理的稳定结论。
- 23:22:49 屏幕锁定后，一个 release 循环的 footprint 从 216.5 降到 65.8 MiB，原因相同。该点已从释放收益中排除。
- 结论：**不能用终端 RSS/footprint 的下降单独证明图像被删除或回收**；必须同时看 IOAccelerator、MALLOC active/empty、命令日志和窗口状态。相反，终端内存指标也会受 macOS 窗口遮挡/锁屏影响，需要记录窗口层级。

## 5. 优化比较

### 5.1 紧致组件 vs 完整透明画布

**终端实测（补充）**：同一面板、同一主图/wordmark/徽标内容，full-canvas 版本 3 层均 924×814，tight 版本 600×457 / 375×64 / 160×126 并按内容 bbox 映射到同一显示区域。补充一轮：full footprint +31.5 MiB、IOAccelerator +9.3 MiB、`MALLOC_LARGE` active 11.5 MiB；tight footprint +4.8 MiB、IOAccelerator +1.5 MiB。full/tight footprint 比约 6.6×，IOAccelerator 比约 6.2×。这是单轮终端测量，没有截图，视觉对齐未像素验收；下面的离线几何表用于解释源像素差异。

| 层 | full 画布源 | tight 源 | full 原始 RGBA/帧（MiB） | tight 原始 RGBA/帧（MiB） | 压缩 PNG |
| --- | --- | --- | ---: | ---: | ---: |
| 主图 924 | 924×814 | 600×457 | 2.87 | 1.05 | 97.3 KB / 90.5 KB |
| wordmark 924 | 924×814 | 375×64 | 2.87 | 0.092 | 14.7 KB / 10.2 KB |
| 徽标 924 | 924×814 | 160×126 | 2.87 | 0.077 | 25.6 KB / 19.3 KB |
| 主图 1848 | 1848×1628 | 1200×910 | 11.48 | 4.17 | 215.3 KB / 194.7 KB |

- 代表性 924 主题（主图 full + word/badge/spark tight）的 CPU 双帧/静态原始数据约 6.0 MiB，当前帧纹理约 3.1 MiB，活动合计约 9.1 MiB；全部 full-canvas 版本约 17.2 MiB CPU + 11.5 MiB 纹理 = 28.7 MiB，约 3.1 倍。若连主图也紧致，CPU 约 2.4 MiB、活动约 5.5 MiB；但主图紧致必须覆盖整段运动的固定边界，本轮未在终端验证。该推断利用本轮实测的“CPU 帧≈原始 RGBA、当前帧纹理≈原始 RGBA”关系，但未在终端上逐项验证。
- 紧致边界并不仅省压缩字节：Ghostty 按源像素保存 CPU 帧和纹理，所以透明画布会按完整像素计费。不能只看 PNG 文件大小。
- 视觉上，full 与 tight 的差异是图层定位/透明运动余量，不是画质；若采用紧致边界，必须保留覆盖整个 clip 运动范围的固定边界，不能逐帧改画布尺寸。
- 多层终端测量为补充单轮（full +31.5 vs tight +4.8 MiB footprint）；视觉对齐和更多轮次仍未做。

### 5.2 有限分辨率档位

同一高参考 master 离线生成 924×814 与 1848×1628 两档，终端放在同一 placement 区域比较：

| 指标 | 924 档 | 1848 档 | 比例 |
| --- | ---: | ---: | ---: |
| 单帧原始 RGBA | 2.87 MiB | 11.48 MiB | 4.0× |
| 双帧 CPU active（实测） | 5.8 MiB | 23.0 MiB | 4.0× |
| 当前帧 GPU 纹理（实测） | 3.1 MiB | 11.9 MiB | 3.8× |
| 首次双帧 footprint（实测） | +13.4 MiB | +55.3 MiB | 4.1× |
| 平均 PNG（30 fps，实测帧集） | 40.7 KB/帧 | 83.8 KB/帧 | 2.06× |
| 平均 PNG（60 fps，实测帧集） | 41.8 KB/帧 | 85.1 KB/帧 | 2.04× |
| 宿主双帧写入（存储实验） | 6.1 ms | 8.3 ms | 1.35× |

- 终端内存几乎按源像素线性增长；PNG 传输只约 2×，因为压缩率不同。不能把“上传字节少 2 倍”当成“终端内存少 2 倍”。
- 恢复延迟只测到宿主写入/命令往返；没有终端解码/显示时间。分辨率档位对可见恢复时间的影响未测。
- 离线缩放耗时：Pillow Lanczos 1848×1628→924×814 约 50 ms/帧（3 轮中位，系统负载下），不计入恢复；89 帧约 4.5 秒，177 帧约 8.9 秒。缓存磁盘：89 帧 30 fps 为 3.5 MiB（924）/7.1 MiB（1848）；177 帧 60 fps 为 7.1 MiB/14.4 MiB（本轮帧集，压缩级别/内容不同，仅作量级）。大帧在 `/tmp/paneskin-session-memory/frames`，35 MiB，未纳入证据仓库。
- **视觉代价**：没有终端截图。离线 Pillow 对比（1848 源缩小到 924 源尺寸 vs 原生 924 源）显示：代码凝聚帧 040 平均 RGB 差 5.29、4.9% 像素 >32；主图紧致区 2.04、2.5% >32；wordmark 紧致区 19.29、8.0% >32；徽标 8.07、9.75% >32。说明小字号 wordmark/徽标对源分辨率更敏感，不只是代码凝聚；这是离线指标，不是终端视觉验收，不能据此宣称“可接受”或“零代价”。有限分辨率档位是实验选项，不是已接受的主题格式。

### 5.3 后台释放

- 释放的直接收益是 GPU 当前帧纹理：每曾显示过的 924 会话约 3.1–3.4 MiB，1848 约 11.9 MiB。9 个隐藏 924 会话实测释放 30.4 MiB IOAccelerator / 28.6–32.4 MiB footprint。
- 释放 CPU 双帧的收益在 footprint 上不可见（active→empty）；只有在后续图像复用该池时才避免增长。对从未显示的隐藏会话，release 与 retain 的 footprint 完全相同。
- 只撤 placement 的 retain 会保留 GPU 纹理；如果目标是省 GPU 内存，必须删除数据，而不是只隐藏。
- 5 秒/30 秒不是本报告的默认建议；没有可见恢复延迟数据，host 往返差异很小。产品决策应由 Rust 端到端测量决定。

## 6. 建议预算

以下把实测值、推断值和未测的 Rust 基线分开。不要把任何一行当成硬保证。

| 项目 | 924×814 代表性会话 | 1848×1628 双帧层 | 依据 |
| --- | ---: | ---: | --- |
| 隐藏、仅数据（无 placement） | 约 5.7 MiB CPU | 约 23.0 MiB CPU | 实测 background/10-seen |
| 可见、数据保留 | 再加约 3.1–3.4 MiB 纹理 | 再加约 11.9 MiB 纹理 | 实测 storage/10-seen |
| 首次加载额外池 | 约 5–7 MiB | 约 20 MiB | 实测 storage |
| 撤 placement 后 | 不变（纹理保留） | 不变（纹理保留） | 实测 |
| `d=I` 后活动资源 | 纹理 0；CPU→池 | 纹理 0；CPU→池 | 实测 |
| 10 会话（1 可见，9 隐藏未显示，保留） | 终端 +65.8 MiB footprint（3 轮） | 未测；按 CPU 约 230 MiB 外推 | 实测 10-retain |
| 10 会话（10 都曾可见，9 隐藏保留） | 终端 +90.6–100.0 MiB footprint | 未测；约 230 CPU + 115 纹理外推 | 实测 10-seen-retain |
| 10 会话（10 都曾可见，9 隐藏删除） | 终端 +62.0–70.0 MiB footprint | 未测；约 230 MiB 池 + 可见层 | 实测 10-seen-release |
| 终端空基线（测试实例） | 约 200–202 MiB footprint | 同左 | 实测 |
| tmux server/client | 约 5 MiB + 4.5 MiB | 同左 | 实测 |
| Python host（10 个） | 约 257 MiB RSS，合计含共享页 | 同左 | 实测，仅原型 |
| Rust 宿主基线 | 未测 | 未测 | 缺口 |

**建议（不是产品决定）：**
1. 10 个 924 会话的终端图像预算按约 62–100 MiB 规划（1 可见/9 隐藏保留 65.8；全部曾可见保留 90.6–100.0；释放 62.0–70.0），另加终端基线约 200–202 MiB、tmux 约 10 MiB；不要把这 62–100 MiB 说成整机独占内存。
2. 后台会话如果只撤 placement，会保留 GPU 纹理；如果 GPU 内存是约束，隐藏后应删除图像数据，而不是只撤 placement。删除后 CPU 数据仍在池中，因此不要把“删除”宣传成立即降低 RSS/footprint。
3. 如果恢复速度更重要，短时保留是合理的；但 5 秒/30 秒的收益在本轮 host 往返上只有约 2–3 ms，且没有可见延迟证据。不要把 5 秒写成默认值；等 Rust 端到端可见恢复测量再定。
4. 1848 10 会话未实测；按 23 MiB CPU/隐藏会话 + 12 MiB 纹理/曾显示会话外推，图像数据约 230–345 MiB，低于 640 MB 限制但不能保证；必须单独做 10×1848 和接近限额的淘汰测试。
5. 紧致边界应按源像素节省；全画布透明层不能用 PNG 压缩后的大小来估算终端内存。补充终端实测 full +31.5 MiB vs tight +4.8 MiB footprint（约 6.6×），但只有一轮且没有像素级视觉验收。
6. 以上都不是 Rust 空闲会话的绝对保证；Rust 的 PTY、VT 状态、缓存索引、单写入队列和线程栈未测。

## 7. 事实 / 观察 / 推断 / 未决项

### 事实（代码、规范或实测直接支持）

- Ghostty 配置 `image-storage-limit = 640000000` 字节；测试 tmux server 使用 `allow-passthrough=all`、`status off`。
- 双槽协议：每层一个 image id，root 帧 + `a=f` 第二帧；更新非当前帧用 `a=f,r=1/2`，选择用 `a=a,c=1/2,s=1`。本轮每层最多 2 帧，没有完整原生 frameset。
- 924 双帧：首次 footprint +13.4 MiB，IOAccelerator +3.1 MiB，CPU active 5.8 MiB。
- 1848 双帧：首次 footprint +55.3 MiB，IOAccelerator +11.9 MiB，CPU active 23.0 MiB（MALLOC_LARGE active），另有 28.7 MiB empty/池。
- 撤 placement 不改变任何内存指标；`d=I` 才释放 GPU 纹理。
- 隐藏 pane 的 `d=I` 在 `allow-passthrough=all` + 有客户端时到达终端，并释放了 3.1 MiB 纹理。
- 删除后 footprint 不立即下降；`MALLOC_LARGE` active→empty，30 次循环和 60 秒观察没有增长。
- 10 会话 924：1 可见 + 9 隐藏未显示 = +65.8 MiB footprint（3 轮一致）；10 都曾可见 + 9 隐藏保留 = +90.6–100.0 MiB；删除 9 个曾显示会话 = +62.0–70.0 MiB，IOAccelerator 节省 30.4 MiB、footprint 节省 28.6–32.4 MiB。
- 924 @30/60 60 秒播放 0 丢帧、内存平台稳定；补充 924 @30 5 分钟 9000 帧 0 丢帧、内存平台稳定、隐藏会话 0 帧；1848 @30 60 秒 1 丢帧，系统 compressor +约 0.95 GB；1848 @60 仅 15 秒、0 丢帧、CPU 约一个核满载。
- 直连 Ghostty q=0：`a=t`、`a=f,r=2`、`a=p` 有 `OK` 回复；`a=a`、`d=i`、`d=I` 无回复。回复只表示终端处理，不是屏幕可见。
- 隐藏-only 5 分钟：5 个隐藏 924 双帧加载 +35 MiB footprint；释放 5 秒 246 MB、300 秒 243 MB（基线 211）；active 28.8→empty 43.1 MiB；IOAccel 不变；5 分钟未归还 CPU 图像数据。
- 最后一个 client detach：IOAccel 110.1→107.0、active→empty；无 client 删除 no-op；reattach 不恢复。双 client：每个终端各一份；仍有剩余 client 时删除使其 IOAccel −3.1 MiB。
- 多层 full vs tight 终端实测：full footprint +31.5 MiB、IOAccel +9.3 MiB；tight +4.8 MiB、IOAccel +1.5 MiB（各 1 轮，无截图）。
- 屏幕锁定后新 Ghostty 实例是无窗口的约 74 MB 进程；`screencapture` 因缺少 Screen Recording 权限失败。
- 测试窗口被遮挡/锁屏时，IOAccelerator/IOSurface 可被系统释放，footprint 大幅下降；该现象不等于图像删除。

### 观察（实测现象，受环境/代理限制）

- 本轮所有终端测量都在同一台 M1 Max、同一 Ghostty/tmux 版本、同一 4K 120 Hz 屏幕上完成；没有终端矩阵。
- 测试窗口被 yabai 平铺，几何在 111×56 和 54×27 格之间变化；placement 只影响显示区域，源图像内存仍按源分辨率。
- 10 会话的 Python host 合计约 257 MiB RSS；tmux server 约 5 MiB。终端增量与 host 增量必须分开看。
- 1848 @30 60 秒的 compressor 增加是单轮现象；之后 1848 @60 15 秒没有同样增加，补充 5 分钟 924 播放时 compressor 下降约 17 MB。不能把 0.95 GB 归因于单一因素；按停止规则没有重复。
- 30 秒后台 release 循环的最后一个内存点因屏幕锁定无效；延迟点仍有效。不要把该 footprint 降幅写成释放收益。
- `ten-seen` 旧 1 + 补充 2 轮的窗口在正常窗口层不是最前（但有 IOAccelerator 驻留，没有遮挡释放）；所有像素可见性结论仍不成立。补充 storage/10-session 的 `front=false` 也不等于遮挡。

### 推断（有测量/规范依据，但未直接端到端验证）

- Ghostty 的活动图像存储约为：每个动画层 2×源 RGBA（CPU 双帧）+ 1×源 RGBA（当前帧 GPU 纹理），再加首次分配池。旧公式 2×RGBA 只覆盖 CPU 双帧。
- 全画布透明层会按完整源像素计费；补充终端实测 full +31.5 MiB vs tight +4.8 MiB footprint，支持按源像素比例降低 CPU/纹理的模型。
- 低分辨率档位把终端内存降到约 1/4，把 PNG 传输降到约 1/2；wordmark/徽标的小字细节风险高于主图。
- 释放隐藏会话主要省 GPU 纹理和防止活动 CPU 增长；不保证立即降低 footprint。分配器池会在后续图像中复用。
- 10×1848 约 230–345 MiB 图像数据，低于 640 MB 配置限制，但未测淘汰、池和系统压力。

### 未决项 / 需要的新证据

- **已完成补充（23:42 解锁后）**：storage 924/1848 与 10 会话 retain/release 各 3 轮（10 秒基线）、all-seen 2 轮、5 分钟 924 播放 + 后台释放、隐藏-only 5 分钟、直连 q=0、多层 full/tight、detach 单 client、双 client。仍未完成：pane zoom、不同 session/多 client 的可见性判定、120 fps、10×1848、30/50 会话、SSH、Rust 端到端、idle 单独验收、截图视觉验收、30 次循环的 3 轮重复。
- **视觉证据缺失**：Screen Recording 权限未授予，无法截图；所有“屏幕可见”结论未验证。需要人工在专用窗口做视觉验收，尤其是 wordmark/徽标和代码凝聚档位。
- **idle 未单独验收**：本轮只用静态图和 intro 双帧循环覆盖同一双槽机制，没有单独生成/测量 idle 循环；它应与 intro 双帧同量级，但 idle 的内容、循环稳定性和 5 分钟观察未做。
- **恢复可见延迟**：当前只有 host 命令往返；需要终端侧 KGP 回复/屏幕录制或人工秒表，区分上传完成、协议确认、画面可见。
- **Rust 运行时**：本轮是 Python host，不能给出 Rust 空闲/播放的绝对内存、CPU、队列上限；需要 PaneSkin 端到端。
- **5 秒策略**：没有证据支持 5 秒作为默认；需要 Rust 端到端在快速切回/5 秒/30 秒下的可见恢复时间和内存。
- **分配器归还**：60 秒不够证明长期归还；需要更长的释放后观察或在可控内存压力下的回收测试（不能影响用户）。
- **1848 长播/多会话**：只做了 1 轮 60 秒和 1 轮 15 秒；系统压力异常，未重复。
- **图存限额淘汰**：没有接近 640 MB 的测试；10×1848 是否会触发淘汰未知。
- **多客户端可见性**：两个 client 连接同一 session 时每个终端各存一份、detach 一个后剩余 client 仍持有图像并接受删除，已初步测量；不同 session/“被另一 client 看到”的判定、pane zoom 仍未测；tmux 格式可读，但 PaneSkin 判定逻辑未实现。
- **输入响应**：没有独立 PTY 回显代理的实测；不能说明主题上传对应用输入的影响。
- **磁盘缓存**：Ghostty 本轮未显示帧磁盘缓存；未测长时间/大规模下的磁盘行为。
- **帧数/配额**：无法查询 Ghostty 实际帧数；本报告只记录 host 账本（每层 2 帧）和内存曲线，不能把账本当成终端内部状态。

## 8. 受阻记录与人工复测步骤

### 8.1 实际受阻

- 2026-10-31 22:50:10–22:55:15 屏幕锁定：两个 storage 运行的新 Ghostty 实例无窗口，tmux client 未 attach；这组数据无效，保留在 `evidence/.../blocked/`。
- 2026-10-31 23:22:49 起再次锁定：当次 direct KGP ACK 运行、后续多层/5 分钟/重复实验无法启动；新实例表现为约 74 MB、NSApplication 事件循环、无窗口、命令未执行。23:42:38 解锁后，上述补充实验重新启动并完成；`blocked/direct-1793460308` 保留为锁屏当时的失败记录。
- Screen Recording 权限缺失：`screencapture` 对全屏、区域、窗口均报错；没有截图。
- 23:22 后的 release 30 秒循环内存点受锁屏 drawable 释放影响，已排除。

### 8.2 复测入口与已完成项

1. 确认屏幕解锁（`CGSSessionScreenIsLocked=0`），并保留一个专用 Ghostty 窗口；不要使用用户 pane。
2. storage 924/1848 各 3 轮已完成（10 秒基线）：924 双帧 3 轮 +14.3 MiB、删除 −2.9 MiB；1848 双帧 3 轮 +55.3 MiB、删除中位 −11.4 MiB。复测时继续用 `scripts/run_storage.py 924|1848`，每轮新进程。
3. 10 会话 retain/release 各 3 轮已完成（1 可见/9 隐藏均 +65.8 MiB；release footprint 不降，`MALLOC_LARGE` active→empty）；all-seen 完成旧 1 + 补充 2 轮（保留 +90.6–100.0，释放 +62.0–70.0）。复测时继续记录 10 会话窗口/pane 拓扑和 host 总数。
4. 直连 q=0 已完成（上传/追加/placement 有回复，`a=a`/删除无回复）；仍缺终端侧可见延迟。截图需先在系统设置中授予 Screen Recording 权限，并只截专用测试窗口。
5. 多层 full/tight 已完成一轮终端测量（full +31.5 vs tight +4.8 MiB footprint）；仍需多轮和像素级视觉验收。
6. 5 分钟可见播放 + 隐藏释放已完成合并观察；隐藏-only 5 分钟也已补做（5 个隐藏图像，释放后 300 秒仍 243 MB vs 基线 211）。仍需 idle 循环单独观察。
7. detach/双 client 已完成初步测量：最后一个 client detach 会清图像；仍有 client 时删除可达；双 client 每个终端各存一份。仍需不同 session 的“被另一 client 看到”判定、pane zoom 和 detach/attach 后的宿主恢复时序。
8. 1848 扩展：先做 5 分钟、10 会话、接近 640 MB 限额的受控测试；监控 compressor/swap，出现压力立即停止。

## 9. 证据入口与清理

- 报告：`/Users/ghot/repo/own/paneskin/docs/session-memory-investigation-report.md`
- 证据目录：`/Users/ghot/repo/own/paneskin/docs/evidence/session-memory-investigation/`（约 22 MiB）
  - [`README.md`](evidence/session-memory-investigation/README.md)（复现、指标、缺口）与 [`visual/README.md`](evidence/session-memory-investigation/visual/README.md)（无截图原因与人工视觉步骤）
  - [`summary/summary.md`](evidence/session-memory-investigation/summary/summary.md) / [`summary/summary.json`](evidence/session-memory-investigation/summary/summary.json)；补充 3 轮/5 分钟/直连/多层见 [`summary/supplementary.md`](evidence/session-memory-investigation/summary/supplementary.md) / [`summary/supplementary.json`](evidence/session-memory-investigation/summary/supplementary.json)；hidden-only、detach、双 client 的原始数据在对应 `raw/`，`supplementary.md` 末节也有汇总（JSON 只覆盖第一批补充）
  - [`environment.json`](evidence/session-memory-investigation/environment.json)
  - [`raw/`](evidence/session-memory-investigation/raw/)：主实验的 events（gzip）、host 日志（gzip）、vmmap、cycles.json、tmux.conf、launch.sh
  - [`supplementary/`](evidence/session-memory-investigation/supplementary/)：早期 smoke/scale，仅作补充；scale 末尾受 22:50 锁屏影响
  - [`blocked/`](evidence/session-memory-investigation/blocked/)：锁屏/遮挡失败运行，用于说明缺口
  - [`scripts/`](evidence/session-memory-investigation/scripts/)：host、lab、实验脚本和窗口/锁屏检查 Swift 源码
  - `component-geometry.json`、`resolution-offline-metrics.json`、`frames-summary.json`：离线几何/缩放指标
- 大体积临时帧：`/tmp/paneskin-session-memory/frames`，35 MiB（89+177 帧 × 2 档 + 组件），保留供复测，未提交；离线来源和生成命令在 `environment.json`。
- 清理记录：[`cleanup.json`](evidence/session-memory-investigation/cleanup.json)。清理时已删除：原始与补充运行目录 `/tmp/paneskin-session-memory/runs`（原始终端与后续补充合计约 313 MiB；压缩副本已保存在证据 `raw/`）、失败的 `GhosttyTest.app` 副本（约 69 MB）及 entitlements、以及 `/tmp/tmux-501/paneskin_*` 残留测试 socket。保留：35 MiB 帧、脚本/汇总、以及不属于本实验的旧缓存 `/tmp/paneskin-cache-investigation`（约 641 MiB，只读使用，未删除）。`cleanup.json` 记录了 2026-11-01 00:45 的清理状态。
- 本实验只终止自己创建的进程；结束时已关闭测试 Ghostty/tmux server，未修改用户 tmux server、用户 Ghostty 配置或用户缓存。清理后没有本实验的 Ghostty/tmux 测试进程；用户 Ghostty 进程未被触碰。锁屏后如果仍看到无窗口的 `Ghostty.app` 子进程，先按启动脚本路径确认归属再终止。
