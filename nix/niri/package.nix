# niri with the patches in ./patches, applied in order of their names. Any fuzz
# fails the build, so that a new niri release shows what needs a look.
{ lib, niri }:
niri.overrideAttrs (old: {
  patches =
    (old.patches or [ ])
    ++ lib.filter (path: lib.hasSuffix ".patch" (toString path)) (
      lib.filesystem.listFilesRecursive ./patches
    );
  patchFlags = [
    "-p1"
    "--fuzz=0"
  ];
})
