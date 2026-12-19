"""Review-bundle orchestration tests; no real terminal, cargo or tmux is launched."""

from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import shlex
import subprocess
import tempfile
import unittest
from unittest import mock

import graphics_review_bundle as review


class ReviewBundleTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="paneskin-bundle-test-")
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name) / "repository ' $(no-shell)"
        self.root.mkdir()
        (self.root / "tests").mkdir()
        self.tool = self.root / "tests/graphics_review_bundle.py"
        self.tool.write_text("tool fixture")
        (self.root / "tests/graphics_terminal_probe.py").write_text("probe fixture")
        self.bundle = Path(self.directory.name) / "bundle ' $(no-shell)"
        self.bundle.mkdir()
        self.addCleanup(mock.patch.stopall)
        mock.patch.object(review, "ROOT", self.root).start()
        mock.patch.object(review, "TOOL", self.tool).start()
        mock.patch.object(
            review.platform, "platform", return_value="test-platform"
        ).start()
        mock.patch.object(
            review.platform, "machine", return_value="test-machine"
        ).start()
        mock.patch.object(
            review.platform, "python_version", return_value="test-python"
        ).start()
        mock.patch.dict(os.environ, {}, clear=True).start()

    def manifest(self):
        for name in review.FIXTURES:
            (self.bundle / name).write_text("{}")
        (self.bundle / "tmux.conf").write_text("set -g allow-passthrough all\n")
        manifest = {
            "schema_version": 1,
            "repository": str(self.root),
            "tool_sha256": review.digest(self.tool),
            "probe_sha256": review.digest(
                self.root / "tests/graphics_terminal_probe.py"
            ),
            "fixtures": {
                name: review.digest(self.bundle / name) for name in review.FIXTURES
            },
            "tmux_config_sha256": review.digest(self.bundle / "tmux.conf"),
            "passthrough": "all",
            "tmux": {"executable": "/private/tmux ' $(no-shell)"},
        }
        review.write_json(self.bundle / "manifest.json", manifest)
        return manifest

    def test_launch_command_quotes_paths_as_single_arguments(self):
        command = review.launch_command(
            self.bundle,
            tool=self.tool,
            python="/python ' $(no-shell)",
            ghostty="/Ghostty ' $(no-shell).app",
        )
        argv = shlex.split(command)
        self.assertEqual(argv[:3], ["open", "-na", "/Ghostty ' $(no-shell).app"])
        self.assertEqual(
            argv[-6:],
            [
                "/python ' $(no-shell)",
                str(self.tool),
                "run",
                "--bundle",
                str(self.bundle),
                "--owned-terminal",
            ],
        )

    def test_private_tmux_can_find_the_bundled_ghostty_terminfo(self):
        app = self.root / "QA terminal.app"
        info = app / "Contents/Resources/terminfo"
        argv = shlex.split(review.launch_command(self.bundle, ghostty=app))
        self.assertFalse(any(arg.startswith("TERMINFO=") for arg in argv))
        (info / "78").mkdir(parents=True)
        (info / "78/xterm-ghostty").touch()
        argv = shlex.split(review.launch_command(self.bundle, ghostty=app))
        self.assertEqual(argv[-7], f"TERMINFO={info}")

    def test_prepare_uses_argv_records_hashes_and_supports_both_tmux_policies(self):
        for policy in ("on", "all"):
            bundle = self.bundle / policy
            bundle.mkdir()
            calls = []

            def execute(argv, **kwargs):
                calls.append((argv, kwargs))
                self.assertNotIn("shell", kwargs)
                if argv[0] == "cargo":
                    output = Path(argv[argv.index("--output") + 1])
                    output.write_text(json.dumps({"fixture": output.name}))
                return subprocess.CompletedProcess(argv, 0, "version fixture", "")

            with (
                mock.patch.object(
                    review.shutil, "which", return_value="/private/tmux path"
                ),
                mock.patch.object(review.tempfile, "mkdtemp", return_value=str(bundle)),
                mock.patch.object(review.subprocess, "run", side_effect=execute),
                redirect_stdout(io.StringIO()),
            ):
                self.assertEqual(review.prepare_bundle(policy), bundle.resolve())
            manifest = review.read_json(bundle / "manifest.json")
            self.assertEqual(manifest["passthrough"], policy)
            self.assertEqual(
                set(manifest["environment"]), {"platform", "machine", "python"}
            )
            self.assertEqual(
                manifest["fixtures"],
                {name: review.digest(bundle / name) for name in review.FIXTURES},
            )
            self.assertIn(
                f"allow-passthrough {policy}", (bundle / "tmux.conf").read_text()
            )
            cargo = [argv for argv, _kwargs in calls if argv[0] == "cargo"]
            self.assertEqual(len(cargo), 2)
            self.assertNotIn("--tmux", cargo[0])
            self.assertIn("--tmux", cargo[1])
            self.assertFalse(any(argv[0] == "open" for argv, _kwargs in calls))
            self.assertTrue(all(kwargs["timeout"] > 0 for _argv, kwargs in calls))

    def integration_bundle(self):
        for name in review.INTEGRATION_INPUTS:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(name)
        with (
            mock.patch.object(review.shutil, "which", return_value="/private/tmux"),
            mock.patch.object(
                review.tempfile, "mkdtemp", return_value=str(self.bundle)
            ),
            mock.patch.object(review, "command_info", return_value={}),
            mock.patch.object(review.subprocess, "run") as run,
            redirect_stdout(io.StringIO()) as output,
        ):
            self.assertEqual(review.main(["prepare", "--integration"]), 0)
        run.assert_not_called()
        self.assertIn("--owned-terminal", output.getvalue())
        return review.validate_bundle(self.bundle)

    def test_integration_hashes_cover_probe_dependency_and_payload(self):
        manifest = self.integration_bundle()
        self.assertEqual(manifest["suite"], "integration")
        self.assertNotIn("fixtures", manifest)
        self.assertFalse(any((self.bundle / name).exists() for name in review.FIXTURES))
        for filename in review.INTEGRATION_INPUTS:
            with self.subTest(filename=filename):
                path = self.root / filename
                original = path.read_bytes()
                path.write_bytes(b"changed")
                with self.assertRaisesRegex(review.ReviewError, "changed"):
                    review.validate_bundle(self.bundle)
                path.write_bytes(original)
        (self.bundle / "run-started.json").touch()
        with self.assertRaisesRegex(review.ReviewError, "already started"):
            review.validate_bundle(self.bundle)

    def test_integration_direct_outcome_controls_private_tmux_routing(self):
        manifest = self.integration_bundle()
        scenarios = (
            ("passed", None, True, None, 0, True, 0),
            ("failed", "unsupported_protocol", True, None, 1, True, 1),
            ("failed", "unsupported_protocol", False, None, 1, False, 1),
            ("failed", "exception", True, None, 1, False, 1),
            ("passed", None, False, None, 0, False, 1),
            ("inconclusive", None, True, None, 1, True, 1),
            ("inconclusive", None, True, 23, 1, False, 1),
        )
        for status, cause, restored, pending, rc, launch_tmux, bundle_exit in scenarios:
            with self.subTest(status=status, cause=cause, restored=restored):
                calls = []

                def execute(argv, **kwargs):
                    calls.append(argv)
                    transport = argv[argv.index("--transport") + 1]
                    self.assertEqual(
                        kwargs["env"]["PANESKIN_OWNED_TERMINAL_PROBE"], "1"
                    )
                    self.assertIn(str(self.root / review.INTEGRATION_PROBE), argv)
                    result = Path(argv[argv.index("--result") + 1])
                    review.write_json(
                        result,
                        {
                            "schema_version": 1,
                            "transport": transport,
                            "status": status if transport == "direct" else "passed",
                            "failure_kind": cause if transport == "direct" else None,
                            "restoration_ok": restored
                            if transport == "direct"
                            else True,
                            "allocation_pending": pending
                            if transport == "direct"
                            else None,
                            "errors": ["probe failed"]
                            if transport == "direct" and status == "failed"
                            else [],
                        },
                    )
                    return subprocess.CompletedProcess(
                        argv, rc if transport == "direct" else 0
                    )

                with (
                    mock.patch.object(review.os, "isatty", return_value=True),
                    mock.patch.object(review.termios, "tcgetattr", return_value=[]),
                    mock.patch.object(review.termios, "tcsetattr") as restore,
                    mock.patch.object(review, "command_info", return_value={}),
                    mock.patch.object(review.subprocess, "run", side_effect=execute),
                    redirect_stdout(io.StringIO()),
                    mock.patch("sys.stderr", new_callable=io.StringIO),
                ):
                    self.assertEqual(review.run_bundle(self.bundle, True), bundle_exit)
                restore.assert_called_once()
                self.assertEqual(len(calls), 2 if launch_tmux else 1)
                if launch_tmux:
                    self.assertEqual(
                        calls[1][:5],
                        [
                            manifest["tmux"]["executable"],
                            "-S",
                            str(self.bundle.resolve() / "probe.sock"),
                            "-f",
                            str(self.bundle.resolve() / "tmux.conf"),
                        ],
                    )
                    self.assertNotIn("--fixture", calls[1])
                for name in (*review.RESULTS, "run-started.json"):
                    (self.bundle / name).unlink(missing_ok=True)

    def test_bundle_reads_reject_symlinks_oversize_and_fifo(self):
        data = self.bundle / "data"
        data.write_bytes(b"x" * (review.MAX_JSON + 1))
        with self.assertRaisesRegex(review.ReviewError, "limit"):
            review.digest(data)
        link = self.bundle / "link"
        link.symlink_to(data)
        with self.assertRaises(OSError):
            review.read_json(link)
        fifo = self.bundle / "fifo"
        os.mkfifo(fifo)
        with self.assertRaisesRegex(review.ReviewError, "regular file"):
            review.digest(fifo)

    def test_integration_summary_distinguishes_inconclusive_report(self):
        review.write_json(
            self.bundle / review.RESULTS[0],
            {"status": "inconclusive", "errors": [], "restoration_ok": True},
        )
        with redirect_stdout(io.StringIO()) as output:
            self.assertFalse(review.summarize(self.bundle, integration=True))
        self.assertIn("direct-result.json: inconclusive", output.getvalue())

    def test_run_rejects_missing_owned_flag_non_tty_and_existing_tmux(self):
        with mock.patch.object(review.os, "isatty", return_value=True):
            with self.assertRaisesRegex(review.ReviewError, "--owned-terminal"):
                review.run_bundle(self.bundle, False)
            with mock.patch.dict(os.environ, {"TMUX": "/existing-user-server"}):
                with self.assertRaisesRegex(review.ReviewError, "outside existing"):
                    review.run_bundle(self.bundle, True)
        with mock.patch.object(review.os, "isatty", return_value=False):
            with self.assertRaisesRegex(review.ReviewError, "fresh owned terminal"):
                review.run_bundle(self.bundle, True)
        self.assertEqual(list(self.bundle.iterdir()), [])

    def test_reused_or_changed_bundle_is_rejected_before_terminal_changes(self):
        self.manifest()
        for name in (*review.RESULTS, "probe.sock", "run-started.json"):
            entry = self.bundle / name
            entry.touch()
            with self.assertRaisesRegex(review.ReviewError, "already started"):
                review.validate_bundle(self.bundle)
            entry.unlink()
        (self.bundle / review.FIXTURES[0]).write_text("changed")
        with self.assertRaisesRegex(review.ReviewError, "fixture hashes"):
            review.validate_bundle(self.bundle)

    def test_run_routes_only_to_private_socket_and_restores_terminal(self):
        manifest = self.manifest()
        calls = []

        def execute(argv, **kwargs):
            calls.append((argv, kwargs))
            self.assertNotIn("shell", kwargs)
            if "--result" in argv:
                result = Path(argv[argv.index("--result") + 1])
                review.write_json(result, {"status": "passed", "errors": []})
            if "new-session" in argv:
                (self.bundle / "probe.sock").touch()
            return subprocess.CompletedProcess(argv, 0, "", "")

        with (
            mock.patch.object(review.os, "isatty", return_value=True),
            mock.patch.object(review.termios, "tcgetattr", return_value=["original"]),
            mock.patch.object(review.termios, "tcsetattr") as restore,
            mock.patch.object(
                review, "command_info", return_value={"output": "revision"}
            ),
            mock.patch.object(review.subprocess, "run", side_effect=execute),
            redirect_stdout(io.StringIO()) as output,
        ):
            self.assertEqual(review.run_bundle(self.bundle, True), 0)
        restore.assert_called_once_with(0, review.termios.TCSANOW, ["original"])
        tmux_calls = [
            argv for argv, _kwargs in calls if argv[0] == manifest["tmux"]["executable"]
        ]
        self.assertEqual(len(tmux_calls), 2)
        for argv in tmux_calls:
            self.assertEqual(
                argv[1:3], ["-S", str(self.bundle.resolve() / "probe.sock")]
            )
        self.assertIn("kill-server", tmux_calls[-1])
        self.assertIn(
            "visible pixels, pacing and FPS are not verified", output.getvalue()
        )
        started = review.read_json(self.bundle / "run-started.json")
        self.assertEqual(set(started["environment"]), {"platform", "machine", "python"})
        self.assertIn("tmux", started)
        self.assertIn("ghostty", started)

    def test_failed_direct_skips_tmux_and_reports_missing_result(self):
        self.manifest()
        with (
            mock.patch.object(review.os, "isatty", return_value=True),
            mock.patch.object(review.termios, "tcgetattr", return_value=[]),
            mock.patch.object(review.termios, "tcsetattr") as restore,
            mock.patch.object(review, "command_info", return_value={}),
            mock.patch.object(
                review.subprocess,
                "run",
                return_value=subprocess.CompletedProcess([], 1),
            ) as run,
            redirect_stdout(io.StringIO()) as output,
            mock.patch("sys.stderr", new_callable=io.StringIO),
        ):
            self.assertEqual(review.run_bundle(self.bundle, True), 1)
        self.assertEqual(run.call_count, 1)
        restore.assert_called_once()
        self.assertIn("tmux-result.json: missing (not completed)", output.getvalue())

    def test_cleanup_timeout_cannot_skip_terminal_restore_or_summary(self):
        self.manifest()

        def execute(argv, **_kwargs):
            if "kill-server" in argv:
                raise subprocess.TimeoutExpired(argv, 5)
            result = Path(argv[argv.index("--result") + 1])
            review.write_json(result, {"status": "passed", "errors": []})
            if "new-session" in argv:
                (self.bundle / "probe.sock").touch()
            return subprocess.CompletedProcess(argv, 0)

        with (
            mock.patch.object(review.os, "isatty", return_value=True),
            mock.patch.object(review.termios, "tcgetattr", return_value=[]),
            mock.patch.object(review.termios, "tcsetattr") as restore,
            mock.patch.object(review, "command_info", return_value={}),
            mock.patch.object(review.subprocess, "run", side_effect=execute),
            redirect_stdout(io.StringIO()) as output,
            mock.patch("sys.stderr", new_callable=io.StringIO),
        ):
            self.assertEqual(review.run_bundle(self.bundle, True), 1)
        restore.assert_called_once()
        self.assertIn("direct-result.json: passed", output.getvalue())

    def test_malformed_manifest_is_an_actionable_error(self):
        review.write_json(self.bundle / "manifest.json", [])
        with self.assertRaisesRegex(review.ReviewError, "manifest must be an object"):
            review.validate_bundle(self.bundle)

    def test_interrupt_still_restores_terminal_and_prints_missing_summary(self):
        self.manifest()
        with (
            mock.patch.object(review.os, "isatty", return_value=True),
            mock.patch.object(review.termios, "tcgetattr", return_value=[]),
            mock.patch.object(review.termios, "tcsetattr") as restore,
            mock.patch.object(review, "command_info", return_value={}),
            mock.patch.object(review.subprocess, "run", side_effect=KeyboardInterrupt),
            redirect_stdout(io.StringIO()) as output,
        ):
            with self.assertRaises(KeyboardInterrupt):
                review.run_bundle(self.bundle, True)
        restore.assert_called_once()
        self.assertIn("direct-result.json: missing (not completed)", output.getvalue())

    def test_termios_restore_error_still_prints_summary_and_fails(self):
        self.manifest()
        with (
            mock.patch.object(review.os, "isatty", return_value=True),
            mock.patch.object(review.termios, "tcgetattr", return_value=[]),
            mock.patch.object(
                review.termios,
                "tcsetattr",
                side_effect=review.termios.error(5, "restore failed"),
            ),
            mock.patch.object(review, "command_info", return_value={}),
            mock.patch.object(
                review.subprocess,
                "run",
                return_value=subprocess.CompletedProcess([], 1),
            ),
            redirect_stdout(io.StringIO()) as output,
            mock.patch("sys.stderr", new_callable=io.StringIO) as errors,
        ):
            self.assertEqual(review.run_bundle(self.bundle, True), 1)
        self.assertIn("Terminal restore:", errors.getvalue())
        self.assertIn("direct-result.json: missing (not completed)", output.getvalue())

    def test_summary_does_not_treat_missing_failed_or_malformed_as_success(self):
        for raw in (
            None,
            '{"status":"failed"}',
            "{}",
            '{"status":"passed","errors":["failure"]}',
            "[]",
        ):
            with self.subTest(raw=raw):
                path = self.bundle / review.RESULTS[0]
                if raw is not None:
                    path.write_text(raw)
                with redirect_stdout(io.StringIO()) as output:
                    self.assertFalse(review.summarize(self.bundle))
                self.assertIn(
                    "tmux-result.json: missing (not completed)", output.getvalue()
                )
                path.unlink(missing_ok=True)


if __name__ == "__main__":
    unittest.main()
