# The boot splash as a Plymouth theme package, drawn by the generator that is
# built with halfling (`crates/halfling-plymouth`).
{
  lib,
  runCommand,
  halfling,
  accent ? "amber",
  variant ? "dark",
}:
runCommand "halfling-plymouth-theme-${variant}" { } ''
  ${halfling}/libexec/halfling-plymouth-theme theme \
    --accent ${lib.escapeShellArg accent} --variant ${variant} \
    --name halfling --out $out/share/plymouth/themes/halfling
''
