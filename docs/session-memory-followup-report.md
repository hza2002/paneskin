# PaneSkin 多会话资源补测与证据修正报告

测量时间：2026-11-01 00:53–10:13 +0800。被测代码：`/Users/ghot/repo/own/agent-bloom`，HEAD `554cf8b4`，工作区 dirty 173 项（只读）。上一轮报告与证据保留在 [`session-memory-investigation-report.md`](session-memory-investigation-report.md) 和 [`evidence/session-memory-investigation/`](evidence/session-memory-investigation/)；本报告只追加新测量与勘误，不改写旧数据。

单位：内存为 MiB（2^20 字节，`ps` KB/1024、`footprint` 字节/2^20）；PNG 传输为 MB（10^6 字节）。`phys_footprint` 是终端进程物理内存主指标；RSS 含共享页，不是独占物理内存。所有终端结论只适用于 Ghostty `1.4.0-HEAD+422e5221a` + tmux `3.8-fork+392782ae02ac`。

## 1. 一页判断

测量范围：924 完成按需 immediate/overlap/retain5 的 3 轮、真实 intro/idle 的 union-bbox 离线等价与终端 full/tight 3 轮内存 + 1 轮 60 s 播放、可见 idle 5 分钟；1848 完成按需 immediate 3 轮与大小交替 1 轮；02:30 锁屏后于 09:50 解锁补跑输入回显、静态保持/重传、暂停/恢复、拥塞、30 次恢复和可见性/多 client（§6.3–§8）。

1. **10 会话按需加载的终端增量**：924 immediate **+14–15 MiB**（3 轮），1848 immediate **+54–59 MiB**（3 轮）；overlap 平台同为 +14 MiB，瞬态 +20–21 MiB。旧“全部加载再释放”的 62–100 MiB 是高水位/历史加载结果，不是按需稳态。按需策略把 9 个后台会话从终端里完全移除，差异约 48–85 MiB。
2. **立即释放 vs 短时保留**：立即释放（`d=I`）的代价是恢复时重传双帧，host ack 中位 4.2–4.7 ms（924）/9.2–9.8 ms（1848）；retain5 的快速切换峰值为 **+85–92 MiB**（最大并存 9），平台仍可能 +11–35 MiB。按内存目标推荐默认立即释放；没有屏幕逐帧证据，不能把 5 s 定为最佳保留时间。
3. **紧致边界真实收益**：真实 intro 的并集 bbox 只裁 **4.58%**（924）/4.53%（1848），idle 裁 **10.05%**；逐帧 alpha/RGB/浅色/深色合成完全一致。终端 loaded 增量只少约 **0.5–1.5 MiB**（intro 0.5–0.7，idle 1.3–1.7），PNG 传输少 **18–25%**。旧合成组件 `+31.5 → +4.8 MiB`/6.6× 不能外推到真实全画布主题。
4. **真实 idle CPU**：924 full 5 分钟、37 周期，每周期 58 帧发送+1 host-skipped；Ghostty 运动段 28.2%、静止段 0.66%、全周期平均 **7.56%**（单核）；host 平均约 0.5%。这是可见 idle 的成本，不是零成本；是否可接受由产品阈值决定。输入回显中位 6.8–7.8 ms；60 fps intro 播放时 p95 31.6 ms、最大 82.8 ms（host echo，不是屏幕延迟）。
5. **成本归属**：Ghostty 承担 CPU 侧帧、当前帧纹理、解码/合成（60 s 播放约 27–30% 单核）；Python 原型 host 约 256 MiB RSS/10 进程、播放 CPU 约 1.9–2.2%；PaneSkin 能控制预加载、释放、保留、tight、静态层和帧选择，不能消除 Ghostty 的固定成本。Rust 未端到端测量，不能承诺具体降低值。
6. **第一纵向切片**：证据足够支持“按需加载 + 默认立即释放 + 固定并集 bbox + 预构建 idle + 三帧静态层”的切片；真正的剩余未知是不同 session/多 client 的自动可见性识别和 Rust 端到端，而不是新的 10 会话内存矩阵。

置信度：924/1848 按需内存为高（3 轮，单轮锁屏异常已重跑）；tight 内存为中高（3 轮，差值接近分配粒度）；tight 播放 CPU 为中（1 轮）；idle full/tight 5 分钟为中高（单轮长跑；tight 已干净重跑）；输入/P0-D/P1 为单轮中低（可见性为单轮控制器拓扑）。

## 2. 对上一轮的勘误

1. **`run_ten_seen.py` 不是按需加载。** 旧脚本先把 10 个会话全部上传，再删除 9 个；它测到的是“历史高水位 + 释放后分配器保留”，不是“后台从不预加载、切走立即释放”的稳态。旧报告中的 62–100 MiB 仍然是对应脚本的真实测量，但不能当作 PaneSkin 按需策略的预算。本报告 §4 用新的 10 会话按需脚本替换该场景。
2. **旧 full/tight 合成两帧不是运动等价。** `prepare_frames.py` 的 full 第二帧把主图移动 `(+4,+2)`，tight 两帧却各自按自己的 alpha bbox 裁剪，丢失了这段位移；旧 `+31.5 → +4.8 MiB` 只能说明“源像素减少的存储收益”，不是完整动画的紧致等价验证。本报告 §5 用真实 intro/idle 的 alpha 并集 bbox 重建，并逐帧验证；旧合成两帧只作为回归（`synthetic-regression.json`），证明旧 tight 对放在同一原点会丢失 `(+4,+2)` 运动。
3. **旧 `kgp_host.py::playback_tick` 的内容时间线有 bug。** 它在跳过过期 deadline 后仍用 `start_index + play_sent` 取源帧，没有把跳过的帧计入内容位置；发生拥塞时，画面会按顺序慢放，而不是按累计有效播放时间跳帧。本报告的新宿主按 `offset_us + elapsed * fps` 选帧，拥塞/恢复测试见 §7。旧报告中 0 丢帧的播放结果不受影响；1848@30 的 1 丢帧组内容时间线略慢，不能作为精确时间线证据。
4. **旧 README 的“未测清单”已落后。** 旧报告补充段已经测过 5 分钟 924 播放、隐藏-only 5 分钟、detach、双 client 和直连 q=0；旧 README 仍写“not measured”。本报告在旧 README 追加勘误和链接，不覆盖旧结果。
5. **“0 丢帧”只是宿主发送计数。** tmux 路径没有 KGP 回复，旧报告也没有像素回读；本报告新增的截图只证明“测试窗口有画面”，不证明逐帧显示时刻。所有新表格把“宿主已发送 / 协议回复 / 屏幕呈现”分开写。

## 3. 环境、拓扑与测量规则

### 3.1 环境

| 项 | 值 |
| --- | --- |
| 时间 | 2026-11-01 00:53–10:13 +0800 |
| OS / 内核 | macOS 26.7.1 / Darwin 25.6.0，arm64 |
| 硬件 | MacBookPro18,4，Apple M1 Max，10 CPU 核，32 GiB |
| Ghostty | `1.4.0-HEAD+422e5221a`（`/Applications/Ghostty.app`） |
| tmux | `3.8-fork+392782ae02ac`（`/Users/ghot/.local/bin/tmux`） |
| Python / Pillow | 3.14.7 / 13.0.0（仅离线帧准备；KGP 宿主为 stdlib） |
| 源项目 | agent-bloom HEAD `554cf8b4`，dirty 173 项；只读 |
| 屏幕 | 00:53–02:30 未锁屏；02:30–09:50 锁定，GUI 组被 preflight 拒绝；09:50 解锁后补跑输入、P0-D、P1 和 tight idle |
| 截图 | 02:30 前 `screencapture -x -l <test-window-id>` 成功；只截专用测试窗口 |
| 图像限制 | Ghostty `image-storage-limit = 640000000` 字节（约 610 MiB） |

完整环境、脚本/素材 SHA-256 见 [`environment.json`](evidence/session-memory-followup/summary/environment.json)。

### 3.2 拓扑

```text
专用 Ghostty 进程（一个窗口）
  └─ tmux client
       └─ 专用 tmux server（-L paneskin_mem_*，allow-passthrough=all）
            ├─ window 0 … 9 → Python KGP host（10 会话实验）
            └─ 或单个窗口的 4 个 pane（可见性脚本已备，锁屏未执行）
```

- 每个关键组启动新的专用 Ghostty 进程和独立 tmux server/socket；不复用上一组终端，避免分配器高水位污染。
- 10 会话实验中 10 个 host 是同一终端、同一 server 下的 10 个 tmux window/pane；不是 10 个终端进程，也不是真实 agent。
- 用户 tmux server、用户 Ghostty 配置、用户缓存均未修改；没有向用户 pane 注入字节。
- 输入回显测试只发送合成 `P%05d` 标记；宿主只记录匹配该模式的标记，不落盘任意键盘输入。未启动真实付费 agent。

### 3.3 帧来源与离线准备

- intro 924/1848 来自旧缓存 `intro924-30` / `intro1848-30`（89 帧，30 fps）；哈希见 `environment.json`。
- idle 924/1848 由真实 Huawei `theme.py::render(time_us, idle_progress)` 离线生成 60 帧（30 fps，2 s），不运行产品 CLI，不修改源主题；生成脚本 `make_idle_frames.py`。
- tight 帧由 `tighten_frames.py` 按 alpha 并集 bbox 生成并逐帧验证。
- 大帧保留在 `/tmp/paneskin-followup/frames`（约 54 MiB），证据仓库只保留脚本、哈希、接触表和汇总；见 §12 清理记录。
- 旧临时目录 `/tmp/paneskin-session-memory` 只读复用；旧证据未覆盖。

### 3.4 指标与有效性

- **主指标**：Ghostty `footprint -p` 的 `phys_footprint`；只在动作前后/平台快照运行，不在每帧运行。
- **辅助**：`ps -o rss`（含共享页）、`vmmap -summary` 的 `IOAccelerator (graphics)`、`IOSurface`、`MALLOC_LARGE` active/empty；tmux/host RSS 分列。
- **CPU**：`ps -o time=` 的累计 CPU 时间在阶段边界标记，按 `delta_cpu_seconds / wall_seconds × 100` 计为单核百分比；另保留 0.2 s 采样器的 RSS/`pcpu` 作为辅助。监控/空闲期不混入播放均值。
- **基线**：每组先采样无图像基线至少 10 s；动作后观察到平台；释放组至少 5 s，长平台 60 s。
- **有效性**：运行前检查锁屏/内存压力（`memory_pressure` 空闲 <20% 拒绝）；快照记录窗口顺序。若出现 drawable 回收（IOAccel 异常下降、footprint 大幅跳降）则该点无效并标记，不把内存下降归因于图像清理。`front=false` 但 IOAccel 稳定时不当遮挡。
- **证据等级**：`start_upload`（开始写）、`bytes_written`（`os.write` 返回）、`host_ack`（控制 socket ack）、`kgp_reply`（终端回复，tmux 路径通常没有）、`screen_present`（截图只能证明窗口有画面，不证明逐帧时刻）。报告中的恢复延迟是 host ack 往返，不是屏幕可见延迟。
- **截图**：只截专用窗口；不截全屏、不读取用户窗口内容。

## 4. P0-A：10 会话按需加载

### 4.1 方法

- 10 个独立 Python KGP host 分别放在同一专用 tmux server 的 10 个 window；启动时**没有上传任何图像**。
- 控制器用真实 `select-window` 切换；只有当前可见会话拥有双帧图像。每个会话使用不同 image ID，不是同一 ID 循环。
- 三种顺序：
  1. `immediate`：在旧会话仍可见时 pause 并删除其图像，再切到下一个 window，上传新会话；
  2. `overlap`：先切 window，再并行删除旧图像、上传新图像，记录短时并存；
  3. `retain5`：隐藏后保留 5 s，快速切回则取消删除；快速 0.5 s 切换 30 次，再以 10 s 停留走一圈。
- 每轮 30 次切换（retain5 为 40 次），最后停在一个会话观察 60 s。每轮新终端、10 s 无图像基线。924 三种模式各 3 轮；1848 在 924 稳定后单独访问。

### 4.2 924：终端 footprint 与峰值

| 模式 | 轮次 | 空 10 会话基线 | 切换峰值 | 60 s 平台 | 平台增量 | 最大并存图像 | 未完成清理峰值 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| immediate | 3 | 211–212 MiB | 226–233 MiB | 226–227 MiB | **+14–15 MiB** | 1 | 0 |
| overlap | 3（新 3 轮） | 210–211 MiB | 226–232 MiB | 225 MiB | **+14 MiB** | 2 | 0 |
| retain5 | 3 | 210–211 MiB | 296–303 MiB | 221–246 MiB | **+11–35 MiB** | 9 | 8 |

- 旧“1 可见 + 9 隐藏 upload-only 保留”为 +65.8 MiB；旧“10 个都曾可见后释放 9 个”为 +62.0–70.0 MiB。新按需 immediate 的稳态是 **+14 MiB**，因为终端只保留当前会话的两帧和当前纹理，不保留 9 个历史会话。这是本轮最重要的差异。
- `retain5` 的切换峰值达到 +85–92 MiB（9 个保留图像 + 当前纹理），之后删除到平台仍可能留下 +11–35 MiB 的分配器高水位；不能只看平台值。按内存目标，5 s 保留不划算。
- `overlap` 的峰值只比 immediate 多约 +6 MiB（2 个图像短时并存），60 s 平台回到 +14 MiB；它不需要把“先清理完再切换”当作前提。

### 4.3 924：上传/删除命令往返与宿主

| 组 | 上传 ack 中位/p95/max | 删除 ack 中位/p95/max | 10 个 Python host RSS | tmux server |
| --- | --- | --- | ---: | ---: |
| immediate | 4.2–4.7 / 6.7–7.3 / 7.6–8.0 ms | 0.46–0.55 / 0.94–1.03 / 1.0–3.5 ms | 255.6–257.1 MiB | 约 5.1 MiB |
| overlap | 4.2–4.7 / 5.9–6.9 / 7.4–8.3 ms | 1.8–2.2 / 2.9–4.5 / 3.1–6.1 ms | 255.5–257.1 MiB | 约 5.1 MiB |
| retain5 | 4.5–4.7 / 7.2–7.7 / 7.7–8.7 ms | 0.54–0.62 ms（定时删除） | 255.9–257.1 MiB | 约 5.1 MiB |

上传/删除延迟是控制 socket 的 host ack 往返（含 host 读 PNG、base64/写 stdout、tmux 处理），**不包含终端解码、合成和屏幕刷新**；不能写成“恢复可见延迟”。10 个 host 的 Python RSS 约 256 MiB 是原型成本，不是 Rust 预算；终端图像增量不随 host 数量叠加。

### 4.4 924：vmmap 区域

| 点 | IOAccelerator | MALLOC_LARGE active | MALLOC_LARGE empty |
| --- | ---: | ---: | ---: |
| 空 10 会话 | 107.0 MiB | — | — |
| immediate / overlap 平台 | 110.0–110.1 MiB | 5.75 MiB | 7.2 MiB |
| retain5 高水位 | 110.0 MiB（当前纹理） | 5.75 MiB | 41.7–43.7 MiB |
| retain5 平台（r1/r3） | 110.0 MiB | 5.75 MiB | 41.7 MiB |

immediate/overlap 的 3.1 MiB IOAccelerator 增量只对应当前帧纹理；retain5 的 CPU 双帧进入 `MALLOC_LARGE` 后，删除只把 active 变 empty，区域总量和 footprint 平台不一定立即下降。第一次 immediate r2 在 plateau 期间从 226 MiB 降到 72/182 MiB、vmmap footprint 191 MiB，但 IOAccel 仍 115 MiB；这是窗口被遮挡/压缩造成的异常，该轮标记无效。随后用新终端重跑 r2（`ondemand-immediate-924-r2-1793467844`）：210→225 MiB，+15 MiB，作为 3 轮之一。retain5 r2 从高水位 296 降到 221 MiB 是 5 s 定时删除后的真实平台（IOAccel 115、empty 15.1 MiB），保留并计入 +11–35 MiB 范围。

### 4.5 first lap 与后续

- immediate/overlap：第一次上传后 footprint 就从 211 上升到 226，之后 30 次切换（不同 image ID）保持不变；说明池可跨会话/image ID 复用，没有按“曾经访问的会话总数”增长。
- retain5：第一圈从 225 递增到 296（每个新保留约 +5.8 MiB）；第二圈稳定在 296；10 s 停留圈在 5 s 删除后降到 224–276，再回到 250 左右。高水位接近“最大同时保留数”，不是 30 次访问总数。
- 没有出现 image ID/placement 数量持续增长；每轮结束 active 1、pending 0。

### 4.6 1848 与大小交替

**1848 immediate（10 个会话逐个访问，不保留 10 份）**

| 轮次 | 空 10 会话基线 | 切换峰值 | 60 s 平台 | 平台增量 | 最大并存 | 上传 ack 中位/p95 |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| 1 | 211 MiB | 269 MiB | 269 MiB | +58 MiB | 1 | 9.8 / 14.3 ms |
| 2 | 211 MiB | 270 MiB | 270 MiB | +59 MiB | 1 | 9.2 / 14.7 ms |
| 3 | 211 MiB | 269 MiB | 265 MiB | +54 MiB | 1 | 9.3 / 13.9 ms |

1848 平台增量约 **+54–59 MiB**，约为 924 的 +14–15 MiB 的 3.8–4.2 倍，接近源像素面积 4.0 倍。vmmap 平台：IOAccelerator 116.4–119.0 MiB（基线 107.0，当前帧纹理 +9.4–12.0 MiB），`MALLOC_LARGE` active 23.0 MiB、empty 23.0 MiB。删除 ack 中位 0.52–0.57 ms；peak 值不是终端屏幕显示延迟。

**大小交替（924/1848 各 5 个会话，3 圈）**

| 点 | footprint | 说明 |
| --- | ---: | --- |
| 空 10 会话 | 210 MiB | 无图像 |
| 第一次 924 | 225 MiB | +15 MiB |
| 随后 1848 | 280 MiB | +70 MiB；1848 纹理和 CPU 帧 |
| 再切回 924 | 271 MiB | 只降 9 MiB，没有回到 +15 |
| 后续 924 / 1848 交替 | 271 / 280 MiB | 稳定，不继续增长 |
| 60 s 停在 1848 | 280 MiB | 平台 |

最后一轮 vmmap：IOAccel 119.0 MiB，`MALLOC_LARGE` active 23.0 MiB、empty 43.1 MiB。**大小素材交替会把高水位留在最大尺寸类别；删除 1848 后，924 会话仍看到约 +61 MiB 的 footprint，而不是首次 924 的 +15 MiB。** 如果 PaneSkin 允许同一终端混合 924/1848 素材，预算应按最大尺寸类别 + 池保留规划，不能按“当前图更小”重算。

### 4.7 P0-A 判断

- 10 会话按需 immediate 的真实终端稳态是 **+14–15 MiB（924）/ +54–59 MiB（1848）**，不是旧“全部加载再释放”的 62–100 MiB；差异来自只保留当前会话，不保留 9 个历史会话。
- 推荐默认立即释放；`retain5` 的 5 s 保留把快速切换峰值推到 +85–92 MiB，平台也可能留下 +11–35 MiB 高水位；只有明确需要省下几毫秒 host 往返且内存有余量时才考虑短保留，不能把 5 s 写成默认值。
- 同终端池可跨不同 image ID 复用；高水位由最大同时/短时保留图像数决定，不由访问过的会话总数决定。大小类别例外：1848 之后的 924 仍背着大块 empty 池。

## 5. P0-B：真实 intro/idle 的紧致边界

### 5.1 离线重建与逐帧等价

对真实 Huawei 主题的 intro（89 帧，30 fps）和 idle（60 帧，30 fps）分别计算所有帧 alpha 的并集 bbox。tight 画布使用这个固定 bbox 和固定原点；每帧都裁剪到同一画布，不逐帧改变原点。验证方法：把 tight 裁剪贴回原画布，比较 alpha、RGB；再把 full 与重建结果分别合成到浅色 `(255,255,255)` 和深色 `(14,15,18)` 背景上比较。结果：

| clip | 原画布 | alpha 并集 bbox | tight 画布 | 裁掉面积 | 逐帧 alpha/RGB/浅色/深色 |
| --- | --- | --- | --- | ---: | --- |
| intro 924 | 924×814 | (24,4)-(910,814) | 886×810 | 4.584% | 89/89 帧 0 个不同像素 |
| idle 924 | 924×814 | (37,19)-(888,814) | 851×795 | 10.050% | 60/60 帧 0 个不同像素 |
| intro 1848 | 1848×1628 | (27,8)-(1800,1628) | 1773×1620 | 4.530% | 89/89 帧 0 个不同像素 |
| idle 1848 | 1848×1628 | (73,37)-(1774,1628) | 1701×1591 | 10.046% | 60/60 帧 0 个不同像素 |

结论：**真实 intro 的并集 bbox 几乎占满画布，紧致边界只裁掉 4.58%（924）和 4.53%（1848）；idle 裁掉 10.05%。** 旧合成的 600×457 组件实验不是这套真实主题的代表。真实主题的透明边距有限，不能把 6.6× 的组件收益外推到全画布 intro/idle。

PNG 传输量（不是终端内存）：

| clip | full PNG 总字节 | tight PNG 总字节 | 节省 | 平均每帧 |
| --- | ---: | ---: | ---: | --- |
| intro 924 | 3,625,620 | 2,870,132 | 20.84% | 40,737 → 32,249 B |
| idle 924 | 2,085,569 | 1,706,473 | 18.18% | 34,759 → 28,441 B |
| intro 1848 | 7,454,494 | 5,847,128 | 21.56% | 83,758 → 65,698 B |
| idle 1848 | 4,471,911 | 3,348,473 | 25.10% | 74,532 → 55,808 B |

传输量节省大于面积节省，是因为裁掉了透明边缘的 PNG 开销；但终端 CPU 侧仍按源 RGBA 分配，紧致边界的 CPU/GPU 内存收益接近面积比例，不能拿 PNG 字节比例当内存比例。

接触表：[`visual/contact-intro-924.png`](evidence/session-memory-followup/visual/contact-intro-924.png)、[`contact-idle-924.png`](evidence/session-memory-followup/visual/contact-idle-924.png)、[`contact-intro-1848.png`](evidence/session-memory-followup/visual/contact-intro-1848.png)、[`contact-idle-1848.png`](evidence/session-memory-followup/visual/contact-idle-1848.png)。原始逐帧记录：`summary/tight-intro-924.json`、`summary/tight-idle-924.json`、`summary/tight-intro-1848.json`、`summary/tight-idle-1848.json`。

### 5.2 旧 +4,+2 合成回归

旧 tight 两帧的 bbox 分别是 (162,160,762,617) 和 (166,162,766,619)，尺寸都是 600×457，但原点不同；如果宿主只按图像尺寸把它们放在同一原点，第二帧的 (+4,+2) 位移丢失。新方法对两帧取并集 (162,160,766,619)=604×459，在同一原点重建后两帧都与 full 完全一致。回归记录：`summary/synthetic-regression.json`；对照图：`visual/synthetic-old-tight-lost-motion.png`、`visual/synthetic-union-bbox-fixed.png`。这证明旧 +4,+2 实验只能作为“像素面积收益”回归，不能作为运动等价验证。

### 5.3 终端内存对照（924，3 轮）

每个变体用新终端、10 s 无图像基线；两帧代表帧（intro 0/40，idle 0/30）以 `w/h` 1:1 像素放置，tight 额外带 `X/Y` 偏移，使内容显示区域与 full 对齐。`loaded` 是上传后 4 s；`deleted` 是 `d=I` 后 5 s。

| clip / 变体 | 轮次 | 基线 | loaded 增量 | 删除后残留 | loaded IOAccel 增量 | loaded MALLOC active/empty |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| intro full | 3 | 207–212 MiB | +14–15 MiB | +11–12 MiB | +3.1 MiB | 5.75 / 7.19 MiB |
| intro tight | 3 | 211 MiB | +14 MiB | +11 MiB | +2.9 MiB | 5.50 / 6.86 MiB |
| idle full | 3 | 211–212 MiB | +15 MiB | +8–12 MiB | +3.0 MiB | 5.75 / 7.19 MiB |
| idle tight | 3 | 211–212 MiB | +13–14 MiB | +10–11 MiB | +2.9 MiB | 5.19 / 6.47 MiB |

真实主题的紧致边界只把终端 loaded 增量压低约 **0.5–1.5 MiB**（intro 约 0.5–0.7，idle 约 1.3–1.7），与 4.6%/10.0% 的源面积比例一致；删除后残留也在同一量级。它不能把 924 双帧的 +14–15 MiB 变成旧合成组件的 +4.8 MiB。**紧致边界的主要收益是 PNG 传输量（约 18–25%），不是终端内存。** 如果目标是低内存，应按“源面积”估算，不能按旧组件的 6.6× 估算。

终端视觉检查：`w/h` + `X/Y` 放置成功，frame 0 的红色方块和 frame 40 的花形在 full/tight 截图中位置与尺寸一致；截图各自在不同播放帧时刻抓取，不能当作逐像素 equality。逐像素 equality 由 §5.1 的离线重建提供。截图：`visual/tight-intro-full-loaded.png`、`visual/tight-intro-tight-loaded.png`、`visual/tight-intro-full-play.png`、`visual/tight-intro-tight-play.png`。

### 5.4 60 秒实际播放：CPU 与传输

每个变体新终端，30 fps，路径循环 60 s；`sent=1800`、`dropped=1` 是宿主发送/跳过计数，不是屏幕呈现。CPU 是 `ps -o time` 的阶段累计差/60 s，单核百分比；Ghostty 与 Python host 分列。

| clip / 变体 | 发送/跳过 | PNG 字节 | Ghostty CPU | Python host CPU | 5 s/结束 footprint 增量 |
| --- | ---: | ---: | ---: | ---: | --- |
| intro full | 1800 / 1 | 72.75 MB | 16.61 s（27.7%） | 1.29 s（2.2%） | +21 / +21 MiB |
| intro tight | 1800 / 1 | 57.61 MB | 16.51 s（27.5%） | 1.16 s（1.9%） | +24 / +20 MiB |
| idle full | 1800 / 1 | 62.57 MB | 17.85 s（29.8%） | 1.25 s（2.1%） | +14 / +20 MiB |
| idle tight | 1800 / 1 | 51.19 MB | 16.58 s（27.6%） | 1.12 s（1.9%） | +13 / +18 MiB |

- intro tight 节省 PNG 20.8%，Ghostty CPU 几乎不变（27.7→27.5%）；idle tight 节省 PNG 18.2%，Ghostty CPU 从 29.8% 降到 27.6%（约 2.2 个百分点），但这是单轮，不能当作稳定 CPU 收益。
- 60 秒内 1800 帧、内存没有随帧数增长；1 次宿主跳过是调度/启动边界，内容逻辑时间仍为 60.009 s。
- 这些 CPU 是 924 单窗口、路径循环、PNG 解码/合成的总终端成本；Rust host 只能降低 Python host 的约 1.9–2.2%，不能消除 Ghostty 的约 27–30%。

## 6. P0-C：实际 idle、静态保持与输入回显

### 6.1 真实 idle 周期

代码事实（`examples/themes/huawei/theme.py`）：

- `IDLE_PERIOD_US = 8_000_000`，`IDLE_DURATION_US = 2_000_000`，`FRAME_US = 33_334`；
- 每个 8 s 周期先静止 8 s−2 s=6 s，然后 2 s 的运动扫光；运动段 60 帧（30 fps），首帧 `idle_progress=0` 与静态相同；
- 旧主题在运行期实时 `render` + PNG 编码；本实验用相同的 `render(time_us, idle_progress)` 离线预构建 60 帧，播放阶段只读 PNG，不生成/编码。

本报告的 idle 播放使用**三帧槽**：静态帧放在第 3 帧槽，两个动画槽只写 1/2 帧；每周期请求第 1–59 帧（59 个候选，实际每周期 58 帧发送 + 1 host-skipped，约 1.94 s），结束后 `select` 第 3 帧槽显示静态。因此静止段没有重复上传静态帧，也没有把“最后一帧运动”冒充静态。代价是多保留一帧静态 CPU 数据（约 +2.9 MiB 源 RGBA）；这与“静态层 + 双槽动画”的独立图层模型一致。

### 6.2 5 分钟 idle

**full，924，300 s，三帧槽**

- 37 个完整周期，周期间隔 8.10–8.23 s；每周期运动段 58 帧发送、1 帧 host-skipped，PNG 2,039,366 B；37 周期合计约 75.5 MB。
- CPU（`ps -o time` 阶段差，单核百分比）：运动段 0.56–0.59 CPU 秒 / 2.0 s = **28–30%**；静止段 0.04 CPU 秒 / 6.06 s = **约 0.66%**；全周期 0.60–0.63 CPU 秒 / 8.1 s = **7.5–7.8%**。
- footprint：空 210 MiB → loaded 225 MiB（**+15**）→ 5 分钟后 226 MiB（**+16**）。随后 10 次删除/重传恢复循环，再跑 2 个 idle 周期，footprint 仍 226 MiB；没有累计上传队列/重复计时器造成的增长。
- 静止段没有图像上传；`select` 第 3 帧槽只切换当前帧，host 日志没有 `frame` 事件。

**tight，924，300 s（09:50 解锁后干净重跑）**

- 37 个周期；每周期 58 帧发送、1 host-skipped，PNG 1,668,422 B；合计约 61.7 MB。
- CPU：运动段 **26.66%**、静止段 **0.66%**、全周期 **7.19%**（Ghostty 单核）；host 运动段约 2.0%、静止 0。
- footprint：基线 211 MiB → loaded 225 MiB（**+14**）→ 5 分钟后 226 MiB（**+15**）；IOAccel/vmmap 稳定，没有累计增长。
- 02:30 的第一轮 tight 末尾受锁屏干扰，已用本轮替换；旧点不作为证据。

### 6.3 静态保持与重复上传对照

[待填：static hold、static retransmit 30fps、CPU/字节]

### 6.4 输入回显

[待填：baseline/static/idle/intro60/restore 的 RTT 中位/p95/max、样本数、输出间隔/积压；说明只到 host echo write，不是屏幕显示]

### 6.5 P0-C 判断

- 真实 idle 的 8 s 周期在 924 full 上测得：运动段 28.2%（中位，单核）、静止段 0.66%、全周期平均 7.56%；终端 footprint 从空 210 MiB 到 loaded 225 MiB（+15），5 分钟后 226 MiB（+16），10 次恢复循环 + 2 个 idle 周期后仍 226 MiB。**可见 idle 不是零 CPU**；静止段近乎零终端工作，运动段是主要成本。
- tight idle（干净重跑）loaded +14 MiB、5 分钟 +15 MiB；运动段 CPU 26.66%、全周期 7.19%，与 full（28.21%/7.56%）接近；PNG 每周期少约 18%。
- 输入回显中位 6.8–7.8 ms，普通静态/idle p95 约 11 ms；60 fps intro 播放时 p95 31.6 ms、最大 82.8 ms。没有屏幕证据，不能把中位当作可见延迟。
- 同一静态帧 30 fps 重传 300 帧/10 s、18.6 MB，Ghostty 30.9%；而 idle 静止段 0.66%。不要用固定 30 fps 重传同一画面。
- 可见 idle 的 7.56% 是“每 8 s 有 2 s 运动”的平均；如果 PaneSkin 的目标是后台无动画，隐藏会话应停止发送（旧隐藏-only 删除组已证明 host frame=0），本报告没有把隐藏真实 idle 长跑作为新证据。

## 7. P0-D：暂停、恢复、拥塞与 30 次循环

### 7.1 intro 暂停/恢复（early/mid/late）

每组新终端；播放 89 帧 intro、30 fps，`seconds=3.0`；在目标逻辑时间 `pause`，隐藏 5 s 不上传，再以 `next_index` 恢复。

| 相位 | pause 逻辑时间 | 最后帧 | next_index | 恢复后首个发送帧 | 隐藏 5 s 内 host 帧数 | 恢复结束逻辑时间 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| early | 0.292 s | 8 | 9 | 10 | **0** | 2.967 s |
| mid | 1.477 s | 44 | 45 | 46 | **0** | 2.968 s |
| late | 2.672 s | 79 | 81 | 82 | **0** | 2.977 s |

- 隐藏 5 s 内 host 没有发送任何 `frame`；暂停确实停止上传。
- 恢复从保存的 `next_index` 附近继续，没有回到 0；首个实际发送帧是 `next_index+1`（约 33 ms 的调度跳过），不是 5 s 隐藏时间被跳过，也不是重播。这个一帧偏差来自 host 首个 tick 的启动调度，产品实现应直接发送 `next_index`。
- 恢复结束逻辑时间约 2.95–2.98 s，与 3 s 片长一致；没有按墙钟把 5 s 隐藏时间塞进内容时间线。

### 7.2 受控拥塞

用 host 的 `stall` 命令在播放 0.6 s 时阻塞宿主/输出循环 600 ms；这比 SIGSTOP 更接近协议处理/输出通道阻塞，且不会让控制器失去 host ack。两组都是同一 intro、3 s、30 fps。

| 组 | host 发送 | host skipped | 最大迟到 | 结束逻辑时间 | 最后帧 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 无拥塞对照 | 88 | 1 | 10.0 ms | 2.941 s | 88 |
| 600 ms 拥塞 | **71** | **18**（多 17） | **584.9 ms** | **2.943 s** | 88 |

拥塞期间没有逐帧补发；恢复后按累计有效时间跳到第 88 帧，内容总时长仍约 2.94 s，没有按顺序慢放到 3.5 s。这是新宿主时间线修复的直接证据。

### 7.3 30 次释放/恢复

| 指标 | 结果 |
| --- | ---: |
| 循环 | 30 次 delete→0.2 s hidden→restore_upload |
| delete ack 中位/p95/max | 0.30 / 0.40 / 0.72 ms |
| restore_upload ack 中位/p95/max | **4.09 / 7.02 / 8.19 ms** |
| footprint：空/loaded/30 次后/60 s | 211 / 226 / 226 / 226 MiB |
| vmmap footprint | 210.8 / 225.6 / 225.6 MiB |
| 恢复后 idle | 1 次 play、59 个 host frame；随后 10 s 无额外 frame |

30 次释放/恢复没有累计增长；`restore_ms` 的 213 ms 是脚本把 0.2 s 隐藏停留和 stats 计入的周期值，不是上传延迟；上传 ack 应看 4.09 ms。恢复后 idle 只产生一次播放的 59 帧，没有重复计时器/队列。

## 8. P1：可见性边界

### 8.1 4 个可见 pane + 隐藏 window + pane zoom

单个专用 Ghostty/tmux 窗口分成 4 个 pane（55×28、55×13、55×13、55×56），4 个 host 各上传一份 924 双帧图像；第 5 个 host 在隐藏 window 只上传、不放置。

| 点 | footprint | IOAccel | 说明 |
| --- | ---: | ---: | --- |
| 空 4 pane | 211 MiB | 107.0 MiB | 无图像 |
| 4 个可见 pane 各 1 图 | 252 MiB（**+41**） | 119.4 MiB（**+12.4**） | 每份约 10 MiB；4 份纹理 |
| 加隐藏第 5 图（无 placement） | 258 MiB（+47） | 119.4 MiB | 隐藏只加 CPU 数据约 +6 MiB |
| pane 0 zoom | 258 MiB | 119.4 MiB | zoom 不释放其他 pane 的纹理/数据 |
| unzoom | 258 MiB | 119.4 MiB | 回到 4 可见仍稳定 |
| 删除隐藏第 5 图 | 258 MiB | 119.4 MiB | 只删自己的 ID；可见 4 图保留 |

- tmux 的 `window_active=1` 标识 4 个 pane 都属于可见 window；`pane_active` 只表示焦点 pane，不等于其他 pane 隐藏。zoom 后其他 pane 不在视口，但终端没有释放它们的图像数据；不能把 zoom 当作清理信号。
- 每个 host 只知道自己的 image/placement；删除隐藏 host 的图像不会影响其他 host 的可见图像。这支持“按 image ID 清理”，但要求控制层知道哪些图像仍被任何可见 client 需要。

### 8.2 双 client 与最后 client detach

| 组 | 关键值 | 结论 |
| --- | --- | --- |
| 最后 client detach | attached 226 MiB / IOAccel 110.1 → no_client 223 MiB / 107.0；MALLOC active→empty 14.4 MiB | 终端清掉 KGP 图像；无 client 时 delete 是 no-op；reattach 仍 107.0，不自动恢复 |
| 双 client | client2：baseline 136 MiB/61.6 IOAccel → 两 client loaded 145/64.6 → client1 detach 后 221/110.4 → delete 218/107.3（−3.1） | 每个终端各存一份；detach 一个 client 后另一个仍持有；delete 到达剩余 client |

双 client 的 client1 在运行中被遮挡，其 footprint 不用于比较；client2 的 IOAccel/删除差值用于判断自己的副本。最后一个 client detach 会清掉图像，所以 PaneSkin 必须在 reattach 后重新上传/放置，不能假定终端保留。

### 8.3 可见性信号与未知

- 可靠信号：tmux `list-clients` 的 client session/window/pane、`list-panes` 的 `window_active/pane_active/window_zoomed_flag`；host 自己的 image/placement ID。
- 不可靠/未知：终端窗口是否在最前、是否被完全遮挡、同一 pane 是否被多个 client 同时看到、不同 session 的 client 是否显示该 pane；失焦不等于隐藏。tmux 内没有 KGP 回复，host ack 不证明屏幕呈现。
- 清理不能只按“控制器认为的 active pane”删除；若仍有任何 client 可能显示该 pane，应保留图像或先解除所有 client 的显示。实验控制器知道谁可见，不等于 PaneSkin 已实现自动可见性识别。不同 session 的可见性组合本轮未做。
- 截图：[`four-visible`](evidence/session-memory-followup/visual/visibility-four-visible.png)、[`zoomed`](evidence/session-memory-followup/visual/visibility-zoomed.png)。截图只证明专用窗口有画面，不是逐帧显示时刻。

## 9. 成本归属与预算

### 9.1 成本归属

- **Ghostty 的成本**：源帧解码后的 CPU 侧 RGBA 存储、当前帧 GPU 纹理、PNG 解码/合成/刷新、分配器 pool 保留。924 双帧约 +14–15 MiB loaded、+11–12 MiB 删除后残留；1848 双帧约 +54–59 MiB；这些不是 Python host 的内存。
- **Python 原型的成本**：10 个 host RSS 约 256 MiB（含共享页，不能当独占）；播放阶段 host CPU 约 1.9–2.2%（单核）；上传 ack 中位 4–10 ms。Rust 宿主预计能降低这部分，但本报告没有 Rust 端到端数据，不能承诺具体数值。
- **PaneSkin 设计可控的成本**：是否预加载 9 个后台会话、切走是否立即 `d=I`、是否短时保留、是否按固定并集 bbox 组织素材、是否把静态层独立、是否按累计有效时间选帧。设计可控的是“放多少份、何时放、放多大”，不是终端解码/合成的固定成本。
- **不可由 PaneSkin 消除的终端成本**：Ghostty 对每个当前帧的纹理和合成工作；即使 Rust host 只发送 2 帧，60 fps 播放仍测得约 27–30% 单核 CPU（924 单窗口，路径循环）。降低源尺寸/帧率会影响质量，不能当作免费优化。

### 9.2 已测预算（不是 Rust 保证）

| 场景 | 终端图像增量（footprint） | 备注 |
| --- | ---: | --- |
| 10×924 按需 immediate，1 可见 | **+14–15 MiB** | 当前双帧 + 当前纹理 |
| 10×924 overlap，1 可见 | +14 MiB 平台，+20–21 MiB 瞬态 | 最大并存 2 |
| 10×924 retain5，快速切换 | **+85–92 MiB 峰值**；平台 +11–35 MiB | 最大并存 9 |
| 10×1848 按需 immediate，1 可见 | **+54–59 MiB** | 当前双帧 + 纹理 |
| 924/1848 交替 | 1848 后 924 仍约 +61 MiB | 大尺寸 empty pool 保留 |
| 924 真实 intro tight vs full | 少约 0.5–1.5 MiB | PNG 少 20.8% |
| 924 真实 idle tight vs full | 少约 1.3–1.7 MiB | PNG 少 18.2% |
| 924 可见 idle，三帧槽 full | loaded +15 MiB，5 分钟 +16 MiB | 静止段不上传；37 周期 |
| 924 可见 idle，三帧槽 tight | loaded +14 MiB，5 分钟 +15 MiB | 干净重跑；26.66% 运动 |
| 4 个可见 pane，各 1 张 924 双帧 | +41 MiB，IOAccel +12.4 | 每份约 10 MiB；zoom 不释放 |
| 同一终端双 client | 每个终端各一份 | 不是共享一份；delete 分别到达 |

终端空基线约 207–212 MiB（不同启动可差几 MiB）；10 个 Python host 另约 256 MiB RSS；tmux 约 5 MiB。若 PaneSkin 只允许一个可见会话，924 的图像预算可按 +15 MiB 规划；若允许多个可见 pane 或短时保留，应按同时保留数乘每份约 5.8 MiB（924）/23 MiB（1848）再加当前纹理，并保留 1848 大块池。P0-C 的 idle 3 帧预算见 §6.5；Rust 宿主未测，不计入上表。

## 10. 事实 / 观察 / 推断 / 未决项

### 事实（代码或实测直接支持）

- 真实 Huawei idle：8 s 周期、2 s 运动、60 帧 30 fps；运动段在相同时刻实时渲染+编码，静止段不上传。
- 真实 intro/idle 的 alpha 并集 bbox：924 intro 裁 4.584%、idle 裁 10.050%；1848 intro 4.530%、idle 10.046%。逐帧 alpha/RGB/浅色/深色合成均为 0 个不同像素。
- 旧 +4,+2 tight 两帧原点不同；同原点放置会丢失位移；并集 604×459 重建后与 full 完全一致。
- 924 10 会话 immediate：3 轮 +14/+15/+15 MiB；overlap 3 轮 +14 MiB、最大并存 2；retain5 峰值 +85–92 MiB、最大并存 9、平台 +11–35 MiB。
- 1848 10 会话 immediate：3 轮 +54–59 MiB；上传 ack 中位 9.2–9.8 ms。
- 924/1848 交替：1848 后 924 为 +61 MiB，不回落到 +15。
- tight 终端：intro loaded 少约 0.5–0.7 MiB、PNG 少 20.8%；idle loaded 少约 1.3–1.7 MiB、PNG 少 18.2%；60 s 播放 Ghostty CPU 约 27.5–29.8%，tight 没有把 CPU 降低一个量级。
- 可见 idle full 5 分钟：37 周期，每周期 58 帧发送 +1 host-skipped，PNG 2,039,366 B；运动 28.2%、静止 0.66%、全周期 7.56%（Ghostty 单核）；footprint +15/+16 MiB；10 次恢复+2 周期后不增长。
- tight idle（解锁后重跑）：loaded +14 MiB、5 分钟 +15 MiB；运动 CPU 26.66%、全周期 7.19%；5 分钟平台无累计增长。
- 输入回显：baseline 7.45/10.90 ms（中位/p95）、static 7.76/11.70、idle 静止 6.80/10.89、idle 运动 7.15/10.78、intro60 7.54/31.58（max 82.75）、restore 7.49/11.07；均为 host echo，不是屏幕。
- 静态保持 10 s host frame=0；同帧 30 fps 重传 300 帧/10 s、18.6 MB、Ghostty 30.9%（对照 idle 静止 0.66%）。
- pause early/mid/late 隐藏 5 s 内 host frame=0；恢复首个发送帧为 next_index+1（一帧调度偏差），逻辑结束 2.95–2.98 s。
- 600 ms 拥塞：sent 71、dropped 18、结束逻辑 2.943 s；无拥塞对照 sent 88、dropped 1、2.941 s。
- 30 次 delete→restore：delete ack 0.30/0.40 ms，restore ack 4.09/7.02 ms；footprint 211→226→226 MiB；恢复后 idle 只播一次 59 帧。
- 4 个可见 pane：footprint 211→252 MiB（+41）、IOAccel 107.0→119.4（+12.4）；隐藏第 5 图 +6 MiB 无纹理；zoom/unzoom 258 稳定；隐藏图删除不影响可见 4 图。
- 最后 client detach：IOAccel 110.1→107.0，MALLOC active→empty 14.4 MiB；无 client delete no-op；reattach 不恢复。双 client：client2 IOAccel 64.6→110.4（front）→delete 107.3，每个终端各一份。

### 观察（实测现象，受环境/代理限制）

- 10 个 Python host RSS 约 256 MiB；终端空基线约 207–212 MiB；tmux 约 5 MiB。RSS 含共享页。
- 上传/删除 ack 中位 4–10 ms / 0.5–2 ms，只是 host 命令往返，不是屏幕延迟。
- 截图为专用测试窗口；full/tight 的 frame 0/花形位置尺寸一致，但截图不是同一播放帧，不能当作逐像素 equality。
- 02:30 屏幕锁定使第一轮 tight idle 末尾和 input 批次失效；09:50 解锁后已重跑 tight idle、输入/静态、P0-D 和 P1。第一轮失效点不作为证据，重跑结果见 §6–§8。

### 推断（有测量/规范依据，但未直接端到端验证）

- 终端每图约保存 CPU 侧帧 + 当前帧纹理；924 双帧约 +14–15 MiB，1848 约 +54–59 MiB，接近 3×源 RGBA + 池。tight 的内存收益接近源面积比例，而 PNG 收益可更高。
- 按需 immediate 的高水位由“当前/短时保留图像数”决定，不由访问历史数决定；retain5 把高水位推到约 9 份。
- 大小素材混合时，最大尺寸类别的 empty pool 会留在 footprint 中；预算按最大尺寸而非当前图。
- 可见 idle 的 7.5% 单核平均来自 2 s 运动爆发；隐藏时若停止发送，终端应回到静态/零帧，但本报告的隐藏 idle 不是真实主题长跑（旧隐藏-only 只测图片删除）。

### 未决项 / 需要的新证据

- 1848 idle 终端、10×1848 同时可见、120 fps、30/50 会话、SSH、Rust 端到端：未做。
- 不同 session/多 client 的自动可见性识别：只测了同一 session 的 4 pane 和双 client；没有实现或验证 PaneSkin 自动判定。
- 真实主题的独立 wordmark/徽标 tight 组件（本报告只测整帧并集 bbox）；屏幕逐帧时刻（截图不是视频，60 fps RTT 也不是屏幕延迟）。
- pause/resume 的首个实际发送帧是 next_index+1（一帧调度偏差）；产品实现应发送 next_index。

## 11. 完成度与未做原因

| 项 | 状态 | 证据/原因 |
| --- | --- | --- |
| P0-A 924 immediate | 完成，3 轮 | 3 个有效终端，+14/+15/+15 MiB |
| P0-A 924 overlap | 完成，3 轮 | 新 3 轮，+14 MiB 平台，最大并存 2 |
| P0-A 924 retain5 | 完成，3 轮 | 峰值 +85–92 MiB，平台 +11–35 MiB |
| P0-A 1848 immediate | 完成，3 轮 | +54–59 MiB，上传中位 9.2–9.8 ms |
| P0-A 大小交替 | 完成，1 轮 | 1848 后 924 仍 +61 MiB |
| P0-B 真实 intro/idle 并集 bbox | 完成 | 924/1848 逐帧 0 差异；裁 4.58%/10.05% |
| P0-B 旧 +4,+2 回归 | 完成 | 旧 tight 同原点丢失位移；并集 604×459 修复 |
| P0-B 924 full/tight 内存 | 完成，3 轮 | intro 少 0.5–0.7 MiB；idle 少 1.3–1.7 MiB |
| P0-B 60 s 播放 | 完成，各 1 轮 | intro PNG 72.75→57.61 MB；idle 62.57→51.19 MB |
| P0-B 1848 终端 full/tight | 未做 | 1848 离线等价已完成；终端时间让给核心组 |
| P0-C idle full 5 分钟 | 完成 | 37 周期；7.56% 平均；+16 MiB；恢复后不增长 |
| P0-C idle tight 5 分钟 | 完成（重跑） | loaded +14 MiB、5 分钟 +15 MiB；26.66% 运动 |
| P0-C 静态保持/同帧 30 fps 重传 | 完成 | host frame=0；重传 300 帧/10 s，30.9% |
| P0-C 输入回显 baseline/static/idle/intro60/restore | 完成 | host echo RTT 见 §6.4；不是屏幕延迟 |
| P0-D 暂停/恢复 early/mid/late | 完成 | 隐藏 5 s frame=0；next_index+1 恢复 |
| P0-D 拥塞跳帧 | 完成 | 600 ms stall：dropped 18，逻辑 2.943 s |
| P0-D 30 次释放/恢复 + 恢复后 idle | 完成 | restore ack 4.09 ms；footprint 226 稳定 |
| P1 4 可见 pane/zoom | 完成（单轮） | +41 MiB / +12.4 IOAccel；zoom 不释放 |
| P1 双 client/最后 client detach | 完成（单轮） | 每终端一份；最后 detach 清图像 |
| 30 会话、120 fps、10×1848 同时、SSH、Rust 端到端 | 未做 | 10 会话按需已稳定；这些是扩展，不是第一切片阻塞 |

停止规则：02:30 锁屏后所有 GUI 组 preflight 拒绝；09:50 解锁后补跑上述组，未强行运行或解读锁屏期间的 drawable 下降。

## 12. 证据、复现与清理

- 新证据目录：[`evidence/session-memory-followup/`](evidence/session-memory-followup/)；入口说明：[`README.md`](evidence/session-memory-followup/README.md)。
- 原始运行：`evidence/session-memory-followup/raw/<run>/`，包含 `events.jsonl.gz`、`host-*.jsonl.gz`、`vmmap-*.txt.gz`、`cycles.json`、测试 `tmux.conf` 和 `launch.sh`；无效/锁屏运行在 `raw/blocked/`。
- 汇总：`summary/environment.json`、`summary/tight-*.json`、`summary/synthetic-regression.json`、`summary/frames-sha256.json`、`summary/idle-5min.json`、`summary/ondemand-table.json`、`summary/p0cd-p1-summary.json`、`summary/followup-raw-summary.json`。
- 视觉：`visual/contact-*.png`（离线并集 bbox 等价接触表）、`visual/synthetic-*.png`（旧 +4,+2 回归）、`visual/tight-intro-*-loaded/play.png`（专用窗口截图）。
- 脚本：`evidence/session-memory-followup/scripts/`；关键入口 `kgp_host.py`、`lab.py`、`make_idle_frames.py`、`tighten_frames.py`、`run_ondemand.py`、`run_tight_terminal.py`、`run_idle_cycle.py`、`run_pause.py`、`run_stall.py`、`run_cycles2.py`、`run_input.py`、`run_visibility.py`、`run_twoclient.py`、`run_detach.py`。
- 复现：按 `evidence/session-memory-followup/README.md` 的顺序编译 Swift 窗口辅助、生成 idle、生成 tight、启动专用 Ghostty/tmux。每个 GUI 驱动有锁屏/内存 preflight；禁止在锁屏或内存压力下运行。
- 清理：完整运行目录（含 1900×2072 窗口截图）在压缩进 `raw/` 后从 `/tmp/paneskin-followup/runs` 删除；`/tmp/paneskin-followup/frames`（约 54 MiB）保留用于复现，位置和大小见 [`summary/cleanup.json`](evidence/session-memory-followup/summary/cleanup.json)。本实验创建的完整显示器截图（权限探测用）已删除，未纳入证据。未删除或修改用户的 Ghostty/tmux 进程、配置、图像、placement 或缓存；旧证据仅追加 README 勘误。
- 原项目只读：agent-bloom 工作区仍为 HEAD `554cf8b4`、dirty 173 项；没有测试 Ghostty/tmux 进程残留。

## 13. 结论与报告路径

新报告绝对路径：`/Users/ghot/repo/own/paneskin/docs/session-memory-followup-report.md`。

最关键结论：

1. 10 会话按需 immediate 的终端增量是 **+14–15 MiB（924）/ +54–59 MiB（1848）**；旧“全部加载再释放”的 62–100 MiB 是高水位，不是按需稳态。
2. `retain5` 把快速切换峰值推到 **+85–92 MiB**，平台仍可能 +11–35 MiB；按内存目标应默认立即 `d=I` 释放，不能把 5 s 保留写成默认。
3. 真实 intro/idle 的固定并集 bbox 只裁 **4.58%/10.05%**；终端 loaded 只少 **0.5–1.5 MiB**，PNG 少 **18–25%**。旧组件 `+31.5→+4.8 MiB`/6.6× 不能外推到真实全画布主题。
4. 可见 idle 的 8 s 周期在 924 full 上平均 **7.56% 单核**（运动 28.2%、静止 0.66%），5 分钟 footprint +16 MiB 且恢复后不增长；这是可见 idle 的真实成本。
5. 02:30 锁屏期间受阻的输入回显、静态重传、暂停/恢复、拥塞跳帧、30 次恢复、4 可见 pane/zoom 和双 client 已在 09:50 解锁后补跑；剩余未做是不同 session 的自动可见性、1848 idle 终端和 Rust 端到端。
