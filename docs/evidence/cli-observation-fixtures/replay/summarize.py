"""Print structural counts/differences only, never predicted screen contents."""

import argparse
import json
from pathlib import Path


def summarize(directory):
    manifest = json.loads((directory / "manifest.json").read_text())
    reports = {
        mode: json.loads((directory / (mode + ".json")).read_text())
        for mode in ("original", "split1", "split7")
    }
    base = reports["original"]
    keys = ("cells_sha256", "cursor", "alternate")
    result = {
        "actual_output_observed_bytes": manifest["output_bytes"],
        "utf8_valid": manifest["utf8_valid"],
        "predictions_are_ground_truth": False,
        "reply_events_fed": False,
        "action_events_fed": False,
        "checkpoints": [],
        "output_event_count": len(base["output_event_summaries"]),
        "different_output_events": [],
        "refragmentation": {},
    }
    for checkpoint in base["checkpoints"]:
        result["checkpoints"].append(
            {
                "event_index": checkpoint["event_index"],
                "phase": checkpoint["phase"],
                "columns": checkpoint["columns"],
                "rows": checkpoint["rows"],
                "model_pair_difference": checkpoint["difference"],
                "avt_dirty_row_count": len(
                    checkpoint["avt"]["dirty_rows_since_checkpoint"]
                ),
            }
        )
    for event in base["output_event_summaries"]:
        difference = event["difference"]
        if (
            difference["cell_count"]
            or not difference["cursor_equal"]
            or not difference["screen_equal"]
        ):
            result["different_output_events"].append(
                {"event_index": event["event_index"], "difference": difference}
            )
    for mode, report in reports.items():
        result["refragmentation"][mode] = {}
        for model in ("avt", "vt100"):
            different = []
            for section in ("checkpoints", "output_event_summaries"):
                if len(report[section]) != len(base[section]):
                    different.append({"section": section, "reason": "count"})
                    continue
                for checkpoint, reference in zip(report[section], base[section]):
                    if checkpoint["event_index"] != reference["event_index"] or any(
                        checkpoint[model][key] != reference[model][key] for key in keys
                    ):
                        different.append(
                            {
                                "section": section,
                                "event_index": reference["event_index"],
                                "phase": reference["phase"],
                            }
                        )
            result["refragmentation"][mode][model] = {
                "state_equal": not different,
                "different_checkpoints": different,
            }
    result["avt_dirty_union_equal_across_fragmentation"] = all(
        [c["avt"]["dirty_rows_since_checkpoint"] for c in report[section]]
        == [c["avt"]["dirty_rows_since_checkpoint"] for c in base[section]]
        for report in reports.values()
        for section in ("checkpoints", "output_event_summaries")
    )
    result["vt100_callback_counts_equal_across_fragmentation"] = all(
        report["control_summary"]["vt100_callbacks"]
        == base["control_summary"]["vt100_callbacks"]
        for report in reports.values()
    )
    result["control_summary"] = {
        "vt100_query_candidates": base["control_summary"]["vt100_query_candidates"],
        "distinct_vt100_callback_kinds": len(
            base["control_summary"]["vt100_callbacks"]
        ),
        "complete": False,
    }
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    print(json.dumps(summarize(parser.parse_args().directory), indent=2))
