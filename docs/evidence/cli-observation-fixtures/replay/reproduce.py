"""Replay explicitly supplied sanitized cases; print metadata-only summaries."""

import argparse
import json
from pathlib import Path
import re
import subprocess

from prepare import prepare, write_private
from summarize import summarize


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixtures", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument(
        "--compact",
        action="store_true",
        help="retain original prediction and comparison summary only",
    )
    parser.add_argument(
        "--cases", nargs="+", default=["startup-resize", "menu-resize-exit"]
    )
    args = parser.parse_args()
    if any(not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", case) for case in args.cases):
        parser.error("case names must be simple filename stems")
    root = Path(__file__).resolve().parent
    args.output.mkdir(mode=0o700)
    subprocess.run(
        [
            "cargo",
            "build",
            "--offline",
            "--locked",
            "--manifest-path",
            str(root / "Cargo.toml"),
            "--target-dir",
            str(root / "target"),
        ],
        check=True,
    )
    binary = root / "target/debug/paneskin-avt-observation-research"
    for case in args.cases:
        destination = args.output / case
        manifest = prepare(args.fixtures / (case + ".events.json"), destination)
        if not manifest["utf8_valid"]:
            print(json.dumps({"case": case, "utf8_valid": False, "replayed": False}))
            continue
        for mode in ("original", "split1", "split7"):
            subprocess.run(
                [
                    str(binary),
                    str(destination / (mode + ".plan")),
                    str(destination / (mode + ".json")),
                ],
                check=True,
            )
        summary = summarize(destination)
        write_private(
            destination / "summary.json",
            (json.dumps(summary, indent=2) + "\n").encode(),
        )
        print(
            json.dumps(
                {
                    "case": case,
                    "output_bytes": manifest["output_bytes"],
                    "checkpoints": len(summary["checkpoints"]),
                    "all_model_pairs_equal": not summary["different_output_events"]
                    and all(
                        c["model_pair_difference"]["cell_count"] == 0
                        and c["model_pair_difference"]["cursor_equal"]
                        and c["model_pair_difference"]["screen_equal"]
                        for c in summary["checkpoints"]
                    ),
                    "all_refragmentations_equal": all(
                        v["state_equal"]
                        for mode in summary["refragmentation"].values()
                        for v in mode.values()
                    ),
                    "query_candidates": summary["control_summary"][
                        "vt100_query_candidates"
                    ],
                    "output_events": summary["output_event_count"],
                    "different_output_events": len(summary["different_output_events"]),
                }
            )
        )
        if args.compact:
            for mode in ("split1", "split7"):
                (destination / (mode + ".json")).unlink()
            for mode in ("original", "split1", "split7"):
                (destination / (mode + ".plan")).unlink()


if __name__ == "__main__":
    main()
