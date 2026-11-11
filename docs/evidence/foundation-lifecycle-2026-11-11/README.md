# Local foundation lifecycle evidence

Environment: macOS/aarch64, Rust1.98.0. Baseline8cdefdb was checked out independently
and only the new regression harness copied in. The two recorded failures are
expected evidence of the unfixed behavior, not failures of the current implementation.

The final source patch was independently applied to a second worktree from8cdefdb.
verification.txt records fmt, Clippy, Nextest31tests, doc tests, build and20privatePTY
scenarios. No test uses the user's active terminal or normal log directory.

Advisory/source audit: cargo-deny0.20.2 --locked check advisories sources returned0
(advisories ok, sources ok); default-config notice is expected because the repository
has not adopted a final license policy. RustSecDB28d73fc95e5972af3403225a217def57dcaba3c4.
Nextest0.9.151 and cargo-deny binaries came from official releases with SHA256 checked.
These checks do not certify release licensing, Linux execution or real TUI rendering.
