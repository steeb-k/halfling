#!/bin/sh
# Pictures of the splash, made offscreen: one loop of the animation as an
# animated PNG at 1920x1080, every drawing on one sheet, and the passphrase
# screens. The screens are the theme's own script at work, in the harness.
#
# Usage: preview.sh GENERATOR HARNESS OUTPUT_DIR WORK_DIR [ACCENT]
set -eu
generator=$1
harness=$2
out=$3
work=$4
accent=${5:-amber}
tab=$(printf '\t')
mkdir -p "$out" "$work"

for variant in dark light; do
    theme=$work/$variant
    "$generator" theme --accent "$accent" --variant "$variant" --name halfling --out "$theme"
    play() {
        sed "s/|/$tab/g" | "$harness" "$theme" "$theme/halfling.script" "$1" boot
    }

    # Which drawing each of the loop's 150 refresh calls shows, and from that
    # where to take a picture and for how long it stays.
    echo 'trace|150' | play 1920x1080 >"$work/trace"
    awk -v work="$work" -v variant="$variant" '
        { if (NR == 1 || $1 != last) { n++; at[n] = NR; last = $1 } }
        END {
            before = 0
            for (i = 1; i <= n; i++) {
                until = i < n ? at[i + 1] : NR + 1
                printf "refresh|%d\nshot|%s/%s-%03d.png|0\n", at[i] - before, work, variant, i
                printf "%s/%s-%03d.png %d\n", work, variant, i, (until - at[i]) * 20 > (work "/list")
                before = at[i]
            }
        }' "$work/trace" >"$work/shots"
    play 1920x1080 <"$work/shots" >/dev/null
    "$generator" animate --frames "$work/list" --out "$out/boot-$variant.png"
    "$generator" sheet --accent "$accent" --variant "$variant" --out "$out/frames-$variant.png"

    play 1920x1080 >/dev/null <<END
password|Please enter passphrase for disk Samsung SSD 980 PRO (cryptroot):|9
shot|$out/passphrase-$variant.png|0
normal
password|Please enter passphrase for disk Samsung SSD 980 PRO (cryptroot):|0
capslock|1
refresh|2
shot|$out/passphrase-wrong-capslock-$variant.png|0
END
    play 640x400 >/dev/null <<END
password|Please enter passphrase for disk Samsung SSD 980 PRO (cryptroot):|9
shot|$out/passphrase-640x400-$variant.png|0
END
done
