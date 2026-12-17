# load-environ

Imports variables from environ(7) files, such as `/proc/PID/environ`, into
bash, zsh, or a command.

```sh
load-environ ./env --all                 # export everything but the shell's own state
load-environ ./env PATH CC CFLAGS        # export only these
load-environ ./.env -n --all -- make     # run make under a newline-separated file
```

`load-environ --help` shows the full manual.

## Install

```sh
cargo install --path .
```

Exporting into the current shell needs the shell function, defined from the
shell's startup file:

```sh
eval "$(load-environ --print-function=bash)"   # ~/.bashrc
eval "$(load-environ --print-function=zsh)"    # ~/.zshrc
```

Running a command with `-- CMD ARGS...` works without it.

## Smaller builds

With a nightly toolchain, std can be rebuilt to abort without unwinding, which
drops the unwinding and backtrace code the prebuilt std carries:

```sh
cargo +nightly -Zunstable-options -Zbuild-std=std,panic_abort -Zpanic-immediate-abort \
    --config 'profile.release.panic="immediate-abort"' \
    build --release --artifact-dir DIR
install DIR/load-environ DEST
```

## Shell function

The function (in `src/shell/`) only resets the shell's options and evals what
the executable prints. The executable decides everything: for each variable it
prints a `case` on the variable's current type in the shell (`declare -p` in
bash, `${(t)VAR}` in zsh) that exports it only when the assignment would be a
plain string. With a `--` among the arguments, the function runs the
executable directly instead, which execs CMD with the environment.

Both halves are written to hold up against the calling shell's state: its
aliases (keywords and zsh global and suffix aliases included), options, zsh
`histchars`, and DEBUG/ERR/RETURN traps inherited under bash's `set -T` /
`set -E`. The tests in `tests/shell.rs` run it in real bash and zsh.

## License

MIT
