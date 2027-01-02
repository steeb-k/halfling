# niri patches

A small patch series on top of niri 26.12 (`release.nix`). halfling needs
them: only the patched niri is supported. The gestures, the swipe marks, remembered
window sizes, screenshot results and the session fades all depend on it.
`stock.nix` builds the unpatched release from its own source tag, as the base the
patches are applied to and for comparing behavior.

| Patch | Adds |
|---|---|
| `0001-ipc-features` | The `Features` IPC request: which additions are present |
| `0002-screenshot-clipboard-option` | `copy_to_clipboard` / `copy-to-clipboard=` on the screenshot actions |
| `0004-screenshot-result` | The `ScreenshotWithResult` IPC request: saved, not saved, canceled or failed |
| `0005-swipe-axis-split` | `gestures { swipes }`: four-finger swipes split by axis (overview, or the client); `window-fingers` |
| `0006-swipe-app-keys` | Per-app entries there: a sideways swipe types a key chord, is forwarded or does nothing |
| `0007-swipe-progress` | The `GestureEventStream` IPC request: how far such a swipe has come |
| `0008-swipe-lock` | No swipes while locked, except three fingers up or down running a command; `ignore-all` |
| `0009-swipe-lock-only` | `locked-only`: the section then leaves unlocked swipes as upstream |
| `0010-power-key-reload` | The power key inhibitor follows `disable-power-key-handling` on a config reload |
| `0011-key-repeat-focus` | A held key stops repeating when the keyboard focus moves to another surface, which is not told of it either |
| `0012-maximize-request-column` | `maximize-request-fills-column`: a window's maximize request toggles the column's full width, as `maximize-column` does |
| `0013-overview-search-guard` | `focus-on-type-in-overview` acts only in an overview the user opened, only while nothing has asked for the keyboard since, and not on a window that may be a prompt; navigating the overview does not count. The `OverviewSearchStream` IPC request says when it would act |
| `0014-resize-lone-height` | Dragging changes a tiled window's height only when it is stacked with others |
| `0015-session-fades` | The lock screen fades into the desktop, and a halfling session starts black and fades in once its background is there |
| `0016-window-memory` | `remember-window-sizes`: a window opens at the size, and floating at the position, that the user last gave one of its application; `ForgetWindowSizes` |

Each file starts with what it adds, why, what uses it and how to detect it.
There is no `0003`: niri 26.12 does what it did (`send_notification` /
`send-notification=` on the screenshot actions).

## Building

`nix build .#niri-halfling`; a NixOS configuration gets it with
`programs.halfling.enable = true`. `.#niri-stock` is the unpatched release, for comparison
only. The first build takes about 9 minutes and 5 GiB of memory. From
a source tree of the matching release:

```sh
for p in /path/to/nix/niri/patches/*.patch; do patch -p1 --fuzz=0 < "$p"; done
cargo build --release
```

## Moving to a new niri release

1. Unpack the new release and apply the patches in order with `--fuzz=0`.
2. Fix any rejects, and write the patch files again, keeping their opening text.
   halfling recognizes the message "the screenshot UI is already open" (`0004`).
3. Change `release.nix`, the source and vendor hashes in `stock.nix`, and the
   `niri-ipc` version in the root `Cargo.toml`.
4. `cargo test` in the patched tree, then `nix build .#niri-halfling`, which runs
   niri's tests.
5. Run halfling's checks, and try the screenshot items live: no copy, cancel,
   result. Then swipes: overview, keys into an app, a
   forwarded swipe, and swipes on the lock screen.
