# load-environ, bash
#
# Printed by `load-environ --print-function=bash` for the shell to eval.
# @BIN@ is replaced by the executable and these comments are removed. The
# definitions are evaluated with aliases off, and no variable is set.
#
# With --print-function or a -- argument the executable runs directly. Otherwise
# it prints export commands (or, for help, a command that reruns it outside the
# capture), which the function evals. --__from-function passes the bash
# version and BASHOPTS.

# Under set -E or -T the caller's ERR, DEBUG and RETURN traps are inherited for
# the whole function even after set +ET, so the work is done in a nested
# function that is entered with them off.
load-environ() {
    builtin local -
    builtin set +aeEfkTuvx +o posix
    _le_run "$@" || builtin return
}

# bash re-parses command substitutions with the caller's aliases, so commands
# inside are escaped. printf, not echo, because xpg_echo would read the \b of
# \builtin as an escape.
_le_run() {
    if _le_direct "$@"; then
        command @BIN@ "$@"
    else
        builtin eval "$(\command @BIN@ --__from-function="bash ${BASH_VERSINFO[0]}.${BASH_VERSINFO[1]} $BASHOPTS" "$@" || \builtin printf '%s\n' "\\builtin return $?")"
    fi
}

# Whether the executable should run directly: --print-function, or a --
# argument. Shifts rather than using a loop variable, which would be visible to
# the eval's exports. test, not case or [[ ]], which obey nocasematch.
_le_direct() {
    builtin test "${1%%=*}" = --print-function && builtin return 0
    while (( $# )); do
        builtin test "$1" = -- && builtin return 0
        builtin shift
    done
    builtin return 1
}
