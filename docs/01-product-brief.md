# Product brief

## Problem

Agent TUIs such as Claude Code and Codex own the terminal screen, cursor,
alternate screen and input. There is no safe, reusable way to add visual
identity or gentle motion around them without forking the TUI or corrupting its
display. Existing tools either own the whole application, replace the screen, or
provide raw image protocols without safe-region and lifecycle management.

## Product

PaneSkin is a display/theme layer outside an existing TUI:

- proxies the application PTY;
- replaces adapter-identified application icons/text with user/theme content;
- reuses supported original content through the same target-binding interface;
- independently finds stable decorative space, or leaves that region untouched;
- paints multiple image layers there;
- keeps input, cursor, selection, prompts, status and errors out of scope;
- fails open: a theme failure never breaks the application.

## Audience

Primary: developers using Claude Code or Codex in Ghostty + tmux on macOS.
Future: other CLI/TUI applications through dedicated adapters using the same core.
Not promised: every TUI, terminal or remote link.

## Goals

- Safe coexistence with the wrapped TUI.
- Independent decorative layers with layout priorities.
- High quality and high frame rate where the terminal supports it.
- Prebuilt playback with no runtime theme rendering or PNG encoding.
- Bounded memory and explicit capability/remote degradation.
- Declarative external themes with optional build-time rendering.
- A core reusable beyond agent tools.

## Non-goals

- Replacing the wrapped application's UI or input.
- Unscoped global text/component replacement; explicit adapter targets are supported (D49).
- A TUI framework, terminal emulator, multiplexer or video codec.
- Guaranteed high frame rate on every terminal, display or remote link.
- Every terminal protocol in V1.

## V1

- Claude Code CLI and Codex CLI adapters only; no generic blank-space fallback.
- Ghostty + tmux locally; SSH automatic downgrade with notice.
- Multi-placement independent layers.
- Static component, one-time intro, idle animation.
- 60/120fps capability range; 120 is the practical ceiling on a 120Hz display.
- Rust runtime; Python prebuild.
- New repository; working name PaneSkin.

## Success

A user can wrap a TUI, see theme art in safe space, resize and use the
application normally, and never lose input or content because of the theme. A
warm cache plays without per-frame theme work. A missing capability produces a
clear fallback/notice, not silent corruption.
