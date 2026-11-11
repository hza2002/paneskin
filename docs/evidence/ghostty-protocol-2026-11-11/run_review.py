import argparse, json, os, pathlib, subprocess, sys, termios
parser=argparse.ArgumentParser(description="Probe only an explicitly owned, fresh Ghostty window")
parser.add_argument("--owned-terminal",action="store_true",required=True)
parser.parse_args()
if not os.isatty(0) or not os.isatty(1):
    parser.error("requires a fresh owned terminal on stdin and stdout")
if os.environ.get("TMUX") or os.environ.get("TMUX_PANE") or os.environ.get("STY"):
    parser.error("run outside existing tmux/screen, in a fresh Ghostty window")
ROOT=pathlib.Path('/Users/ghot/repo/own/paneskin')
HERE=pathlib.Path(__file__).resolve().parent
TMUX='/Users/ghot/.local/bin/tmux'
if TMUX is None:
    raise SystemExit("tmux executable unavailable")
results=[HERE/"direct-result.json",HERE/"tmux-result.json"]
socket=HERE/"probe.sock"
if any(p.exists() for p in results) or socket.exists():
    raise SystemExit("review already started; preserve its results and request a fresh bundle")
probe=ROOT/"tests/graphics_terminal_probe.py"
environment=dict(os.environ,PANESKIN_OWNED_TERMINAL_PROBE="1")
original=termios.tcgetattr(0)
try:
    direct=[sys.executable,str(probe),"--fixture",str(HERE/"direct.json"),"--result",str(results[0])]
    result=subprocess.run(direct,env=environment,timeout=45)
    if result.returncode:
        raise SystemExit("Direct probe failed; tmux skipped. Results: "+str(HERE))
    child=[sys.executable,str(probe),"--fixture",str(HERE/"tmux.json"),"--result",str(results[1])]
    command=[TMUX,"-S",str(socket),"-f",str(HERE/"tmux.conf"),"new-session","-s","probe",*child]
    result=subprocess.run(command,env=environment,timeout=50)
    if result.returncode:
        raise SystemExit("Private tmux probe failed. Results: "+str(HERE))
finally:
    try:
        if socket.exists():
            subprocess.run([TMUX,"-S",str(socket),"kill-server"],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,timeout=5)
    finally:
        termios.tcsetattr(0,termios.TCSANOW,original)
for path in results:
    data=json.loads(path.read_text())
    print(path.name+": "+data["status"])
print("Results: "+str(HERE))
print("This checks protocol/cursor behavior, not visual pacing or FPS.")
