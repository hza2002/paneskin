# Tests and evidence

New implementation tests follow docs/05-acceptance.md and docs/08-validation-plan.md.
Pure logic and isolated PTY fixtures run automatically. Real terminal and visual
acceptance require separate evidence; CI cannot declare those checks passed.

Historical measurements in docs/evidence are immutable reference evidence, not
new-runtime test results. Never run historical launch scripts as the new test suite.
