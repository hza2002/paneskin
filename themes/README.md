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

| Clip | Reviewed transparent master (SHA-256 prefix) | Playback |
| --- | --- | --- |
| Intro | `curtsy-51-opening.mov` (`3313a1fc3af0`) | 136 frames, 5⅔ s, once including the wake reveal and handoff |
| Idle | `steady-51-loop.mov` (`cd8ccffeb370`) | 48 frames, 2 s, repeat while visible |

These 1440×1440 masters are kept locally in `out/deepseek-authoring/jobs/`.
The package keeps their full 1440×1440 resolution in lossless FFV1. FFmpeg is used
only during a cold prebuild. Prebuild holds the curtsy master’s first frame for
28 frames under the wake reveal, then plays the original 108-frame sequence at
24 fps. It adds the lettering below the character within the same stage.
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
   missing-cache fallback, resize, title restoration and the default Huawei launch. See
   [the test commands](../tests/README.md).

The proposed external authoring format is tracked in
[the theme format review](../docs/reference/theme-format-review.md).
