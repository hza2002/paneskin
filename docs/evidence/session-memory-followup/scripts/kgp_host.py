#!/usr/bin/env python3
"""Experimental KGP session host for the PaneSkin memory investigation.

This is evidence tooling, not product code. It owns only the image IDs it is
given, never sends global deletes, and logs every protocol write with a
monotonic timestamp. Control is a newline-delimited JSON socket.
"""
import argparse
import base64
import json
import os
import re
import select
import signal
import socket
import struct
import sys
import time
import termios
import tty


def mono_ns():
    return time.monotonic_ns()


class Log:
    def __init__(self, path):
        self.fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o644)

    def event(self, name, **fields):
        rec = {"t_ns": mono_ns(), "ev": name}
        rec.update(fields)
        data = (json.dumps(rec, separators=(",", ":")) + "\n").encode()
        try:
            os.write(self.fd, data)
        except OSError:
            pass


def png_size(raw):
    if raw[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG")
    w, h = struct.unpack(">II", raw[16:24])
    return w, h


def packet(keys, payload=b"", tmux=False):
    data = b"\x1b_G" + keys.encode("ascii")
    if payload:
        data += b";" + payload
    data += b"\x1b\\"
    if tmux:
        data = b"\x1bPtmux;" + data.replace(b"\x1b", b"\x1b\x1b") + b"\x1b\\"
    return data


def transfer_packets(raw, image_id, tmux, *, frame=None, width=None, height=None,
                     quiet=True):
    """Yield packets for a root image (frame None) or a new/edited frame."""
    if width is None or height is None:
        width, height = png_size(raw)
    q = 2 if quiet else 0
    total = len(raw)
    for offset in range(0, total, 3072):
        chunk = base64.b64encode(raw[offset:offset + 3072])
        last = offset + 3072 >= total
        m = 0 if last else 1
        if offset == 0:
            if frame is None:
                keys = "a=t,f=100,s=%d,v=%d,i=%d,q=%d,m=%d" % (
                    width, height, image_id, q, m)
            elif frame == 0:
                keys = "a=f,i=%d,f=100,s=%d,v=%d,X=1,q=%d,m=%d" % (
                    image_id, width, height, q, m)
            else:
                keys = "a=f,i=%d,f=100,s=%d,v=%d,X=1,r=%d,q=%d,m=%d" % (
                    image_id, width, height, frame, q, m)
        else:
            prefix = "" if frame is None else "a=f,"
            keys = "%sm=%d" % (prefix, m)
        yield packet(keys, chunk, tmux=tmux)


class Host:
    def __init__(self, args):
        self.args = args
        self.log = Log(args.log)
        self.tmux = args.tmux
        self.q = 0 if args.acks else 2
        self.sock = None
        self.recv_buf = b""
        self.reply_buf = b""
        self.saved_term = None
        self.owned = {}
        self.play = None
        self.echo = False
        self.inbuf = b""
        self.stopping = False
        self.quit_after_ack = False
        self.sent_bytes = 0
        self.sent_packets = 0
        self.play_t0 = 0
        self.play_deadline = 0
        self.play_sent = 0
        self.play_dropped = 0
        self.play_bytes = 0
        self.play_last_slot = None
        self.play_last_rel = -1
        self.play_next_frame = 0
        self.play_max_late_us = 0
        self.play_done_sent = True
        self.current_slot = {}
        self.pending_replies = []
        self.log.event("host_start", pid=os.getpid(), tmux=self.tmux,
                       id_base=args.id_base, argv=sys.argv)

    def connect(self):
        deadline = time.monotonic() + 20.0
        while time.monotonic() < deadline:
            try:
                s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                s.connect(self.args.socket)
                s.setblocking(False)
                self.sock = s
                try:
                    size = os.get_terminal_size(1)
                    cols, rows = size.columns, size.lines
                except OSError:
                    cols = rows = None
                self.send_event("hello", pid=os.getpid(), tmux=self.tmux,
                                cols=cols, rows=rows)
                self.log.event("connected", socket=self.args.socket)
                return True
            except OSError:
                time.sleep(0.1)
        self.log.event("connect_failed", socket=self.args.socket)
        return False

    def send_event(self, ev, **fields):
        if self.sock is None:
            return
        rec = {"ev": ev, "t_ns": mono_ns()}
        rec.update(fields)
        data = (json.dumps(rec, separators=(",", ":")) + "\n").encode()
        deadline = time.monotonic() + 1.0
        offset = 0
        while offset < len(data):
            try:
                sent = self.sock.send(data[offset:])
            except BlockingIOError:
                if time.monotonic() > deadline:
                    self.log.event("socket_send_blocked")
                    return
                select.select([], [self.sock], [], 0.05)
                continue
            except OSError as exc:
                self.log.event("socket_send_error", error=str(exc))
                return
            if sent <= 0:
                return
            offset += sent

    def write(self, data):
        start = mono_ns()
        os.write(1, data)
        end = mono_ns()
        self.sent_bytes += len(data)
        self.sent_packets += 1
        return start, end

    def ksuite(self, keys, payload=b""):
        return packet(keys, payload, tmux=self.tmux)

    def upload_image(self, image_id, path, *, frame=None):
        with open(path, "rb") as fh:
            raw = fh.read()
        w, h = png_size(raw)
        t0 = mono_ns()
        packets = 0
        for pkt in transfer_packets(raw, image_id, self.tmux, frame=frame,
                                    width=w, height=h, quiet=self.q == 2):
            self.write(pkt)
            packets += 1
        t1 = mono_ns()
        return {"png_bytes": len(raw), "width": w, "height": h,
                "packets": packets, "upload_ns": t1 - t0,
                "sent_bytes": len(raw) * 4 // 3 + packets * 96}

    def place(self, image_id, placement):
        p = placement
        row = p.get("row", 0)
        col = p.get("col", 0)
        if row or col:
            self.write(("\x1b[%d;%dH" % (row + 1, col + 1)).encode())
        keys = "a=p,i=%d,p=%d,c=%d,r=%d,z=%d,C=1,q=%d" % (
            image_id, p["p"], p["cols"], p["rows"], p.get("z", 0), self.q)
        if p.get("w") is not None:
            keys += ",w=%d" % p["w"]
        if p.get("h") is not None:
            keys += ",h=%d" % p["h"]
        if p.get("x") is not None:
            keys += ",X=%d" % p["x"]
        if p.get("y") is not None:
            keys += ",Y=%d" % p["y"]
        t0 = mono_ns()
        self.write(self.ksuite(keys))
        t1 = mono_ns()
        return {"place_ns": t1 - t0, "row": row, "col": col}

    def remove_placement(self, image_id, placement_id=None):
        if placement_id is None:
            keys = "a=d,d=i,i=%d,q=%d" % (image_id, self.q)
        else:
            keys = "a=d,d=i,i=%d,p=%d,q=%d" % (image_id, placement_id, self.q)
        t0 = mono_ns()
        self.write(self.ksuite(keys))
        t1 = mono_ns()
        return t1 - t0

    def delete_image(self, image_id):
        t0 = mono_ns()
        self.write(self.ksuite("a=d,d=I,i=%d,q=%d" % (image_id, self.q)))
        t1 = mono_ns()
        self.owned.pop(image_id, None)
        self.current_slot.pop(image_id, None)
        return t1 - t0

    def select_frame(self, image_id, slot):
        t0 = mono_ns()
        self.write(self.ksuite("a=a,i=%d,c=%d,s=1,q=%d" % (image_id, slot, self.q)))
        t1 = mono_ns()
        self.current_slot[image_id] = slot
        return t1 - t0

    def update_slot(self, image_id, slot, path):
        meta = self.upload_image(image_id, path, frame=slot)
        self.select_frame(image_id, slot)
        return meta

    def handle(self, cmd):
        name = cmd.get("cmd")
        if name == "ping":
            return {"ok": True}
        if name == "upload_static":
            image_id = cmd["id"]
            meta = self.upload_image(image_id, cmd["path"])
            place_meta = self.place(image_id, cmd["placement"]) if cmd.get("placement") else {}
            self.owned[image_id] = {"kind": "static", "path": cmd["path"],
                                    "placement": cmd.get("placement"),
                                    "frames": 1}
            self.current_slot[image_id] = 1
            out = {"ok": True, "id": image_id, **meta, **place_meta,
                   "placement_id": (cmd.get("placement") or {}).get("p")}
            self.log.event("upload_static", **out)
            return out
        if name == "upload_anim":
            image_id = cmd["id"]
            paths = cmd["frames"]
            meta1 = self.upload_image(image_id, paths[0])
            meta2 = self.upload_image(image_id, paths[1], frame=0)
            place_meta = self.place(image_id, cmd["placement"]) if cmd.get("placement") else {}
            self.owned[image_id] = {"kind": "anim", "paths": list(paths),
                                    "placement": cmd.get("placement"),
                                    "frames": 2}
            self.current_slot[image_id] = 1
            out = {"ok": True, "id": image_id, "png_bytes": meta1["png_bytes"] + meta2["png_bytes"],
                   "upload_ns": meta1["upload_ns"] + meta2["upload_ns"],
                   "packets": meta1["packets"] + meta2["packets"],
                   "width": meta1["width"], "height": meta1["height"],
                   **place_meta, "placement_id": (cmd.get("placement") or {}).get("p")}
            self.log.event("upload_anim", **out)
            return out
        if name == "upload_anim3":
            image_id = cmd["id"]
            paths = cmd["frames"]
            static = paths[0]
            meta1 = self.upload_image(image_id, static)
            meta2 = self.upload_image(image_id, paths[1], frame=0)
            meta3 = self.upload_image(image_id, static, frame=0)
            place_meta = self.place(image_id, cmd["placement"]) if cmd.get("placement") else {}
            self.owned[image_id] = {"kind": "anim3", "paths": list(paths),
                                    "placement": cmd.get("placement"), "frames": 3}
            self.select_frame(image_id, 3)
            out = {"ok": True, "id": image_id,
                   "png_bytes": meta1["png_bytes"] + meta2["png_bytes"] + meta3["png_bytes"],
                   "upload_ns": meta1["upload_ns"] + meta2["upload_ns"] + meta3["upload_ns"],
                   "packets": meta1["packets"] + meta2["packets"] + meta3["packets"],
                   "width": meta1["width"], "height": meta1["height"],
                   **place_meta, "placement_id": (cmd.get("placement") or {}).get("p")}
            self.log.event("upload_anim3", **out)
            return out
        if name == "update":
            image_id = cmd["id"]
            slot = int(cmd["slot"])
            meta = self.update_slot(image_id, slot, cmd["path"])
            out = {"ok": True, "id": image_id, "slot": slot,
                   "png_bytes": meta["png_bytes"], "upload_ns": meta["upload_ns"],
                   "packets": meta["packets"]}
            self.log.event("update", **out)
            return out
        if name == "play":
            image_id = cmd["id"]
            frames = cmd["frames"]
            if not frames:
                return {"ok": False, "error": "no frames"}
            if image_id not in self.owned:
                return {"ok": False, "error": "unknown image"}
            fps = float(cmd.get("fps", 30))
            if fps <= 0:
                return {"ok": False, "error": "fps must be positive"}
            count = len(frames)
            start_us = cmd.get("start_us")
            if start_us is not None:
                start_us = float(start_us)
                start_index = int(start_us * fps / 1e6) % count
                offset_us = start_us - start_index * 1e6 / fps
            else:
                start_index = int(cmd.get("start_index", 0)) % count
                offset_us = float(cmd.get("offset_us", 0.0))
            self.play = {"id": image_id, "frames": list(frames),
                         "fps": fps,
                         "seconds": float(cmd.get("seconds", 60)),
                         "start_index": start_index,
                         "offset_us": offset_us,
                         "loop": bool(cmd.get("loop", True)),
                         "select": bool(cmd.get("select", True))}
            now = mono_ns()
            period_ns = int(1e9 / fps)
            offset_frames = offset_us * fps / 1e6
            self.play_t0 = now
            self.play_deadline = now + max(0, int((1 - offset_frames) * period_ns))
            self.play_sent = 0
            self.play_dropped = 0
            self.play_bytes = 0
            self.play_last_slot = self.current_slot.get(image_id, 1)
            self.play_last_rel = -1
            self.play_max_late_us = 0
            self.play_done_sent = False
            content_start_us = start_index * 1e6 / fps + offset_us
            self.log.event("play_start", id=image_id, fps=fps,
                           seconds=self.play["seconds"], frames=count,
                           start_index=start_index, offset_us=offset_us,
                           content_start_us=content_start_us,
                           loop=self.play["loop"])
            return {"ok": True, "fps": fps,
                    "seconds": self.play["seconds"], "frames": count,
                    "start_index": start_index, "offset_us": offset_us,
                    "content_start_us": content_start_us,
                    "loop": self.play["loop"]}
        if name == "stall":
            ms = int(cmd.get("ms", 500))
            t0 = mono_ns()
            self.log.event("stall_start", id=(self.play or {}).get("id"), ms=ms)
            time.sleep(max(0, ms) / 1000.0)
            self.log.event("stall_end", id=(self.play or {}).get("id"),
                           actual_ms=round((mono_ns() - t0) / 1e6, 2))
            return {"ok": True, "ms": ms,
                    "actual_ms": round((mono_ns() - t0) / 1e6, 2)}
        if name == "pause":
            if self.play is None:
                return {"ok": True, "playing": False}
            now = mono_ns()
            play = self.play
            fps = play["fps"]
            elapsed_ns = max(0, now - self.play_t0)
            rel = int(play["offset_us"] * fps / 1e6 + elapsed_ns * fps / 1e9)
            logical_us = int(play["start_index"] * 1e6 / fps + play["offset_us"]
                             + elapsed_ns / 1000)
            last_rel = self.play_last_rel
            last_index = ((play["start_index"] + last_rel) % len(play["frames"])
                          if last_rel >= 0 else None)
            next_index = (play["start_index"] + rel + 1) % len(play["frames"])
            self.log.event("play_pause", id=play["id"],
                           sent=self.play_sent, dropped=self.play_dropped,
                           bytes=self.play_bytes, logical_us=logical_us,
                           last_index=last_index, next_index=next_index)
            self.play = None
            self.play_done_sent = True
            return {"ok": True, "playing": False, "logical_us": logical_us,
                    "last_index": last_index, "next_index": next_index,
                    "sent": self.play_sent, "dropped": self.play_dropped,
                    "bytes": self.play_bytes}
        if name == "remove_placement":
            image_id = cmd["id"]
            placement_id = cmd.get("placement_id")
            ns = self.remove_placement(image_id, placement_id)
            if image_id in self.owned:
                self.owned[image_id]["placement"] = None
            self.log.event("remove_placement", id=image_id,
                           placement_id=placement_id, cmd_ns=ns)
            return {"ok": True, "ns": ns}
        if name == "delete_image":
            image_id = cmd["id"]
            ns = self.delete_image(image_id)
            self.log.event("delete_image", id=image_id, cmd_ns=ns)
            return {"ok": True, "ns": ns}
        if name == "restore_placement":
            image_id = cmd["id"]
            info = self.owned.get(image_id)
            if info is None:
                return {"ok": False, "error": "unknown image"}
            placement = cmd.get("placement") or info.get("placement")
            if placement is None:
                return {"ok": False, "error": "no placement geometry"}
            meta = self.place(image_id, placement)
            info["placement"] = placement
            self.log.event("restore_placement", id=image_id, **meta)
            return {"ok": True, "id": image_id, **meta}
        if name == "restore_upload":
            image_id = cmd["id"]
            paths = cmd["frames"]
            meta1 = self.upload_image(image_id, paths[0])
            if len(paths) > 1:
                meta2 = self.upload_image(image_id, paths[1], frame=0)
            else:
                meta2 = {"png_bytes": 0, "upload_ns": 0, "packets": 0}
            meta = self.place(image_id, cmd["placement"])
            self.owned[image_id] = {"kind": "anim" if len(paths) > 1 else "static",
                                    "paths": list(paths),
                                    "placement": cmd["placement"],
                                    "frames": len(paths)}
            self.current_slot[image_id] = 1
            out = {"ok": True, "id": image_id,
                   "png_bytes": meta1["png_bytes"] + meta2["png_bytes"],
                   "upload_ns": meta1["upload_ns"] + meta2["upload_ns"],
                   **meta, "placement_id": cmd["placement"].get("p")}
            self.log.event("restore_upload", **out)
            return out
        if name == "select":
            image_id = cmd["id"]
            slot = int(cmd["slot"])
            ns = self.select_frame(image_id, slot)
            self.log.event("select", id=image_id, slot=slot, cmd_ns=ns)
            return {"ok": True, "ns": ns}
        if name == "echo":
            self.echo = bool(cmd.get("on"))
            self.log.event("echo_mode", on=self.echo)
            return {"ok": True}
        if name == "stats":
            play_state = None
            if self.play is not None:
                elapsed_ns = max(0, mono_ns() - self.play_t0)
                play_state = {
                    "id": self.play["id"], "sent": self.play_sent,
                    "dropped": self.play_dropped, "bytes": self.play_bytes,
                    "last_rel": self.play_last_rel,
                    "start_index": self.play["start_index"],
                    "offset_us": self.play["offset_us"],
                    "logical_us": int(self.play["start_index"] * 1e6 / self.play["fps"]
                                      + self.play["offset_us"] + elapsed_ns / 1000),
                }
            return {"ok": True, "owned": {str(k): v for k, v in self.owned.items()},
                    "current_slot": {str(k): v for k, v in self.current_slot.items()},
                    "sent_bytes": self.sent_bytes, "sent_packets": self.sent_packets,
                    "play": play_state}
        if name == "quit":
            self.log.event("quit", owned=list(self.owned))
            self.quit_after_ack = True
            return {"ok": True}
        return {"ok": False, "error": "unknown command: %r" % (name,)}

    def playback_tick(self):
        if self.play is None:
            return
        now = mono_ns()
        if now < self.play_deadline:
            return
        play = self.play
        fps = play["fps"]
        count = len(play["frames"])
        period_ns = int(1e9 / fps)
        offset_frames = play["offset_us"] * fps / 1e6
        elapsed_ns = max(0, now - self.play_t0)
        pos_frames = offset_frames + elapsed_ns * fps / 1e9
        target_rel = int(pos_frames + 1e-9)
        late_us = max(0, (now - self.play_deadline) // 1000)
        if late_us > self.play_max_late_us:
            self.play_max_late_us = late_us
        if target_rel > self.play_last_rel:
            skipped = target_rel - self.play_last_rel - 1
            if skipped > 0:
                self.play_dropped += skipped
            idx = (play["start_index"] + target_rel) % count
            image_id = play["id"]
            slot = 2 if self.play_last_slot == 1 else 1
            path = play["frames"][idx]
            meta = self.update_slot(image_id, slot, path)
            self.play_last_slot = slot
            self.play_last_rel = target_rel
            self.play_sent += 1
            self.play_bytes += meta["png_bytes"]
            logical_us = int(play["start_index"] * 1e6 / fps + play["offset_us"]
                             + elapsed_ns / 1000)
            self.log.event("frame", id=image_id, idx=idx, slot=slot,
                           png_bytes=meta["png_bytes"], upload_ns=meta["upload_ns"],
                           late_us=late_us, sent=self.play_sent,
                           dropped=self.play_dropped, skipped=skipped,
                           logical_us=logical_us, target_rel=target_rel)
        next_rel = max(self.play_last_rel, target_rel) + 1
        self.play_deadline = self.play_t0 + int((next_rel - offset_frames) * period_ns)
        elapsed_s = elapsed_ns / 1e9
        last_rel = self.play_last_rel
        if elapsed_s >= play["seconds"] or (not play["loop"] and last_rel >= count - 1):
            logical_us = int(play["start_index"] * 1e6 / fps + play["offset_us"]
                             + elapsed_ns / 1000)
            last_index = ((play["start_index"] + last_rel) % count
                          if last_rel >= 0 else None)
            self.log.event("play_end", id=play["id"], sent=self.play_sent,
                           dropped=self.play_dropped, bytes=self.play_bytes,
                           elapsed_s=elapsed_s, max_late_us=self.play_max_late_us,
                           logical_us=logical_us, last_index=last_index,
                           last_rel=last_rel)
            self.send_event("play_done", id=play["id"], sent=self.play_sent,
                            dropped=self.play_dropped, bytes=self.play_bytes,
                            max_late_us=self.play_max_late_us,
                            logical_us=logical_us, last_index=last_index,
                            last_rel=last_rel)
            self.play = None
            self.play_done_sent = True

    def handle_stdin(self):
        try:
            data = os.read(0, 4096)
        except OSError:
            return
        if not data:
            return
        t = mono_ns()
        self.inbuf += data
        marker = None
        match = re.match(rb"^P[0-9]+[\r\n]+$", data)
        if match:
            marker = data.decode("ascii", "replace").strip()
        if self.args.log_stdin:
            self.log.event("stdin", hex=data.hex(), n=len(data))
        self.reply_buf += data
        while True:
            start = self.reply_buf.find(b"\x1b_G")
            if start < 0:
                self.reply_buf = self.reply_buf[-32:]
                break
            end = self.reply_buf.find(b"\x1b\\", start + 3)
            if end < 0:
                self.reply_buf = self.reply_buf[start:]
                break
            raw = self.reply_buf[start:end + 2]
            self.reply_buf = self.reply_buf[end + 2:]
            body = raw[3:-2]
            keys, _, payload = body.partition(b";")
            self.log.event("kgp_reply", t_ns=mono_ns(),
                           keys=keys.decode("ascii", "replace"),
                           payload=payload.decode("utf-8", "replace"),
                           raw=raw.hex())
        if self.echo:
            os.write(1, data)
            fields = {"t_read_ns": t, "t_write_ns": mono_ns(), "n": len(data)}
            if marker is not None:
                fields["marker"] = marker
                fields["hex"] = data.hex()
            self.log.event("echo", **fields)

    def cleanup(self):
        for image_id in list(self.owned):
            try:
                self.delete_image(image_id)
            except OSError:
                pass
        self.log.event("cleanup_done", owned=list(self.owned))

    def set_raw_stdin(self):
        if not self.args.read_stdin:
            return
        try:
            self.saved_term = termios.tcgetattr(0)
            tty.setraw(0)
            self.log.event("stdin_raw")
        except Exception as exc:
            self.log.event("stdin_raw_failed", error="%s: %s" % (type(exc).__name__, exc))

    def restore_stdin(self):
        if self.saved_term is not None:
            try:
                termios.tcsetattr(0, termios.TCSADRAIN, self.saved_term)
            except Exception:
                pass
            self.saved_term = None

    def run(self):
        if not self.connect():
            return 1
        self.set_raw_stdin()
        while not self.stopping:
            timeout = None
            if self.play is not None:
                timeout = max(0.0, (self.play_deadline - mono_ns()) / 1e9)
                timeout = min(timeout, 0.25)
            rlist = []
            if self.sock is not None:
                rlist.append(self.sock)
            if self.args.read_stdin:
                rlist.append(0)
            try:
                ready, _, _ = select.select(rlist, [], [], timeout)
            except InterruptedError:
                continue
            if self.sock is not None and self.sock in ready:
                try:
                    chunk = self.sock.recv(65536)
                except OSError:
                    chunk = b""
                if not chunk:
                    self.log.event("controller_disconnected")
                    break
                self.recv_buf += chunk
                while b"\n" in self.recv_buf:
                    line, self.recv_buf = self.recv_buf.split(b"\n", 1)
                    if not line.strip():
                        continue
                    try:
                        cmd = json.loads(line)
                    except ValueError:
                        self.log.event("bad_command", line=line[:200].decode("utf-8", "replace"))
                        continue
                    t0 = mono_ns()
                    try:
                        result = self.handle(cmd)
                    except Exception as exc:  # experiment host: report, keep running
                        result = {"ok": False, "error": "%s: %s" % (type(exc).__name__, exc)}
                        self.log.event("command_error", cmd=cmd.get("cmd"), error=result["error"])
                    result["t_ns"] = mono_ns()
                    result["cmd"] = cmd.get("cmd")
                    result["req"] = cmd.get("req")
                    result["handle_ns"] = result["t_ns"] - t0
                    self.send_event("ack", **result)
                    if self.quit_after_ack:
                        self.stopping = True
                        break
            if 0 in ready and self.args.read_stdin:
                self.handle_stdin()
            self.playback_tick()
        self.cleanup()
        self.restore_stdin()
        time.sleep(0.05)
        return 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--socket", required=True)
    ap.add_argument("--log", required=True)
    ap.add_argument("--id-base", type=int, default=0)
    ap.add_argument("--tmux", action="store_true")
    ap.add_argument("--read-stdin", action="store_true")
    ap.add_argument("--acks", action="store_true")
    ap.add_argument("--log-stdin", action="store_true")
    args = ap.parse_args()

    host = Host(args)

    def stop(signum, frame):
        host.log.event("signal", signum=signum)
        host.stopping = True

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    sys.exit(host.run())


if __name__ == "__main__":
    main()
