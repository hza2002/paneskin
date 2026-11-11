#!/bin/sh
exec '/Users/ghot/repo/own/agent-bloom/.venv/bin/python' '-I' '-u' '/tmp/paneskin-session-memory/scripts/kgp_host.py' '--socket' '/tmp/paneskin-session-memory/runs/direct-1793463024/control.sock' '--log' '/tmp/paneskin-session-memory/runs/direct-1793463024/host-direct.jsonl' '--id-base' '8100000' '--read-stdin' '--acks'
