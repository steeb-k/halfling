# `programs.halfling.plymouth`, off and on. Evaluated, not built.
{
  lib,
  pkgs,
  nixosSystem,
  halflingModule,
}:
let
  evaluate =
    extra:
    (nixosSystem {
      system = pkgs.stdenv.hostPlatform.system;
      modules = [
        halflingModule
        {
          fileSystems."/" = {
            device = "/dev/mapper/cryptroot";
            fsType = "ext4";
          };
          boot.initrd.luks.devices.cryptroot.device = "/dev/disk/by-label/crypt";
          boot.loader.grub.device = "nodev";
          system.stateVersion = "26.11";
          programs.halfling.enable = true;
        }
      ]
      ++ extra;
    }).config;

  failed = config: map (a: a.message) (lib.filter (a: !a.assertion) config.assertions);
  themes = config: map (p: p.name) config.boot.plymouth.themePackages;
  has = config: param: lib.elem param config.boot.kernelParams;

  off = evaluate [ ];
  on = evaluate [ { programs.halfling.plymouth.enable = true; } ];
  light = evaluate [
    {
      programs.halfling.plymouth = {
        enable = true;
        variant = "light";
        quiet = false;
      };
      programs.halfling.settings.appearance.accent = "#12c0a0";
    }
  ];
  own = evaluate [
    {
      programs.halfling.plymouth.enable = true;
      boot.plymouth.theme = "spinner";
      boot.consoleLogLevel = lib.mkDefault 6;
    }
  ];
  # The login screen of an installer's GNOME, left enabled under halfling's.
  gdm = evaluate [
    {
      programs.halfling.plymouth.enable = true;
      programs.halfling.greeter.enable = true;
      services.displayManager.gdm.enable = true;
    }
  ];
  # One at a time: nixpkgs refuses the two together.
  beside =
    other:
    evaluate [
      other
      {
        programs.halfling.greeter.enable = true;
        services.xserver.enable = true;
      }
    ];
  sddm = beside { services.displayManager.sddm.enable = true; };
  lightdm = beside { services.xserver.displayManager.lightdm.enable = true; };
  greeter = evaluate [ { programs.halfling.greeter.enable = true; } ];
  twice = name: config: lib.any (lib.hasInfix "Turn ${name} off") config.warnings;
  bad = evaluate [
    {
      programs.halfling.plymouth.enable = true;
      programs.halfling.settings.appearance.accent = "mauve";
    }
  ];

  wrong = lib.attrNames (
    lib.filterAttrs (_: right: !right) {
      "off: no splash" = !off.boot.plymouth.enable;
      "off: kernel line untouched" =
        !has off "quiet" && !has off "splash" && !has off "plymouth.use-legacy-input";
      "off: log level untouched" = off.boot.consoleLogLevel == 4;
      "off: device scale untouched" = !lib.hasInfix "DeviceScale" off.boot.plymouth.extraConfig;
      "on: plymouth and theme" = on.boot.plymouth.enable && on.boot.plymouth.theme == "halfling";
      "on: console keyboard" =
        has on "plymouth.use-legacy-input" && has light "plymouth.use-legacy-input";
      "on: theme package" = lib.elem "halfling-plymouth-theme-dark" (themes on);
      "on: quiet" = has on "quiet" && has on "splash" && on.boot.consoleLogLevel == 3;
      "on: our font" = lib.hasInfix "IBMPlexSans" (toString on.boot.plymouth.font);
      "on: the font outlives the initrd" =
        on.environment.etc."plymouth/fonts".source
        == on.boot.initrd.systemd.contents."/etc/plymouth/fonts".source;
      "on: scale" = lib.hasInfix "DeviceScale=1" on.boot.plymouth.extraConfig;
      "light: package" = lib.elem "halfling-plymouth-theme-light" (themes light);
      "light: not quiet" = !has light "quiet" && light.boot.consoleLogLevel == 4;
      "own theme wins" = own.boot.plymouth.theme == "spinner";
      "own log level wins" = own.boot.consoleLogLevel == 6;
      "greetd over GDM: somebody ends the splash" =
        lib.elem "multi-user.target" gdm.systemd.services.plymouth-quit.wantedBy;
      "GDM beside the login screen: warned" = twice "GDM" gdm;
      "SDDM and LightDM beside it: warned" = twice "SDDM" sddm && twice "LightDM" lightdm;
      "the login screen alone: no warning" =
        lib.all (name: !twice name greeter) [
          "GDM"
          "SDDM"
          "LightDM"
        ];
      "bad accent refused" = lib.any (lib.hasInfix "appearance.accent") (failed bad);
    }
  );
  # The whole system, with the splash and an encrypted root, evaluates.
  system = builtins.unsafeDiscardStringContext on.system.build.toplevel.drvPath;
in
assert lib.assertMsg (failed off == [ ] && failed on == [ ] && failed light == [ ])
  "failed assertions: ${toString (failed off ++ failed on ++ failed light)}";
assert lib.assertMsg (wrong == [ ]) "wrong: ${toString wrong}";
pkgs.runCommand "halfling-module-plymouth" { inherit system; } ''
  echo "$system" > $out
''
