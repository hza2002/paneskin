# PaneSkin

给 Codex CLI 和 Claude Code 加上开场动画、待机动画，以及与主题配套的标题和图标。在 macOS 的 Ghostty 中，可以直接在当前 tmux pane 里启动。

[播放主题预览](https://hza2002.github.io/paneskin/) · [安装与运行](docs/install.md) · [English guide](docs/cli.md)

| Huawei | DeepSeek |
| --- | --- |
| [![Huawei 主题预览，红色花瓣与主题字标](site/public/media/huawei.webp)](https://hza2002.github.io/paneskin/#huawei) | [![DeepSeek 主题预览，鲸鱼娘与蓝色主题字标](site/public/media/deepseek.webp)](https://hza2002.github.io/paneskin/#deepseek) |
| 花瓣从中心展开，停在带微光的主题画面上。 | 蓝鲸引出鲸鱼娘。她会行礼或挥手开场，呼吸待机时偶尔转身，或害羞地左右摇晃。 |

上图由内置主题素材生成。终端中的画面会根据 pane 尺寸和应用可用空间调整。

## 开始使用

按[安装指南](docs/install.md)准备好环境后，在自己的项目目录运行以下任一命令：

```sh
paneskin codex
```

```sh
paneskin claude
```

每个新会话都会从可用主题中随机选一个。安装脚本会准备 Huawei。装好 FFmpeg 后，运行下面的命令即可把 DeepSeek 加入随机范围。

```sh
paneskin build deepseek
```

想固定使用某个主题时，运行 `paneskin codex --theme deepseek` 或 `paneskin claude --theme huawei`。

PaneSkin 在可用空间里绘制主题，并让原应用处理键盘输入。当主题无法显示时，应用会继续运行。退出后可用 `paneskin logs --last` 查看原因。

## 开发与许可

[CLI 使用说明](docs/cli.md) · [主题和素材来源](themes/README.md) · [项目设计](docs/00-index.md) · [实现与验证状态](docs/11-implementation-status.md)

代码采用 [MIT License](LICENSE)。内置素材分别遵循 [Huawei 授权条款](tools/prebuild/paneskin_prebuild_data/huawei/SOURCE-LICENSE) 和 [DeepSeek 授权条款](tools/prebuild/paneskin_prebuild_data/deepseek/ASSET-LICENSE.md)。
