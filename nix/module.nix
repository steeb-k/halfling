# NixOS module for halfling. The flake wraps this and supplies the package.
{
  config,
  lib,
  options,
  pkgs,
  ...
}:
let
  cfg = config.programs.halfling;
  toml = pkgs.formats.toml { };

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
in
{
  options.programs.halfling = {
    enable = lib.mkEnableOption "halfling, a desktop shell for niri";

    package = lib.mkOption {
      type = lib.types.package;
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
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [
      cfg.package
      # The status icons are looked up in the icon theme.
      pkgs.adwaita-icon-theme
      # Opens the links in notifications.
      pkgs.xdg-utils
    ];
    environment.etc."halfling/config.toml".source = toml.generate "halfling-config.toml" cfg.settings;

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
      // lib.optionalAttrs haveGaze { gaze.control = lib.mkDefault decides; };
    };

    # halfling reads and sets the volume through PulseAudio's protocol.
    services.pipewire.pulse.enable = lib.mkIf config.services.pipewire.enable (lib.mkDefault true);

    # Where the color scheme is written for other programs to follow.
    programs.dconf.enable = lib.mkDefault true;

    # "halfling" in display managers: generates niri's config, then starts niri.
    services.displayManager.sessionPackages = [ cfg.package ];

    # The unit comes from the package; this only starts it with the session.
    systemd.packages = [ cfg.package ];
    systemd.user.services.halfling = {
      wantedBy = [ "graphical-session.target" ];
      # Otherwise NixOS replaces the session's PATH with a minimal one.
      enableDefaultPath = false;
    };
  };
}
