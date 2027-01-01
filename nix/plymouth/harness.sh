#!/bin/sh
# Builds `harness.c` against the script interpreter in Plymouth's sources.
# Usage: harness.sh PLYMOUTH_SOURCE OUTPUT_DIR [HARNESS_C]
# Needs a C compiler, pkg-config, pangocairo and libxkbcommon's headers.
set -eu
plymouth=$1
out=$2
harness=${3:-$(dirname "$0")/harness.c}
script=$plymouth/src/plugins/splash/script
mkdir -p "$out"

# What Plymouth's build makes of its own .script files.
for name in image math plymouth sprite string; do
    {
        echo "static const char *script_lib_${name}_string ="
        sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/.*/"&\\n"/' "$script/script-lib-$name.script"
        echo ';'
    } >"$out/script-lib-$name.script.h"
done
: >"$out/config.h"

# shellcheck disable=SC2046
cc -O1 -w -D_GNU_SOURCE -o "$out/harness" \
    -I"$out" -I"$script" -I"$plymouth/src/libply" -I"$plymouth/src/libply-splash-core" \
    -I"$plymouth/src/libply-splash-graphics" \
    $(pkg-config --cflags pangocairo xkbcommon) \
    "$harness" \
    "$script/script.c" "$script/script-scan.c" "$script/script-parse.c" \
    "$script/script-execute.c" "$script/script-object.c" "$script/script-debug.c" \
    "$script/script-lib-math.c" "$script/script-lib-plymouth.c" "$script/script-lib-string.c" \
    "$plymouth/src/libply/ply-list.c" "$plymouth/src/libply/ply-hashtable.c" \
    "$plymouth/src/libply/ply-logger.c" "$plymouth/src/libply/ply-bitarray.c" \
    "$plymouth/src/libply/ply-utils.c" "$plymouth/src/libply/ply-buffer.c" \
    $(pkg-config --libs pangocairo xkbcommon) -lm -ldl
