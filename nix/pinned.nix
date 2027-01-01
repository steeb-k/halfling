# The nixpkgs that flake.lock names, for a computer without flakes. Building with
# it, whatever the computer's own nixpkgs is, gives the same results as the
# flake does, so a binary cache of halfling's builds has them.
{ system }:
let
  locked = (builtins.fromJSON (builtins.readFile ../flake.lock)).nodes.nixpkgs.locked;
in
import
  (builtins.fetchTarball {
    url = "https://github.com/${locked.owner}/${locked.repo}/archive/${locked.rev}.tar.gz";
    sha256 = locked.narHash;
  })
  {
    inherit system;
    config = { };
    overlays = [ ];
  }
