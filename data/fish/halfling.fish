# halfling's fish setup: starship as the prompt, in the colors halfling writes
# for the user's style and accent (see crates/halfling-config/src/prompt.rs).
#
# Installed in fish's vendor_conf.d, so that every interactive fish of the
# person gets it, over SSH too, and nothing in their ~/.config/fish is touched.
# It uses the prompt file halfling has written for this person; before the
# first one is written, the package's own (dark, in the default accent). It
# steps aside for a prompt of their own: a fish_prompt function in their
# functions directory, a starship.toml of theirs, or STARSHIP_CONFIG.

if status is-interactive; and command -q starship
    set -l config $HOME/.config
    test -n "$XDG_CONFIG_HOME"; and set config $XDG_CONFIG_HOME
    set -l state $HOME/.local/state
    test -n "$XDG_STATE_HOME"; and set state $XDG_STATE_HOME
    set -l theme $state/halfling/starship.toml
    # The package's data directory, filled in when it is built.
    set -l shipped @datadir@/halfling/starship.toml
    test -f $theme; or set theme $shipped

    if test -f $theme; and not test -f $config/fish/functions/fish_prompt.fish
        # Starship reads the file at every prompt, so a change of style or
        # accent shows at the next one.
        if not set -q STARSHIP_CONFIG; and not test -f $HOME/.config/starship.toml
            set -gx STARSHIP_CONFIG $theme
        end
        # The prompt is the welcome. A greeting the person chose stays.
        set -q fish_greeting; or set -g fish_greeting
        starship init fish | source
    end
end
