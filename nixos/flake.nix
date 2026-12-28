{
  description = "Playground VM: niri + Astal, the base for a Rust desktop shell";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

    # nixpkgs no longer packages Astal and points at this flake instead.
    astal = {
      url = "github:Aylur/astal";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { nixpkgs, astal, ... }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      astalPkgs = astal.packages.${system};
      simple-bar = pkgs.callPackage ./pkgs/simple-bar.nix { inherit astal astalPkgs; };
    in
    {
      nixosConfigurations.nixos = nixpkgs.lib.nixosSystem {
        inherit system;
        specialArgs = { inherit simple-bar; };
        modules = [ ./configuration.nix ];
      };

      packages.${system}.simple-bar = simple-bar;

      # `nix develop /etc/nixos`: Rust plus every C library the shell will link.
      devShells.${system}.default = pkgs.mkShell {
        nativeBuildInputs = with pkgs; [
          cargo
          rustc
          clippy
          rustfmt
          rust-analyzer
          pkg-config
          gobject-introspection
        ];
        buildInputs =
          (with pkgs; [
            gtk4
            gtk4-layer-shell
            json-glib
            networkmanager
          ])
          ++ (with astalPkgs; [
            io
            astal4
            apps
            auth
            battery
            bluetooth
            greet
            mpris
            network
            notifd
            powerprofiles
            tray
            wireplumber
            workspace
          ]);
        RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
      };
    };
}
