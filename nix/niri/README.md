# niri patches

A small patch series on top of the niri release that this flake's nixpkgs pins
(26.04). halfling also runs on niri without it.

| Patch | Adds |
|---|---|
| `0001-ipc-features` | The `Features` IPC request: which additions are present |
| `0002-screenshot-clipboard-option` | `copy_to_clipboard` / `copy-to-clipboard=` on the screenshot actions |
| `0003-screenshot-notification-option` | `show_notification` / `show-notification=` on the screenshot actions |
| `0004-screenshot-result` | The `ScreenshotWithResult` IPC request: saved, not saved, canceled or failed |
| `0005-swipe-axis-split` | `gestures { swipes }`: four-finger swipes split by axis (overview, or the client); `window-fingers` |
| `0006-swipe-app-keys` | Per-app entries there: a sideways swipe types a key chord, is forwarded or does nothing |
| `0007-swipe-progress` | The `GestureEventStream` IPC request: how far such a swipe has come |
| `0008-swipe-lock` | No swipes while locked, except three fingers up or down running a command; `ignore-all` |
| `0009-swipe-lock-only` | `locked-only`: the section then leaves unlocked swipes as upstream |
| `0010-power-key-reload` | The power key inhibitor follows `disable-power-key-handling` on a config reload |

Each file starts with what it adds, why, what uses it and how to detect it.

## Building

`nix build .#niri-halfling`, or `programs.halfling.niri.patched = true` in a
NixOS configuration. From a source tree of the matching release:

```sh
for p in /path/to/nix/niri/patches/*.patch; do patch -p1 --fuzz=0 < "$p"; done
cargo build --release
```

## Moving to a new niri release

1. Unpack the new release and apply the patches in order with `--fuzz=0`.
2. Fix any rejects, and write the patch files again, keeping their opening text.
   halfling recognizes the message "the screenshot UI is already open" (`0004`).
3. `cargo test -p niri-config -p niri-ipc` in the patched tree, then
   `nix build .#niri-halfling`, which runs niri's tests.
4. Run halfling's checks, and try the four screenshot items live: no copy, no
   notification, cancel, result. Then swipes: overview, keys into an app, a
   forwarded swipe, and swipes on the lock screen.
