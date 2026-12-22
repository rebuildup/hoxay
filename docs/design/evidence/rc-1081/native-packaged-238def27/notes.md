# Packaged GPUI native app leg @ 238def27 (macOS)

First launch verification of the actual shipping artifact —
`native-dist/hoxay.app` rebuilt at HEAD via `bun scripts/build/native.ts`
(debug profile; release-profile packaging remains an R5 item) — against
isolated herdr session `ht3natpkg` with isolated `XDG_STATE_HOME`.

## Startup (product's own `startup.*` marks, stderr JSON)

| mark | ms |
| --- | --- |
| app_init | 0 |
| window_open | 373 |
| bridge_hostStart | 939 |
| view_construct | 1105 |
| view_firstFrame | 1106 |
| bridge_ready | **1933** |

bridge_ready 1933 ms — well under the 5000 ms contract (debug build;
the shipping release build is faster still).

## Session guard (#1085) on the packaged artifact

- While the native app ran, it held
  `~/.config/herdr/sessions/ht3natpkg/locks/session-*.lock` — the
  socket-dir-rooted lock shared by all backends.
- A second launch of the **packaged Electron** app against the same
  session refused with exit 2:
  `another hoxay instance (pid 94449) already owns this herdr session`.
- After the native app exited (SIGTERM), the lock was released: a
  subsequent Electron launch acquired it and stayed alive. The lock
  *file* remains on disk by design; the flock is what is released.

## Notes

- Debug-profile bundle; `--release` packaging is part of the R5 freeze
  build, not re-verified here.
- RSS at ~20 s: ~111 MB (debug binary, includes debuginfo overhead).
