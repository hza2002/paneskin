"""Synthetic negative cases and reviewed checkpoint recognition; no terminal I/O."""

import copy
import hashlib
import json
from pathlib import Path
import unittest

import candidates

REPO = Path(__file__).resolve().parents[3]
FIXTURES = REPO / "docs/evidence/cli-observation-fixtures/replay"


def recorded(application, case, event):
    path = FIXTURES / ("results-" + application) / case / "original.json"
    checkpoints = json.loads(path.read_text())["checkpoints"]
    return copy.deepcopy(
        next(
            c
            for c in checkpoints
            if c["event_index"] == event and c["phase"] == "before_resize"
        )
    )


def rehash(checkpoint):
    """Synthetic tests only: declare one-cell ASCII/glyph rows, not evidence."""
    columns = checkpoint["columns"]
    cells = [
        [[ch, 1] for ch in row.ljust(columns)]
        for row in checkpoint["vt100"]["text_rows"]
    ]
    checkpoint["vt100"]["cells_sha256"] = hashlib.sha256(
        json.dumps(cells, ensure_ascii=False, separators=(",", ":")).encode()
    ).hexdigest()
    return checkpoint


class CandidateTests(unittest.TestCase):
    def test_recorded_codex_title_and_mark_have_cell_rectangles(self):
        item = candidates.recognize_codex(
            candidates.snapshot(recorded("codex", "main-menu-resize-exit", 137))
        )
        self.assertEqual(item["status"], "tentative")
        self.assertEqual(
            item["candidates"],
            [
                {"role": "title", "rect": [5, 2, 12, 1], "text": "OpenAI Codex"},
                {"role": "mark", "rect": [2, 2, 2, 1], "text": ">_"},
            ],
        )

    def test_recorded_claude_three_line_mark_and_title(self):
        checkpoint = recorded("claude", "main-resize-exit", 34)
        item = candidates.recognize_claude(candidates.snapshot(checkpoint))
        self.assertEqual(item["status"], "tentative")
        self.assertEqual(item["candidates"][0]["rect"], [11, 1, 11, 1])
        self.assertEqual(item["candidates"][1]["rect"], [0, 1, 9, 3])
        self.assertNotIn("decoration", {c["role"] for c in item["candidates"]})

    def test_trust_dialog_is_rejected_even_if_alternate_flag_is_true(self):
        checkpoint = recorded("claude", "main-resize-exit", 13)
        checkpoint["vt100"]["alternate"] = True
        item = candidates.recognize_claude(candidates.snapshot(checkpoint))
        self.assertEqual(item["status"], "absent")
        self.assertEqual(item["reason"], "protected_trust_dialog")

    def test_menu_rejects_residual_header_prompt_and_regular_footer(self):
        checkpoint = recorded("codex", "main-menu-resize-exit", 137)
        checkpoint["vt100"]["text_rows"][20:23] = [
            "Shortcuts",
            "Compose Session Transcript",
            "? / esc close",
        ]
        item = candidates.recognize_codex(candidates.snapshot(rehash(checkpoint)))
        self.assertEqual(item["status"], "absent")
        self.assertEqual(item["reason"], "protected_shortcuts_menu")

    def test_brand_in_transcript_does_not_recreate_departed_header(self):
        checkpoint = recorded("codex", "main-menu-resize-exit", 137)
        checkpoint["vt100"]["text_rows"][2] = ""
        checkpoint["vt100"]["text_rows"][20] = (
            "OpenAI Codex and Claude Code are transcript text."
        )
        item = candidates.recognize_codex(candidates.snapshot(rehash(checkpoint)))
        self.assertEqual(item["status"], "absent")

    def test_duplicate_header_is_ambiguous_and_missing_context_is_absent(self):
        checkpoint = recorded("codex", "main-menu-resize-exit", 137)
        checkpoint["vt100"]["text_rows"][20] = checkpoint["vt100"]["text_rows"][2]
        item = candidates.recognize_codex(candidates.snapshot(rehash(checkpoint)))
        self.assertEqual(item["status"], "ambiguous")
        checkpoint = recorded("codex", "main-menu-resize-exit", 137)
        checkpoint["vt100"]["text_rows"][-1] = ""
        item = candidates.recognize_codex(candidates.snapshot(rehash(checkpoint)))
        self.assertEqual(item["status"], "absent")

    def test_resize_intermediate_and_changed_model_fingerprint_are_unavailable(self):
        checkpoint = recorded("codex", "main-menu-resize-exit", 137)
        checkpoint["phase"] = "after_resize"
        item = candidates.recognize_codex(candidates.snapshot(checkpoint))
        self.assertEqual(item["status"], "unavailable")
        self.assertEqual(item["reason"], "resize_intermediate")
        checkpoint = recorded("codex", "main-menu-resize-exit", 137)
        checkpoint["vt100"]["text_rows"][0] = "CHANGED"
        self.assertFalse(candidates.snapshot(checkpoint)["available"])

    def test_wide_and_combining_text_cannot_be_misindexed_as_cells(self):
        # text_rows lack per-cell widths. No Python string index may become a
        # column for unknown wide/combining text, even with a synthetic hash.
        for text in ("中 >_ OpenAI Codex (v0.167.1)", "e\u0301"):
            with self.subTest(text=text):
                checkpoint = recorded("codex", "main-menu-resize-exit", 137)
                checkpoint["vt100"]["text_rows"][0] = text
                view = candidates.snapshot(rehash(checkpoint))
                item = candidates.recognize_codex(view)
                self.assertEqual(item["status"], "unavailable")
                self.assertEqual(item["candidates"], [])


if __name__ == "__main__":
    unittest.main()
