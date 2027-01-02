# Packaging halfling

What a package has to install, what has to be running, and how to try halfling
without changing the login or lock setup you already have. NixOS users do not
need this: see `nixos/README.md`.

`arch/halfling/` builds halfling for Arch Linux. `arch/niri-halfling/` builds
niri with halfling's patches, in place of Arch's `niri`; `arch/halfling/` depends on it
by name, so pacman replaces an installed `niri`. Only the patched niri is supported.

```sh
cd packaging/arch/niri-halfling
makepkg -si
cd ../halfling
makepkg -si
```

Building niri takes about 9 minutes and 5 GiB of memory, more on a slower machine.

halfling is written for niri 26.12.

## Files

`@bindir@`, `@datadir@`, `@libexecdir@`, `@niri@` and `@agreety@` in the files of
`data/` are to be filled in.

| From | To (Arch) | Notes |
|---|---|---|
| `target/release/halfling`, `halflingctl`, `halfling-settings`, `halfling-terminal`, `halfling-lock`, `halfling-lockd`, `halfling-greeter`, `halfling-greeter-auth` | `/usr/bin/` | none is setuid |
| `data/halfling-session`, `data/halfling-greeter-session` | `/usr/bin/` | scripts |
| `data/halfling.desktop` | `/usr/share/wayland-sessions/` | the "halfling" login session |
| `data/halfling.service`, `halfling-lockd.service`, `halfling-terminal.service` | `/usr/lib/systemd/user/` | |
| `halfling-polkit-agent.service` (in `arch/halfling/`) | `/usr/lib/systemd/user/` | polkit-gnome's agent |
| `session-only.conf` (in `arch/halfling/`) | `/usr/lib/systemd/user/<unit>.service.d/10-session-only.conf` | for the shell, the lock daemon and the agent |
| links to `halfling.service` and `halfling-polkit-agent.service` | `/usr/lib/systemd/user/graphical-session.target.wants/` | the shell's unit brings the lock daemon |
| `data/pam/halfling-lock`, `halfling-lock-fingerprint`, `halfling-lock-face` | `/etc/pam.d/` | the lock screen |
| `data/pam/halfling-greeter-fingerprint`, `halfling-greeter-face` | `/etc/pam.d/` | used by the login screen only |
| `data/pam/greetd.example` | `/usr/share/doc/halfling/` | **never** installed over `/etc/pam.d/greetd` |
| `crates/halfling-greeter/src/greeter.kdl` | `/usr/share/halfling/` | the login screen's niri config |
| `data/halfling-greeter-recover` | `/usr/lib/halfling/` | run as root by the unit below |
| `target/release/halfling-login-helper` | `/usr/lib/halfling/` | run as root by `pkexec` from the settings application; not for anybody's PATH |
| (made by the helper) | `/var/lib/halfling/config.toml` | login screen settings changed in the settings application; read after `/etc/halfling/config.toml`, so it wins; leave it out of the package |
| `data/polkit/org.halfling.settings.login.policy` | `/usr/share/polkit-1/actions/` | names the helper by its path, so `@libexecdir@` is filled in |
| `target/release/halfling-shell-helper`, `data/polkit/org.halfling.settings.shell.policy` | `/usr/lib/halfling/`, `/usr/share/polkit-1/actions/` | the "Use fish" button: changes the login shell of the person who runs it, after their own password; `@libexecdir@` is filled in |
| `data/fish/halfling.fish`, `data/starship.toml` | `/usr/share/fish/vendor_conf.d/`, `/usr/share/halfling/` | the prompt for fish, and the prompt file it uses until halfling has written the person's own; `@datadir@` is filled in |
| `data/halfling-greeter-recover.service`, `.path` | `/usr/lib/systemd/system/` | installed, not enabled |
| `data/icons/hicolor/` | `/usr/share/icons/hicolor/` | the application icon: scalable, 16 px and symbolic |
| `data/logo/*.svg` | `/usr/share/halfling/logo/` | the logo files |
| `data/dev.halfling.Settings.desktop` | `/usr/share/applications/` | |
| made by `target/release/halfling-plymouth-theme` | `/usr/share/plymouth/themes/halfling/`, `halfling-light/` | the boot splash; the program itself is not installed |
| `packaging/README.md` | `/usr/share/doc/halfling/` | this file |
| `LICENSE` | `/usr/share/licenses/halfling/` | |

On a first install (not an upgrade) the Arch package's `halfling.install` makes fish the
login shell of accounts with uid 1000 to 60000 whose shell is bash; it prints each one, and
`chsh -s /bin/bash` changes back. Other accounts, root and system accounts are left alone.
Settings, Terminal has "Use fish" for everybody else. fish does not read `/etc/profile`, so
`halfling-session` reads it itself when the login shell is fish; greetd's own `sh` does
too. A plain fish login on a console or over SSH lacks what `/etc/profile.d` sets, for
instance Flatpak's `XDG_DATA_DIRS` (its package ships a `.sh` and a `.csh` file, none for
fish; the systemd user manager gets it from an environment generator).

niri's configuration is not installed: halfling writes it into the user's
`~/.config/niri` when the session starts.

The `session-only.conf` drop-in and the links are there so that installing the
package changes nothing in other sessions: `halfling-session` sets
`HALFLING_SESSION`, and the units ask for it. A distribution that wants the units
in every niri session can leave the drop-ins out.

The Arch package uses the stock `wf-recorder`. halfling then records
the pointer always and uses more CPU on a still screen; `nix/wf-recorder.patch`
removes both limits.

## Boot splash

The package installs a Plymouth theme, `halfling` (dark) and `halfling-light`, in
amber. It does not depend on Plymouth and does not switch it on: that changes how
the computer starts, and where an encrypted disk's passphrase is typed. To make the
theme for another accent:

```sh
halfling-plymouth-theme theme --accent blue --variant dark --name halfling \
  --out /usr/share/plymouth/themes/halfling
```

(the program is built with `cargo build --release -p halfling-plymouth`).

To turn it on, with `plymouth` installed:

1. Add `plymouth` to `HOOKS` in `/etc/mkinitcpio.conf`, after `udev` or `systemd` and
   before `encrypt` or `sd-encrypt`. Add your GPU's module (`i915`, `xe`, `amdgpu`,
   `nouveau`) to `MODULES`, so that the splash is up before the passphrase is asked.
2. In `/etc/plymouth/plymouthd.conf`, under `[Daemon]`, add `DeviceScale=1`.
   Without it the theme is the right size on a dense screen, but soft.
3. Add `quiet splash` to the kernel command line in your boot loader.
4. `sudo plymouth-set-default-theme -R halfling` (rebuilds the initramfs).

With an encrypted disk: keep a way to start without the splash. Adding
`plymouth.enable=0` to the kernel command line at the boot menu does that; Escape
shows the boot messages. Try it once with the passphrase at hand. For the keyboard
layout, Plymouth takes `XKBLAYOUT` from `/etc/vconsole.conf` and falls back to US:
check that it is set, or add `plymouth.use-legacy-input` to the kernel command line,
which reads the passphrase from the console with its `KEYMAP`.

To turn it off, take `plymouth` out of `HOOKS`, `splash` off the kernel command
line, and rebuild the initramfs (`mkinitcpio -P`).

## What has to be running

| Service | For | Without it |
|---|---|---|
| systemd with logind, and a user manager | everything | halfling does not work |
| `halfling-lockd.service` (user) | locking before sleep and on `loginctl lock-session` | the session can suspend unlocked |
| PipeWire with `pipewire-pulse` (or PulseAudio) | volume, recording sound | no volume control |
| NetworkManager | the Network page and status | unavailable |
| UPower | battery, lid | unavailable |
| power-profiles-daemon (or a program that provides its interface) | power mode | unavailable |
| BlueZ (`bluetooth.service`) | Bluetooth | unavailable |
| fprintd | fingerprint | password only |

Do not run a second notification server (mako, dunst, swaync) in the same
session: halfling is one.

## Locking

`halfling-lockd` holds a logind delay inhibitor. Before the machine sleeps, and
on `loginctl lock-session`, it starts `halfling-lock` in a unit of its own, and
lets sleep go when the compositor has confirmed the lock. After 4.5 s (with
logind's default `InhibitDelayMaxSec` of 5 s) it lets go without one and writes
an error to the journal. It also starts a new locker when one dies with the
session locked. It cannot unlock. The screen is always locked before the machine
sleeps.

`halfling.service` wants it, so it runs wherever the shell was started. To run it
without the shell: `systemctl --user enable halfling-lockd`.

**If the lock screen is stuck**, switch to a console (Ctrl+Alt+F3), log in and
run `pkill -USR1 -x halfling-lock` (or with `sudo` for another account).

## Trying it without replacing anything

1. Install the package. Do not touch greetd or your lock setup.
2. Log out and choose the "halfling" session at your login screen.

halfling does not overwrite a niri config you wrote. In an account that has one,
niri starts with it, and whatever it starts (another bar, another notification
server) starts too. The simplest way round that is a **second user account** for
the trial: it has no config yet, so halfling writes one.

```sh
sudo useradd -m -s /bin/bash halftry
sudo passwd halftry
```

In your own account instead: `halflingctl niri adopt` moves your `config.kdl`
aside to `config.kdl.pre-halfling`, **for every niri session**, until you move it
back. halfling also writes the desktop's color scheme, accent color and GTK 3 theme
(`org.gnome.desktop.interface`), which your other sessions read.

## The login screen

This replaces what you log in with. Keep a console logged in while you try it,
and keep copies of both files:

```sh
sudo cp -a /etc/greetd/config.toml /etc/greetd/config.toml.before
sudo cp -a /etc/pam.d/greetd /etc/pam.d/greetd.before
sudo install -m644 /usr/share/doc/halfling/greetd.example /etc/pam.d/greetd
sudo install -d -m700 -o greeter -g greeter /var/lib/halfling-greeter
echo 'd /run/halfling-greeter 0755 greeter greeter' | sudo tee /etc/tmpfiles.d/halfling-greeter.conf
sudo systemd-tmpfiles --create /etc/tmpfiles.d/halfling-greeter.conf
sudo systemctl enable --now halfling-greeter-recover.path
```

Logging in takes the password; a fingerprint or face only unlocks the lock screen.
In `/etc/greetd/config.toml`, set `command =
"halfling-greeter-session"` under `[default_session]`, and restart greetd from
the console (this ends the graphical session).

For each person's accent color on the login screen, per user (the wallpaper there
is halfling's own, and the folder holds nothing else):

```sh
sudo install -d -m 0755 /var/cache/halfling-wallpaper
sudo install -d -o "$USER" -g greeter -m 2750 "/var/cache/halfling-wallpaper/$USER"
```

The way back:

```sh
sudo cp -a /etc/greetd/config.toml.before /etc/greetd/config.toml
sudo cp -a /etc/pam.d/greetd.before /etc/pam.d/greetd
sudo systemctl disable --now halfling-greeter-recover.path
sudo systemctl restart greetd
```

## Removing everything

First the login screen, if you set it up (above). Then:

```sh
sudo pacman -R halfling
sudo rm -rf /var/lib/halfling-greeter /var/cache/halfling-wallpaper /etc/tmpfiles.d/halfling-greeter.conf
```

Not `-Rs` or `-Rns`: these also remove every dependency that nothing else asks for,
and that can be your niri. `pacman -Qdt` lists what nothing needs any more; take out
by hand what came with halfling.

`pacman` keeps a PAM file you changed as `/etc/pam.d/halfling-*.pacsave`. In each
account that used halfling:

```sh
rm -rf ~/.config/halfling ~/.local/state/halfling ~/.cache/halfling
```

With an accent color other than amber, halfling also writes the application icon in that
color for the account, and removes it again when the accent is set back:

```sh
rm -f ~/.local/share/icons/hicolor/{scalable,16x16}/apps/dev.halfling.Halfling.svg
```

halfling's niri files are `~/.config/niri/config.kdl` (only if its first line
says halfling wrote it), `~/.config/niri/halfling/` and
`~/.config/niri/user.kdl`. If you used `adopt`, move
`config.kdl.pre-halfling` back to `config.kdl`. The remembered window sizes are in
`~/.local/state/niri/`. To undo the color settings:

```sh
gsettings reset org.gnome.desktop.interface color-scheme
gsettings reset org.gnome.desktop.interface accent-color
gsettings reset org.gnome.desktop.interface gtk-theme
```

A trial account goes with `sudo userdel -r halftry`.
