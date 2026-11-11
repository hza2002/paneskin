# Private blob-reader fixture

`frames.bin` concatenates the existing red and green 16x16 PNG fixtures without
outer compression. `index.json` records Python hashlib SHA-256 and byte ranges.
Its shape is test data, not the public theme or cache manifest format.

Regenerate with `python3 tests/build_cache_fixture.py`; verify reproducibility
without writing with `python3 tests/build_cache_fixture.py --check`. Rust tests
consume the committed bytes and descriptors directly. Full image validation and
production cache publication are outside this fixture's scope.
