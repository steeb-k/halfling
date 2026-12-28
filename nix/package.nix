# The halfling shell and halflingctl.
{
  lib,
  rustPlatform,
  pkg-config,
  gobject-introspection,
  wrapGAppsHook4,
  gtk4,
  gtk4-layer-shell,
  libadwaita,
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
    astalPkgs.io
    astalPkgs.astal4
  ];

  # Only the shell is a GTK program. halflingctl stays an unwrapped binary so
  # that it starts instantly from a keybind.
  dontWrapGApps = true;
  postFixup = ''
    wrapGApp $out/bin/halfling
  '';

  postInstall = ''
    install -Dm644 data/halfling.service $out/lib/systemd/user/halfling.service
    substituteInPlace $out/lib/systemd/user/halfling.service \
      --replace-fail @bindir@ $out/bin
  '';

  meta.mainProgram = "halfling";
}
