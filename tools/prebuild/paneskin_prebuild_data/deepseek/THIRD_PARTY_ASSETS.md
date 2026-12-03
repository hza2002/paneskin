# 第三方资源许可说明

## PaneSkin DeepSeek 主题

本主题保留鲸鱼娘造型及原动作的参考来源。当前入场和待机画面由
MiniMax Hailuo 3 的高清样片制作，使用 VideoMaMa 抠图，另行修整了耳朵和鱼鳍边缘。
原片与验收通过的透明 1440 × 1440 母版保存在本地
`out/deepseek-authoring/`。

| 包内素材 | 透明母版 | 帧数 / 时长 |
| --- | --- | --- |
| `curtsy.mkv` | `curtsy-51-opening.mov` | 108 帧 / 4.5 秒 |
| `wave.mkv` | H3 四图挥手入场，耳侧挂饰局部修正，末六帧衔接呼吸 | 124 帧 / 5⅙ 秒 |
| `turn.mkv` | H3 2K 侧身重拍，VideoMaMa 透明母版，首尾各 6 帧光流衔接 | 124 帧 / 5⅙ 秒 |
| `shy.mkv` | H3 2K 五图重拍「害羞惊讶」，以 PC2005-cloud/dsh-pet 同名动作为参考，经 VideoMaMa 抠图和左耳修整，首帧衔接呼吸，收势回到呼吸 | 120 帧 / 5 秒 |
| `steady.mkv` | `steady-51-loop.mov` | 48 帧 / 2 秒 |

包内母版保留原尺寸 1440 × 1440 及每个可见像素，仅清除完全透明像素中的隐藏 RGB，
再按 24 fps 编码成无损 FFV1 BGRA。预构建时从包内母版生成 RGBA PNG 缓存，
沿用已验收的帧顺序、抠图和构图。下面保留动画参考项目的素材来源和授权说明。

---

[English](https://github.com/luweiyabo/dsh-whale-pet/blob/main/THIRD_PARTY_ASSETS_EN.md)

## 适用范围

本项目的原创源代码使用仓库根目录 [LICENSE](https://github.com/luweiyabo/dsh-whale-pet/blob/main/LICENSE) 中的 MIT License。
该 MIT 授权不适用于 `assets/thumb/` 中实际从上游项目取得的动画媒体资源。
该目录也包含本项目制作的动画；本说明中的上游资源条款仅适用于取自上游的部分。
此外，`assets/thumb/poster/idle.png` 与 `assets/thumb/static/**` 下的静态帧图（webp）都是从这些动画抽取的首帧，属于派生资源，同样适用上游条款。

## 动画资源

- 来源：[PC2005-cloud/dsh-pet](https://github.com/PC2005-cloud/dsh-pet)
- 上游资源路径：`assets/thumb/`
- 本项目资源路径：`assets/thumb/`（其中的大部分动画）
- 上游作者：PC2005-cloud/dsh-pet contributors

截至本项目发布准备时，上游 README 对动画、提示词及源视频等资源声明：允许在
开源项目中使用，但禁止商业使用。因此，这些动画资源不是由本项目以 MIT License
重新授权；复制、分发、修改或使用这些资源时，必须同时遵守上游的资源条款并保留
来源署名。

上游条款可能发生变化。使用前请核对：

- [上游 README（资源许可说明）](https://github.com/PC2005-cloud/dsh-pet#license)
- [上游 LICENSE](https://github.com/PC2005-cloud/dsh-pet/blob/main/LICENSE)

如需商业使用，请在使用前联系上游权利人取得明确授权。若不接受上述媒体资源条款，
请勿复制、分发或使用 `assets/thumb/` 中的动画文件。

本包为混合授权：原创源代码以 MIT License 授权，而 `assets/thumb/` 中的大部分动画
来自上游项目，受单独的禁商用资源条款约束。该条款仅适用于实际取自上游项目的动画。
