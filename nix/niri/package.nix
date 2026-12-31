# niri with the patches in ./patches, applied in order of their names. Any fuzz
# fails the build, so that a new niri release shows what needs a look.
{
  lib,
  callPackage,
}:
let
  release = import ./release.nix;
  stock = callPackage ./stock.nix { };
in
assert lib.assertMsg (stock.version == release) ''
  halfling's niri patches are written for niri ${release}, but nixpkgs ships niri
  ${stock.version}. Carry nix/niri/patches forward and change nix/niri/release.nix,
  or set programs.halfling.niri.patched = false to run niri without them.
'';
stock.overrideAttrs (old: {
  patches =
    (old.patches or [ ])
    ++ lib.filter (path: lib.hasSuffix ".patch" (toString path)) (
      lib.filesystem.listFilesRecursive ./patches
    );
  patchFlags = [
    "-p1"
    "--fuzz=0"
  ];
})
