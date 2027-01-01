# Notes for a coding session

halfling is a desktop environment for niri, in Rust with GTK4 and libadwaita (relm4). It has its own panel,
launcher, settings app, lock screen, login screen, dropdown terminal and boot splash, and it writes niri's
configuration. License: GPL-3.0-or-later.

## Ask the owner first

These are not in the repository on purpose. Ask before you need them:

- The address of the main repository and how this machine pushes to it.
- The address and public key of the binary cache.
- `docs/` exists only on the owner's build machine (briefs, results, open issues, dependency list). A fresh clone
  does not have it. Never `git add` anything under `docs/` or `halfling-logo/`.

## Repositories, CI and releases

- **The main repository is the owner's Forgejo.** GitHub (`steeb-k/halfling`) is a push mirror that Forgejo
  overwrites. Never push to GitHub: anything pushed there is lost at the next sync. A clone made from GitHub has
  GitHub as `origin`; change that before pushing.
- **CI is manual.** `.forgejo/workflows/build.yml` runs only when started ("Run workflow" on the Actions page, or
  the workflow dispatch API). It runs `nix flake check`, builds the packages and the test VM's system, and on
  success moves the branch `stable` to that commit. Pushes to `main` build nothing. Batch commits, then ask the
  owner before starting a build.
- **`stable` is what installed machines follow**, through the channel described in `packaging/nixos/README.md`.
  A change reaches them only after a build has passed.
- The runner serves its Nix store as a binary cache. Packages are built with the nixpkgs in `flake.lock`
  whatever the installing machine uses (`nix/pinned.nix`, `nix/packages.nix`), so cached builds fit. The check
  `no-flake` fails if `default.nix` and the flake stop producing the same builds. Do not break that.
- The runner is slow. Tests must not depend on something finishing within a few seconds under load; two such
  tests failed there and were fixed by making threads of one program take turns (`edit.rs`, `install.rs`).

## Commits

- One short, vague line ("Fix lock screen", "Packaging"). No body, no attribution or co-author lines.
- Author: the repository's configured GitHub no-reply address. Never a personal email address.
- American English in code, comments, UI text and documentation.
- Never open or comment on an issue, pull request or discussion in any upstream project. Work around the problem
  or carry a patch.

## Layout

- `crates/halfling`: the shell (panel, launcher, quick settings, clock panel, notifications, swipe marks).
- `crates/halfling-settings`, `-lock`, `-lockd`, `-greeter`, `-greeter-auth`, `-terminal`, `halflingctl`: the
  other programs.
- `crates/halfling-config` (config file and edits), `-niri` (writes niri's files, reads its IPC), `-services`,
  `-ipc`, `-auth`, `-lockinfo`, `-screen` (wallpaper, backdrops), `-plymouth` (splash frames): libraries.
- `nix/module.nix`: the NixOS module (`programs.halfling.*`). `nix/niri/patches/`: our niri patch series,
  applied with `--fuzz=0` to the niri release named in `nix/niri/release.nix`. `nix/plymouth/`: the boot splash.
- `nixos/default.nix`, `default.nix`: entry points without flakes. `flake.nix`: development, CI and the VM.
- `packaging/nixos/README.md`: the install guide. `packaging/arch/`: PKGBUILDs, pinned to a commit that built.
- `hosts/vm/`: the test VM's system. Keep `hosts/vm/modules/vm-guest.nix` working.

## Building and testing

```sh
nix develop -c cargo test -j 8 --workspace
nix develop -c cargo clippy -j 8 --workspace --all-targets -- -D warnings
nix develop -c cargo fmt --check
nix build --cores 8 --max-jobs 1 .#checks.x86_64-linux.module-bare   # and the other checks in flake.nix
```

All three cargo commands and the flake checks must pass before a push. Format Nix files with the pinned
formatter: `nix run --inputs-from . nixpkgs#nixfmt -- <files>`.

After a change to the packaging pins or a batch that built, move `_commit` in both PKGBUILDs to the commit that
`stable` points at.

## Decisions that stand

- Only our patched niri is supported. Compatibility with stock niri is not a goal.
- GNOME look, IBM Plex fonts (do not trim the font package), dark by default, accessibility on.
- The accent color is the user's; the default is amber `#F5A524`. The logo follows the accent. Do not edit or
  redraw the logo artwork.
- Touchpad first: 3 fingers for windows and the shell, 4 fingers up/down for the overview, 4 fingers sideways for
  per-app gestures.
- Key binds: nothing global without Mod except Print and XF86 keys. Never bind `Ctrl+Shift+R` or
  `Ctrl+Shift+4`. Every monitor bind uses `Alt`. The dropdown terminal is `Mod+Ctrl+grave`.
- Notification history stays in memory only. Nothing ever pastes by itself.
- The login screen takes a password by default; fingerprint and face there are opt-in. Fingerprint (fprintd) and
  face (Gaze) on the lock screen have to work well.
- No new flake inputs. Tools behind built-in features are required dependencies of the packages.
- Small visual choices: decide, then say what you chose. Ask about key binds, feature scope, security trade-offs
  and anything that changes the machine you are running on.
- If a request can be read two ways, say so before giving the owner steps to carry out.

## Where things run

- On the owner's daily machine, halfling is only built and tested with `cargo`; nothing of it is run or
  installed there, and its system is not changed.
- A NixOS virtual machine and a NixOS test laptop run it. The test laptop follows `stable` and may be broken
  and reinstalled.
- Not yet tried on real hardware, or only briefly: suspend and lid, two displays, fingerprint and face unlock
  with the unlock fade, Bluetooth audio, the boot splash on an encrypted disk.

## Open questions for the owner

- Should "Use the computer's layout" be the default keyboard setting for new users? (Today a new user starts
  on `us` whatever the computer uses.)
- Should Suspend on the login screen ask first, as it does on the lock screen?
- Should the terminal default to a higher opacity in the light style?
- Should media cover art be downloaded from web addresses that players give? It is off.
- Ideas not built: low battery warning, a notice when the config file is broken, night light, mounting USB
  drives, a keyboard layout indicator, finer brightness steps at the low end, calendar events from a server.
