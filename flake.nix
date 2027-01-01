{
  description = "halfling: a Rust desktop shell for niri, and the VM that tests it";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";
  };

  outputs =
    {
      self,
      nixpkgs,
      ...
    }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      inherit (import ./nix/packages.nix pkgs) niri-stock halfling niri-halfling;
      # The NixOS module, with this flake's builds as the default packages.
      halflingModule =
        {
          config,
          lib,
          pkgs,
          ...
        }:
        let
          built = self.packages.${pkgs.stdenv.hostPlatform.system};
        in
        {
          imports = [ ./nix/module.nix ];
          programs.halfling.package = lib.mkDefault built.halfling;
          programs.halfling.niri.package = lib.mkDefault (
            if config.programs.halfling.niri.patched then built.niri-halfling else built.niri-stock
          );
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
        inherit halfling niri-halfling niri-stock;
        default = halfling;
        # The boot splash with the default accent, as the module builds it.
        plymouth-theme = pkgs.callPackage ./nix/plymouth/theme.nix { inherit halfling; };
        plymouth-theme-light = pkgs.callPackage ./nix/plymouth/theme.nix {
          inherit halfling;
          variant = "light";
        };
      };

      # The login screen's PAM stack, for every combination of modules.
      checks.${system} = {
        greeter-pam = import ./nix/greeter-pam-test.nix {
          inherit pkgs halflingModule;
          inherit (nixpkgs) lib;
          inherit (nixpkgs.lib) nixosSystem;
        };
        # The module with nothing but `enable = true`.
        module-bare = import ./nix/module-bare-test.nix {
          inherit
            pkgs
            halflingModule
            niri-halfling
            niri-stock
            ;
          inherit (nixpkgs) lib;
          inherit (nixpkgs.lib) nixosSystem;
        };
        # The boot splash option, on and off.
        module-plymouth = import ./nix/module-plymouth-test.nix {
          inherit pkgs halflingModule;
          inherit (nixpkgs) lib;
          inherit (nixpkgs.lib) nixosSystem;
        };
        # The boot splash's script, run by Plymouth's interpreter.
        plymouth-script = import ./nix/plymouth/check.nix {
          inherit pkgs;
          themes = [
            self.packages.${system}.plymouth-theme
            self.packages.${system}.plymouth-theme-light
          ];
        };
        # What the script that restarts a hung greetd does and leaves alone.
        greeter-recover = import ./nix/greeter-recover-test.nix { inherit pkgs; };
        # Without flakes, the same builds: a binary cache has only the flake's.
        no-flake =
          let
            plain = import ./default.nix { inherit system; };
            same = name: plain.${name}.outPath == self.packages.${system}.${name}.outPath;
          in
          assert nixpkgs.lib.assertMsg (
            same "halfling" && same "niri-halfling" && same "niri-stock"
          ) "default.nix builds something else than the flake does";
          pkgs.emptyFile;
        # The tests again, with the patched niri validating what only it takes.
        halfling-patched-niri = halfling.override { niri = niri-halfling; };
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
          # For `niri validate`, in the tests.
          niri-stock
        ];
        buildInputs = with pkgs; [
          gtk4
          gtk4-layer-shell
          gsettings-desktop-schemas
          ibm-plex
          libadwaita
          linux-pam
          vte-gtk4
          # Headers only, for `nix/plymouth/harness.c`.
          libxkbcommon
        ];
        RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
        # The tests draw SVGs, the logo among them.
        GDK_PIXBUF_MODULE_FILE = pkgs.gnome._gdkPixbufCacheBuilder_DO_NOT_USE {
          extraLoaders = [
            pkgs.librsvg
            pkgs.webp-pixbuf-loader
          ];
        };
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
