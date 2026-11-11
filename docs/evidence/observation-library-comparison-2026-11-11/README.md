# Observation library comparison checkpoint

Synthetic-only comparison; no runtime dependency or screen authorization added.
See [the report](REPORT.md), locked standalone reproducer and exact stdout.
The primary agent independently reran the offline locked executable and compared
stdout byte-for-byte with results.txt: identical. Allocation counts are requested
heap bytes, not process RSS or an accepted per-session resource guarantee.

Neither candidate has passed real application/terminal differential replay. avt's
intermediate-damage API is useful, but simple combining input shifts its model's
columns; bulk no-history input also has a substantial per-call allocation peak.
vt100 retains its previously documented limitations. No new library is selected.

For collection, the narrower [owner-reviewable worker task](../../tasks/cli-observation-fixtures.md)
is authoritative: start with direct, empty-workspace startup/resize/local-menu
cases without model requests. The report's broader synthetic-response matrix is
a later possible extension, not authorization to call a model or capture input.
Real output collection requires explicit owner opt-in and sanitization.
