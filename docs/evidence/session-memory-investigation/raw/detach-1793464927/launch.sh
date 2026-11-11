#!/bin/sh
"/Users/ghot/.local/bin/tmux" -L "paneskin_mem_detach_1793464927_44867" -f "/tmp/paneskin-session-memory/runs/detach-1793464927/tmux.conf" attach-session -t main
while [ ! -f "/tmp/paneskin-session-memory/runs/detach-1793464927/reattach" ]; do sleep 0.2; done
rm -f "/tmp/paneskin-session-memory/runs/detach-1793464927/reattach"
exec "/Users/ghot/.local/bin/tmux" -L "paneskin_mem_detach_1793464927_44867" -f "/tmp/paneskin-session-memory/runs/detach-1793464927/tmux.conf" attach-session -t main
