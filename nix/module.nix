# NixOS module for halfling. The flake wraps this and supplies the package.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.halfling;
  toml = pkgs.formats.toml { };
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
