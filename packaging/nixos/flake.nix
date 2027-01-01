# A starting point for /etc/nixos/flake.nix, beside the configuration.nix and
# hardware-configuration.nix that the NixOS installer wrote. See README.md.
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";
    # The newest commit that has been built and checked. For the very newest,
    # which may not build: leave out "/stable".
    halfling.url = "github:steeb-k/halfling/stable";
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

            # niri is built from source with halfling's patches, which on the first
            # install takes about 9 minutes and 5 GiB of memory. Without them:
            # programs.halfling.niri.patched = false;

            # Turn these on later, one at a time.

            # NixOS then offers the reader for sudo and login as well.
            # programs.halfling.biometrics.fingerprint.enable = true;

            # Replaces your login screen.
            # programs.halfling.greeter.enable = true;

            # halfling's boot splash, which also asks for an encrypted disk's
            # passphrase. See "Boot splash" in the README first.
            # programs.halfling.plymouth.enable = true;
          }
        ];
      };
    };
}
