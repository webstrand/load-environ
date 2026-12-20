// Runs the shell functions in real bash and zsh. A test is skipped when its
// shell is not installed.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_load-environ");

// An environ(7) file in its own temp directory, removed on drop.
struct Environ {
    path: PathBuf,
}

impl Drop for Environ {
    fn drop(&mut self) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

// Creates an environ(7) file of RECORDS.
fn environ(records: &[&str]) -> Environ {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "load-environ-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("environ");
    let mut data = Vec::new();
    for r in records {
        data.extend_from_slice(r.as_bytes());
        data.push(0);
    }
    std::fs::write(&path, data).unwrap();
    Environ { path }
}

// Runs SCRIPT in SHELL without startup files, with $BIN and $ENVIRON set.
// None if SHELL is not installed.
fn run(shell: &str, environ: &Environ, script: &str) -> Option<Output> {
    let mut cmd = Command::new(shell);
    if shell == "zsh" {
        cmd.arg("-f");
    } else {
        cmd.args(["--norc", "--noprofile"]);
    }
    let out = cmd
        .arg("-c")
        .arg(script)
        .env("BIN", BIN)
        .env("ENVIRON", &environ.path)
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(out) => Some(out),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("{shell} not installed; skipped");
            None
        }
        Err(e) => panic!("cannot run {shell}: {e}"),
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn define(shell: &str) -> String {
    format!(r#"eval "$("$BIN" --print-function={shell})""#)
}

#[test]
fn exports_all_safe_variables() {
    let env = environ(&["FOO=bar baz", "QUOTE=it's", "IFS=x", "1BAD=x"]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            load-environ "$ENVIRON" --all || exit 9
            printf '%s|%s|%s\n' "$FOO" "$QUOTE" "$([[ $IFS == x ]] && echo clobbered || echo kept)""#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(stdout(&out), "bar baz|it's|kept\n", "{shell}: {out:?}");
    }
}

#[test]
fn integer_values_are_checked() {
    let env = environ(&["N=$(echo pwned >&2)", "M=08", "K=-12"]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            typeset -i N=1 M=1 K=1
            load-environ "$ENVIRON" --all
            echo "$N $M $K""#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(stdout(&out), "1 1 -12\n", "{shell}: {out:?}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("pwned"),
            "{shell}"
        );
    }
}

#[test]
fn named_variable_that_cannot_be_exported_is_an_error() {
    let env = environ(&["arr=x"]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            typeset -a arr=(1 2)
            load-environ "$ENVIRON" arr; echo "rc=$?""#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(stdout(&out), "rc=1\n", "{shell}: {out:?}");
    }
}

#[test]
fn runs_command_with_environment() {
    let env = environ(&["FOO=from-file"]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            load-environ "$ENVIRON" FOO -- sh -c 'echo "$FOO"'; echo "outer=${{FOO-unset}}""#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(stdout(&out), "from-file\nouter=unset\n", "{shell}: {out:?}");
    }
}

#[test]
fn bash_aliases_do_not_apply() {
    let env = environ(&["FOO=bar"]);
    // Aliases are active both at definition and at call time.
    let aliases = r#"shopt -s expand_aliases
        alias builtin='echo HIJACK' command='echo HIJACK' _le_export='echo HIJACK'
        alias _le_main='echo HIJACK' _le_direct='echo HIJACK' _le_exportable='echo HIJACK'"#;
    let script = format!(
        r#"{aliases}
        {}
        load-environ "$ENVIRON" --all; echo "FOO=$FOO"
        shopt -q expand_aliases && echo still-on"#,
        define("bash")
    );
    let Some(out) = run("bash", &env, &script) else {
        return;
    };
    assert_eq!(stdout(&out), "FOO=bar\nstill-on\n", "{out:?}");
}

#[test]
fn zsh_aliases_and_histchars_do_not_apply() {
    let env = environ(&["FOO=bar"]);
    let script = format!(
        r#"alias builtin='echo HIJACK' command='echo HIJACK' _le_export='echo HIJACK'
        alias _le_direct='echo HIJACK' _le_exportable='echo HIJACK'
        alias -g a='HIJACK' n='HIJACK'
        histchars='!^%'
        setopt rc_quotes
        {}
        load-environ "$ENVIRON" --all; echo "FOO=$FOO"
        [[ -o aliases && -o rc_quotes && $histchars == '!^%' ]] && echo unchanged"#,
        define("zsh")
    );
    let Some(out) = run("zsh", &env, &script) else {
        return;
    };
    assert_eq!(stdout(&out), "FOO=bar\nunchanged\n", "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{out:?}");
}

#[test]
fn bash_inherited_traps_see_only_the_wrapper() {
    let env = environ(&["FOO=bar"]);
    let script = format!(
        r#"{}
        set -T
        trap 'echo "DEBUG $BASH_COMMAND"' DEBUG
        load-environ "$ENVIRON" --all
        trap - DEBUG
        echo "FOO=$FOO""#,
        define("bash")
    );
    let Some(out) = run("bash", &env, &script) else {
        return;
    };
    let text = stdout(&out);
    for inner in ["declare", "export", "case"] {
        assert!(!text.contains(inner), "DEBUG trap saw {inner}: {text}");
    }
    assert!(text.ends_with("FOO=bar\n"), "{text}");
}

#[test]
fn bash_nocasematch_does_not_make_options_help() {
    let env = environ(&["FOO=bar"]);
    let script = format!(
        r#"{}
        shopt -s nocasematch
        load-environ "$ENVIRON" -H 2>/dev/null; echo "rc=$?""#,
        define("bash")
    );
    let Some(out) = run("bash", &env, &script) else {
        return;
    };
    // -H reaches the executable, which rejects it.
    assert_eq!(stdout(&out), "rc=1\n", "{out:?}");
}

#[test]
fn named_refusal_exports_nothing() {
    let env = environ(&["A=1", "arr=x"]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            typeset -a arr=(1 2)
            load-environ "$ENVIRON" A arr; echo "rc=$? A=${{A-unset}}""#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(stdout(&out), "rc=1 A=unset\n", "{shell}: {out:?}");
    }
}

#[test]
fn command_reads_a_pipe_once() {
    // FILE must be read once, by the CMD run, not by the run that is eval'd.
    let env = environ(&[]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            load-environ <(printf 'FOO=piped\0') FOO -- sh -c 'echo "$FOO"'"#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(stdout(&out), "piped\n", "{shell}: {out:?}");
    }
}

#[test]
fn bash_before_5_3_uses_command_substitution() {
    let env = environ(&["N=$(echo pwned >&2)", "FOO=bar"]);
    let script = r#"f() { eval "$("$BIN" --__from-function='bash 5.2 ' "$ENVIRON" --all)"; }
        typeset -i N=1
        f; echo "N=$N FOO=$FOO""#;
    let Some(out) = run("bash", &env, script) else {
        return;
    };
    assert_eq!(stdout(&out), "N=1 FOO=bar\n", "{out:?}");
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("pwned"),
        "{out:?}"
    );
}

#[test]
fn keyword_aliases_do_not_apply() {
    let env = environ(&["FOO=bar"]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            alias case='echo HIJACK' esac='echo HIJACK' always='echo HIJACK'
            {}
            load-environ "$ENVIRON" FOO; echo "FOO=$FOO""#,
            if shell == "bash" {
                "shopt -s expand_aliases"
            } else {
                ""
            },
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(stdout(&out), "FOO=bar\n", "{shell}: {out:?}");
    }
}

#[test]
fn defining_and_calling_leave_no_variables() {
    let env = environ(&["FOO=bar"]);
    // Variable names, excluding ones that change on their own and FOO.
    let names = |shell: &str| match shell {
        "bash" => "compgen -v | grep -vxE '_|BASH_.*|FUNCNAME|PIPESTATUS|FOO|before|after|state'",
        _ => "print -rl -- ${(k)parameters} | grep -vxE '_|FOO|before|after|state|parameters'",
    };
    for shell in ["bash", "zsh"] {
        for state in ["on", "off"] {
            let aliases = match (shell, state) {
                ("bash", "on") => "shopt -s expand_aliases",
                ("bash", _) => "shopt -u expand_aliases",
                (_, "on") => "setopt aliases",
                _ => "unsetopt aliases",
            };
            let query = match shell {
                "bash" => "shopt -q expand_aliases",
                _ => "[[ -o aliases ]]",
            };
            let script = format!(
                r#"{aliases}
                before=$({names} | sort)
                {}
                load-environ "$ENVIRON" --all
                after=$({names} | sort)
                [[ "$before" == "$after" ]] || {{ diff <(echo "$before") <(echo "$after"); exit 1; }}
                {query} && echo on || echo off"#,
                define(shell),
                names = names(shell),
            );
            let Some(out) = run(shell, &env, &script) else {
                continue;
            };
            assert_eq!(
                stdout(&out),
                format!("{state}\n"),
                "{shell} {state}: {out:?}"
            );
        }
    }
}

#[test]
fn help_and_no_arguments_under_the_function() {
    let env = environ(&[]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            load-environ >/dev/null 2>&1; echo "none=$?"
            load-environ --help >/dev/null 2>&1; echo "help=$?"
            load-environ --help 2>/dev/null | grep -c '^NAME' | sed 's/^/pages=/'"#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(
            stdout(&out),
            "none=2\nhelp=0\npages=1\n",
            "{shell}: {out:?}"
        );
    }
}

#[test]
fn modes_are_first_arguments_only() {
    let env = environ(&["FOO=bar"]);
    let run_bin = |args: &[&str]| {
        Command::new(BIN)
            .args(args)
            .env("LOAD_ENVIRON_SHELL", "zsh")
            .env("LOAD_ENVIRON_TARGET", "bash")
            .output()
            .unwrap()
    };
    let path = env.path.to_str().unwrap();
    // Elsewhere they are unknown options.
    let out = run_bin(&[path, "--__from-function=zsh", "FOO"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    // Without --__from-function there is no shell.
    let out = run_bin(&[path, "FOO"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let out = run_bin(&["--print-function=bash", "x"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let out = run_bin(&["--print-function=fish"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn function_pins_the_executable_found_along_path() {
    // Defined via a bare name on PATH, the function still finds the
    // executable after PATH changes.
    let bin = PathBuf::from(BIN);
    let dir = bin.parent().unwrap().to_str().unwrap().to_owned();
    let env = environ(&["PATH=/nonexistent", "FOO=bar"]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"PATH="{dir}:$PATH"
            eval "$(load-environ --print-function={shell})"
            load-environ "$ENVIRON" PATH FOO
            load-environ "$ENVIRON" FOO -- /bin/sh -c 'echo "$FOO"'"#
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(stdout(&out), "bar\n", "{shell}: {out:?}");
    }
}

// Runs BIN directly with ARGS and PATH.
fn bin(args: &[&std::ffi::OsStr], path: &str) -> Output {
    Command::new(BIN)
        .args(args)
        .env("PATH", path)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn startup_line_can_run_again() {
    let env = environ(&["FOO=bar"]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{0}
            PATH="${{BIN%/*}}:$PATH"
            eval "$(load-environ --print-function={shell})" || exit 9
            load-environ "$ENVIRON" FOO; echo "FOO=$FOO""#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(stdout(&out), "FOO=bar\n", "{shell}: {out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{shell}: {out:?}");
    }
}

#[test]
fn bash_xpg_echo_keeps_the_exit_status() {
    let env = environ(&[]);
    let script = format!(
        r#"{}
        shopt -s xpg_echo
        load-environ /nonexistent --all 2>/dev/null; echo "rc=$?""#,
        define("bash")
    );
    let Some(out) = run("bash", &env, &script) else {
        return;
    };
    assert_eq!(stdout(&out), "rc=1\n", "{out:?}");
}

#[test]
fn zsh_csh_junkie_quotes_does_not_break_the_definition() {
    let env = environ(&["FOO=bar"]);
    let script = format!(
        r#"setopt csh_junkie_quotes
        {}
        load-environ "$ENVIRON" FOO; echo "FOO=$FOO""#,
        define("zsh")
    );
    let Some(out) = run("zsh", &env, &script) else {
        return;
    };
    assert_eq!(stdout(&out), "FOO=bar\n", "{out:?}");
}

#[test]
fn integers_beyond_64_bits_and_negative_zero_are_refused() {
    let env = environ(&["N=99999999999999999999", "M=-0", "K=9223372036854775807"]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            typeset -i N=1 M=1 K=1
            load-environ "$ENVIRON" --all
            echo "$N $M $K""#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(
            stdout(&out),
            "1 1 9223372036854775807\n",
            "{shell}: {out:?}"
        );
    }
}

#[test]
fn nul_within_a_newline_separated_record_is_an_error() {
    let env = environ(&[]);
    std::fs::write(&env.path, b"A=x\0y\nB=2\n").unwrap();
    let out = bin(
        &[
            env.path.as_os_str(),
            "-n".as_ref(),
            "A".as_ref(),
            "--".as_ref(),
            "/bin/true".as_ref(),
        ],
        "/usr/bin:/bin",
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("NUL"),
        "{out:?}"
    );
}

#[test]
fn variable_named_dashdash_is_written_joined() {
    let env = environ(&["--=d", "FOO=bar"]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            load-environ "$ENVIRON" FOO -x--; echo "joined rc=$? FOO=$FOO"
            load-environ "$ENVIRON" FOO -x -- 2>&1; echo "separate rc=$?""#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        let text = stdout(&out);
        assert!(text.starts_with("joined rc=0 FOO=bar\n"), "{shell}: {text}");
        assert!(
            text.contains("written joined, as -i-- or -x--"),
            "{shell}: {text}"
        );
        assert!(text.ends_with("separate rc=1\n"), "{shell}: {text}");
    }
}

#[test]
fn help_starts_with_the_page() {
    let out = bin(
        &["--help".as_ref()],
        &std::env::var("PATH").unwrap_or_default(),
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(stdout(&out).starts_with("NAME"), "{out:?}");
}

#[test]
fn help_without_man_is_plain_text() {
    let out = bin(&[], "/nonexistent");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.starts_with("NAME\n"), "{text}");
    assert!(
        text.contains("load-environ FILE [-0 | -n] [OPS...] [-- CMD ARGS...]"),
        "{text}"
    );
    let out = bin(&["-h".as_ref()], "/nonexistent");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(stdout(&out).contains("SYNOPSIS"), "{out:?}");
}

#[test]
fn zsh_hidden_value_scalars_are_exported() {
    let env = environ(&["A=bar"]);
    let script = format!(
        r#"{}
        typeset -H A=x
        load-environ "$ENVIRON" A; echo "rc=$? A=$A""#,
        define("zsh")
    );
    let Some(out) = run("zsh", &env, &script) else {
        return;
    };
    assert_eq!(stdout(&out), "rc=0 A=bar\n", "{out:?}");
}

#[test]
fn command_lookup_passes_over_what_cannot_be_executed() {
    use std::os::unix::fs::PermissionsExt;
    let env = environ(&["FOO=bar"]);
    let dir = env.path.parent().unwrap();
    for (sub, mode) in [("p1", 0o001), ("p2", 0o755)] {
        let tool = dir.join(sub).join("tool");
        std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
        std::fs::write(&tool, format!("#!/bin/sh\necho {sub} \"$FOO\"\n")).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    let path = format!("{0}/p1:{0}/p2:/usr/bin:/bin", dir.display());
    let out = bin(
        &[
            env.path.as_os_str(),
            "FOO".as_ref(),
            "--".as_ref(),
            "tool".as_ref(),
        ],
        &path,
    );
    assert_eq!(stdout(&out), "p2 bar\n", "{out:?}");
}

#[test]
fn option_given_a_value_names_it() {
    let env = environ(&["FOO=bar"]);
    let out = bin(&[env.path.as_os_str(), "-a=1".as_ref()], "/usr/bin:/bin");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains("option '-a' takes no value, but was given '1'"),
        "{text}"
    );
}

// The absolute path of NAME along the tests' own PATH, for commands that run
// where PATH is replaced. Not /usr/bin, which a build sandbox (Nix) lacks.
fn tool(name: &str) -> String {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found along PATH"))
        .into_os_string()
        .into_string()
        .unwrap()
}

// Runs BIN directly with ARGS in exactly the environment AMBIENT.
fn bin_in(args: &[&str], ambient: &[(&str, &str)]) -> String {
    let out = Command::new(BIN)
        .args(args)
        .env_clear()
        .envs(ambient.iter().copied())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    stdout(&out)
}

#[test]
fn all_with_command_fills_the_terminal_and_restores_the_rest() {
    let env = environ(&[
        "PWD=/elsewhere",
        "SHLVL=9",
        "PATH=/before/bin",
        "HOME=/home/before",
        "MAIL=/var/mail/before",
        "TERM=before-term",
        "GPG_TTY=/dev/pts/9",
        "TMUX=/tmp/tmux-before",
        "KITTY_WINDOW_ID=9",
        "PS4=before> ",
        "TIMEFMT=before",
    ]);
    let file = env.path.to_str().unwrap();
    // Like after sudo: TERM kept, GPG_TTY empty, TMUX stripped, user
    // variables of the target user.
    let ambient = [
        ("PATH", "/usr/sbin:/usr/bin"),
        ("HOME", "/root"),
        ("MAIL", "/var/mail/root"),
        ("TERM", "here-term"),
        ("GPG_TTY", ""),
        ("KITTY_WINDOW_ID", "1"),
    ];
    let has = |text: &str, line: &str| text.lines().any(|l| l == line);
    let env_bin = tool("env");
    let env_bin = env_bin.as_str();

    let text = bin_in(&[file, "--all", "--", env_bin], &ambient);
    for line in [
        "PATH=/before/bin",
        "HOME=/home/before",
        "MAIL=/var/mail/before",
        "TERM=here-term",
        "GPG_TTY=",
        "TMUX=/tmp/tmux-before",
        "KITTY_WINDOW_ID=1",
        "PS4=before> ",
        "TIMEFMT=before",
    ] {
        assert!(has(&text, line), "--all lacks {line}: {text}");
    }
    for line in ["PWD=/elsewhere", "SHLVL=9"] {
        assert!(!has(&text, line), "--all has {line}: {text}");
    }

    // A terminal variable named explicitly is replaced, in either order.
    for args in [
        [file, "--all", "TERM", "--", env_bin],
        [file, "TERM", "--all", "--", env_bin],
    ] {
        let text = bin_in(&args, &ambient);
        assert!(has(&text, "TERM=before-term"), "{args:?}: {text}");
        assert!(has(&text, "GPG_TTY="), "{args:?}: {text}");
    }

    // --clobber replaces everything, including process state.
    let text = bin_in(&[file, "--clobber", "--", env_bin], &ambient);
    for line in [
        "TERM=before-term",
        "GPG_TTY=/dev/pts/9",
        "KITTY_WINDOW_ID=9",
        "PWD=/elsewhere",
        "SHLVL=9",
    ] {
        assert!(has(&text, line), "--clobber lacks {line}: {text}");
    }
}

#[test]
fn all_into_the_shell_leaves_its_terminal_user_and_variables() {
    let env = environ(&[
        "PWD=/elsewhere",
        "SHLVL=9",
        "HOME=/home/before",
        "GPG_TTY=/dev/pts/9",
        "TERM=before-term",
        "TMUX=/tmp/tmux-before",
        "COLORTERM=truecolor",
        "PS4=before> ",
        "PROMPT_COMMAND=before",
        "TIMEFMT=before",
        "KEPT=yes",
    ]);
    for shell in ["bash", "zsh"] {
        // Terminal variables missing from this shell are not filled in.
        let script = format!(
            r#"{}
            unset TMUX COLORTERM
            export GPG_TTY=here
            T=$TERM
            load-environ "$ENVIRON" --all || exit 9
            echo "KEPT=$KEPT PS4=$([[ $PS4 == 'before> ' ]] && echo clobbered || echo kept) PROMPT_COMMAND=${{PROMPT_COMMAND-unset}} TIMEFMT=$([[ $TIMEFMT == before ]] && echo clobbered || echo kept)"
            echo "GPG_TTY=$GPG_TTY HOME-kept=$([[ $HOME != /home/before ]] && echo yes) TERM-kept=$([[ $TERM == "$T" ]] && echo yes) TMUX=${{TMUX-unset}} COLORTERM=${{COLORTERM-unset}}""#,
            define(shell)
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(
            stdout(&out),
            "KEPT=yes PS4=kept PROMPT_COMMAND=unset TIMEFMT=kept\n\
             GPG_TTY=here HOME-kept=yes TERM-kept=yes TMUX=unset COLORTERM=unset\n",
            "{shell}: {out:?}"
        );
    }
}

#[test]
fn all_into_the_shell_keeps_either_shells_variables_from_its_children() {
    let env = environ(&[
        "SHELLOPTS=xtrace",
        "BASH_ENV=/nonexistent",
        "ENV=/nonexistent",
        "ZDOTDIR=/nonexistent",
        "ARGV0=fake",
        "HOST=elsewhere",
        "TMOUT=1",
        "KEPT=yes",
    ]);
    for shell in ["bash", "zsh"] {
        let script = format!(
            r#"{}
            unset HOST TMOUT
            load-environ "$ENVIRON" --all || exit 9
            {} | {} -E '^(SHELLOPTS|BASH_ENV|ENV|ZDOTDIR|ARGV0|HOST|TMOUT|KEPT)=' | {}"#,
            define(shell),
            tool("env"),
            tool("grep"),
            tool("sort"),
        );
        let Some(out) = run(shell, &env, &script) else {
            continue;
        };
        assert_eq!(stdout(&out), "KEPT=yes\n", "{shell}: {out:?}");
    }
}
