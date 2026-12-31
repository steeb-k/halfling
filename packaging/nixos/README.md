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
| `programs.halfling.greeter.enable` | halfling's login screen, in place of yours; do this last |

niri has halfling's patches by default, which the touchpad gestures and some
screen capture options need. `programs.halfling.niri.patched = false;` gives niri
without them, of the same release.

What logind does with the power button and lid when the shell is not running is set
with `programs.halfling.logindFallback`; the screen is locked before a suspend in
either case.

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

## Update

Change or remove the commit in the `halfling.url` line, then:

```sh
sudo nix --extra-experimental-features "nix-command flakes" flake update halfling --flake /etc/nixos
sudo nixos-rebuild boot --flake /etc/nixos#laptop
```
