# niri, halfling, and stand-ins for parts not yet written.
{
  lib,
  pkgs,
  ...
}:

let
  sessionService = description: exec: {
    inherit description;
    wantedBy = [ "graphical-session.target" ];
    partOf = [ "graphical-session.target" ];
    after = [ "graphical-session.target" ];
    serviceConfig = {
      ExecStart = exec;
      Restart = "on-failure";
      RestartSec = 2;
    };
  };
in
{
  programs.niri.enable = true;
  # niri reads this when ~/.config/niri/config.kdl does not exist.
  environment.etc."niri/config.kdl".source = ../niri/config.kdl;

  services.greetd = {
    enable = true;
    useTextGreeter = true;
    settings.default_session.command = "${lib.getExe pkgs.tuigreet} --time --remember --asterisks --cmd niri-session";
  };
  security.pam.services.greetd.enableGnomeKeyring = true;
  security.pam.services.swaylock = { };

  programs.halfling = {
    enable = true;
    # Written to /etc/halfling/config.toml; a user file overrides it per key.
    settings.bar.clock.format = "%a %b %-d  %H:%M";
  };

  # Accessibility. Without this NixOS exports GTK_A11Y=none.
  services.gnome.at-spi2-core.enable = true;

  # Stand-ins that the Rust shell should eventually replace.
  systemd.user.services.mako = sessionService "Notification daemon" (lib.getExe pkgs.mako);
  systemd.user.services.polkit-agent = sessionService "Polkit authentication agent" "${pkgs.polkit_gnome}/libexec/polkit-gnome-authentication-agent-1";

  # D-Bus services that the Astal libraries are clients of.
  services.upower.enable = true;
  services.power-profiles-daemon.enable = true;
  hardware.bluetooth.enable = true;
  security.rtkit.enable = true;
  services.pipewire = {
    enable = true;
    alsa.enable = true;
    alsa.support32Bit = true;
    pulse.enable = true;
  };

  fonts.enableDefaultPackages = true;
  fonts.packages = with pkgs; [
    adwaita-fonts
    ibm-plex
    nerd-fonts.symbols-only
  ];
  fonts.fontconfig.defaultFonts = {
    sansSerif = [ "IBM Plex Sans" ];
    monospace = [ "IBM Plex Mono" ];
  };

  environment.systemPackages = with pkgs; [
    adwaita-icon-theme
    fuzzel
    kitty
    libnotify
    nautilus
    swaylock
    wdisplays
    wl-clipboard
    xwayland-satellite
  ];
}
