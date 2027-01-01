# The NixOS module, for a computer without flakes:
#
#   imports = [ <halfling/nixos> ];
#
# with this repository added as the channel `halfling`. See
# packaging/nixos/README.md.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  built = import ../nix/packages.nix (
    import ../nix/pinned.nix { inherit (pkgs.stdenv.hostPlatform) system; }
  );
in
{
  imports = [ ../nix/module.nix ];
  programs.halfling.package = lib.mkDefault built.halfling;
  programs.halfling.niri.package = lib.mkDefault (
    if config.programs.halfling.niri.patched then built.niri-halfling else built.niri-stock
  );
}
