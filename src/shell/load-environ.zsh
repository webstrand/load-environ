# load-environ, zsh
#
# Printed by `load-environ --print-function=zsh` for the shell to eval.
# @BIN@ is replaced by the executable and these comments are removed (zsh's
# comment character depends on histchars). The definition is parsed by
# `emulate zsh -o no_aliases -c`, quoted as $'...' without a literal newline
# (csh_junkie_quotes would refuse one). The words before it are parsed with the
# caller's aliases, which zsh cannot escape against; that is left as is.
#
# With --print-function or a -- argument the executable runs directly.
# Otherwise it prints export commands (or, for help, a command that reruns it
# outside the capture), which the function evals.

# The function runs in zsh emulation with aliases off whatever the caller's
# options; local_options restores them and local_traps scopes the trap change.
load-environ() {
    builtin setopt local_options local_traps
    builtin trap - ZERR DEBUG
    if [[ $1 == --print-function* ]] || (( ${@[(Ie)--]} )); then
        command @BIN@ "$@"
    else
        builtin eval "$(command @BIN@ --__from-function=zsh "$@" || builtin print -r -- "builtin return $?")"
    fi
}
