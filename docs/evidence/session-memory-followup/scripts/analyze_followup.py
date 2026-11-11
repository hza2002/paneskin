#!/usr/bin/env python3
"""Aggregate follow-up runs into machine-readable and Markdown summaries."""
import glob
import gzip
import json
import os
import re
import statistics
import sys

BASE = "/tmp/paneskin-followup"
RUNS = os.path.join(BASE, "runs")


def percentile(values, fraction):
    if not values:
        return None
    ordered = sorted(values)
    index = max(0, min(len(ordered) - 1,
                       int(round(len(ordered) * fraction)) - 1))
    return ordered[index]


def parse_unit(text):
    m = re.match(r"([0-9.]+)\s*([KMG]?)", text.strip())
    if not m:
        return None
    value = float(m.group(1))
    unit = m.group(2)
    return value * {"": 1, "K": 1024, "M": 1024 ** 2, "G": 1024 ** 3}[unit]


def read_jsonl(path):
    opener = gzip.open if path.endswith(".gz") else open
    records = []
    try:
        with opener(path, "rt") as fh:
            for line in fh:
                try:
                    records.append(json.loads(line))
                except ValueError:
                    pass
    except OSError:
        pass
    return records


def vmmap_regions(path):
    out = {}
    try:
        with open(path) as fh:
            text = fh.read()
    except OSError:
        return out
    for line in text.splitlines():
        if line.startswith("IOAccelerator (graphics)"):
            out["ioaccel"] = parse_unit(line.split()[2])
        elif line.startswith("IOSurface"):
            out["iosurface"] = parse_unit(line.split()[2])
        elif line.startswith("MALLOC_LARGE (empty)"):
            out["malloc_empty"] = parse_unit(line.split()[2])
        elif line.startswith("MALLOC_LARGE "):
            out["malloc_active"] = parse_unit(line.split()[2])
    return out


def analyze_run(name):
    run_dir = os.path.join(RUNS, name)
    events = read_jsonl(os.path.join(run_dir, "events.jsonl"))
    out = {"name": name, "dir": run_dir, "events": len(events)}
    footprints = {}
    vmmaps = {}
    cpu_times = []
    injects = {}
    switches = []
    latencies = {"create": [], "delete": []}
    play_results = []
    topology = None
    for event in events:
        label = event.get("label")
        kind = event.get("ev")
        if kind == "footprint" and label:
            footprints[label] = event.get("data", {}).get("phys_footprint")
        elif kind == "vmmap" and label:
            path = event.get("path")
            regions = vmmap_regions(path)
            vmmaps[label] = regions
        elif kind == "cpu_time":
            cpu_times.append(event)
        elif kind == "inject":
            injects[event.get("marker")] = event
        elif kind in ("switch_done", "overlap_complete", "switch"):
            switches.append(event)
        elif kind == "resource_create":
            if event.get("latency_ns"):
                latencies["create"].append(event["latency_ns"] / 1e6)
        elif kind == "resource_delete":
            if event.get("latency_ns"):
                latencies["delete"].append(event["latency_ns"] / 1e6)
        elif kind == "play_result":
            play_results.append(event.get("done"))
        elif kind == "topology":
            topology = event
        elif kind == "round_end":
            out["round_end"] = event
    out["footprints"] = footprints
    out["vmmaps"] = vmmaps
    out["switches"] = switches
    out["latencies_ms"] = {
        key: {"count": len(values), "median": statistics.median(values),
              "p95": percentile(values, .95), "max": max(values)}
        for key, values in latencies.items() if values}
    out["play_results"] = play_results
    out["topology"] = topology
    # Host RSS: all sampled processes except the terminal, tmux server and client.
    known = set()
    if topology:
        for key in ("ghostty_pid", "tmux_server_pid", "client_pid"):
            if topology.get(key):
                known.add(int(topology[key]))
    host_rss = {}
    for event in events:
        if event.get("ev") in ("quick", "snapshot") and event.get("label"):
            proc = event.get("proc") or {}
            host_rss[event["label"]] = round(sum(
                value.get("rss_kb", 0) for pid, value in proc.items()
                if int(pid) not in known) / 1024, 1)
    out["host_rss_mib"] = host_rss
    # Host logs.
    host_files = sorted(glob.glob(os.path.join(run_dir, "host-*.jsonl")))
    hosts = {}
    for path in host_files:
        recs = read_jsonl(path)
        frames = [r for r in recs if r.get("ev") == "frame"]
        plays = [r for r in recs if r.get("ev") in ("play_start", "play_end", "play_pause")]
        echoes = [r for r in recs if r.get("ev") == "echo" and r.get("marker")]
        hosts[os.path.basename(path)] = {
            "frames": len(frames),
            "frame_bytes": sum(r.get("png_bytes", 0) for r in frames),
            "skipped": sum(r.get("skipped", 0) for r in frames),
            "first_idx": frames[0].get("idx") if frames else None,
            "last_idx": frames[-1].get("idx") if frames else None,
            "last_logical_us": frames[-1].get("logical_us") if frames else None,
            "plays": plays,
            "echoes": {r["marker"]: r for r in echoes},
            "uploads": [r for r in recs if r.get("ev") in
                        ("upload_static", "upload_anim", "upload_anim3",
                         "restore_upload")],
        }
    out["hosts"] = hosts
    # Echo RTT: controller inject -> host read/write.
    rtt_read = []
    rtt_write = []
    missing = 0
    for marker, inject in injects.items():
        echo = None
        for host in hosts.values():
            echo = host["echoes"].get(marker)
            if echo:
                break
        if not echo:
            missing += 1
            continue
        rtt_read.append((echo["t_read_ns"] - inject["t_send_ns"]) / 1e6)
        rtt_write.append((echo["t_write_ns"] - inject["t_send_ns"]) / 1e6)
    out["rtt_ms"] = {
        "injected": len(injects), "matched": len(rtt_read), "missing": missing,
        "read": {"median": statistics.median(rtt_read) if rtt_read else None,
                 "p95": percentile(rtt_read, .95), "max": max(rtt_read) if rtt_read else None},
        "write": {"median": statistics.median(rtt_write) if rtt_write else None,
                  "p95": percentile(rtt_write, .95), "max": max(rtt_write) if rtt_write else None},
    }
    # CPU deltas between consecutive cpu_time marks with the same label pattern.
    cpu = {}
    by_label = {e["label"]: e for e in cpu_times}
    out["cpu_marks"] = {e["label"]: e.get("times") for e in cpu_times}
    out["cpu_deltas"] = {}
    labels = [e["label"] for e in cpu_times]
    for first, second in zip(labels, labels[1:]):
        a, b = by_label[first], by_label[second]
        wall = (b["t_ns"] - a["t_ns"]) / 1e9
        if wall <= 0:
            continue
        deltas = {}
        for pid, value in b.get("times", {}).items():
            if pid in a.get("times", {}):
                deltas[pid] = (value - a["times"][pid]) / wall * 100
        out["cpu_deltas"]["%s->%s" % (first, second)] = deltas
    # Screenshots.
    out["screenshots"] = [e.get("path") for e in events if e.get("ev") == "screenshot"]
    return out


def main():
    if not os.path.isdir(RUNS):
        raise SystemExit("no runs")
    names = sorted(n for n in os.listdir(RUNS) if os.path.isdir(os.path.join(RUNS, n)))
    data = {name: analyze_run(name) for name in names}
    path = os.path.join(BASE, "summary", "followup-raw-summary.json")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as fh:
        json.dump(data, fh, ensure_ascii=False, indent=1)
    print("wrote", path, "runs", len(data))
    for name, run in data.items():
        fp = run["footprints"]
        keys = [k for k in fp if k in ("base10", "loaded", "plateau_end", "deleted",
                                       "base", "four_visible", "zoomed", "unzoomed")]
        print(name, {k: fp[k] for k in keys}, "create", run["latencies_ms"].get("create"),
              "delete", run["latencies_ms"].get("delete"),
              "rtt", run["rtt_ms"].get("read") if run["rtt_ms"]["injected"] else None)


if __name__ == "__main__":
    main()
