# The theme's script, run by Plymouth's own interpreter: every callback, at
# several screen sizes. Only the drawing is stood in for (`harness.c`).
{
  pkgs,
  themes,
}:
pkgs.runCommandCC "halfling-plymouth-script"
  {
    nativeBuildInputs = [ pkgs.pkg-config ];
    buildInputs = [
      pkgs.pango
      pkgs.libxkbcommon
    ];
    FONTCONFIG_FILE = pkgs.makeFontsConf { fontDirectories = [ pkgs.ibm-plex ]; };
  }
  ''
    export HOME=$TMPDIR
    sh ${./harness.sh} ${pkgs.plymouth.src} $TMPDIR/harness ${./harness.c}
    for theme in ${toString themes}; do
      sh ${./scenarios.sh} $TMPDIR/harness/harness $theme/share/plymouth/themes/halfling
    done
    touch $out
  ''
