# halfling on NixOS

Tested on NixOS 26.11, in a virtual machine only. Suspend and wake have not been
tested on real hardware yet, so save your work first.

## Install

1. Your user has to be in the `networkmanager` group. In
   `/etc/nixos/configuration.nix`:

   ```nix
   users.users.<you>.extraGroups = [ "networkmanager" "wheel" ];
   ```

2. If you have **no** `/etc/nixos/flake.nix`, copy the one here:

   ```sh
   nix-shell -p git --run "git clone https://github.com/steeb-k/halfling ~/halfling"
   sudo cp ~/halfling/packaging/nixos/flake.nix /etc/nixos/
   ```

   If you have one, add the `halfling` input, `halfling.nixosModules.default` and
   `programs.halfling.enable = true;` from it to yours.

3. Build it for the next boot, then restart:

   ```sh
   sudo nixos-rebuild boot --flake /etc/nixos#laptop
   reboot
   ```

   halfling is built from source, and so is niri, with halfling's patches: the
   first time is slow (niri alone takes about 9 minutes and 5 GiB of memory, more
   on a slower machine). `laptop` is the name in the flake file, not the host name.

4. At your usual login screen, choose the **halfling** session.

That one option also brings niri, a lock screen, a terminal and a file manager, and
turns on PipeWire, NetworkManager, UPower, power-profiles-daemon and Bluetooth. A
`~/.config/niri/config.kdl` you already have is not overwritten.

## Then, one at a time

Remove the `#` in front of the line, and rebuild.

| Option | |
|---|---|
| `programs.halfling.biometrics.fingerprint.enable` | the fingerprint reader; NixOS offers it for `sudo` and login too |
| `programs.halfling.greeter.enable` | halfling's login screen, in place of yours; do this last, and turn GDM (or SDDM, LightDM) off |
| `programs.halfling.plymouth.enable` | the boot splash; see below |

niri has halfling's patches by default, which the touchpad gestures and some
screen capture options need. `programs.halfling.niri.patched = false;` gives niri
without them, of the same release.

What logind does with the power button and lid when the shell is not running is set
with `programs.halfling.logindFallback`; the screen is locked before a suspend in
either case.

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

Then `sudo nixos-rebuild boot --flake /etc/nixos#laptop` and restart.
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
sudo nixos-rebuild boot --flake /etc/nixos#laptop \
  --option extra-substituters "CACHE-ADDRESS" \
  --option extra-trusted-public-keys "CACHE-PUBLIC-KEY"
```

After that, the commands under "Update" are enough.

The cache has what `stable` points at, so keep the `halfling.url` line on
`/stable`. Do not add `halfling.inputs.nixpkgs.follows` to the flake: halfling
would then be built with another nixpkgs than the cache's copy was, and be
compiled here after all.

To see that it worked, watch the rebuild: it should say "copying path" for
halfling and niri, and not "building".

## Update

The starter flake follows `stable`, the newest commit that has been built and
checked. If your `halfling.url` line names a commit instead, change its end to
`/stable`. Then:

```sh
sudo nix --extra-experimental-features "nix-command flakes" flake update halfling --flake /etc/nixos
sudo nixos-rebuild boot --flake /etc/nixos#laptop
```
