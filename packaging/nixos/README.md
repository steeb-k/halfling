# halfling on NixOS

Tested on NixOS 26.11, in a virtual machine only. Suspend and wake have not been
tested on real hardware yet, so save your work first.

## Install

1. Your user has to be in the `networkmanager` group. In
   `/etc/nixos/configuration.nix`:

   ```nix
   users.users.<you>.extraGroups = [ "networkmanager" "wheel" ];
   ```

2. Add halfling as a channel, and fetch it:

   ```sh
   sudo nix-channel --add https://github.com/steeb-k/halfling/archive/stable.tar.gz halfling
   sudo nix-channel --update
   ```

   (All channels at once: naming only `halfling` fails on some systems.)

   `stable` is the newest commit that has been built and checked.

3. In `/etc/nixos/configuration.nix`, load it and turn it on:

   ```nix
   imports = [
     ./hardware-configuration.nix
     <halfling/nixos>
   ];

   programs.halfling.enable = true;
   ```

   Then build it for the next boot, and restart:

   ```sh
   sudo nixos-rebuild boot
   reboot
   ```

   Without a binary cache (see "Prebuilt binaries"), halfling is built from
   source, and so is niri, with halfling's patches: the first time is slow (niri
   alone takes about 9 minutes and 5 GiB of memory, more on a slower machine).

4. At your usual login screen, choose the **halfling** session.

That one option also brings niri, a lock screen, a terminal and a file manager, and
turns on PipeWire, NetworkManager, UPower, power-profiles-daemon and Bluetooth. A
`~/.config/niri/config.kdl` you already have is not overwritten.

## Then, one at a time

Add the line to `configuration.nix` with `= true;`, and rebuild.

| Option | |
|---|---|
| `programs.halfling.biometrics.fingerprint.enable` | the fingerprint reader; NixOS offers it for `sudo` and login too |
| `programs.halfling.greeter.enable` | halfling's login screen, in place of yours; do this last, and turn GDM (or SDDM, LightDM) off |
| `programs.halfling.plymouth.enable` | the boot splash; see below |

niri is always built with halfling's patches, which the touchpad gestures and some
screen capture options need. Only the patched niri is supported.

The login screen's settings can be changed in the settings application, after it
asks for an administrator. They are kept in `/var/lib/halfling/config.toml`, which is
read after `/etc/halfling/config.toml` and so wins over `programs.halfling.settings`.

The Wi-Fi hotspot works without setup. For the devices that join it, the firewall
lets in DHCP (UDP 67) and DNS (UDP and TCP 53) on Wi-Fi interfaces, those named
`wl…`; NetworkManager brings its own dnsmasq and does the forwarding. To close
those ports, set `programs.halfling.hotspot.enable = false;`. To open them on
other interfaces, list them in `programs.halfling.hotspot.interfaces`.

What logind does with the power button and lid when the shell is not running is set
with `programs.halfling.logindFallback`; the screen is locked before a suspend in
either case.

## Fonts

IBM Plex is the default sans, monospace and serif font of the system. The icons of
shell prompts such as starship's come from the Nerd Fonts symbols font, which is
installed beside it, and in the dropdown terminal the arrows and round ends that join
their segments come from Adwaita Mono, which is too; text stays in IBM Plex Mono.
With Flatpak turned on, the system's fonts are also mounted at `/usr/share/fonts`, which is where
Flatpak programs look for them; `programs.halfling.fonts.flatpak = false;` leaves that
out. Both take a rebuild of the system to show.

## Files, drives, terminal and accessibility

Folders open in Files (Nautilus), and programs that ask for a terminal get kitty, with
`wl-copy` and `wl-paste` installed for programs in it that use the clipboard. Files
also gets trash, network places and USB drives (gvfs and udisks2 are turned on), and the
accessibility bus is on, so screen readers work. Each is a default, so
`services.gvfs.enable = false;` and the like turn it off.

The terminals (kitty and halfling's dropdown) start fish, with starship as its prompt in
halfling's colors. fish and starship are installed with the module, and a fish or
starship setup of your own in `~/.config` takes precedence.

fish is also the login shell of the users your configuration declares
(`users.defaultUserShell`, as a default that yours overrides). A user with a `shell` of
their own keeps it, and root keeps bash, so that a broken fish cannot lock you out of
the rescue shell. To keep bash for everybody: `programs.halfling.fish.loginShell =
false;`. The session does not depend on the login shell: greetd starts it through
`/bin/sh`, which reads `/etc/profile`.

## Boot splash

halfling's logo, with the slide of the H moving, while the computer starts and shuts
down, and the passphrase prompt for an encrypted disk in the same look. It is off
until you ask for it.

**New, and proven in virtual machines only so far.** On one laptop the start stopped
for good at "Hold until boot process finishes up", before the login screen. One cause
is found and fixed: GDM left enabled next to halfling's login screen. Update halfling
before you turn the splash on, keep only one login screen enabled, and know the ways
past a start that hangs: choose the previous generation in the boot menu, or press
`e` there and add `plymouth.enable=0` to the line.

One line, next to `programs.halfling.enable`:

```nix
programs.halfling.plymouth.enable = true;
```

Then `sudo nixos-rebuild boot` and restart.
`programs.halfling.plymouth.variant = "light";` gives a near white background. The
color is amber, or `appearance.accent` in `programs.halfling.settings` if you set
one there; the color you choose in Settings is your own, and the splash comes
before anybody has logged in.

What the line changes:

- Plymouth is turned on, with the theme `halfling`, IBM Plex Sans as its font and
  `DeviceScale=1` (the theme picks image sizes itself).
- The kernel line gets `splash`, `plymouth.use-legacy-input` (the passphrase is
  read with `console.keyMap`, as without a splash), and, unless
  `programs.halfling.plymouth.quiet = false;`, `quiet udev.log_level=3
  systemd.show_status=auto` with `boot.consoleLogLevel = 3`.

Not set for you, as it depends on your hardware: your graphics driver in the initrd.
Without it the splash, and with it an encrypted disk's prompt, can take about 8
seconds to appear and then use the firmware's picture. In your configuration,
whichever is yours:

```nix
boot.initrd.kernelModules = [ "i915" ];   # Intel; or "xe", "amdgpu", "nouveau"
```

**With an encrypted disk**, have the passphrase at hand the first time, and know the
way back:

- Escape at the splash shows the boot messages, and the prompt with them.
- In the boot menu press `e` and add `plymouth.enable=0` to the line, and remove
  `quiet`: the disk asks in plain text, as before. Or choose the previous generation.
- After three wrong passphrases the splash ends and "Press Enter to continue" shows,
  with a note about a locked root account: press Enter, and the disk asks again in
  plain text. Or restart.
- With a USB keyboard, wait a moment after the prompt appears: the first keys can be
  lost while the keyboard is still being set up. The dots show what has arrived.
- Check symbols against your console layout (`console.keyMap`).

To look at it without restarting, from a text console (Ctrl+Alt+F3), which takes
the screen for ten seconds:

```sh
sudo sh -c 'plymouthd --kernel-command-line=splash; plymouth show-splash; sleep 10; plymouth quit'
```

The way back is to remove the line, rebuild and restart.

## If something goes wrong

- **The lock screen does not unlock:** press Ctrl+Alt+F3, log in, and run
  `loginctl unlock-sessions`. If that does nothing, try
  `sudo pkill -USR1 '^\.?halfling-lock(-.*)?$'`.
- **Anything worse:** choose the previous generation in the boot menu.
- **What happened:** `journalctl --user -b -u halfling -u halfling-lockd`

## Try first

1. Close the lid, on battery and plugged in. It should sleep, and be locked when it
   wakes.
2. Join a Wi-Fi network, and see that it comes back after a sleep.
3. Pair a Bluetooth device, and see that it connects.
4. The battery reading, the brightness and volume keys, the touchpad.

## Prebuilt binaries

Without this, the computer compiles halfling and niri itself at every update. With
a Nix binary cache that holds halfling's builds, it downloads them instead. You
need the cache's address and its public key from whoever runs it. Put both into
`configuration.nix`:

```nix
nix.settings = {
  substituters = [ "CACHE-ADDRESS" ];
  trusted-public-keys = [ "CACHE-PUBLIC-KEY" ];
  # Away from the cache: give up on it after 3 seconds and build here.
  connect-timeout = 3;
  fallback = true;
};
```

NixOS keeps its own cache in the list; these lines add to it.

The setting only counts once it is part of the running system, so the rebuild that
adds it would still compile everything. Give that one rebuild the cache by hand:

```sh
sudo nixos-rebuild boot \
  --option extra-substituters "CACHE-ADDRESS" \
  --option extra-trusted-public-keys "CACHE-PUBLIC-KEY"
```

After that, the commands under "Update" are enough.

The cache has what `stable` points at, which is what the channel follows.
halfling and niri are built with the nixpkgs that halfling names, whatever the
computer's own is: that is why the cache's copies fit.

To see that it worked, watch the rebuild: it should say "copying path" for
halfling and niri, and not "building".

## Update

```sh
sudo nixos-rebuild boot --upgrade
```

That updates NixOS and halfling together; restart afterwards. (`switch` in place
of `boot` changes the running system at once, which can end your session.)

## With a flake

If your system is a flake already, use that in place of the channel. The starter
is [`flake.nix`](flake.nix) here: add its `halfling` input,
`halfling.nixosModules.default` and `programs.halfling.enable = true;` to yours,
or copy it to `/etc/nixos/` if you have none and want one. Then:

```sh
sudo nixos-rebuild boot --flake /etc/nixos#laptop
```

`laptop` is the name in the flake file, not the host name. To update:

```sh
sudo nix --extra-experimental-features "nix-command flakes" flake update halfling --flake /etc/nixos
sudo nixos-rebuild boot --flake /etc/nixos#laptop
```

Do not add `halfling.inputs.nixpkgs.follows`: halfling would then be built with
another nixpkgs than a binary cache's copy was.

### From the flake to the channel

1. Move the options from the flake's inline module (`programs.halfling...`) into
   `configuration.nix`, and add the `imports` line from "Install".
2. Add the channel, as in "Install". `sudo nix-channel --list` should also show a
   `nixos` channel; if it does not, add the one for your release, for example
   `sudo nix-channel --add https://channels.nixos.org/nixos-26.11 nixos`, and run
   `sudo nix-channel --update`.
3. Move the flake away: `nixos-rebuild` uses it for as long as it is there.

   ```sh
   sudo mv /etc/nixos/flake.nix /etc/nixos/flake.nix.old
   sudo mv /etc/nixos/flake.lock /etc/nixos/flake.lock.old
   ```

4. Rebuild, and restart. A system that was built from a flake looks for nixpkgs
   in that flake, so this one rebuild has to be told where the channels are:

   ```sh
   sudo nixos-rebuild boot \
     -I nixpkgs=/nix/var/nix/profiles/per-user/root/channels/nixos \
     -I halfling=/nix/var/nix/profiles/per-user/root/channels/halfling \
     -I nixos-config=/etc/nixos/configuration.nix
   ```

   With a binary cache, add the two `--option` lines from "Prebuilt binaries".
   Afterwards `sudo nixos-rebuild boot --upgrade` is enough.
