# Built-in themes

Huawei is the first working built-in. Its packaged Python renderer and artwork
live in `tools/prebuild/paneskin_prebuild_data/huawei/`. Python runs only during
an explicit build. The application adapters identify the display targets;
the Rust launcher supplies the selected theme's assets and bindings.

For the next built-in:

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
