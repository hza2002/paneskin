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

脚本编译 PaneSkin、构建 Huawei 主题缓存，并在 `~/.local/bin` 中链接命令。请保留源码目录。之后若要在新终端直接使用 `paneskin`，把上面的 PATH 设置加入 shell 配置。更新时在同一源码目录运行 `git pull --ff-only`，再运行安装脚本。

回到自己的项目目录，任选一个命令启动：

```sh
paneskin codex
```

```sh
paneskin claude
```

默认使用 Huawei。选择 DeepSeek 前，先构建一次主题缓存：

```sh
paneskin build deepseek
paneskin doctor deepseek
paneskin claude --theme deepseek
```

两个应用都可以使用两个主题，例如 `paneskin codex --theme deepseek` 和 `paneskin claude --theme huawei`。

在 Ghostty 的 tmux 会话中，PaneSkin 默认使用当前 pane。主题显示需要 UTF-8、真彩色、可识别的终端单元尺寸，以及 tmux 的 `allow-passthrough` 设为 `on` 或 `all`。如需在当前 tmux 服务中启用 passthrough，可以运行：

```sh
tmux set-option -g allow-passthrough on
```

在 tmux 外运行时会打开专用的 Ghostty 窗口。也可以在 tmux 中用 `paneskin codex --new-window` 显式打开同样的窗口，出现提示后按 Enter。

## 排查主题显示

如果主题缓存、终端能力或应用布局不满足显示条件，原应用仍可使用。退出后可查看主题诊断：

```sh
paneskin logs --last
```

可用 `paneskin doctor huawei` 或 `paneskin doctor deepseek` 检查正在使用的主题缓存。`logs --last` 显示最近一次会话的诊断，可加 `--json` 获取结构化输出。
