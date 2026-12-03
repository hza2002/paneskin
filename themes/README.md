# Built-in themes

Huawei is the first working built-in. Its packaged Python renderer and artwork
live in `tools/prebuild/paneskin_prebuild_data/huawei/`. Python runs only during
an explicit build. The application adapters identify the display targets;
the Rust launcher supplies the selected theme's assets and bindings.

## DeepSeek

Both adapters bind their welcome logo to the blue whale and their verified
header to `DSH · Codex` or `DSH·Claude`. The header uses terminal text in tmux.
The dedicated dark Ghostty window uses an opaque header overlay. In the
welcome area, a blue whale draws a wake that reveals the Whale Girl, then
settles into the original whale print on her apron. The blue DeepSeek wordmark
sweeps outward from its center during the curtsy and covers 70% of the stage
width. A separate caption block defaults to Traditional Chinese and uses the
Huawei text animation. From approximately 4.12 to 5.22 s the
bright bold slogan, muted subtitle and blue ruled footer enter in sequence.
The three rows share a periodic sheen during idle.
[Brand artwork and copy](../tools/prebuild/paneskin_prebuild_data/deepseek/brand/SOURCES.md).

| Clip | Packaged master | Playback at 24 fps |
| --- | --- | --- |
| Curtsy opening | `curtsy.mkv` | 136 frames including the whale reveal |
| Wave opening | `wave.mkv` | 152 frames including the whale reveal |
| Breathing idle | `steady.mkv` | 48 frames, 2 s per loop |
| Idle turn | `turn.mkv` | 124 frames, 5⅙ s |
| Shy reaction | `shy.mkv` | 120 frames, 5 s. The first frame joins the end of a breathing loop. |

Each session plays one opening. Turn and shy reaction then play in random order
between complete breathing loops. Both appear once per group while the welcome
area stays visible. Pausing the animation preserves its place in the sequence.

The package keeps the full 1440×1440 transparent masters in lossless FFV1.
FFmpeg runs only during a cold prebuild. The prebuilder holds the opening
pose for the 28-frame whale reveal and adds the lettering below the character.
One build prepares both the welcome artwork and the idle actions. They live in
separate packs so each fits within the 1 GiB limit.
The runtime chooses from 8:9 PNGs at widths of 96, 320, 720, 960 and 1440 px
according to the safe region’s physical pixel demand and the transfer budget.
The largest stage is 1440×1620, including the wordmark. The static
asset uses the first idle frame. [Animation sources and credits](../tools/prebuild/paneskin_prebuild_data/deepseek/THIRD_PARTY_ASSETS.md).

## Adding a built-in theme

1. Keep its profile names, generator and inputs in its own package. Register
   the package in `tools/prebuild/paneskin_prebuild_data/catalog.py`. Give it a
   `<theme>-inputs.txt` covering its renderer, source art and shared build
   inputs. Changing another package's registration alone does not change
   Huawei's fingerprint.
2. Register the input stamp in `crates/paneskin/build.rs` and the theme's
   profile and manifest checks in `crates/paneskin/src/builtin.rs`. Bind its
   content to the existing adapters in `crates/paneskin/src/owned_cli.rs`.
3. In one cache directory, build and check both themes, repeat the builds to
   confirm reuse, then launch the theme on every declared compatible app. For
   a single-app theme, check the other app’s compatibility fallback. Check
   missing-cache fallback, resize, title restoration and random selection with
   one or several eligible themes. See
   [the test commands](../tests/README.md).

The proposed external authoring format is tracked in
[the theme format review](../docs/reference/theme-format-review.md).
