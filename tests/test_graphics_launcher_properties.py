"""Inspect the dedicated-window command without running open or a GUI."""

from pathlib import Path
import subprocess
import unittest


LAUNCHER = Path(__file__).resolve().parents[1] / "crates/paneskin/src/ghostty.sh"


class LauncherTests(unittest.TestCase):
    def test_codex_owns_daemon_policy(self):
        # Capture the actual argv at the platform boundary, including empty values.
        script = LAUNCHER.read_text()
        self.assertEqual(script.count("exec /usr/bin/open "), 1)
        capture = script.replace("exec /usr/bin/open ", r"printf '%s\0' ")
        for cache in ("/tmp/cache", "/tmp/cache with spaces"):
            for args in ([], ["--no-daemon"], ["--", "two words", ""]):
                with self.subTest(cache=cache, args=args):
                    output = subprocess.check_output(
                        [
                            "/bin/sh",
                            "-c",
                            capture,
                            "paneskin",
                            "/bin/false",
                            "codex",
                            cache,
                            "",
                            *args,
                        ],
                        env={"PATH": "/usr/bin:/bin"},
                    )
                    argv = output.decode().split("\0")[:-1]
                    self.assertEqual(argv[argv.index("--") + 1 :], args)
