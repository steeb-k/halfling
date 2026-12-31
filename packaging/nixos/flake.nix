# A starting point for /etc/nixos/flake.nix, beside the configuration.nix and
# hardware-configuration.nix that the NixOS installer wrote. See README.md.
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";
    # A commit that has been tried out. Without it: the newest.
    halfling.url = "github:steeb-k/halfling/5d02400";
  };

  outputs =
    { nixpkgs, halfling, ... }:
    {
      nixosConfigurations.laptop = nixpkgs.lib.nixosSystem {
        modules = [
          ./configuration.nix
          halfling.nixosModules.default
          {
            programs.halfling.enable = true;

            # Turn these on later, one at a time.

            # Touchpad gestures. Builds niri from source.
            # programs.halfling.niri.patched = true;

            # NixOS then offers the reader for sudo and login as well.
            # programs.halfling.biometrics.fingerprint.enable = true;

            # Replaces your login screen.
            # programs.halfling.greeter.enable = true;
          }
        ];
      };
    };
}
