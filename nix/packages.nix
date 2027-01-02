# What halfling builds, from one nixpkgs. The flake and the entry points for a
# computer without flakes (../default.nix, ../nixos) both use this, so that they
# build the same things.
pkgs: rec {
  # The package's own tests run against the unpatched release, which is the
  # base of the patched build and so is there anyway; `halfling-patched-niri`
  # in the flake runs them again with the patched one.
  halfling = pkgs.callPackage ./package.nix { niri = pkgs.callPackage ./niri/stock.nix { }; };
  niri-halfling = pkgs.callPackage ./niri/package.nix { };
}
