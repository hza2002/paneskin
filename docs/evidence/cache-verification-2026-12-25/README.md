# Cache verification on Linux, 2026-12-25

Baseline `bcf4b85`, x86_64, Rust 1.98.0 release. The [cache contract](../../reference/builtin-cache-contract.md)
keeps file access and leases off the Session reactor.

## Integrated reader

Manifest validation proves that physical blob order covers the whole pack
without gaps or overlap. Explicit verification reads in that order and reuses
one bounded buffer. The pack digest takes precedence over frame errors. For
multiple frame errors, report the first in manifest order. Check even blobs
absent from the playback timeline. Playback still verifies each requested
descriptor, range, file length before and after the read, SHA-256, PNG header,
dimensions and budgets. A PNG is limited to 4 MiB. The worker's aggregate
payload limit remains 16 MiB.

The integrated reader uses `read_exact_at` for each admitted blob. The
following counts cover only `LeasedPack::verify_all` on the same six freshly
built objects. A private probe sampled Linux `/proc/self/io` before and after
the call, subtracting the counter read itself. The counters include page-cache
hits. Short reads can require more calls on other systems.

| Theme | Blobs | Logical bytes before | Logical bytes after | Read calls before | Read calls after |
|---|---:|---:|---:|---:|---:|
| Huawei | 1,773 | 108,623,564 | 54,311,782 | 5,077 | 1,773 |
| DeepSeek | 2,700 | 2,528,132,688 | 1,264,066,344 | 97,680 | 2,700 |

The six packs together exceed the proposed 1 GiB shared disk target.
The per-pack limit and retention policy are unchanged. Both themes include
the shared still recipes in their source fingerprints.

## Earlier isolated measurement

The [per-object counters](io.csv), [paired doctor timings](doctor.csv) and
[peak RSS samples](rss.csv) cover the intermediate single-pass change alone.
Its reader still split each blob at 16 KiB and its prebuilder predates the
shared still recipes. The CSV `final` columns and artifact IDs refer to that
experiment. On CPU 3, alternating warm runs of `paneskin doctor THEME --json`
took 39.27 → 34.89 ms for Huawei (30 pairs) and 706.45 → 627.71 ms for
DeepSeek (12 pairs). A concurrent prebuild ran during Huawei timing. RSS
samples showed no clear improvement. These timings do not measure playback.

## Regression checks

```sh
cargo test --locked -p paneskin-runtime --features graphics-lab --lib full_check_reports
cargo build --locked -p paneskin-runtime --features graphics-lab --example asset_inspect --example cache_collect
tools/prebuild/.venv/bin/python tests/prebuild_roundtrip.py \
  --inspector target/debug/examples/asset_inspect --collector target/debug/examples/cache_collect
```
