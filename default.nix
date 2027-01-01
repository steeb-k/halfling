# halfling's packages, without flakes: `nix-build -A halfling`.
{
  system ? builtins.currentSystem,
}:
import ./nix/packages.nix (import ./nix/pinned.nix { inherit system; })
