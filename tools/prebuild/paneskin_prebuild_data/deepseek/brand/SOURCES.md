# DeepSeek presentation sources

- `whale.png` is a transparent 320-pixel raster of the original DeepSeek whale
  outline used by Agent Bloom. The source is [DeepSeek's ICON.svg](https://github.com/deepseek-ai/awesome-deepseek-integration/blob/main/docs/_logo%20svg/ICON.svg).
  To reproduce the raster from Agent Bloom's copy, run
  `rsvg-convert --width 320 --keep-aspect-ratio prototypes/theme-lab/themes/deepseek/whale.svg -o whale.png`.
  DeepSeek names and marks remain with their rights holder. This community
  theme claims no official affiliation or endorsement.
- Header labels and footer arrangement come from the original Agent Bloom
  DeepSeek catalog. The first two footer lines come from the [DeepSeek home
  page](https://www.deepseek.com/) and [Harness page](https://www.deepseek.com/harness/).
  The final line collects the names of open-source DeepSeek projects.
- `wordmark.png` is the lettering group from the [DeepSeek logo SVG](https://github.com/deepseek-ai/DeepSeek-LLM/blob/main/images/logo.svg).
  Agent Bloom's `deepseek-wordmark-source.svg` has SHA-256
  `ac13bdc805820c46bf0faf053aa5d31f72b051794abfe1dd72a682f09de2966b`.
  Keep the clipped group and its definitions, remove the separate top-level
  whale path, render at 8× with librsvg and trim to the alpha bounding box.
  The result is a 1077×200 transparent wordmark in the original brand blue.
