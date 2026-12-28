# niri, halfling, and stand-ins for parts not yet written.
{
  config,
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
  # halfling writes niri's config, in ~/.config/niri.
  programs.niri.enable = true;

  services.greetd = {
    enable = true;
    useTextGreeter = true;
    settings.default_session.command = "${lib.getExe pkgs.tuigreet} --time --remember --asterisks --cmd halfling-session";
    # Logs in without a password after boot, so that tests can exercise a fresh
    # login. This is for the playground VM only; logging out shows the greeter.
    settings.initial_session = {
      command = "${config.programs.halfling.package}/bin/halfling-session";
      user = "steeb";
    };
  };
  security.pam.services.greetd.enableGnomeKeyring = true;
  security.pam.services.swaylock = { };

  programs.halfling = {
    enable = true;
    # Written to /etc/halfling/config.toml; a user file overrides it per key.
    settings = {
      bar.clock.format = "%a %b %-d  %H:%M";
      niri = {
        input.keyboard.options = "caps:menu";
        # Boxes gives the VM twice the window's logical size, so 2 matches the host.
        outputs."Virtual-1".scale = 2;
      };
    };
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
    # `dconf read`, to see the color scheme halfling sets.
    dconf
    fuzzel
    kitty
    libnotify
    nautilus
    # A tray application to test with: `nm-applet --indicator`.
    networkmanagerapplet
    swaylock
    wdisplays
    wl-clipboard
    xwayland-satellite
  ];
}
