#!/bin/sh
"/Users/ghot/.local/bin/tmux" -L "paneskin_mem_detach_1793498582_9762" -f "/tmp/paneskin-followup/runs/detach-1793498582/tmux.conf" attach-session -t main
while [ ! -f "/tmp/paneskin-followup/runs/detach-1793498582/reattach" ]; do sleep 0.2; done
rm -f "/tmp/paneskin-followup/runs/detach-1793498582/reattach"
exec "/Users/ghot/.local/bin/tmux" -L "paneskin_mem_detach_1793498582_9762" -f "/tmp/paneskin-followup/runs/detach-1793498582/tmux.conf" attach-session -t main
