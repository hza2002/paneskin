# Optional grid transactions for tmux 3.8

A tmux pane can shrink between the cursor move and the cursor return in a synchronized update. The intermediate cursor position can change which application rows tmux retains. A complete edit queued before a resize can also arrive too late and overwrite the new prompt.

This development patch lets the **server** validate a whole edit before the first cursor move. PaneSkin detects it on the existing read-only route check. The installer leaves tmux and its configuration alone. Unpatched servers keep the existing cursor checkpoints and the resize limitation above.

## Build and verify

Use a disposable, clean tmux source tree at tag `3.8`, commit `7f2a35ad3321f9ba57a1062ca73b1f3ff26aca53`, with the upstream build prerequisites and utf8proc. From the PaneSkin checkout, set `TMUX_SRC` to that source directory. No installation or running server is required.

```sh
patch="$PWD/contrib/tmux/grid-transaction.patch"
(
    set -eu
    cd "$TMUX_SRC"
    git apply --check --whitespace=error-all "$patch"
    git apply --whitespace=error-all "$patch"
    sh autogen.sh
    ./configure --enable-utf8proc
    make
) && python3 tests/tmux_grid_transaction.py --tmux "$TMUX_SRC/tmux"
```

The test starts its own server and sleeping child. It compares the grid, cursor, styles and follow-up printing with an uninterrupted edit or a no-edit control. It checks all cuts of a small edit, a long pause, a round trip to the original dimensions, rows retained after a deep shrink, changed widths, inherited character sets, copy mode, stale requests and the size limit. Its test-only cursor query never enters a user session.

For the [PaneSkin integration checks](../../tests/README.md#current-pane-theme-checks), supply the same binary via `--tmux`. Run `tests/tmux_region_recovery.py` and `tests/tmux_badge_restore.py` with both patched and unpatched servers. Compare title and badge restoration, redraw and application input. The protocol test above requires a patched server.

## Contract

The server advertises `#{pane_grid_transaction}` as `1.<epoch>`. The nonzero unsigned 32-bit epoch starts at one per pane and advances on a dimension or `codepoint-widths` change. Zero retires the capability on exhaustion. The initial observation binds the server, pane, tty and protocol for the session. If a later check fails, protected edits cannot fall back to raw writes. An unseen change invalidates old cell observations even if the dimensions match again.

Version 1 uses one private CSI per contiguous set of grid edits. Decimal fields use canonical unsigned notation. Coordinates are zero-based. Length counts decoded bytes. Spaces outside the payload below separate symbols.

```text
ESC [ =1;pane;epoch;columns;rows;x;y;length+payload g
```

Encode each byte as its high then low nibble, adding 0x20 to each. All payload bytes are CSI intermediates. A long suspension leaves an incomplete edit pending. Use `g` to draw and `r` to restore. Only the final byte can commit. Cancel an open edit with a private `~`, completing the CSI introducer first if necessary. Leave a complete request intact. The server sends no reply.

At dispatch the pane, epoch, dimensions and application cursor must match. Require the base alternate screen, ordinary addressing, full scrolling region, wrapping enabled and no open synchronized update. A pane mode rejects drawing. Restoration can reach the base screen while copy mode displays a separate view. The receiver checks printable text, cursor addressing, SGR, erase, repeat and balanced synchronized updates before invoking the native parser. Each update must end at the original cursor. Combining marks must follow a glyph in that edit. The sender remains responsible for the verified character set, safe regions and backups.

The 1 MiB transaction limit includes the header, encoded body and adjacent image commands. Each write is at most 16 KiB. An image transfer before an edit and a deletion after it remain independently deliverable. Application bytes, image content and animation selections stay outside the edit. Submission alone cannot prove display or cleanup.

## Rollback

Start a new session with an unpatched server. Changing the client executable leaves a running server's parser unchanged. No cache, configuration or theme migration is involved.
