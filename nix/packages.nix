# What halfling builds, from one nixpkgs. The flake and the entry points for a
# computer without flakes (../default.nix, ../nixos) both use this, so that they
# build the same things.
pkgs: rec {
  # niri without the patches, at the release halfling is written for.
  niri-stock = pkgs.callPackage ./niri/stock.nix { };
  halfling = pkgs.callPackage ./package.nix { niri = niri-stock; };
  niri-halfling = pkgs.callPackage ./niri/package.nix { };
}
