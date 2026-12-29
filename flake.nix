{
  description = "halfling: a Rust desktop shell for niri, and the VM that tests it";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

    # nixpkgs no longer packages Astal and points at this flake instead.
    astal = {
      url = "github:Aylur/astal";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      astal,
      ...
    }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      astalPkgs = astal.packages.${system};
      halfling = pkgs.callPackage ./nix/package.nix { inherit astalPkgs; };
      # The NixOS module, with this flake's build as the default package.
      halflingModule =
        { lib, pkgs, ... }:
        {
          imports = [ ./nix/module.nix ];
          programs.halfling.package = lib.mkDefault self.packages.${pkgs.stdenv.hostPlatform.system}.halfling;
        };
      # The host's fontconfig setup plus IBM Plex, which the host may not have.
      devFonts = pkgs.writeText "halfling-fonts.conf" ''
        <?xml version="1.0"?>
        <!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
        <fontconfig>
          <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
          <dir>${pkgs.ibm-plex}/share/fonts</dir>
        </fontconfig>
      '';
    in
    {
      nixosConfigurations.vm = nixpkgs.lib.nixosSystem {
        inherit system;
        modules = [
          halflingModule
          ./hosts/vm/configuration.nix
        ];
      };

      nixosModules = {
        halfling = halflingModule;
        default = halflingModule;
      };

      packages.${system} = {
        inherit halfling;
        default = halfling;
      };

      # `nix develop`: Rust plus every C library the shell will link.
      devShells.${system}.default = pkgs.mkShell {
        nativeBuildInputs = with pkgs; [
          cargo
          rustc
          clippy
          rustfmt
          rust-analyzer
          pkg-config
          gobject-introspection
          # For `niri validate`, in the tests.
          niri
        ];
        buildInputs =
          (with pkgs; [
            gtk4
            gtk4-layer-shell
            gsettings-desktop-schemas
            ibm-plex
            json-glib
            libadwaita
            linux-pam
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
        # Outside NixOS there is no /run/opengl-driver, so Nix-built GTK finds no
        # GPU driver and silently draws in software. Point it at the pinned Mesa.
        shellHook = ''
          if [ ! -e /run/opengl-driver ]; then
            export __EGL_VENDOR_LIBRARY_FILENAMES=${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json
            export VK_DRIVER_FILES=${pkgs.mesa}/share/vulkan/icd.d
            export FONTCONFIG_FILE=${devFonts}
          fi
        '';
      };
    };
}
