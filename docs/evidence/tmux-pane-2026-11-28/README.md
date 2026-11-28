# Huawei image placement and reply routing in tmux

Two disposable tmux servers and a new Ghostty process were used for the placement
and input tests. Both servers used the binary matching the running user server,
`3.8-fork+6757fa17f111`, with truecolor and `allow-passthrough all`.
No application or terminal settings in the user's server were changed.

## Placement

The private right-hand pane uploaded the existing Huawei dark-full static PNG
via tmux passthrough. The virtual placement requested 52 columns and 21 rows.
The isolated test chose image ID 66051 and suppressed replies. Each row printed
Kitty Unicode placeholders in the pane's own grid with RGB (1, 2, 3) encoding
the test ID. The file below is cropped from the Ghostty window capture.

![Huawei image inside the right-hand pane](huawei-in-pane.png)

For a 3840 × 2160 full-window capture, the red-minus-green threshold (>160)
count was zero before placement, 217092 after placement, zero in a different
window of the same tmux session, and 217092 on return. The bounding rectangle
was (2037,161) to (2803,730) exclusive in both visible samples. This measures
one static image in a private terminal. There was no running agent underneath.

## Reply ownership

In a separate experiment both split panes read their own raw PTY input. The
inactive requester sent a passthrough KGP query tagged with ID 720031 while
the other pane was active. Only the other pane received the tagged reply.
Checking which pane is active once during startup cannot prevent this routing.
The same protocol's query and cursor checks had passed in a single-pane
private server, which does not exercise this case.

Suppressing replies avoids this input path but does not allocate a confirmed
private image ID. The fixed ID used above was confined to a disposable Ghostty
process. Collision-free ownership and clean reconnect to a new client have not
been established for a shared terminal. Normal tmux launches therefore retain
the transparent fallback.
