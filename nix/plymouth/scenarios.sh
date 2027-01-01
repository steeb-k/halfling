#!/bin/sh
# Takes a built theme through what plymouthd can ask of it, with the harness.
# Usage: scenarios.sh HARNESS THEME_DIR [PICTURE_DIR]
set -eu
harness=$1
theme=$2
pictures=${3:-}
name=$(basename "$theme"/*.script .script)
tab=$(printf '\t')

# run SIZES MODE: the commands on stdin, with | for a tab.
run() {
    sed "s/|/$tab/g" | "$harness" "$theme" "$theme/$name.script" "$1" "$2" >/dev/null
}
# The picture of the first display, if pictures are wanted.
shot() {
    if [ -n "$pictures" ]; then echo "shot|$pictures/$1.png|0"; else echo "#"; fi
}

root='Please enter passphrase for disk Samsung SSD 980 PRO 1TB (cryptroot):'
data='Please enter passphrase for disk Backup (cryptdata):'
wrong='That passphrase did not work'

for size in 640x400 640x480 800x600 1024x768 1280x800 1920x1080 2560x1600 3840x2160 480x800 1080x1920; do
    echo "size $size"
    run "$size" boot <<END
password|$root|0
expect-text|(cryptroot)
expect-images|entry-|1
expect-images|bullet-|0
password|$root|8
expect-images|bullet-|8
no-text|SECRET-TYPED
password|$root|200
expect-images|bullet-|21
$(shot "prompt-$size")
normal
expect-images|entry-|0
expect-images|bullet-|0
password|$root|0
expect-text|$wrong
capslock|1
refresh|2
expect-text|Caps Lock is on
$(shot "retry-capslock-$size")
password|$root|3
no-text|$wrong
capslock|0
refresh|2
no-text|Caps Lock
END
done

echo "two disks"
run 1280x800 boot <<END
password|$root|0
password|$root|5
normal
password|$data|0
no-text|$wrong
expect-text|(cryptdata)
password|$data|4
normal
password|$root|0
expect-text|$wrong
password|$data|0
password|$root|0
expect-text|$wrong
END

echo "queued without a normal screen between"
run 1280x800 boot <<END
password|$root|6
password|$data|0
no-text|$wrong
password|$data|2
password|$root|0
expect-text|$wrong
END

echo "backspacing to nothing is not a wrong passphrase"
run 1280x800 boot <<END
password|$root|3
password|$root|0
no-text|$wrong
END

echo "question, messages, updates"
run 1280x800 boot <<END
question|Enter the recovery key|
expect-text|recovery key
question|Enter the recovery key|abcdef-123456
expect-text|abcdef-123456
expect-images|bullet-|0
question|Enter the recovery key|$(printf '%0200d' 7)
$(shot question)
normal
no-text|recovery
message|Checking the file system on /dev/sda2: 40%
expect-text|Checking the file system
message|A second message
message|A third message
message|A fourth message
expect-text|fourth
no-text|Checking
hide-message|A fourth message
no-text|fourth
expect-text|Checking
$(shot message)
password|$data|2
expect-text|(cryptdata)
expect-text|third
$(shot message-and-prompt)
END
run 1920x1080 updates <<END
update|42
expect-text|Installing updates
expect-text|42%
$(shot updates)
END

echo "a path with no spaces, and a very long prompt"
run 640x400 boot <<END
password|Passphrase for /dev/disk/by-uuid/0123456789abcdef-0123-4567-89ab-cdef01234567-and-yet-more-of-it-to-be-sure|1
password|Please enter the passphrase for the disk with a very long description that goes on and on, and then on for a while longer than any screen is wide (cryptlong):|1
expect-text|cryptlong
END

echo "animation"
printf 'trace\t300\n' | "$harness" "$theme" "$theme/$name.script" 1920x1080 boot |
    awk 'BEGIN { last = 0; most = 0 }
        { d = $1 - last; if (d < -1 || d > 1) { print "jump at " NR; exit 1 }
          last = $1; if ($1 > most) most = $1
          # The trace starts one call after the first; the loop is 150 long.
          if (NR % 150 == 149 && $1 != 0) { print "not home at " NR; exit 1 } }
        END { if (NR != 300 || most != 27) { print "did not run: " NR " " most; exit 1 } }'

echo "displays"
run 2560x1600 boot <<END
expect-images|mark-2-|1
display-add|1920x1080
expect-images|mark-2-|1
expect-images|word-2|1
password|$root|4
$(shot two-displays)
END
run 1920x1080,800x600 boot <<END
password|$root|4
expect-images|entry-1|1
END
run 3840x2160 boot <<END
expect-images|mark-2-|1
display-add|640x480
expect-images|mark-1-|1
END
run 400x700 boot <<END
expect-images|word-|0
expect-images|mark-1-|1
END
# The keyboard the Plymouth library holds goes with its display: after one is
# gone, Caps Lock is not asked for again.
run 1920x1080,1280x800 boot <<END
password|$root|1
refresh|2
display-remove
capslock-forget
refresh|5
password|$root|2
refresh|5
expect-capslock-unasked
END

echo "quit"
for mode in boot shutdown; do
    run 1920x1080 "$mode" <<END
refresh|20
password|$root|2
quit
expect-frame|0
expect-images|entry-|0
expect-images|word-|1
no-text|cryptroot
refresh|20
expect-frame|0
$(shot "quit-$mode")
END
done
echo "all scenarios passed"
