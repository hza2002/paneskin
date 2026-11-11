# Visual evidence status

No screenshots were captured. This is a measurement gap, not a successful
visual acceptance.

## What was tried

```text
screencapture -x -o -l <test-window-id> ...  -> could not create image from window
screencapture -x ...                         -> could not create image from display
screencapture -x -R <test-window-rect> ...   -> could not create image from rect
```

The process lacks macOS Screen Recording permission. The test window was
present in `CGWindowList` with a valid window id, but its contents could not be
read. No user screen content was captured.

## Window state

- The dedicated Ghostty test window was activated with
  `NSRunningApplication(processIdentifier:).activate(options: [.activateAllWindows])`
  for the clean single-session runs; `window_order.front=true` in those
  snapshots.
- Some 10-session runs were tiled side by side with the user's window and
  reported `front=false`; IOAccelerator stayed allocated and no occlusion
  teardown occurred, but this is not pixel evidence.
- When the window was occluded or the screen locked, macOS released its
  drawable/IOSurface and IOAccelerator (example: footprint 146 MiB -> 71 MiB,
  IOAccelerator 56.5 MiB -> 4.0 MiB; and at the 23:22:49 lock, 216.5 MiB ->
  65.8 MiB). Those points were excluded from image-release conclusions.

## Manual visual checklist for a follow-up

1. Unlock the screen and grant Screen Recording to the terminal application
   that runs `screencapture` (System Settings -> Privacy & Security -> Screen
   Recording). Do not change any other terminal/tmux configuration.
2. Launch a dedicated Ghostty test window and a dedicated tmux server as in
   `../README.md`. Do not use a user pane.
3. Capture only the test window:
   `scripts/winlist` -> window id; `screencapture -x -o -l <id> shot.png`.
4. Check static, intro first/last frames, idle loop, wordmark readability,
   code-condensation pattern, hide/restore, and 1/2/4 visible panes.
5. Compare 924 and 1848 source tiers at the same placement; record the actual
   cell rect and backing scale with the image.
6. Record the terminal version, tmux version, display scale and whether the
   window was frontmost. A screenshot alone is not a memory measurement.
