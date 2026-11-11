#!/usr/bin/env python3
"""Copy compressed raw runs into the evidence directory."""
import gzip
import os
import shutil

BASE = "/tmp/paneskin-followup/runs"
DEST = "/Users/ghot/repo/own/paneskin/docs/evidence/session-memory-followup/raw"
VALID = [
 "ondemand-immediate-924-r1-1793465804",
 "ondemand-immediate-924-r3-1793466462",
 "ondemand-immediate-924-r2-1793467844",
 "ondemand-overlap-924-r1-1793466037",
 "ondemand-overlap-924-r2-1793466563",
 "ondemand-overlap-924-r3-1793466665",
 "ondemand-retain5-924-r1-1793466141",
 "ondemand-retain5-924-r2-1793466766",
 "ondemand-retain5-924-r3-1793466976",
 "ondemand-immediate-1848-r1-1793467244",
 "ondemand-immediate-1848-r2-1793467346",
 "ondemand-immediate-1848-r3-1793467448",
 "alt-sizes-1793467550",
 "tight-intro-full-memory-r1-1793467745",
 "tight-intro-full-memory-r2-1793467946",
 "tight-intro-full-memory-r3-1793467985",
 "tight-intro-tight-memory-r1-1793467790",
 "tight-intro-tight-memory-r2-1793468025",
 "tight-intro-tight-memory-r3-1793468064",
 "tight-idle-full-memory-r1-1793468103",
 "tight-idle-full-memory-r2-1793468143",
 "tight-idle-full-memory-r3-1793468182",
 "tight-idle-tight-memory-r1-1793468221",
 "tight-idle-tight-memory-r2-1793468261",
 "tight-idle-tight-memory-r3-1793468300",
 "tight-intro-full-play-r1-1793468339",
 "tight-intro-tight-play-r1-1793468436",
 "tight-idle-full-play-r1-1793468533",
 "tight-idle-tight-play-r1-1793468629",
 "idle-full-1-1793468808",
 "idle-tight-1-1793469161",
 "idle-tight-1-1793498822",
 "input-baseline-1793497807",
 "input-static-1793497853",
 "input-intro60-1793497891",
 "input-restore-1793497929",
 "static-retransmit-1793497967",
 "idle-full-1-1793498012",
 "pause-early-1-1793498087",
 "pause-mid-1-1793498122",
 "pause-late-1-1793498156",
 "stall-no-1-1793498436",
 "stall-yes-1-1793498467",
 "cycles-release-1-1793498252",
 "detach-1793498582",
 "twoclient-1793498623",
 "visibility-1793498670",
]
BLOCKED = [
 "ondemand-immediate-924-r2-1793466360",
 "ondemand-overlap-924-r1-1793465914",
 "input-baseline-1793471381",
 "input-static-1793471381",
 "input-intro60-1793471382",
 "input-restore-1793471382",
 "static-retransmit-1793471383",
 "idle-full-1-1793471380",
 "idle-tight-1-1793469161",
 "stall-yes-1-1793498222",
]


def gz(src, dest):
    with open(src, "rb") as fh, gzip.open(dest, "wb", compresslevel=6) as out:
        shutil.copyfileobj(fh, out)


def copy_run(name, dest_root):
    src = os.path.join(BASE, name)
    if not os.path.isdir(src):
        print("missing", name)
        return
    dest = os.path.join(dest_root, name)
    os.makedirs(dest, exist_ok=True)
    for entry in sorted(os.listdir(src)):
        path = os.path.join(src, entry)
        if entry in ("events.jsonl", "host-w0.jsonl") or entry.startswith("host-"):
            if entry.endswith(".jsonl"):
                gz(path, os.path.join(dest, entry + ".gz"))
        elif entry.startswith("vmmap-") and entry.endswith(".txt"):
            gz(path, os.path.join(dest, entry + ".gz"))
        elif entry in ("cycles.json", "tmux.conf", "launch.sh"):
            shutil.copyfile(path, os.path.join(dest, entry))
    print("copied", name, len(os.listdir(dest)), "files")


def main():
    os.makedirs(DEST, exist_ok=True)
    os.makedirs(os.path.join(DEST, "blocked"), exist_ok=True)
    for name in VALID:
        copy_run(name, DEST)
    for name in BLOCKED:
        copy_run(name, os.path.join(DEST, "blocked"))
    print("done")


if __name__ == "__main__":
    main()
