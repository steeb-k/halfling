# niri at the release halfling is written for, without halfling's patches. Where
# nixpkgs still ships an older one, the release is built from its own source
# tag; where it ships that release or a newer one, that is used as it is.
{
  lib,
  niri,
  fetchFromGitHub,
  copyDesktopItems,
  libdisplay-info,
}:
let
  release = import ./release.nix;
in
if lib.versionOlder niri.version release then
  niri.overrideAttrs (
    finalAttrs: old: {
      version = release;

      src = fetchFromGitHub {
        owner = "niri-wm";
        repo = "niri";
        tag = "v${release}";
        hash = "sha256-wEZbbqNJKD1faBXwjys5UPa6My0rahSmk6VC/nAy2A0=";
      };
      cargoHash = "sha256-GlP/o9r1b2xsgH7Op26+zRV5KLZIFfyKJ64Tbe/GRT0=";

      # What the release needs that nixpkgs' recipe for the older one does not do.
      postPatch = ''
        patchShebangs resources/niri-session
        substituteInPlace resources/niri.service \
          --replace-fail 'ExecStart=niri' "ExecStart=$out/bin/niri"
      '';
      nativeBuildInputs = old.nativeBuildInputs ++ [ copyDesktopItems ];
      # 26.04 took libdisplay-info 0.3; this release takes the current one.
      buildInputs = lib.filter (input: (input.pname or "") != "libdisplay-info") old.buildInputs ++ [
        libdisplay-info
      ];
      desktopItems = [ "${finalAttrs.src}/resources/rs.bxt.niri.desktop" ];
      postInstall = old.postInstall + ''
        install -Dm0644 resources/niri.png -t $out/share/icons/hicolor/256x256/apps
        install -Dm0644 resources/niri.svg -t $out/share/icons/hicolor/scalable/apps
      '';
    }
  )
else
  niri
