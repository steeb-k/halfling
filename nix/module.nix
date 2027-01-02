# NixOS module for halfling. The flake wraps this and supplies the package.
{
  config,
  lib,
  options,
  pkgs,
  utils,
  ...
}:
let
  cfg = config.programs.halfling;
  toml = pkgs.formats.toml { };

  # The boot splash is drawn before anybody logs in: the system's accent.
  splashAccent = cfg.settings.appearance.accent or "amber";
  # As `halfling-config` names them.
  accentNames = [
    "amber"
    "blue"
    "teal"
    "green"
    "yellow"
    "orange"
    "red"
    "pink"
    "purple"
    "slate"
  ];

  pamModule = package: name: "${package}/lib/security/${name}.so";

  # Success ends the stack; anything else ends it too, with that module's own
  # answer, which tells the lock screen "no match" from "could not try".
  decides = "[success=done default=die]";

  # A stack that can only say no, which is how a factor is switched off.
  deny = {
    order = 20000;
    control = "required";
    modulePath = pamModule config.security.pam.package "pam_deny";
  };

  # Declared by Gaze's NixOS module, which halfling does not depend on.
  haveGaze = options.security.pam.services.type.getSubOptions [ ] ? gaze;
  gazeOn = name: haveGaze && config.security.pam.services.${name}.gaze.enable;

  # Where each person's shell leaves the login screen their accent color.
  loginWallpapers = "/var/cache/halfling-wallpaper";
  declaredPeople = lib.filter (user: user.enable && user.isNormalUser) (
    lib.attrValues config.users.users
  );

  greeterUser = config.services.greetd.settings.default_session.user;
  greeterGroup = config.users.users.${greeterUser}.group;
  # Fingerprint and face at the login screen.
  greeterFinger = cfg.greeter.biometrics && config.services.fprintd.enable;
  greeterFace = cfg.greeter.biometrics && gazeOn "halfling-greeter-face";

  # What every declared person has as a shell, and what `useradd` gives one, so
  # that `pam_shells` knows them. Not the shells that only turn people away.
  declaredShells = lib.unique (
    lib.filter
      (
        shell:
        !lib.elem (baseNameOf shell) [
          "nologin"
          "false"
          "true"
          "sync"
          "shutdown"
          "halt"
        ]
      )
      (
        map (shell: toString (utils.toShellPath shell)) (
          [ config.users.defaultUserShell ]
          ++ map (user: user.shell) (
            lib.filter (user: user.enable && (user.isNormalUser || user.name == "root")) (
              lib.attrValues config.users.users
            )
          )
        )
      )
  );

  # The interfaces that get DHCP and DNS for a hotspot's guests. All Wi-Fi
  # ones are matched by a pattern, which each firewall backend spells its own
  # way: iptables takes `wl+`; nftables is given `iifname "wl*"` and needs the
  # quotes to be part of the name. firewalld has no patterns.
  hotspotNames =
    let
      # Older releases have no such option and use iptables.
      backend = config.networking.firewall.backend or "iptables";
    in
    cfg.hotspot.interfaces
    ++ lib.optional (cfg.hotspot.enable && backend != "firewalld") (
      if backend == "nftables" then ''"wl*"'' else "wl+"
    );

  # Where the firewall lets in what a hotspot's guests ask for first; `*` is
  # everywhere.
  hotspotOpen =
    let
      firewall = config.networking.firewall;
      open =
        rules:
        lib.all
          (
            port:
            lib.elem port rules.allowedUDPPorts
            || lib.any (range: range.from <= port && port <= range.to) rules.allowedUDPPortRanges
          )
          [
            53
            67
          ];
    in
    if !firewall.enable || open firewall then
      [ "*" ]
    else
      firewall.trustedInterfaces
      ++ map (lib.replaceStrings [ ''"'' ] [ "" ]) (
        lib.attrNames (lib.filterAttrs (_: open) firewall.interfaces)
      );

  # The rules of `login` that wait for a finger or a face.
  biometricRules = [
    "fprintd"
    "howdy"
    "gaze"
  ];

  # A line of greetd's own stack that has halfling's helper try one factor. It
  # ends the stack on success and is passed over otherwise, so that no answer
  # of it can ever skip the password.
  factorRule = factor: before: {
    order = config.security.pam.services.greetd.rules.auth.login.order - before;
    control = "[success=done default=ignore]";
    modulePath = pamModule config.security.pam.package "pam_exec";
    args = [
      "quiet"
      "stdout"
      "${cfg.package}/bin/halfling-greeter-auth"
      factor
    ];
  };
in
{
  imports = [
    (lib.mkRemovedOptionModule [
      "programs"
      "halfling"
      "niri"
      "patched"
    ] "Only halfling's patched niri is supported; remove this line.")
  ];

  options.programs.halfling = {
    enable = lib.mkEnableOption "halfling, a desktop shell for niri";

    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.callPackage ./package.nix { niri = pkgs.callPackage ./niri/stock.nix { }; };
      defaultText = lib.literalExpression "halfling, built from these sources";
      description = "The halfling package to run.";
    };

    settings = lib.mkOption {
      type = toml.type;
      default = { };
      example = {
        appearance.color_scheme = "light";
        bar.position = "left";
      };
      description = ''
        The system layer of halfling's config, written to
        {file}`/etc/halfling/config.toml`. A user's
        {file}`~/.config/halfling/config.toml` overrides it key by key.
      '';
    };

    niri.package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.callPackage ./niri/package.nix { };
      defaultText = lib.literalExpression "niri, as halfling's flake builds it";
      description = ''
        The niri that {option}`programs.niri.package` defaults to. From
        halfling's flake it is built with the nixpkgs pinned there, whatever
        the system's own is, so that a binary cache of halfling's builds has it.
      '';
    };

    bluetooth.enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Whether to turn Bluetooth on ({option}`hardware.bluetooth.enable`), for
        the Bluetooth page and pairing. Without an adapter it does nothing.
      '';
    };

    fonts.flatpak = lib.mkOption {
      type = lib.types.bool;
      default = config.services.flatpak.enable;
      defaultText = lib.literalExpression "config.services.flatpak.enable";
      description = ''
        Whether Flatpak programs can use the fonts of the system, IBM Plex
        among them. They see the host's `/usr/share/fonts`, which NixOS does
        not have and which cannot be a link into `/nix/store`, as the store is
        not visible to them. This puts a read-only copy of every package in
        {option}`fonts.packages` there, through `bindfs`. It takes a rebuild of
        the system to show.
      '';
    };

    hotspot.enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Whether the firewall lets in DHCP and DNS (UDP ports 53 and 67, TCP
        port 53) on every Wi-Fi interface, those whose names start with `wl`,
        which whoever joins a hotspot of this computer needs to get an address.
        This is what makes the hotspot work without naming the interface. The
        ports are open there also while the computer is a client of a
        network. Turn it off to keep them closed; the firewall is not touched
        where it is off, or is firewalld.
      '';
    };

    hotspot.interfaces = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      example = [ "wlan0" ];
      description = ''
        More interfaces, by name, on which the firewall lets in the same ports
        as for {option}`programs.halfling.hotspot.enable`, for a Wi-Fi adapter
        that is not named `wl…`.
      '';
    };

    biometrics = {
      fingerprint.enable = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = ''
          Whether to turn on fprintd ({option}`services.fprintd.enable`). The
          lock screen, and the login screen if it is halfling's, then offer the
          fingerprint reader. NixOS also adds it to `login`, `sudo` and others.
        '';
      };

      face.enable = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = ''
          Whether halfling's screens look at the camera, with Gaze. halfling
          does not bring Gaze: import its NixOS module and set
          `services.gaze.enable = true` as well.
        '';
      };
    };

    polkitAgent.enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Whether to run polkit-gnome's authentication agent in the niri session,
        which asks for the password that some power actions need. Turn it off
        to run another agent.
      '';
    };

    plymouth = {
      enable = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = ''
          Whether to show halfling's boot splash, with Plymouth, at boot and
          shutdown. It is also where an encrypted disk's passphrase is then
          typed. Off by default, as it changes how the computer starts. It uses
          the accent of {option}`programs.halfling.settings` if one is set
          there, else amber; a user's own accent cannot apply, as no user is
          known yet.
        '';
      };

      variant = lib.mkOption {
        type = lib.types.enum [
          "dark"
          "light"
        ];
        default = "dark";
        description = "The boot splash's background: near black or near white.";
      };

      quiet = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = ''
          Whether to keep the kernel's and systemd's messages off the screen
          (`quiet`, `udev.log_level=3`, `systemd.show_status=auto` and
          {option}`boot.consoleLogLevel` 3), so that the splash is not written
          over. Escape at the splash shows the messages either way.
        '';
      };
    };

    logindFallback =
      let
        action =
          what:
          lib.mkOption {
            type = lib.types.nullOr (
              lib.types.enum [
                "ignore"
                "poweroff"
                "reboot"
                "halt"
                "suspend"
                "hibernate"
                "hybrid-sleep"
                "suspend-then-hibernate"
                "lock"
              ]
            );
            default = null;
            description = ''
              What logind does ${what} while nothing else has taken it over:
              at the login screen, on a console, or with the halfling shell
              not running. `null` leaves logind's setting as it is. Whatever
              is chosen, a suspend still locks the session first.
            '';
          };
      in
      {
        powerKey = action "when the power button is pressed";
        lidSwitch = action "when the lid is closed";
        lidSwitchExternalPower = action "when the lid is closed on external power";
        lidSwitchDocked = action "when the lid is closed with a dock or another display";
      };

    fish.loginShell = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Whether fish is the login shell of the people declared in the
        configuration: {option}`users.defaultUserShell` is fish, as a default
        that the configuration's own value overrides. An account with a
        {option}`users.users.<name>.shell` of its own keeps it. root keeps bash,
        so that a broken fish cannot take the rescue shell away, and so do
        system accounts. Nothing happens without {option}`programs.fish.enable`.
        The session does not depend on the login shell: greetd starts it
        through {file}`/bin/sh`, which reads {file}`/etc/profile`.
      '';
    };

    greeter = {
      enable = lib.mkEnableOption "halfling's login screen, run by greetd";

      requireListedShell = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = ''
          Whether the login screen refuses an account whose shell is not in
          {file}`/etc/shells`, as `nologin` is not. The shells of every user
          declared in the configuration are put there. Off by default: an
          account made with `useradd`, or one from a directory, whose shell is
          not listed could no longer log in here.
        '';
      };

      biometrics = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = ''
          Whether the login screen tries a fingerprint, where
          {option}`services.fprintd.enable` is set, and a face, where Gaze is
          enabled for `halfling-greeter-face`. Off by default, so that logging in
          always takes the password; the lock screen takes a finger or a face
          regardless of this. A login without the password leaves the keyring
          locked, and skips everything else that `login` asks for.
        '';
      };
    };
  };

  config = lib.mkMerge [
    (lib.mkIf cfg.plymouth.enable {
      assertions = [
        {
          assertion =
            lib.isString splashAccent
            && (lib.elem splashAccent accentNames || builtins.match "#[0-9a-fA-F]{6}" splashAccent != null);
          message = ''
            programs.halfling.plymouth.enable: appearance.accent in
            programs.halfling.settings has to be ${lib.concatStringsSep ", " accentNames}
            or "#rrggbb".
          '';
        }
      ];

      # systemd's initrd, which the passphrase prompt needs, is the only one
      # this NixOS has.
      boot.plymouth = {
        enable = lib.mkDefault true;
        # NixOS's own, with a crash fixed that a script theme runs into when the
        # boot ends before the graphics driver is up.
        package = lib.mkDefault (
          (pkgs.plymouth.override { systemd = config.boot.initrd.systemd.package; }).overrideAttrs (old: {
            patches = old.patches ++ [ ./plymouth/keyboard-removed.patch ];
          })
        );
        theme = lib.mkDefault "halfling";
        themePackages = [
          (pkgs.callPackage ./plymouth/theme.nix {
            halfling = cfg.package;
            accent = splashAccent;
            inherit (cfg.plymouth) variant;
          })
        ];
        # The only font in the initrd, and smaller than NixOS's DejaVu.
        font = lib.mkDefault "${pkgs.ibm-plex}/share/fonts/opentype/IBMPlexSans-Regular.otf";
        # Plymouth would draw a theme's images doubled, and soft, on a dense
        # screen; the theme picks images of the right size itself. The first of
        # two such lines counts, so one of the configuration's own wins.
        extraConfig = lib.mkAfter "DeviceScale=1";
      };

      boot.kernelParams = [
        # Plymouth reads the passphrase from the console, with `console.keyMap`,
        # as the prompt without a splash does. Its own reading of the keyboard
        # takes the layout from `XKBLAYOUT`, which NixOS does not write: it
        # would be US whatever the console's is, if the layouts' data were there.
        "plymouth.use-legacy-input"
      ]
      ++ lib.optionals cfg.plymouth.quiet [
        "quiet"
        "udev.log_level=3"
        "systemd.show_status=auto"
      ];
      # Under a value the configuration or a hardware profile gives, even as a
      # default.
      boot.consoleLogLevel = lib.mkIf cfg.plymouth.quiet (lib.mkOverride 1100 3);

      # NixOS has the splash's font in the initrd only. Plymouth outlives the
      # initrd: with the file gone, text in a size it has not drawn yet is empty
      # boxes, such as a wrong passphrase's message for a disk opened later.
      environment.etc."plymouth/fonts".source =
        config.boot.initrd.systemd.contents."/etc/plymouth/fonts".source;

      # greetd waits for Plymouth to end but never tells it to: this unit does.
      # NixOS's GDM module takes it out of the boot, as GDM does it itself. With
      # GDM still enabled and greetd in its place, nobody would, and the boot
      # would wait for good.
      systemd.services.plymouth-quit.wantedBy = lib.mkIf (
        config.services.greetd.enable && !config.services.greetd.greeterManagesPlymouth
      ) (lib.mkForce [ "multi-user.target" ]);

      # Plymouth's own unit sets no limit to that wait: a splash that hangs would leave no way to log in. One that does
      # is killed, which also frees the display. Not at shutdown, where this unit
      # is stopped too and another Plymouth shows the splash.
      systemd.services.plymouth-quit-wait.serviceConfig = {
        TimeoutStartSec = 15;
        ExecStopPost = "-${pkgs.writeShellScript "halfling-end-splash" ''
          [ "$SERVICE_RESULT" = success ] || ${pkgs.procps}/bin/pkill -KILL -x plymouthd
        ''}";
      };
    })

    (lib.mkIf cfg.greeter.enable {
      # A warning, as the combination does boot. `or false`: a nixpkgs without
      # one of these options must still evaluate.
      warnings =
        lib.mapAttrsToList
          (name: _: ''
            Two login screens are enabled: halfling's (programs.halfling.greeter.enable) and ${name}.
            ${name} takes over parts of the boot sequence even while greetd shows the login screen.
            Turn ${name} off.
          '')
          (
            lib.filterAttrs (_: enabled: enabled) {
              GDM = config.services.displayManager.gdm.enable or false;
              SDDM = config.services.displayManager.sddm.enable or false;
              LightDM = config.services.xserver.displayManager.lightdm.enable or false;
            }
          );

      assertions = [
        {
          assertion = cfg.enable;
          message = "programs.halfling.greeter.enable needs programs.halfling.enable.";
        }
        {
          assertion = !gazeOn "greetd" && !gazeOn "halfling-greeter-password";
          message = ''
            Gaze in the greetd PAM service would make a typed password wait for
            the camera. Set security.pam.services.halfling-greeter-face.gaze.enable
            instead.
          '';
        }
      ];

      services.greetd = {
        enable = true;
        settings.default_session.command = lib.concatStringsSep " " [
          "${pkgs.coreutils}/bin/env"
          "HALFLING_SESSION_DATA=${config.services.displayManager.sessionData.desktops}/share"
          "${cfg.package}/bin/halfling-greeter-session"
        ];
      };
      # A login screen that failed is started again. This does not log anybody
      # in by itself: greetd runs initial_session only once per boot.
      systemd.services.greetd = {
        serviceConfig.Restart = lib.mkOverride 90 "always";
        serviceConfig.RestartSec = lib.mkDefault 1;
        # And is never given up on: that would leave the seat without a login.
        startLimitIntervalSec = lib.mkDefault 0;
      };

      # A greetd whose session worker was killed hangs for good. The login
      # screen notices and asks, through a file, for it to be restarted; the
      # units come with the package.
      systemd.paths.halfling-greeter-recover.wantedBy = [ "paths.target" ];
      # NixOS gives a unit a PATH only when the module says something about it.
      systemd.services.halfling-greeter-recover.path = [ config.systemd.package ];

      # A folder for each declared person, which only they can write to and only
      # they and the login screen can read. The group is passed on to the file.
      # Nobody can make a folder for another, so nobody can plant a file or a
      # link where another's shell will write.
      systemd.tmpfiles.settings."10-halfling-wallpaper" = {
        ${loginWallpapers}.d = {
          user = "root";
          group = "root";
          mode = "0755";
        };
      }
      // lib.listToAttrs (
        map (
          user:
          lib.nameValuePair "${loginWallpapers}/${user.name}" {
            d = {
              user = user.name;
              group = greeterGroup;
              mode = "2750";
            };
          }
        ) declaredPeople
      );

      systemd.tmpfiles.settings."10-halfling-greeter" = {
        # Who logged in last.
        "/var/lib/halfling-greeter".d = {
          user = greeterUser;
          group = greeterGroup;
          mode = "0700";
        };
        # How the login screen reaches the helper that PAM runs as root.
        "/run/halfling-greeter".d = {
          user = greeterUser;
          group = greeterGroup;
          mode = "0755";
        };
      };

      # Listed whether or not it is enforced.
      environment.shells = declaredShells;

      security.pam.services = {
        greetd.rules.auth = {
          # Ahead of the factors. `required`, not `requisite`: the stack goes on
          # to the password prompt as for anybody, and after this failure no
          # success of a later line can end it.
          halfling-shells = lib.mkIf cfg.greeter.requireListedShell {
            order = config.security.pam.services.greetd.rules.auth.login.order - 300;
            control = "required";
            modulePath = pamModule config.security.pam.package "pam_shells";
          };
          # NixOS includes the `login` service here, fingerprint and all, and
          # greetd cannot end a module that is waiting for a finger.
          login.modulePath = lib.mkForce "halfling-greeter-password";
          halfling-face = lib.mkIf greeterFace (factorRule "face" 200);
          halfling-fingerprint = lib.mkIf greeterFinger (factorRule "fingerprint" 100);
        };

        # `login` without the biometric modules: its own rules, not a second set
        # of defaults, so that a second factor or a rule somebody added to
        # `login` is asked for here too.
        halfling-greeter-password = {
          useDefaultRules = false;
          rules.auth = lib.mapAttrs (_: rule: {
            inherit (rule)
              enable
              order
              control
              modulePath
              args
              ;
          }) (removeAttrs config.security.pam.services.login.rules.auth biometricRules);
        };

        # What the helper runs, one factor each.
        halfling-greeter-fingerprint = {
          useDefaultRules = false;
          rules.auth = {
            fprintd = {
              enable = config.services.fprintd.enable;
              order = 10000;
              control = decides;
              modulePath = pamModule config.services.fprintd.package "pam_fprintd";
              # Long enough to walk up and touch the reader, short enough that
              # the screen settles on the password. Typing never waits.
              args = [
                "max-tries=3"
                "timeout=30"
              ];
            };
            inherit deny;
          };
        };
        halfling-greeter-face = {
          useDefaultRules = false;
          rules.auth = {
            inherit deny;
            # Gaze ignores a root caller whose service it does not know
            # unless it is told.
            gaze = lib.mkIf (gazeOn "halfling-greeter-face") { args = [ "local" ]; };
          };
        }
        // lib.optionalAttrs haveGaze {
          gaze = {
            control = lib.mkDefault decides;
            enable = lib.mkIf (cfg.biometrics.face.enable && cfg.greeter.biometrics) (lib.mkDefault true);
          };
        };
      };
    })

    (lib.mkIf cfg.enable {
      assertions = [
        {
          assertion = cfg.biometrics.face.enable -> haveGaze && (config.services.gaze.enable or false);
          message = ''
            programs.halfling.biometrics.face.enable needs Gaze: import its NixOS
            module and set services.gaze.enable = true.
          '';
        }
      ];

      # For "Automatic location" in the Info Panel settings, which is off until
      # the user turns it on. Until then nothing asks GeoClue: it only runs
      # when asked. The shell names itself `halfling` to GeoClue (`DesktopId`),
      # and as a system component it needs no agent to be let in.
      services.geoclue2.enable = lib.mkDefault true;
      services.geoclue2.appConfig.halfling = {
        isAllowed = true;
        isSystem = true;
      };

      # The lock screen asks `passwd -S` whether the password is locked before it
      # lets a finger or a face in.
      warnings =
        lib.optional (!config.networking.networkmanager.enable) ''
          programs.halfling: networking.networkmanager.enable is off, so the
          Network page and the network status are unavailable.
        ''
        ++ lib.optional (!config.services.upower.enable) ''
          programs.halfling: services.upower.enable is off, so there is no battery
          status and halfling cannot act on the lid.
        ''
        ++ lib.optional (!config.services.pipewire.pulse.enable && !config.services.pulseaudio.enable) ''
          programs.halfling: neither services.pipewire.pulse.enable nor
          services.pulseaudio.enable is on, so volume control is unavailable.
        ''
        ++ lib.optional (!config.services.power-profiles-daemon.enable) ''
          programs.halfling: services.power-profiles-daemon.enable is off, so
          there is no power mode.
        ''
        # Gaze is on and halfling's lock screen was not let use it.
        ++
          lib.optional
            (
              haveGaze
              && (config.services.gaze.enable or false)
              && !cfg.biometrics.face.enable
              && !gazeOn "halfling-lock-face"
            )
            ''
              programs.halfling: services.gaze.enable is on, but halfling's lock screen is
              not allowed to use your face. Set
              programs.halfling.biometrics.face.enable = true.
            ''
        ++
          lib.optional
            (
              !config.users.mutableUsers
              && !(config.security.wrappers ? passwd)
              && (config.services.fprintd.enable || gazeOn "halfling-lock-face")
            )
            ''
              programs.halfling: with users.mutableUsers = false NixOS installs no setuid
              passwd, so the lock screen cannot tell whether your password is locked and
              offers no fingerprint or face unlock. The password works as before.
            '';

      environment.systemPackages = [
        # GTK 3 programs, the password dialog among them, follow a theme's name
        # and not the color scheme. GTK 3 has no dark theme of its own.
        pkgs.adw-gtk3
        cfg.package
        # The status icons are looked up in the icon theme.
        pkgs.adwaita-icon-theme
        # Opens the links in notifications.
        pkgs.xdg-utils
        # The default terminal, and the file manager the Mod+E bind starts and
        # "Show in Files" asks for.
        pkgs.kitty
        # The prompt the terminals' fish shows; fish itself comes with
        # programs.fish below.
        pkgs.starship
        pkgs.nautilus
        # What GLib and the portals start for programs that want a terminal;
        # /etc/xdg/xdg-terminals.list below names ours.
        pkgs.xdg-terminal-exec
        # niri starts it for X11 programs.
        pkgs.xwayland-satellite
        # What programs in a terminal read and write the clipboard with. Claude
        # Code pastes images, and text on Ctrl+V, only through wl-paste.
        pkgs.wl-clipboard
      ];
      environment.etc."halfling/config.toml".source = toml.generate "halfling-config.toml" cfg.settings;

      # Where config.toml is kept that the settings application has an
      # administrator write, on every OS. It is read after the file above, so
      # it wins over programs.halfling.settings. The helper refuses a folder
      # that is not root's.
      systemd.tmpfiles.settings."10-halfling-local" = {
        "/var/lib/halfling".d = {
          user = "root";
          group = "root";
          mode = "0755";
        };
      };

      networking.firewall.interfaces = lib.genAttrs hotspotNames (_: {
        allowedUDPPorts = [
          53
          67
        ];
        allowedTCPPorts = [ 53 ];
      });
      # For the Network page, which cannot read the firewall's rules.
      environment.etc."halfling/hotspot-interfaces".text = lib.concatMapStrings (
        name: name + "\n"
      ) hotspotOpen;

      # The lock screen's three ways in, one PAM service each. halfling runs them
      # side by side, so that no module here has to wait for another.
      security.pam.services = {
        # The password alone.
        halfling-lock = {
          fprintAuth = false;
          howdy.enable = false;
        };

        halfling-lock-fingerprint = {
          useDefaultRules = false;
          rules.auth = {
            fprintd = {
              enable = config.services.fprintd.enable;
              order = 10000;
              control = decides;
              modulePath = pamModule config.services.fprintd.package "pam_fprintd";
              # halfling counts the attempts. The timeout is long because the
              # reader waits for as long as the screen is locked.
              args = [
                "max-tries=1"
                "timeout=300"
              ];
            };
            inherit deny;
          };
        };

        # Gaze's module adds its line when the user sets
        # security.pam.services.halfling-lock-face.gaze.enable.
        halfling-lock-face = {
          useDefaultRules = false;
          rules.auth = { inherit deny; };
        }
        // lib.optionalAttrs haveGaze {
          gaze = {
            control = lib.mkDefault decides;
            enable = lib.mkIf cfg.biometrics.face.enable (lib.mkDefault true);
          };
        };
      };

      # The session, and what niri needs around it (portals, keyring, polkit).
      programs.niri.enable = lib.mkDefault true;
      security.polkit.enable = true;

      # Sandboxed programs hold back sleep and logout through halfling, which
      # serves the Inhibit portal itself. Added to what programs.niri routes.
      xdg.portal.extraPortals = [ cfg.package ];
      xdg.portal.config.niri."org.freedesktop.impl.portal.Inhibit" = lib.mkDefault "halfling";

      # The services halfling is a client of. Each can be turned off; the part
      # of halfling that needs it then says it is unavailable.
      services.pipewire = {
        # As nixpkgs has it for any desktop. With services.pulseaudio.enable,
        # which halfling works with too, nixpkgs asks for the second to be off.
        enable = lib.mkDefault true;
        # halfling reads and sets the volume through PulseAudio's protocol.
        pulse.enable = lib.mkDefault true;
      };
      security.rtkit.enable = lib.mkDefault true;
      networking.networkmanager.enable = lib.mkDefault true;
      services.upower.enable = lib.mkDefault true;
      # Not beside another program that manages the same thing.
      services.power-profiles-daemon.enable = lib.mkDefault (
        !(config.services.tlp.enable || config.services.auto-cpufreq.enable || config.services.tuned.enable)
      );
      hardware.bluetooth.enable = lib.mkIf cfg.bluetooth.enable (lib.mkDefault true);
      services.fprintd.enable = lib.mkIf cfg.biometrics.fingerprint.enable (lib.mkDefault true);

      # The file chooser Flatpak programs get is Nautilus's, through the
      # portal: trash, network places and drives need gvfs, and mounting a
      # USB stick needs udisks2.
      services.gvfs.enable = lib.mkDefault true;
      services.udisks2.enable = lib.mkDefault true;

      # Accessibility is on. Without this NixOS sets GTK_A11Y=none and
      # NO_AT_BRIDGE=1, and there is no accessibility bus.
      services.gnome.at-spi2-core.enable = lib.mkDefault true;

      services.logind.settings.Login = lib.filterAttrs (_: action: action != null) {
        HandlePowerKey = cfg.logindFallback.powerKey;
        HandleLidSwitch = cfg.logindFallback.lidSwitch;
        HandleLidSwitchExternalPower = cfg.logindFallback.lidSwitchExternalPower;
        HandleLidSwitchDocked = cfg.logindFallback.lidSwitchDocked;
      };

      fonts.packages = [
        pkgs.ibm-plex
        # The icons of shell prompts (Nerd Font code points, in the private
        # use area), for kitty and the dropdown terminal. Without it fontconfig
        # gives them to IBM Plex Sans TC or Unifont CSUR, which have other
        # glyphs there. Being monospaced, it comes first for them after IBM
        # Plex Mono; text stays Plex.
        pkgs.nerd-fonts.symbols-only
        # The dropdown terminal's second font, for the ends and separators of
        # prompts (in U+E0A0 to U+E0BF): the symbols font's are about three
        # quarters of a row of Plex Mono, Adwaita Mono's nearly all of it.
        # kitty draws these itself.
        pkgs.adwaita-fonts
      ];

      # What programs use when they ask for no font in particular.
      fonts.fontconfig.defaultFonts = {
        sansSerif = lib.mkDefault [ "IBM Plex Sans" ];
        monospace = lib.mkDefault [ "IBM Plex Mono" ];
        serif = lib.mkDefault [ "IBM Plex Serif" ];
      };

      # Flatpak shows its programs the host's /usr/share/fonts, with the files
      # in it and not links into the store, which they cannot see.
      system.fsPackages = lib.mkIf cfg.fonts.flatpak [ pkgs.bindfs ];
      fileSystems = lib.mkIf cfg.fonts.flatpak {
        "/usr/share/fonts" =
          let
            aggregated = pkgs.buildEnv {
              name = "halfling-system-fonts";
              paths = config.fonts.packages;
              pathsToLink = [ "/share/fonts" ];
            };
          in
          {
            device = "${aggregated}/share/fonts";
            fsType = "fuse.bindfs";
            options = [
              "ro"
              "resolve-symlinks"
              "x-gvfs-hide"
              # Without FUSE the computer still boots, with no fonts for Flatpak.
              "nofail"
            ];
          };
      };

      # Folders open in the file manager, not in whatever entry sorts first.
      xdg.mime.defaultApplications = lib.mkDefault {
        "inode/directory" = "org.gnome.Nautilus.desktop";
      };

      # The terminal for programs that ask for one (Terminal=true entries
      # opened through GLib or the portals).
      environment.etc."xdg/xdg-terminals.list".text = lib.mkDefault "kitty.desktop\n";

      # fish is the shell the terminals start. This installs it, lists it in
      # /etc/shells and links the package's share/fish/vendor_conf.d, where the
      # prompt's snippet is.
      programs.fish.enable = lib.mkDefault true;

      # And it is the login shell of normal users, ahead of nixpkgs' own default
      # (bash, at mkDefault) and behind anything the configuration says. root's
      # shell follows `users.defaultUserShell` in nixpkgs, so it is named here at
      # the same priority: a broken fish must not take away the rescue shell.
      # Not when the default is something else than fish, which is then the
      # configuration's own choice for everybody.
      users.defaultUserShell = lib.mkIf (cfg.fish.loginShell && config.programs.fish.enable) (
        lib.mkOverride 900 pkgs.fish
      );
      users.users.root.shell = lib.mkIf (
        cfg.fish.loginShell && config.programs.fish.enable && config.users.defaultUserShell == pkgs.fish
      ) (lib.mkOverride 900 pkgs.bashInteractive);

      # kitty starts fish, or the login shell where there is none.
      environment.etc."xdg/kitty/kitty.conf" =
        if config.programs.fish.enable then
          { source = "${cfg.package}/share/halfling/kitty.conf"; }
        else
          { text = "include ${cfg.package}/share/halfling/kitty.conf\nshell .\n"; };

      # Where the color scheme is written for other programs to follow.
      programs.dconf.enable = lib.mkDefault true;

      # Over nixpkgs' own niri, but under one the configuration names.
      programs.niri.package = lib.mkDefault cfg.niri.package;

      # So that the backgrounds other packages install are found, with their
      # light and dark pairs.
      environment.pathsToLink = [
        "/share/backgrounds"
        "/share/gnome-background-properties"
      ];

      # "halfling" in display managers: generates niri's config, then starts niri.
      services.displayManager.sessionPackages = [ cfg.package ];

      # The unit comes from the package; this only starts it with the session.
      systemd.packages = [ cfg.package ];
      systemd.user.services.halfling = {
        wantedBy = [ "graphical-session.target" ];
        # Otherwise NixOS replaces the session's PATH with a minimal one.
        enableDefaultPath = false;
      };
      # Locks before sleep and on logind's request, whatever the shell does.
      systemd.user.services.halfling-lockd = {
        wantedBy = [ "graphical-session.target" ];
        # The lock command is looked for on the session's PATH.
        enableDefaultPath = false;
      };
      systemd.user.services.halfling-polkit-agent = lib.mkIf cfg.polkitAgent.enable {
        description = "Polkit authentication agent for halfling's session";
        wantedBy = [ "graphical-session.target" ];
        partOf = [ "graphical-session.target" ];
        after = [ "graphical-session.target" ];
        # Other desktops bring their own.
        unitConfig.ConditionEnvironment = "NIRI_SOCKET";
        serviceConfig = {
          # Without the schemas it cannot read the desktop's settings, the theme
          # among them, and would always be light.
          ExecStart = pkgs.writeShellScript "halfling-polkit-agent" ''
            export XDG_DATA_DIRS="${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}:${pkgs.adw-gtk3}/share''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
            exec ${pkgs.polkit_gnome}/libexec/polkit-gnome-authentication-agent-1
          '';
          Restart = "on-failure";
          RestartSec = 2;
        };
      };
      # The dropdown terminal, started when first asked for. What runs in it
      # gets the session's PATH too.
      systemd.user.services.halfling-terminal.enableDefaultPath = false;
    })
  ];
}
