# Placeholder shell: Astal's own GTK 4 example bar, built unmodified from the
# pinned Astal source. Delete this once the Rust shell can draw a bar.
{
  stdenv,
  astal,
  astalPkgs,
  meson,
  ninja,
  pkg-config,
  gobject-introspection,
  wrapGAppsHook4,
  blueprint-compiler,
  dart-sass,
  vala,
}:
stdenv.mkDerivation {
  name = "simple-bar";
  src = "${astal}/examples/gtk4/simple-bar/vala";
  nativeBuildInputs = [
    meson
    ninja
    pkg-config
    gobject-introspection
    wrapGAppsHook4
    blueprint-compiler
    dart-sass
    vala
  ];
  buildInputs = with astalPkgs; [
    astal4
    battery
    wireplumber
    network
    mpris
    powerprofiles
    tray
    bluetooth
  ];
  meta.mainProgram = "simple-bar";
}
