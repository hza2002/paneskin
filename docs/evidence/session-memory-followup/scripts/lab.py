#!/usr/bin/env python3
"""Isolated Ghostty + tmux laboratory for PaneSkin memory evidence.

Runs one dedicated Ghostty instance and one dedicated tmux server. Samples
only the processes created by this lab. Never touches the user's tmux server.
"""
import argparse
import json
import os
import re
import select
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
from collections import defaultdict

BASE = "/tmp/paneskin-followup"
GHOSTTY = "/Applications/Ghostty.app/Contents/MacOS/ghostty"
WINLIST = BASE + "/scripts/winlist"
ACTIVATE = BASE + "/scripts/activate"
HOST = BASE + "/scripts/kgp_host.py"
FRAMES = BASE + "/frames"
SESSION_STATE = BASE + "/scripts/session_state"

TB = "/Users/ghot/.local/bin/tmux"


def mono_ns():
    return time.monotonic_ns()


def run(cmd, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, **kw)


class Logger:
    def __init__(self, path):
        self.fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o644)
        self.lock = threading.Lock()

    def event(self, event_name, **fields):
        rec = {"t_ns": fields.pop("t_ns", mono_ns()), "ev": event_name}
        rec.update(fields)
        data = (json.dumps(rec, separators=(",", ":")) + "\n").encode()
        with self.lock:
            try:
                os.write(self.fd, data)
            except OSError:
                pass


class HostConn:
    def __init__(self, sock, pid, info):
        self.sock = sock
        self.pid = pid
        self.info = info
        self.buf = b""


class ControlServer(threading.Thread):
    def __init__(self, path, logger, sample_log):
        super().__init__(daemon=True)
        self.path = path
        self.logger = logger
        self.sample_log = sample_log
        self.hosts = {}
        self.acks = {}
        self.events = []
        self.pending = []
        self.cond = threading.Condition()
        self.stop_flag = False
        self.sock = None
        self.lock = threading.Lock()

    def run(self):
        try:
            os.unlink(self.path)
        except OSError:
            pass
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        srv.bind(self.path)
        srv.listen(32)
        srv.setblocking(False)
        self.sock = srv
        while not self.stop_flag:
            rlist = [srv] + [h.sock for h in self.hosts.values()] + [s["conn"] for s in self.pending]
            try:
                ready, _, _ = select.select(rlist, [], [], 0.2)
            except (OSError, ValueError):
                break
            for s in ready:
                if s is srv:
                    try:
                        conn, _ = srv.accept()
                    except OSError:
                        continue
                    conn.setblocking(False)
                    self.logger.event("host_socket_accept")
                    state = {"buf": b"", "conn": conn}
                    self.pending.append(state)
                    self._read_pending(state)
                else:
                    state = next((p for p in self.pending if p["conn"] is s), None)
                    if state is not None:
                        self._read_pending(state)
                    else:
                        self._read_socket(s)
        try:
            srv.close()
        except OSError:
            pass

    def _read_pending(self, state):
        try:
            chunk = state["conn"].recv(65536)
        except OSError:
            chunk = b""
        if not chunk:
            if state in self.pending:
                self.pending.remove(state)
            return
        state["buf"] += chunk
        while b"\n" in state["buf"]:
            line, state["buf"] = state["buf"].split(b"\n", 1)
            if not line.strip():
                continue
            try:
                msg = json.loads(line)
            except ValueError:
                continue
            if msg.get("ev") == "hello":
                pid = msg.get("pid")
                host = HostConn(state["conn"], pid, msg)
                self.hosts[pid] = host
                if state in self.pending:
                    self.pending.remove(state)
                self.logger.event("host_hello", pid=pid, info=msg)
                with self.cond:
                    self.cond.notify_all()
                return

    def _read_socket(self, sock):
        host = next((h for h in self.hosts.values() if h.sock is sock), None)
        if host is None:
            return
        try:
            chunk = sock.recv(65536)
        except OSError:
            chunk = b""
        if not chunk:
            self.logger.event("host_socket_closed", pid=host.pid)
            return
        host.buf += chunk
        while b"\n" in host.buf:
            line, host.buf = host.buf.split(b"\n", 1)
            if not line.strip():
                continue
            try:
                msg = json.loads(line)
            except ValueError:
                continue
            msg.setdefault("pid", host.pid)
            if msg.get("ev") == "ack":
                with self.cond:
                    self.acks[msg.get("req")] = msg
                    self.cond.notify_all()
            elif msg.get("ev") == "play_done":
                with self.cond:
                    self.events.append(msg)
                    self.cond.notify_all()
                self.logger.event("host_play_done", **msg)
            else:
                self.logger.event("host_event", **msg)

    def wait_host(self, pid=None, timeout=20.0):
        deadline = time.monotonic() + timeout
        with self.cond:
            while True:
                if pid is not None and pid in self.hosts:
                    return self.hosts[pid]
                if pid is None and self.hosts:
                    return next(iter(self.hosts.values()))
                left = deadline - time.monotonic()
                if left <= 0:
                    return None
                self.cond.wait(min(left, 0.2))

    def send(self, pid, cmd, timeout=60.0):
        host = self.hosts.get(pid)
        if host is None:
            raise RuntimeError("host %s not connected" % pid)
        req = "%d" % (mono_ns() ^ os.getpid())
        cmd = dict(cmd)
        cmd["req"] = req
        data = (json.dumps(cmd, separators=(",", ":")) + "\n").encode()
        with self.lock:
            offset = 0
            send_deadline = time.monotonic() + 10
            while offset < len(data):
                try:
                    sent = host.sock.send(data[offset:])
                except BlockingIOError:
                    if time.monotonic() > send_deadline:
                        raise RuntimeError("send to host %s blocked" % pid)
                    select.select([], [host.sock], [], 0.05)
                    continue
                except OSError as exc:
                    raise RuntimeError("send to host %s failed: %s" % (pid, exc))
                if sent <= 0:
                    raise RuntimeError("send to host %s closed" % pid)
                offset += sent
        deadline = time.monotonic() + timeout
        with self.cond:
            while req not in self.acks:
                left = deadline - time.monotonic()
                if left <= 0:
                    raise RuntimeError("ack timeout for %s on host %s" % (cmd.get("cmd"), pid))
                self.cond.wait(min(left, 0.2))
            return self.acks.pop(req)

    def wait_play_done(self, image_id, timeout=120.0):
        deadline = time.monotonic() + timeout
        with self.cond:
            while True:
                for i, ev in enumerate(self.events):
                    if ev.get("id") == image_id:
                        return self.events.pop(i)
                left = deadline - time.monotonic()
                if left <= 0:
                    return None
                self.cond.wait(min(left, 0.2))

    def stop(self):
        self.stop_flag = True


class Sampler(threading.Thread):
    def __init__(self, logger, pids_fn, interval=0.2):
        super().__init__(daemon=True)
        self.logger = logger
        self.pids_fn = pids_fn
        self.interval = interval
        self.stop_flag = False
        self.peaks = defaultdict(lambda: {"rss_kb": 0, "cpu": 0.0})
        self.count = 0

    def run(self):
        next_sys = 0.0
        while not self.stop_flag:
            t0 = time.monotonic()
            pids = [p for p in self.pids_fn() if p]
            procs = {}
            if pids:
                arg = ",".join(str(p) for p in pids)
                res = run(["ps", "-p", arg, "-o", "pid=,rss=,pcpu="])
                for line in res.stdout.splitlines():
                    parts = line.split()
                    if len(parts) < 3:
                        continue
                    try:
                        pid, rss, cpu = int(parts[0]), int(parts[1]), float(parts[2])
                    except ValueError:
                        continue
                    procs[str(pid)] = {"rss_kb": rss, "cpu": cpu}
                    peak = self.peaks[str(pid)]
                    peak["rss_kb"] = max(peak["rss_kb"], rss)
                    peak["cpu"] = max(peak["cpu"], cpu)
            self.logger.event("sample", proc=procs)
            if time.monotonic() >= next_sys:
                vm = run(["vm_stat"]).stdout
                swap = run(["sysctl", "-n", "vm.swapusage"]).stdout.strip()
                self.logger.event("sys", vm=parse_vm_stat(vm), swap=swap)
                next_sys = time.monotonic() + 1.0
            self.count += 1
            elapsed = time.monotonic() - t0
            time.sleep(max(0.0, self.interval - elapsed))

    def stop(self):
        self.stop_flag = True


def parse_vm_stat(text):
    page_size = 16384
    m = re.search(r"page size of (\d+) bytes", text)
    if m:
        page_size = int(m.group(1))
    out = {}
    for line in text.splitlines():
        m = re.match(r"([^:]+):\s+(\d+)\.", line.strip())
        if not m:
            continue
        key = m.group(1).strip()
        pages = int(m.group(2))
        out[key] = pages * page_size
    return out


class Lab:
    def __init__(self, name, mode, *, id_base=7000000, host=HOST, frames=FRAMES, acks=False):
        self.name = name
        self.mode = mode
        self.id_base = id_base
        self.host_script = host
        self.frames = frames
        self.acks = acks
        self.run_dir = os.path.join(BASE, "runs", name)
        os.makedirs(self.run_dir, exist_ok=True)
        self.log_path = os.path.join(self.run_dir, "events.jsonl")
        self.logger = Logger(self.log_path)
        self.socket_path = os.path.join(self.run_dir, "control.sock")
        self.server = ControlServer(self.socket_path, self.logger, self.log_path)
        self.sampler = None
        self.ghostty_pid = None
        self.launcher = None
        self.launcher_override = None
        self.tmux_socket = None
        self.tmux_config = None
        self.tmux_server_pid = None
        self.client_pid = None
        self.host_pids = {}
        self.pane_map = {}
        self.window_id = None
        self.geometry = {}
        self.hosts_started = 0
        self.closed = False
        self.start_wall = None

    def host_cmd(self, index, id_base, pane_tag):
        cmd = [
            sys.executable, "-I", "-u", self.host_script,
            "--socket", self.socket_path,
            "--log", os.path.join(self.run_dir, "host-%s.jsonl" % pane_tag),
            "--id-base", str(id_base),
            "--read-stdin",
        ]
        if self.mode == "tmux":
            cmd.append("--tmux")
        if self.acks:
            cmd.append("--acks")
        return cmd

    def write_host_launcher(self, tag, index):
        path = os.path.join(self.run_dir, "host-%s.sh" % tag)
        cmd = self.host_cmd(index, self.id_base + index * 100, tag)
        body = "#!/bin/sh\nexec " + " ".join(shlex_quote(c) for c in cmd) + "\n"
        with open(path, "w") as fh:
            fh.write(body)
        os.chmod(path, 0o755)
        return path

    def env_clean(self):
        env = dict(os.environ)
        env.pop("TMUX", None)
        env.pop("TERM_PROGRAM", None)
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        return env

    def tmux(self, *args, target=None, timeout=30):
        cmd = [TB, "-L", self.tmux_socket, "-f", self.tmux_config]
        cmd += list(args)
        res = subprocess.run(cmd, capture_output=True, text=True,
                             env=self.env_clean(), timeout=timeout)
        return res

    def tmux_ok(self, *args, target=None, timeout=30):
        res = self.tmux(*args, target=target, timeout=timeout)
        if res.returncode != 0:
            raise RuntimeError("tmux %s failed: %s %s" % (args, res.stdout, res.stderr))
        return res.stdout.strip()

    def preflight(self):
        """Refuse to run when the screen is locked or memory is under pressure."""
        state = run([SESSION_STATE])
        text = state.stdout.strip()
        locked = "CGSSessionScreenIsLocked 1" in text or "'CGSSessionScreenIsLocked': 1" in text
        if locked or state.returncode != 0:
            raise RuntimeError("screen locked or state unavailable: %s" % text)
        mp = run(["memory_pressure"])
        m = re.search(r"System-wide memory free percentage:\s*(\d+)%", mp.stdout)
        free = int(m.group(1)) if m else None
        swap = run(["sysctl", "-n", "vm.swapusage"]).stdout.strip()
        if free is None or free < 20:
            raise RuntimeError("memory pressure too high (free=%s%%, %s)" % (free, swap))
        self.logger.event("preflight", screen_state=text, memory_free_pct=free,
                          swap=swap)

    def start(self):
        self.start_wall = time.time()
        self.logger.event("lab_start", mode=self.mode, name=self.name,
                          argv=sys.argv, python=sys.executable)
        self.preflight()
        self.server.start()
        if self.mode == "tmux":
            self.start_tmux()
        self.start_ghostty()
        self.wait_ready()
        self.start_sampler()
        self.snapshot("ready", vmmap=False)
        return self

    def start_tmux(self):
        self.tmux_socket = "paneskin_mem_%s_%d" % (re.sub(r"[^A-Za-z0-9_]", "_", self.name), os.getpid())
        self.tmux_config = os.path.join(self.run_dir, "tmux.conf")
        with open(self.tmux_config, "w") as fh:
            fh.write(
                "set -g allow-passthrough all\n"
                "set -g status off\n"
                "set -g window-size latest\n"
                "set -g history-limit 2000\n"
                "set -g default-terminal tmux-256color\n"
                "set -g escape-time 0\n"
                "set -g focus-events off\n"
                "set -g mouse off\n"
                "set -g remain-on-exit on\n"
                "set -g monitor-activity off\n"
                "set -g visual-activity off\n"
                "set -g pane-border-status off\n"
            )
        script = self.write_host_launcher("w0", 0)
        res = subprocess.run(
            [TB, "-L", self.tmux_socket, "-f", self.tmux_config,
             "new-session", "-d", "-s", "main", "-n", "w0", script],
            capture_output=True, text=True, env=self.env_clean())
        if res.returncode != 0:
            raise RuntimeError("tmux new-session failed: %s %s" % (res.stdout, res.stderr))
        self.logger.event("tmux_started", socket=self.tmux_socket,
                          config=self.tmux_config, out=res.stdout.strip())
        # Wait for the first host to connect.
        pane_pid = self.pane_pids().get(("main", 0, 0))
        host = self.server.wait_host(pane_pid, timeout=20)
        if host is None:
            raise RuntimeError("first tmux host did not connect (expected pane pid %s)" % pane_pid)
        self.host_pids[("main", 0, 0)] = host.pid
        self.hosts_started = 1
        self.tmux_server_pid = int(self.tmux_ok("display", "-p", "#{pid}"))
        self.logger.event("tmux_server", pid=self.tmux_server_pid, pane_pid=pane_pid,
                          host_pid=host.pid)

    def start_ghostty(self):
        self.launcher = os.path.join(self.run_dir, "launch.sh")
        if self.launcher_override:
            body = self.launcher_override.format(
                tmux=TB, socket=self.tmux_socket, config=self.tmux_config,
                run_dir=self.run_dir)
        elif self.mode == "tmux":
            body = "#!/bin/sh\nexec %s -L %s -f %s attach-session -t main\n" % (
                TB, self.tmux_socket, self.tmux_config)
        else:
            cmd = self.host_cmd(0, self.id_base, "direct")
            body = "#!/bin/sh\nexec " + " ".join(shlex_quote(c) for c in cmd) + "\n"
        with open(self.launcher, "w") as fh:
            fh.write(body)
        os.chmod(self.launcher, 0o755)
        args = [
            "open", "-na", "/Applications/Ghostty.app", "--args",
            "--command=" + self.launcher,
            "--quit-after-last-window-closed=true",
            "--window-save-state=never",
            "--window-padding-x=0",
            "--window-padding-y=0",
            "--background-opacity=1",
            "--macos-titlebar-style=hidden",
        ]
        res = run(args)
        self.logger.event("ghostty_launch", args=args, rc=res.returncode,
                          out=res.stdout, err=res.stderr)
        deadline = time.monotonic() + 25
        while time.monotonic() < deadline:
            self.ghostty_pid = self.find_ghostty_pid()
            if self.ghostty_pid:
                break
            time.sleep(0.2)
        if not self.ghostty_pid:
            raise RuntimeError("test Ghostty process not found")
        self.logger.event("ghostty_pid", pid=self.ghostty_pid)

    def find_ghostty_pid(self):
        needle = "--command=" + self.launcher
        res = run(["ps", "-axo", "pid=,ppid=,command="])
        found = []
        for line in res.stdout.splitlines():
            if needle in line and "Ghostty.app/Contents/MacOS/ghostty" in line:
                parts = line.split(None, 2)
                try:
                    pid = int(parts[0])
                except ValueError:
                    continue
                found.append(pid)
        return max(found) if found else None

    def wait_ready(self):
        deadline = time.monotonic() + 90
        last_log = 0.0
        while time.monotonic() < deadline:
            if self.mode == "tmux":
                out = self.tmux("list-clients", "-F", "#{client_pid}")
                if out.returncode == 0 and out.stdout.strip():
                    self.client_pid = int(out.stdout.split()[0])
                    break
            else:
                host = self.server.wait_host(timeout=0.2)
                if host:
                    break
            if time.monotonic() - last_log > 5:
                last_log = time.monotonic()
                proc = self.proc_sample()
                self.logger.event("client_wait", elapsed_s=round(90 - (deadline - time.monotonic()), 1),
                                  ghostty_alive=self.pid_alive(self.ghostty_pid) if self.ghostty_pid else None,
                                  proc=proc, clients=self.list_clients())
            time.sleep(0.2)
        if self.mode == "tmux" and not self.client_pid:
            self.logger.event("client_wait_failed", clients=self.list_clients(),
                              panes=self.pane_info(),
                              ghostty_alive=self.pid_alive(self.ghostty_pid) if self.ghostty_pid else None)
            raise RuntimeError("tmux client did not attach within 90s")
        if self.mode == "tmux":
            host = self.server.wait_host(timeout=5)
            if host is None:
                raise RuntimeError("tmux host not connected")
        else:
            host = self.server.wait_host(timeout=10)
            if host is None:
                raise RuntimeError("direct host not connected")
            self.host_pids[("direct", 0, 0)] = host.pid
        # Let the terminal settle after resize.
        time.sleep(2.0)
        if self.mode == "tmux":
            self.pane_map = self.pane_pids()
            for key, pid in self.pane_map.items():
                h = self.server.wait_host(pid, timeout=3)
                if h:
                    self.host_pids[key] = h.pid
            self.geometry = self.client_geometry()
            self.window_id = self.window_id_for_pid(self.ghostty_pid)
            self.logger.event("topology", mode=self.mode,
                              ghostty_pid=self.ghostty_pid,
                              tmux_server_pid=self.tmux_server_pid,
                              client_pid=self.client_pid,
                              host_pids={str(k): v for k, v in self.host_pids.items()},
                              panes=self.pane_info(),
                              geometry=self.geometry,
                              window_id=self.window_id,
                              clients=self.list_clients())
        else:
            self.geometry = self.direct_geometry()
            self.geometry["host_cols"] = host.info.get("cols")
            self.geometry["host_rows"] = host.info.get("rows")
            self.window_id = self.window_id_for_pid(self.ghostty_pid)
            self.logger.event("topology", mode=self.mode,
                              ghostty_pid=self.ghostty_pid,
                              host_pids={str(k): v for k, v in self.host_pids.items()},
                              geometry=self.geometry,
                              window_id=self.window_id)
        self.snapshot("ready_pre_baseline", vmmap=False)

    def start_sampler(self):
        self.sampler = Sampler(self.logger, self.all_pids)
        self.sampler.start()

    def all_pids(self):
        pids = [self.ghostty_pid, self.tmux_server_pid, self.client_pid]
        pids += list(self.host_pids.values())
        return [p for p in pids if p]

    def pane_pids(self):
        if self.mode != "tmux":
            return {}
        out = self.tmux_ok("list-panes", "-a", "-F",
                           "#{session_name}\t#{window_index}\t#{pane_index}\t#{pane_pid}")
        result = {}
        for line in out.splitlines():
            parts = line.split("\t")
            if len(parts) == 4:
                result[(parts[0], int(parts[1]), int(parts[2]))] = int(parts[3])
        return result

    def pane_info(self):
        if self.mode != "tmux":
            return []
        out = self.tmux_ok("list-panes", "-a", "-F",
                           "#{session_name}\t#{window_index}\t#{pane_index}\t"
                           "#{pane_pid}\t#{pane_width}x#{pane_height}\t"
                           "#{window_active}\t#{pane_active}\t#{window_zoomed_flag}\t"
                           "#{pane_current_command}")
        result = []
        for line in out.splitlines():
            parts = line.split("\t")
            if len(parts) >= 9:
                result.append({"session": parts[0], "window": int(parts[1]),
                               "pane": int(parts[2]), "pid": int(parts[3]),
                               "size": parts[4], "window_active": parts[5],
                               "pane_active": parts[6], "zoomed": parts[7],
                               "command": parts[8]})
        return result

    def list_clients(self):
        if self.mode != "tmux":
            return []
        out = self.tmux("list-clients", "-F",
                        "#{client_pid}\t#{client_session}\t#{client_activity}\t"
                        "#{client_width}x#{client_height}\t#{client_termname}")
        if out.returncode != 0:
            return []
        return [line for line in out.stdout.splitlines() if line]

    def client_geometry(self):
        if self.mode == "direct":
            return self.direct_geometry()
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            res = self.tmux("display", "-p", "-t", "main:0",
                            "#{pane_width}\t#{pane_height}")
            cli = self.tmux("list-clients", "-F", "#{client_width}\t#{client_height}")
            if res.returncode == 0 and cli.returncode == 0:
                pane = res.stdout.strip().split("\t")
                client = cli.stdout.strip().split("\t")
                if len(pane) == 2 and len(client) == 2 and all(
                        x.isdigit() for x in pane + client):
                    geo = {"client_cols": int(client[0]), "client_rows": int(client[1]),
                           "pane_cols": int(pane[0]), "pane_rows": int(pane[1])}
                    geo.update(self.window_pixels())
                    return geo
            time.sleep(0.2)
        return {}

    def direct_geometry(self):
        res = run(["stty", "-f", "/dev/tty", "size"])
        return {"stty": res.stdout.strip(), **self.window_pixels()}

    def window_pixels(self):
        if not self.ghostty_pid:
            return {}
        res = run([WINLIST])
        line = None
        for row in res.stdout.splitlines():
            parts = row.split("\t")
            if len(parts) >= 6 and parts[1] == str(self.ghostty_pid):
                line = row
                break
        if line is None:
            return {}
        parts = line.split("\t")
        bounds = parts[5]
        m = dict(re.findall(r'"(\w+)":\s*(-?\d+(?:\.\d+)?)', bounds))
        return {"window_id": int(parts[0]), "window_bounds": bounds,
                "window_points": {k: float(v) for k, v in m.items()},
                "backing_scale_assumed": 2}
    def window_id_for_pid(self, pid):
        res = run([WINLIST])
        for row in res.stdout.splitlines():
            parts = row.split("\t")
            if len(parts) >= 2 and parts[1] == str(pid):
                return int(parts[0])
        return None

    def window_order(self):
        if not self.ghostty_pid:
            return {}
        res = run([WINLIST])
        normal = []
        for row in res.stdout.splitlines():
            parts = row.split("\t")
            if len(parts) >= 5 and parts[2] == "0":
                normal.append({"window": int(parts[0]), "pid": int(parts[1]),
                               "owner": parts[3], "name": parts[4], "bounds": parts[5]})
        pos = next((i for i, w in enumerate(normal) if w["pid"] == self.ghostty_pid), None)
        return {"position": pos, "front": pos == 0, "top": normal[:4],
                "window_id": self.window_id}

    def activate(self):
        if not self.ghostty_pid or not self.pid_alive(self.ghostty_pid):
            return {}
        res = run([ACTIVATE, str(self.ghostty_pid)])
        time.sleep(0.4)
        order = self.window_order()
        self.logger.event("activate", pid=self.ghostty_pid, rc=res.returncode,
                          out=res.stdout.strip(), err=res.stderr.strip(), order=order)
        if not order.get("front"):
            script = ('tell application "System Events" to set frontmost of '
                      '(first process whose unix id is %d) to true' % self.ghostty_pid)
            res2 = run(["osascript", "-e", script])
            time.sleep(0.5)
            order2 = self.window_order()
            self.logger.event("activate_system_events", pid=self.ghostty_pid,
                              rc=res2.returncode, out=res2.stdout.strip(),
                              err=res2.stderr.strip(), order=order2)
            if order2.get("front"):
                return order2
        return order

    def update_host_pids(self):
        if self.mode == "tmux":
            for key, pid in self.pane_pids().items():
                if key not in self.host_pids:
                    h = self.server.wait_host(pid, timeout=5)
                    if h:
                        self.host_pids[key] = h.pid
        return self.host_pids

    def new_window(self, index):
        if self.mode != "tmux":
            raise RuntimeError("new_window requires tmux mode")
        tag = "w%d" % index
        id_base = self.id_base + index * 100
        script = self.write_host_launcher(tag, index)
        self.tmux_ok("new-window", "-d", "-t", "main:", "-n", tag, script)
        # pane index in a new window is 0
        deadline = time.monotonic() + 15
        pid = None
        while time.monotonic() < deadline:
            self.pane_map = self.pane_pids()
            pid = self.pane_map.get(("main", index, 0))
            if pid:
                break
            time.sleep(0.1)
        if pid is None:
            raise RuntimeError("no pane pid for window %s" % index)
        host = self.server.wait_host(pid, timeout=10)
        if host is None:
            raise RuntimeError("host for window %s did not connect (pane pid %s)" % (index, pid))
        self.host_pids[("main", index, 0)] = host.pid
        self.hosts_started += 1
        self.logger.event("new_window", index=index, pane_pid=pid, host_pid=host.pid,
                          id_base=id_base)
        return host.pid

    def select_window(self, index):
        self.tmux_ok("select-window", "-t", "main:%d" % index)
        self.logger.event("select_window", index=index)
        self.snapshot("window_%d" % index)

    def inject(self, window, payload, timeout=10):
        """Send a synthetic marker to a dedicated pane and timestamp it."""
        t0 = mono_ns()
        self.tmux_ok("send-keys", "-t", "main:%d" % window, "-l", "--",
                     payload, timeout=timeout)
        t1 = mono_ns()
        self.logger.event("inject", window=window, marker=payload.strip(),
                          t_send_ns=t0, t_done_ns=t1)
        return t0, t1

    def send(self, host_pid, cmd, timeout=60):
        t0 = mono_ns()
        self.logger.event("send", host=host_pid, cmd=cmd.get("cmd"),
                          args={k: v for k, v in cmd.items() if k not in ("frames",)},
                          n_frames=len(cmd.get("frames", [])))
        ack = self.server.send(host_pid, cmd, timeout=timeout)
        self.logger.event("ack", host=host_pid, cmd=cmd.get("cmd"),
                          ok=ack.get("ok"), error=ack.get("error"),
                          ack=ack, latency_ns=mono_ns() - t0)
        if not ack.get("ok"):
            raise RuntimeError("host command failed: %s" % ack.get("error"))
        return ack

    def quick_snapshot(self, label):
        """Cheap per-action sample: no activation and no vmmap."""
        self.logger.event("quick", label=label, proc=self.proc_sample(),
                          window_order=self.window_order())
        if self.ghostty_pid:
            fp = self.footprint(self.ghostty_pid)
            self.logger.event("footprint", label=label, pid=self.ghostty_pid, data=fp)
        return mono_ns()

    def snapshot(self, label, vmmap=False, lsof=False, activate=True):
        order = self.activate() if activate else self.window_order()
        t = mono_ns()
        self.logger.event("snapshot", label=label, proc=self.proc_sample(),
                          window_order=order)
        if self.ghostty_pid:
            fp = self.footprint(self.ghostty_pid)
            self.logger.event("footprint", label=label, pid=self.ghostty_pid, data=fp)
            if vmmap:
                vm = run(["vmmap", "-summary", str(self.ghostty_pid)])
                path = os.path.join(self.run_dir, "vmmap-%s.txt" % re.sub(r"[^A-Za-z0-9_.-]", "_", label))
                with open(path, "w") as fh:
                    fh.write(vm.stdout)
                self.logger.event("vmmap", label=label, path=path,
                                  summary=parse_vmmap(vm.stdout))
            if lsof:
                lf = run(["lsof", "-p", str(self.ghostty_pid), "-Fn"])
                matches = []
                for line in lf.stdout.splitlines():
                    if line.startswith("n") and any(
                            token in line for token in ("paneskin", "ghostty", "kitty", "image")):
                        matches.append(line[1:])
                self.logger.event("lsof", label=label, matches=matches[:100])
        vm = run(["vm_stat"]).stdout
        swap = run(["sysctl", "-n", "vm.swapusage"]).stdout.strip()
        self.logger.event("sys_snapshot", label=label, vm=parse_vm_stat(vm), swap=swap)
        return t

    def capture_window(self, label):
        """Capture only the dedicated test window; never the full display."""
        if not self.window_id:
            return None
        path = os.path.join(self.run_dir, "window-%s.png" % re.sub(r"[^A-Za-z0-9_.-]", "_", label))
        res = run(["screencapture", "-x", "-l", str(self.window_id), path])
        self.logger.event("screenshot", label=label, window_id=self.window_id,
                          rc=res.returncode, path=path, stderr=res.stderr.strip())
        return path if res.returncode == 0 and os.path.exists(path) else None

    def cpu_time(self, label, pids=None):
        """Log cumulative process CPU time (user+system) at a phase boundary."""
        pids = [p for p in (pids or self.all_pids()) if p]
        if not pids:
            return {}
        res = run(["ps", "-p", ",".join(str(p) for p in pids), "-o", "pid=,time="])
        times = {}
        for line in res.stdout.splitlines():
            parts = line.split()
            if len(parts) < 2:
                continue
            raw = parts[1]
            try:
                pieces = [float(x) for x in raw.split(":")]
            except ValueError:
                continue
            seconds = 0.0
            for piece in pieces:
                seconds = seconds * 60 + piece
            times[parts[0]] = seconds
        self.logger.event("cpu_time", label=label, times=times)
        return times

    def proc_sample(self):
        pids = self.all_pids()
        if not pids:
            return {}
        res = run(["ps", "-p", ",".join(str(p) for p in pids), "-o", "pid=,rss=,pcpu="])
        out = {}
        for line in res.stdout.splitlines():
            parts = line.split()
            if len(parts) >= 3:
                out[parts[0]] = {"rss_kb": int(parts[1]), "cpu": float(parts[2])}
        return out

    def footprint(self, pid):
        res = run(["footprint", "-p", str(pid)])
        data = {}
        for line in res.stdout.splitlines():
            s = line.strip()
            m = re.match(r"phys_footprint:\s+([\d.]+)\s*(\w+)", s)
            if m:
                data["phys_footprint"] = human_bytes(m.group(1), m.group(2))
            m = re.match(r"phys_footprint_peak:\s+([\d.]+)\s*(\w+)", s)
            if m:
                data["phys_footprint_peak"] = human_bytes(m.group(1), m.group(2))
            if s.startswith("IOAccelerator") or s.startswith("IOSurface"):
                data.setdefault("categories", []).append(s)
            if s.startswith("TOTAL"):
                data["total"] = s
        data["rc"] = res.returncode
        data["stderr"] = res.stderr.strip()
        return data

    def pause(self, host_pid):
        return self.send(host_pid, {"cmd": "pause"})

    def stats(self, host_pid):
        return self.send(host_pid, {"cmd": "stats"})

    def close(self):
        if self.closed:
            return
        self.closed = True
        self.logger.event("close_begin")
        for pid in list(self.host_pids.values()):
            try:
                self.server.send(pid, {"cmd": "quit"}, timeout=10)
            except Exception as exc:
                self.logger.event("quit_failed", pid=pid, error=str(exc))
        time.sleep(0.5)
        if self.ghostty_pid and self.is_our_ghostty(self.ghostty_pid):
            try:
                os.kill(self.ghostty_pid, signal.SIGTERM)
            except OSError:
                pass
            for _ in range(50):
                if not self.pid_alive(self.ghostty_pid):
                    break
                time.sleep(0.1)
        if self.tmux_socket:
            try:
                subprocess.run([TB, "-L", self.tmux_socket, "kill-server"],
                               capture_output=True, text=True, env=self.env_clean(), timeout=10)
            except Exception:
                pass
        if self.sampler:
            self.sampler.stop()
            self.sampler.join(timeout=2)
        if self.server:
            self.server.stop()
        if self.sampler:
            self.logger.event("peaks", peaks=dict(self.sampler.peaks))
        self.logger.event("close_end", ghostty_pid=self.ghostty_pid,
                          ghostty_alive=self.pid_alive(self.ghostty_pid) if self.ghostty_pid else None,
                          tmux_socket=self.tmux_socket)

    def is_our_ghostty(self, pid):
        res = run(["ps", "-p", str(pid), "-o", "command="])
        return ("--command=" + self.launcher) in res.stdout

    def pid_alive(self, pid):
        res = run(["ps", "-p", str(pid), "-o", "pid="])
        return bool(res.stdout.strip())


def parse_vmmap(text):
    out = {}
    for line in text.splitlines():
        if line.startswith("Physical footprint:"):
            out["physical_footprint"] = line.split(":", 1)[1].strip()
        elif line.startswith("Physical footprint (peak):"):
            out["physical_footprint_peak"] = line.split(":", 1)[1].strip()
        elif line.startswith("Writable regions:"):
            out["writable_regions"] = line.split(":", 1)[1].strip()
    return out


def human_bytes(value, unit):
    try:
        num = float(value)
    except ValueError:
        return value
    mult = {"B": 1, "KB": 1000, "MB": 1000 ** 2, "GB": 1000 ** 3,
            "KiB": 1024, "MiB": 1024 ** 2, "GiB": 1024 ** 3}.get(unit, 1)
    return int(num * mult)


def shlex_quote(s):
    return "'" + s.replace("'", "'\\''") + "'"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("mode", choices=["direct", "tmux"])
    ap.add_argument("--name", default=None)
    ap.add_argument("--seconds", type=float, default=10)
    ap.add_argument("--image", default=FRAMES + "/static924.png")
    ap.add_argument("--image2", default=FRAMES + "/intro924-30/040.png")
    ap.add_argument("--fps", type=float, default=30)
    args = ap.parse_args()
    name = args.name or ("smoke-%s-%d" % (args.mode, int(time.time())))
    lab = Lab(name, args.mode)
    try:
        lab.start()
        lab.snapshot("baseline_start", vmmap=False)
        time.sleep(args.seconds)
        lab.snapshot("baseline_end", vmmap=True)
        host = next(iter(lab.host_pids.values()))
        c, r = 60, 40
        placement = {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1}
        ack = lab.send(host, {"cmd": "upload_static", "id": lab.id_base + 1,
                              "path": args.image, "placement": placement})
        print("upload ack", json.dumps(ack, indent=2)[:1200])
        time.sleep(5)
        lab.snapshot("after_static", vmmap=True)
        ack = lab.send(host, {"cmd": "delete_image", "id": lab.id_base + 1})
        print("delete ack", ack)
        time.sleep(5)
        lab.snapshot("after_delete", vmmap=True, lsof=True)
        print("stats", json.dumps(lab.stats(host), indent=2)[:1200])
    finally:
        lab.close()
        print("events:", lab.log_path)
        print("ghostty alive after close:", lab.pid_alive(lab.ghostty_pid) if lab.ghostty_pid else None)


if __name__ == "__main__":
    main()
