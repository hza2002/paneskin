## 安装与运行

在 macOS 的 Ghostty 中使用主题。先装好 Codex CLI 或 Claude Code，并确认对应的 `codex` 或 `claude` 命令可用。源码安装需要 Git、Rustup 和 uv。仓库固定了 Rust 工具链版本，uv 负责准备 Python 3.12 或更高版本的构建环境。DeepSeek 还需要 PATH 中有 FFmpeg。

环境安装文档：[Ghostty](https://ghostty.org/download) · [Rustup](https://rustup.rs/) · [uv](https://docs.astral.sh/uv/getting-started/installation/) · [FFmpeg](https://ffmpeg.org/download.html)

在准备长期保留源码的目录中运行：

```sh
git clone --depth 1 https://github.com/hza2002/paneskin.git &&
  cd paneskin &&
  sh scripts/install-local.sh &&
  export PATH="$HOME/.local/bin:$PATH" &&
  paneskin --version
```

即使 Cargo 配置了其他默认编译目标，脚本也会为本机编译 PaneSkin。Huawei 主题缓存构建成功后，脚本才会替换 `target/release/paneskin`。`~/.local/bin` 中的命令链接指向源码目录中的 `target/release` 和 `tools/prebuild/.venv/bin`。请保留源码目录。在新终端使用前，把上面的 PATH 设置加入 shell 配置。

回到自己的项目目录，任选一个命令启动：

```sh
paneskin codex
```

```sh
paneskin claude
```

每个新会话从适用于当前应用且已准备好的主题中随机选一个。安装脚本只构建 Huawei。如果使用 DeepSeek，首次安装或从旧版缓存升级后，请执行下面两条命令。旧缓存未更新时，随机选择会跳过 DeepSeek。

```sh
paneskin build deepseek
paneskin doctor deepseek
```

两套都可用时，各有 50% 的机会。切换 tmux 窗口或调整 pane 大小会沿用本次会话的主题。要为这一次启动指定主题，可以运行 `paneskin codex --theme deepseek` 或 `paneskin claude --theme huawei`。

在 Ghostty 的 tmux 会话中，PaneSkin 默认使用当前 pane。主题显示需要 UTF-8、真彩色、可识别的终端单元尺寸，以及 tmux 的 `allow-passthrough` 设为 `on` 或 `all`。如需在当前 tmux 服务中启用 passthrough，可以运行：

```sh
tmux set-option -g allow-passthrough on
```

使用 `on` 时，单窗格首次启动仍可显示图片。以下两种情况会暂停图片，保留应用文字、输入和经过验证的原生标题。PaneSkin 退出时会给出对应提示。

- 当前窗口有多个窗格时，切换焦点可能丢图。提示为 `PS_TMUX_SPLIT_UNVERIFIED`。放大一个窗格仍算分屏。
- 应用退出并重新进入备用屏幕时，重绘可能丢图。提示为 `PS_TMUX_REENTRY_UNVERIFIED`。

合回单窗格时，tmux 可能还在重绘。只有重新确认兼容的 `all` 转发、应用仍有安全区域时，本次会话才会恢复图片。也可以下次加 `--new-window` 使用独立 Ghostty 窗口。PaneSkin 不会修改 tmux 设置。

tmux 必须把图像占位符 U+10EEEE 计为一列，并把附加标记计为零列。PaneSkin 还会核对应用光标定位和原文恢复所需的字宽。自定义宽度冲突或无法验证时，窗格装饰停用，应用继续运行。运行 `tmux show-options -s codepoint-widths` 可查看自定义设置。

如果运行中字宽变化导致定位失效，PaneSkin 只按图片 ID 请求删除，退出时提示 `PS_TMUX_WIDTHS_CHANGED`。旧字符可能保留到应用下次重绘。恢复兼容字宽后，需要应用重新提供安全绘制依据，主题才能恢复。

在 tmux 外运行时会打开专用的 Ghostty 窗口。也可以在 tmux 中用 `paneskin codex --new-window` 显式打开同样的窗口，出现提示后按 Enter。

如果环境中有 `SSH_CONNECTION`、`SSH_CLIENT` 或 `SSH_TTY`，PaneSkin 会在当前终端直接启动应用，`--new-window` 也不会打开本地窗口。交互模式在启动前尝试输出一次 `PS_SSH_FALLBACK`，最多等待 5 毫秒。标准错误流阻塞时，提示可能不完整或无法送达。由于尚未验证安全的远端图形通路，此时不显示主题，也不生成会话日志。帮助、版本查询和已识别的机器输出模式会保留应用的输出和退出状态，不额外打印提示。

## 更新和回退

在原来的源码目录中，先用 `git status --short` 确认没有未提交的改动。在同一终端中保存当前提交号并更新。不同提交可能显示相同的 `paneskin --version`。

```sh
previous=$(git rev-parse HEAD) &&
  echo "$previous" &&
  git pull --ff-only &&
  sh scripts/install-local.sh
```

安装脚本会重新验证 Huawei 的四个配置。安装、更新或显式构建内置主题成功后，PaneSkin 会分批回收不再使用的内置缓存，包括构建中断后未选中的成品。其他主题仍在使用的素材会保留。正在播放或构建的素材会跳过。下次成功构建任一内置主题时，即使全部复用，也会自动重试。运行应用和 `doctor` 都不会清理缓存。

手动构建和旧开发版缓存会保留。更新时仍需有足够空间同时存放新旧素材，回退时可能需要重新生成素材。详见[缓存维护边界](reference/builtin-cache-contract.md#automatic-retirement)。

若要退回更新前的版本，请用刚才保存的提交号，重新运行该版本的安装脚本。下面的命令会临时取消环境变量中的覆盖设置。如果旧版安装脚本没有指定本机编译目标，请先确认 Cargo 配置文件未设置 `build.target`，否则可能运行过期的程序。

```sh
git switch --detach "$previous" &&
  env -u CARGO_TARGET_DIR -u CARGO_BUILD_TARGET -u UV_PROJECT_ENVIRONMENT sh scripts/install-local.sh
```

回退后，源码目录处于分离 HEAD 状态。要恢复更新后的版本，运行 `git switch - && sh scripts/install-local.sh`。即使素材和 CLI 版本号没有变化，共用预构建工具的修改也可能使两个主题的缓存同时失效。每次切换版本后，如果使用 DeepSeek，也要重新运行 `paneskin build deepseek` 和 `paneskin doctor deepseek`。无需手动清空缓存。

## 排查主题显示

如果主题缓存、终端能力或应用布局不满足显示条件，原应用仍可使用。退出后可查看主题诊断：

```sh
paneskin logs --last
```

可用 `paneskin doctor huawei` 或 `paneskin doctor deepseek` 检查正在使用的主题缓存。如果构建报 `THEME_SOURCE_MISMATCH`，请在同一份源码中重新运行安装脚本，让主程序和预构建工具版本一致，再构建需要的主题。

本地主题会话退出时，PaneSkin 先恢复终端并结束日志写入，再给整条警告最多 2 秒的发送时间。标准错误流阻塞或关闭时，警告可能无法完整送达。`PS_LOG_INCOMPLETE` 表示部分日志可能缺失。仅在确认已保存记录时，警告才会附上日志路径。

`logs --last` 显示最近启动的会话。多次启动时，可按提示用 `paneskin logs --session <ID>` 查看指定会话。两种方式都可加 `--json` 获取结构化输出。`session_warning` 记录中的 `next` 字段会给出与终端提示相同的处理建议。
