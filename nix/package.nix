# The halfling shell itself.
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

  meta.mainProgram = "halfling";
}
