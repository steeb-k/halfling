# The NixOS module on a configuration that says nothing but `enable = true`: it
# evaluates, no assertion of it fails, and it brings the whole session. Nothing
# here is built beyond the note of having looked.
{
  lib,
  pkgs,
  nixosSystem,
  halflingModule,
  niri-halfling,
}:
let
  evaluate =
    extra:
    (nixosSystem {
      system = pkgs.stdenv.hostPlatform.system;
      modules = [
        halflingModule
        {
          # The least a configuration can be and still be one.
          fileSystems."/" = {
            device = "/dev/disk/by-label/nixos";
            fsType = "ext4";
          };
          boot.loader.grub.device = "nodev";
          system.stateVersion = "26.11";
          programs.halfling.enable = true;
        }
      ]
      ++ extra;
    }).config;

  config = evaluate [ ];

  # Only the options of Gaze's module that halfling reads or sets.
  gaze =
    { lib, ... }:
    {
      options.services.gaze.enable = lib.mkEnableOption "a stand-in for Gaze";
      options.security.pam.services = lib.mkOption {
        type = lib.types.attrsOf (
          lib.types.submodule {
            options.gaze = {
              enable = lib.mkEnableOption "Gaze's line";
              control = lib.mkOption {
                type = lib.types.str;
                default = "sufficient";
              };
            };
          }
        );
      };
      config.services.gaze.enable = true;
    };
  toldAboutFace =
    extra:
    lib.any (lib.hasInfix "not allowed to use your face") (evaluate ([ gaze ] ++ extra)).warnings;

  # The shells of a normal user, of one with a shell of its own, of a system
  # user, and of root, for a configuration that adds these people.
  shellsOf =
    extra:
    let
      c = evaluate (
        [
          {
            users.users.alice.isNormalUser = true;
            users.users.carol = {
              isNormalUser = true;
              shell = pkgs.zsh;
            };
            users.users.svc = {
              isSystemUser = true;
              group = "svc";
            };
            users.groups.svc = { };
          }
        ]
        ++ extra
      );
      shell = name: lib.getName c.users.users.${name}.shell;
    in
    {
      alice = shell "alice";
      carol = shell "carol";
      svc = shell "svc";
      root = shell "root";
      listed = c.environment.shells;
    };

  failed = map (a: a.message) (lib.filter (a: !a.assertion) config.assertions);
  missing = lib.attrNames (
    lib.filterAttrs (_: present: !present) {
      "niri" = config.programs.niri.enable;
      "shell unit" = config.systemd.user.services ? halfling;
      "lock daemon" =
        lib.elem "graphical-session.target" config.systemd.user.services.halfling-lockd.wantedBy;
      "lock PAM services" =
        config.security.pam.services ? halfling-lock
        && config.security.pam.services ? halfling-lock-fingerprint
        && config.security.pam.services ? halfling-lock-face;
      "polkit agent" = config.systemd.user.services ? halfling-polkit-agent;
      "PulseAudio server" = config.services.pipewire.pulse.enable;
      "NetworkManager" = config.networking.networkmanager.enable;
      "UPower" = config.services.upower.enable;
      "power-profiles-daemon" = config.services.power-profiles-daemon.enable;
      "Bluetooth" = config.hardware.bluetooth.enable;
      "GeoClue, for the automatic location" =
        config.services.geoclue2.enable
        && config.services.geoclue2.appConfig.halfling.isAllowed
        && config.services.geoclue2.appConfig.halfling.isSystem;
      "local config folder" =
        config.systemd.tmpfiles.settings."10-halfling-local"."/var/lib/halfling".d.user == "root"
        && config.systemd.tmpfiles.settings."10-halfling-local"."/var/lib/halfling".d.mode == "0755";
      # Only a hotspot's DHCP and DNS, and only on Wi-Fi interfaces.
      "no port open unasked" =
        lib.attrNames config.networking.firewall.interfaces == [ "wl+" ]
        && config.networking.firewall.allowedTCPPorts == [ ]
        && config.networking.firewall.allowedUDPPorts == [ ]
        && config.environment.etc."halfling/hotspot-interfaces".text == "lo\nwl+\n";
      "no fingerprint unasked" = !config.services.fprintd.enable;
      "accessibility bus" = config.services.gnome.at-spi2-core.enable;
      "gvfs and udisks2" = config.services.gvfs.enable && config.services.udisks2.enable;
      "folders open in Files" =
        config.xdg.mime.defaultApplications."inode/directory" == "org.gnome.Nautilus.desktop";
      "terminal for GLib" =
        config.environment.etc."xdg/xdg-terminals.list".text == "kitty.desktop\n"
        && lib.any (p: lib.hasPrefix "xdg-terminal-exec" (p.name or "")) config.environment.systemPackages
        && lib.any (p: lib.hasPrefix "kitty" (p.name or "")) config.environment.systemPackages;
      "clipboard tools" = lib.any (
        p: lib.hasPrefix "wl-clipboard" (p.name or "")
      ) config.environment.systemPackages;
      "prompt symbols" = lib.any (
        p: lib.hasPrefix "nerd-fonts-symbols-only" (p.name or "")
      ) config.fonts.packages;
      "prompt shapes" = lib.any (p: lib.hasPrefix "adwaita-fonts" (p.name or "")) config.fonts.packages;
      "fish and its prompt" =
        config.programs.fish.enable
        && lib.any (p: lib.hasPrefix "starship" (p.name or "")) config.environment.systemPackages
        && lib.elem "/share/fish/vendor_conf.d" config.environment.pathsToLink
        && lib.elem "/run/current-system/sw/bin/fish" config.environment.shells;
      "kitty starts fish" =
        let
          conf = config.environment.etc."xdg/kitty/kitty.conf";
          without = (evaluate [ { programs.fish.enable = false; } ]).environment.etc."xdg/kitty/kitty.conf";
        in
        lib.hasSuffix "/share/halfling/kitty.conf" (toString conf.source)
        && lib.hasInfix "\nshell .\n" without.text;
      "no fonts mount without Flatpak" = !(config.fileSystems ? "/usr/share/fonts");
      "fonts mount with Flatpak" =
        let
          mount = (evaluate [ { services.flatpak.enable = true; } ]).fileSystems."/usr/share/fonts";
        in
        mount.fsType == "fuse.bindfs" && lib.elem "nofail" mount.options;
    }
  );
  # niri on a system whose nixpkgs is not the one pinned here.
  niriOnOtherNixpkgs =
    (evaluate [
      {
        nixpkgs.overlays = [
          (_: prev: {
            niri = prev.niri.overrideAttrs { other = "nixpkgs"; };
          })
        ];
      }
    ]).programs.niri.package.drvPath;

  # Evaluated, not built: the whole system's derivation.
  system = builtins.unsafeDiscardStringContext config.system.build.toplevel.drvPath;
in
assert lib.assertMsg (failed == [ ]) "failed assertions: ${toString failed}";
assert lib.assertMsg (toldAboutFace [ ]) "no warning for Gaze without face.enable";
assert lib.assertMsg (
  !toldAboutFace [ { programs.halfling.biometrics.face.enable = true; } ]
) "a warning with face.enable";
assert lib.assertMsg (
  niriOnOtherNixpkgs == niri-halfling.drvPath
) "niri is not the flake's own build, which a binary cache would have";
assert lib.assertMsg (missing == [ ]) "missing: ${toString missing}";
assert lib.assertMsg (
  let
    on = shellsOf [ ];
  in
  on.alice == "fish"
  && on.carol == "zsh"
  && on.root == "bash-interactive"
  && on.svc != "fish"
  && lib.elem "/run/current-system/sw/bin/fish" on.listed
) "login shells by default: ${builtins.toJSON (shellsOf [ ])}";
assert lib.assertMsg (
  let
    off = shellsOf [ { programs.halfling.fish.loginShell = false; } ];
    noFish = shellsOf [ { programs.fish.enable = false; } ];
    zsh = shellsOf [ { users.defaultUserShell = pkgs.zsh; } ];
    mine = shellsOf [ { users.users.root.shell = pkgs.zsh; } ];
  in
  off.alice == "bash-interactive"
  && off.root == "bash-interactive"
  && noFish.alice == "bash-interactive"
  && zsh.alice == "zsh"
  && zsh.root == "zsh"
  && mine.root == "zsh"
  && mine.alice == "fish"
) "login shells when the configuration decides";
pkgs.runCommand "halfling-module-bare" { inherit system; } ''
  echo "$system" > $out
''
