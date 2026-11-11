#!/usr/bin/env python3
"""Aggregate the session-memory investigation runs into summary.json/md."""
import glob
import json
import os
import statistics

BASE = "/tmp/paneskin-session-memory"
RUNS = BASE + "/runs"
OUT = os.path.dirname(os.path.abspath(__file__)) + "/../summary"
os.makedirs(OUT, exist_ok=True)

PRIMARY = [
    "storage-924-1793458757",
    "storage-1848-1793458822",
    "background-924-1793458900",
    "background-1848-1793458972",
    "ten-retain-1793459105",
    "ten-release-1793459209",
    "ten-seen-retain-1793459744",
    "ten-seen-release-1793459846",
    "play-924-30fps-60s-1793459334",
    "play-924-60fps-60s-1793459579",
    "play-1848-30fps-60s-1793459433",
    "play-1848-60fps-15s-1793459682",
    "cycles-retain-1793459975",
    "cycles-release-1793460116",
]


def parse_bytes(text):
    if not text:
        return None
    text = text.strip()
    mult = 1
    if text.endswith("K"):
        mult, text = 1024, text[:-1]
    elif text.endswith("M"):
        mult, text = 1024 ** 2, text[:-1]
    elif text.endswith("G"):
        mult, text = 1024 ** 3, text[:-1]
    try:
        return int(float(text) * mult)
    except ValueError:
        return None


def vmmap_values(path):
    if not os.path.exists(path):
        return {}
    out = {}
    for line in open(path):
        if line.startswith("IOAccelerator (graphics)"):
            parts = line.split()
            if len(parts) >= 3:
                out["ioaccel"] = parse_bytes(parts[2])
        elif line.startswith("IOSurface"):
            parts = line.split()
            if len(parts) >= 3:
                out["iosurface"] = parse_bytes(parts[2])
        elif line.startswith("MALLOC_LARGE (empty)"):
            parts = line.split()
            if len(parts) >= 3:
                out["malloc_large_empty"] = parse_bytes(parts[2])
        elif line.startswith("MALLOC_LARGE "):
            parts = line.split()
            if len(parts) >= 3:
                out["malloc_large"] = parse_bytes(parts[2])
        elif line.startswith("MALLOC_SMALL (empty)"):
            parts = line.split()
            if len(parts) >= 3:
                out["malloc_small_empty"] = parse_bytes(parts[2])
        if line.startswith("Physical footprint:"):
            out["vmmap_footprint"] = line.split(":", 1)[1].strip()
    return out


def analyze_run(name):
    run = os.path.join(RUNS, name)
    events_path = os.path.join(run, "events.jsonl")
    if not os.path.exists(events_path):
        return None
    ev = [json.loads(line) for line in open(events_path)]
    topo = next((e for e in ev if e["ev"] == "topology"), {})
    gpid = str(topo.get("ghostty_pid"))
    tpid = str(topo.get("tmux_server_pid"))
    host_pids = [str(v) for v in topo.get("host_pids", {}).values()]
    snapshots = {}
    footprints = {}
    for e in ev:
        if e["ev"] == "footprint":
            footprints[e.get("label")] = e.get("data", {})
    for e in ev:
        if e["ev"] != "snapshot":
            continue
        label = e["label"]
        proc = e.get("proc", {})
        g = proc.get(gpid, {})
        t = proc.get(tpid, {})
        hosts = sum(proc.get(p, {}).get("rss_kb", 0) for p in host_pids)
        vm = vmmap_values(os.path.join(run, "vmmap-%s.txt" % label))
        fp = footprints.get(label, {}).get("phys_footprint")
        snapshots[label] = {
            "ghostty_rss_kb": g.get("rss_kb"),
            "ghostty_cpu": g.get("cpu"),
            "tmux_rss_kb": t.get("rss_kb"),
            "host_rss_kb_sum": hosts,
            "phys_footprint": fp,
            "vmmap": vm,
            "window_front": (e.get("window_order") or {}).get("front"),
        }
    samples = [e for e in ev if e["ev"] == "sample"]
    g_cpu = [e["proc"][gpid]["cpu"] for e in samples if e["proc"].get(gpid)]
    h_cpu = [e["proc"][p]["cpu"] for e in samples for p in host_pids if e["proc"].get(p)]
    sys_rows = [e for e in ev if e["ev"] == "sys_snapshot"]
    play = next((e["data"] for e in ev if e["ev"] == "play_done_seen"), None)
    if play is None:
        play = next((e for e in ev if e["ev"] == "host_play_done"), None)
    cycles = None
    cycles_path = os.path.join(run, "cycles.json")
    if os.path.exists(cycles_path):
        cycles = json.load(open(cycles_path))
    return {
        "run": name,
        "topology": {
            "mode": topo.get("mode"),
            "ghostty_pid": topo.get("ghostty_pid"),
            "tmux_server_pid": topo.get("tmux_server_pid"),
            "client_pid": topo.get("client_pid"),
            "pane_count": len(topo.get("panes", [])),
            "host_count": len(host_pids),
            "geometry": topo.get("geometry"),
        },
        "snapshots": snapshots,
        "ghostty_cpu_median": round(statistics.median(g_cpu), 2) if g_cpu else None,
        "ghostty_cpu_max": round(max(g_cpu), 2) if g_cpu else None,
        "host_cpu_median": round(statistics.median(h_cpu), 2) if h_cpu else None,
        "host_cpu_max": round(max(h_cpu), 2) if h_cpu else None,
        "system": [
            {"label": e.get("label"),
             "swap": e.get("swap"),
             "compressor_pages": (e.get("vm") or {}).get("Pages occupied by compressor"),
             "swapins": (e.get("vm") or {}).get("Swapins"),
             "swapouts": (e.get("vm") or {}).get("Swapouts")}
            for e in sys_rows
        ],
        "play": play,
        "cycles": summarize_cycles(cycles),
    }


def summarize_cycles(cycles):
    if not cycles:
        return None
    out = {}
    for tag in ("fast", "dwell5", "dwell30"):
        rows = [c for c in cycles if c["tag"] == tag]
        if not rows:
            continue
        dwell = rows[0]["dwell_s"] * 1000
        lat = [c["restore_ms"] - dwell for c in rows]
        out[tag] = {
            "count": len(rows),
            "restore_command_ms_median": round(statistics.median(lat), 3),
            "restore_command_ms_min": round(min(lat), 3),
            "restore_command_ms_max": round(max(lat), 3),
        }
    return out


def delta(snap, base, field):
    a = snap.get(field)
    b = base.get(field) if base else None
    if a is None or b is None:
        return None
    return a - b


def main():
    summary = {"runs": {}}
    for name in PRIMARY:
        result = analyze_run(name)
        if result:
            summary["runs"][name] = result
    with open(os.path.join(OUT, "summary.json"), "w") as fh:
        json.dump(summary, fh, indent=2)

    lines = ["# Session-memory run summary", "",
             "Generated from raw JSONL. RSS in MiB; footprint in MiB; "
             "IOAccelerator/MALLOC in MiB. Deltas are against each run's first "
             "`base`/`ten_empty` snapshot.", ""]
    for name, r in summary["runs"].items():
        lines.append("## %s" % name)
        topo = r["topology"]
        lines.append("mode=%s panes=%s hosts=%s geometry=%s" % (
            topo["mode"], topo["pane_count"], topo["host_count"],
            topo["geometry"].get("client_cols") if topo["geometry"] else None))
        snaps = r["snapshots"]
        base = snaps.get("base") or snaps.get("ten_empty") or next(iter(snaps.values()))
        lines.append("")
        lines.append("| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |")
        lines.append("|---|---:|---:|---:|---:|---|")
        for label, s in snaps.items():
            rss = s["ghostty_rss_kb"]
            fp = s["phys_footprint"]
            drss = delta(s, base, "ghostty_rss_kb")
            dfp = delta(s, base, "phys_footprint")
            vm = s["vmmap"]
            lines.append("| %s | %s (%s) | %s (%s) | %s | %s / %s | %s |" % (
                label,
                round(rss / 1024, 1) if rss else "",
                round(drss / 1024, 1) if drss is not None else "",
                round(fp / 2 ** 20, 1) if fp else "",
                round(dfp / 2 ** 20, 1) if dfp is not None else "",
                round(vm.get("ioaccel", 0) / 2 ** 20, 1) if vm.get("ioaccel") else "",
                round(vm.get("malloc_large", 0) / 2 ** 20, 1) if vm.get("malloc_large") else "",
                round(vm.get("malloc_large_empty", 0) / 2 ** 20, 1) if vm.get("malloc_large_empty") else "",
                s.get("window_front"),
            ))
        if r["play"]:
            p = r["play"]
            lines.append("")
            lines.append("play: sent=%s dropped=%s png_bytes=%s max_late_us=%s" % (
                p.get("sent"), p.get("dropped"), p.get("bytes"), p.get("max_late_us")))
        lines.append("")
        lines.append("ghostty CPU median/max=%s/%s%%; host CPU median/max=%s/%s%%" % (
            r["ghostty_cpu_median"], r["ghostty_cpu_max"],
            r["host_cpu_median"], r["host_cpu_max"]))
        if r["cycles"]:
            lines.append("cycles: `%s`" % json.dumps(r["cycles"]))
        lines.append("")
    with open(os.path.join(OUT, "summary.md"), "w") as fh:
        fh.write("\n".join(lines))
    print("\n".join(lines))


if __name__ == "__main__":
    main()
