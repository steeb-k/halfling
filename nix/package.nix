# The halfling shell, its lock screen, its settings application and halflingctl.
{
  lib,
  rustPlatform,
  pkg-config,
  gobject-introspection,
  wrapGAppsHook4,
  gtk4,
  gtk4-layer-shell,
  libadwaita,
  linux-pam,
  gsettings-desktop-schemas,
  networkmanager,
  niri,
  astalPkgs,
}:
let
  root = ../.;
in
rustPlatform.buildRustPackage {
  pname = "halfling";
  version = "0.1.0";

  src = lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../crates
      ../data
    ];
  };
  cargoLock.lockFile = ../Cargo.lock;

  nativeBuildInputs = [
    pkg-config
    gobject-introspection
    wrapGAppsHook4
  ];
  buildInputs = [
    gtk4
    gtk4-layer-shell
    libadwaita
    linux-pam
    astalPkgs.io
    astalPkgs.astal4
    astalPkgs.battery
    astalPkgs.bluetooth
    astalPkgs.network
    astalPkgs.tray
    astalPkgs.wireplumber
    # libnm, which the network bindings link directly.
    networkmanager
    # org.gnome.desktop.interface, for the desktop-wide color scheme.
    gsettings-desktop-schemas
  ];

  # The tests check the generated config with the real niri.
  nativeCheckInputs = [ niri ];

  # The shell, the lock screen and the settings application are the GTK programs. halflingctl
  # stays an unwrapped binary so that it starts instantly from a keybind.
  dontWrapGApps = true;
  postFixup = ''
    wrapGApp $out/bin/halfling
    wrapGApp $out/bin/halfling-settings
    wrapGApp $out/bin/halfling-lock
  '';

  postInstall = ''
    install -Dm644 data/halfling.service $out/lib/systemd/user/halfling.service
    substituteInPlace $out/lib/systemd/user/halfling.service \
      --replace-fail @bindir@ $out/bin

    install -Dm755 data/halfling-session $out/bin/halfling-session
    substituteInPlace $out/bin/halfling-session --replace-fail @bindir@ $out/bin
    install -Dm644 data/halfling.desktop $out/share/wayland-sessions/halfling.desktop
    substituteInPlace $out/share/wayland-sessions/halfling.desktop \
      --replace-fail @bindir@ $out/bin

    # What launchers list as "Settings".
    install -Dm644 data/dev.halfling.Settings.desktop \
      $out/share/applications/dev.halfling.Settings.desktop
    substituteInPlace $out/share/applications/dev.halfling.Settings.desktop \
      --replace-fail @bindir@ $out/bin
  '';

  # What `services.displayManager.sessionPackages` asks for.
  passthru.providedSessions = [ "halfling" ];

  meta = {
    mainProgram = "halfling";
    license = lib.licenses.gpl3Plus;
  };
}
