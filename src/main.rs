use indexmap::IndexMap;
use os_str_bytes::OsStrBytesExt;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{self, IsTerminal, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio, exit};
use std::sync::LazyLock;

// Concatenates PARTS (anything AsRef<OsStr>) into an OsString; format! would
// require UTF-8.
macro_rules! oscat {
    ($($part:expr),+ $(,)?) => {
        // match, not let, so temporaries in the parts live to the end.
        match [$(AsRef::<std::ffi::OsStr>::as_ref(&$part)),+] {
            parts => {
                let capacity = parts.iter().map(|p| p.len()).sum();
                let mut result = std::ffi::OsString::with_capacity(capacity);
                for p in parts {
                    result.push(p);
                }
                result
            }
        }
    };
}

// The name this was run by, without its directory, for messages.
static ARGV0: LazyLock<OsString> = LazyLock::new(|| {
    std::env::args_os()
        .next()
        .and_then(|a| file_name(Path::new(&a)))
        .or_else(fallback_name)
        .unwrap_or_default()
});

fn file_name(path: &Path) -> Option<OsString> {
    path.file_name().map(|n| n.to_owned())
}

// MESSAGE prefixed with the program name, as a line.
fn message(message: impl AsRef<OsStr>) -> OsString {
    oscat!(*ARGV0, ": ", message, "\n")
}

// Writes MESSAGE to stderr in one write.
fn warn(message: impl AsRef<OsStr>) {
    let _ = std::io::stderr().write_all(self::message(message).as_bytes());
}

fn die(code: i32, message: impl AsRef<OsStr>) -> ! {
    warn(message);
    exit(code)
}

// Path of this executable. Linux appends " (deleted)" when the file has been
// replaced, so that is stripped.
fn own_exe() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(
        match exe.as_os_str().as_bytes().strip_suffix(b" (deleted)") {
            Some(path) => PathBuf::from(OsStr::from_bytes(path)),
            None => exe,
        },
    )
}

// File name of this executable, for when argv[0] has none.
fn fallback_name() -> Option<OsString> {
    file_name(&own_exe().ok()?)
}

// Where the selection goes: CMD's environment or the invoking shell.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Command,
    Export(Target),
}

// What --all does with a variable of FILE.
#[derive(Clone, Copy, PartialEq)]
enum AllRule {
    Take,
    Skip,
    // Taken only if absent from the environment CMD inherits; empty counts
    // as present.
    Fill,
}

// What --all does with KEY in MODE.
//
// Per-process state (PWD, SHLVL, ...) is always skipped.
//
// For CMD, everything else is taken (the use case is restoring the
// environment after sudo), except terminal and session variables, which are
// only filled in when absent.
//
// For the invoking shell, terminal, session and user variables and the
// bash/zsh variables are skipped, since they belong to that shell.
fn all_rule(key: &OsStr, mode: Mode) -> AllRule {
    const PROCESS: &[&str] = &["_", "PWD", "OLDPWD", "SHLVL", "COLUMNS", "LINES"];
    const TERMINAL: &[&str] = &[
        "COLORTERM",
        "EMACS",
        "GPG_TTY",
        "INSIDE_EMACS",
        "SSH_CLIENT",
        "SSH_CONNECTION",
        "SSH_TTY",
        "STY",
        "TERM",
        "TERMCAP",
        "TERMINFO",
        "TERMINFO_DIRS",
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "TMUX",
        "TMUX_PANE",
        "VTE_VERSION",
        "WINDOW",
        "WINDOWID",
        "XDG_SEAT",
        "XDG_SESSION_ID",
        "XDG_VTNR",
    ];
    const TERMINAL_PREFIXES: &[&str] = &["ALACRITTY_", "ITERM_", "KITTY_", "KONSOLE_", "WEZTERM_"];
    const USER: &[&str] = &["HOME", "LOGNAME", "MAIL", "SHELL", "USER"];
    // Variables of bash and zsh, many of which act when assigned. zsh's
    // specials are listed too, as they have no type to check while unset.
    const SHELL_PREFIXES: &[&str] = &["BASH_", "COMP_", "READLINE_", "ZSH_", "ZLE_", "zle_"];
    const SHELL: &[&str] = &[
        "ARGC",
        "ARGV0",
        "BASH",
        "BASHOPTS",
        "BASHPID",
        "BAUD",
        "CDPATH",
        "CHILD_MAX",
        "COMPREPLY",
        "COPROC",
        "CORRECT_IGNORE",
        "CORRECT_IGNORE_FILE",
        "CPUTYPE",
        "DIRSTACK",
        "DIRSTACKSIZE",
        "EGID",
        "ENV",
        "EPOCHREALTIME",
        "EPOCHSECONDS",
        "ERRNO",
        "EUID",
        "EXECIGNORE",
        "FCEDIT",
        "FIGNORE",
        "FPATH",
        "FUNCNAME",
        "FUNCNEST",
        "GID",
        "GLOBIGNORE",
        "GLOBSORT",
        "GROUPS",
        "HISTCHARS",
        "HISTCMD",
        "HISTCONTROL",
        "HISTFILE",
        "HISTFILESIZE",
        "HISTIGNORE",
        "HISTORY_IGNORE",
        "HISTSIZE",
        "HISTTIMEFORMAT",
        "HOST",
        "HOSTFILE",
        "HOSTNAME",
        "HOSTTYPE",
        "IFS",
        "IGNOREEOF",
        "INPUTRC",
        "KEYBOARD_HACK",
        "KEYTIMEOUT",
        "LINENO",
        "LISTMAX",
        "LISTPROMPT",
        "LOGCHECK",
        "MACHTYPE",
        "MAILCHECK",
        "MAILPATH",
        "MAPFILE",
        "MODULE_PATH",
        "NULLCMD",
        "OPTARG",
        "OPTERR",
        "OPTIND",
        "OSTYPE",
        "PERIOD",
        "PIPESTATUS",
        "POSIXLY_CORRECT",
        "POSTEDIT",
        "PPID",
        "PROMPT",
        "PROMPT2",
        "PROMPT3",
        "PROMPT4",
        "PROMPT_COMMAND",
        "PROMPT_DIRTRIM",
        "PROMPT_EOL_MARK",
        "PS0",
        "PS1",
        "PS2",
        "PS3",
        "PS4",
        "PSVAR",
        "RANDOM",
        "READNULLCMD",
        "REPLY",
        "REPORTMEMORY",
        "REPORTTIME",
        "RPROMPT",
        "RPROMPT2",
        "RPS1",
        "RPS2",
        "SAVEHIST",
        "SECONDS",
        "SHELLOPTS",
        "SPROMPT",
        "SRANDOM",
        "STTY",
        "TIMEFMT",
        "TIMEFORMAT",
        "TMOUT",
        "TMPPREFIX",
        "TMPSUFFIX",
        "TRY_BLOCK_ERROR",
        "TRY_BLOCK_INTERRUPT",
        "TTY",
        "TTYIDLE",
        "UID",
        "USERNAME",
        "VENDOR",
        "WATCH",
        "WATCHFMT",
        "WORDCHARS",
        "ZBEEP",
        "ZDOTDIR",
        "argv",
        "cdpath",
        "fignore",
        "fpath",
        "histchars",
        "ignoreeof",
        "mailpath",
        "module_path",
        "path",
        "pipestatus",
        "prompt",
        "psvar",
        "reply",
        "status",
        "watch",
        "zsh_eval_context",
        "zsh_scheduled_events",
    ];
    let listed = |names: &[&str], prefixes: &[&str]| {
        names.iter().any(|&n| key == n) || prefixes.iter().any(|&p| key.starts_with(p))
    };
    if listed(PROCESS, &[]) {
        return AllRule::Skip;
    }
    let terminal = listed(TERMINAL, TERMINAL_PREFIXES);
    match mode {
        Mode::Command if terminal => AllRule::Fill,
        Mode::Command => AllRule::Take,
        Mode::Export(_) if terminal || listed(USER, &[]) || listed(SHELL, SHELL_PREFIXES) => {
            AllRule::Skip
        }
        Mode::Export(_) => AllRule::Take,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Bash,
    Zsh,
}

// zsh: assigning to these changes the shell's user or group (USERNAME fails
// silently), so they are always refused.
const ZSH_IDENTITY: &[&str] = &["UID", "EUID", "GID", "EGID", "USERNAME"];

// zsh: specials whose type cannot be reported while unset, and parameters of
// modules that are not autoloaded (a plain variable would block the load).
// Refused under --all.
const ZSH_UNSEEN: &[&str] = &[
    "ERRNO",
    "ZLE_RPROMPT_INDENT",
    "TERMINFO",
    "TERMINFO_DIRS",
    "POSTEDIT",
    "RPS1",
    "RPS2",
    "RPROMPT",
    "RPROMPT2",
    "TERM",
    "mapfile",
    "errnos",
    "sysparams",
    "langinfo",
    "epochtime",
];
const ZSH_UNSEEN_PREFIXES: &[&str] = &["zcurses_", "ZCURSES_", "ZFTP_"];

// zsh: specials that --all may export.
fn zsh_special_allowed(key: &OsStr) -> bool {
    key == "PATH" || key == "MANPATH" || key == "LANG" || key.starts_with("LC_")
}

fn is_identifier(key: &OsStr) -> bool {
    match key.as_bytes().split_first() {
        Some((first, rest)) => {
            (first.is_ascii_alphabetic() || *first == b'_')
                && rest.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
        }
        None => false,
    }
}

// The KEY of a KEY=VALUE record.
fn key_of(record: &OsStr) -> &OsStr {
    record.split_once('=').map_or(record, |(key, _)| key)
}

enum HelpTo {
    // man pages it when stdout is a terminal
    Stdout,
    // unpaged
    Stderr,
}

// Shows the manual with man, falling back to plain text.
fn help(to: HelpTo) {
    let mut man = Command::new("man");
    man.arg("-l");
    let paged = match to {
        HelpTo::Stdout => io::stdout().is_terminal(),
        HelpTo::Stderr => {
            man.args(["-P", "cat"]);
            if let Ok(fd) = io::stderr().as_fd().try_clone_to_owned() {
                man.stdout(Stdio::from(fd));
            }
            false
        }
    };
    if !paged {
        let mut roffopt = std::env::var_os("MANROFFOPT").unwrap_or_default();
        roffopt.push(" -rLE=1");
        man.env("MANROFFOPT", roffopt);
    }
    man.arg("-").stdin(Stdio::piped());
    let rendered = man.spawn().is_ok_and(|mut child| {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(PAGE.as_bytes());
        }
        child.wait().is_ok_and(|status| status.success())
    });
    // man is missing (e.g. in a container) or failed.
    if !rendered {
        let text = plain_page();
        let _ = match to {
            HelpTo::Stdout => io::stdout().write_all(text.as_bytes()),
            HelpTo::Stderr => io::stderr().write_all(text.as_bytes()),
        };
    }
}

// PAGE as plain text, for when man is unavailable.
fn plain_page() -> String {
    let unescape = |s: &str| {
        s.replace("\\-", "-")
            .replace("\\e", "\\")
            .replace("\\&", "")
            .replace("\\fI", "")
            .replace("\\fB", "")
            .replace("\\fR", "")
    };
    // Joins the arguments of a font request; quoted ones stay whole.
    let words = |s: &str| {
        let mut out = String::new();
        let mut rest = s.trim();
        while !rest.is_empty() {
            let word;
            if let Some(quoted) = rest.strip_prefix('"') {
                let end = quoted.find('"').unwrap_or(quoted.len());
                word = &quoted[..end];
                rest = quoted.get(end + 1..).unwrap_or("").trim_start();
            } else {
                let end = rest.find(' ').unwrap_or(rest.len());
                word = &rest[..end];
                rest = rest[end..].trim_start();
            }
            out.push_str(word);
        }
        unescape(&out)
    };
    // Fills paragraphs and indents like man: 7 under a section, 14 for TP
    // text, 4 more within RS. EX examples are kept verbatim.
    let mut out = String::new();
    let mut para = String::new();
    let mut indent = 7;
    let mut skip = false;
    let mut item = false;
    let mut term = false;
    let mut nested = false;
    let mut example = false;
    let flush = |out: &mut String, para: &mut String, indent: usize| {
        if !para.is_empty() {
            out.push_str(&" ".repeat(indent));
            out.push_str(para);
            out.push('\n');
            para.clear();
        }
    };
    for line in PAGE.lines() {
        if skip {
            skip = !line.starts_with("..") && !line.starts_with(".\\}");
            continue;
        }
        let (request, args) = match line.strip_prefix('.') {
            Some(rest) => rest.split_once(' ').unwrap_or((rest, "")),
            None => ("", line),
        };
        let text = match request {
            "" => unescape(args),
            "B" | "I" | "BR" | "IR" | "RB" | "RI" | "BI" | "IB" => words(args),
            "SH" | "PP" | "TP" => {
                flush(&mut out, &mut para, indent);
                if request == "SH" {
                    out.push_str(&format!("\n{args}"));
                }
                out.push('\n');
                item = request == "TP";
                term = item;
                continue;
            }
            "RS" | "RE" | "EX" | "EE" | "br" => {
                flush(&mut out, &mut para, indent);
                match request {
                    "RS" | "RE" => nested = request == "RS",
                    "EX" | "EE" => example = request == "EX",
                    _ => {}
                }
                continue;
            }
            "if" | "de" => {
                skip = true;
                continue;
            }
            _ => continue,
        };
        indent = 7 + if item && !term { 7 } else { 0 } + if nested { 4 } else { 0 };
        if example {
            out.push_str(&" ".repeat(indent));
            out.push_str(&text);
            out.push('\n');
            continue;
        }
        if !para.is_empty() {
            para.push(' ');
        }
        para.push_str(&text);
        if term {
            flush(&mut out, &mut para, indent);
            term = false;
        }
    }
    flush(&mut out, &mut para, indent);
    out.trim_start().to_owned()
}

// Candidate paths for CMD along the ambient PATH; a name with / is used as is.
fn command_candidates(name: &OsStr) -> Vec<PathBuf> {
    if name.contains('/') {
        return vec![PathBuf::from(name)];
    }
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    path.split(':')
        .map(|dir| Path::new(if dir.is_empty() { OsStr::new(".") } else { dir }).join(name))
        .collect()
}

// Quotes as $'...' for zsh. No literal newline is emitted because
// csh_junkie_quotes refuses one; non-printable bytes become \xHH.
fn ansi_quote(text: &[u8]) -> Vec<u8> {
    let mut out = b"$'".to_vec();
    for &c in text {
        match c {
            b'\\' | b'\'' => out.extend_from_slice(&[b'\\', c]),
            b'\n' => out.extend_from_slice(b"\\n"),
            b' '..=b'~' => out.push(c),
            _ => out.extend_from_slice(format!("\\x{c:02x}").as_bytes()),
        }
    }
    out.push(b'\'');
    out
}

// Single-quotes TEXT for the shell.
fn quote(text: &OsStr) -> Vec<u8> {
    let mut out = b"'".to_vec();
    for &c in text.as_bytes() {
        if c == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(c);
        }
    }
    out.push(b'\'');
    out
}

// Prints the shell function for TARGET to eval.
fn print_function(target: Target, argv0: &OsStr) {
    // Pin the absolute path so the function keeps working if PATH or the
    // working directory change. argv[0] is the fallback.
    let bin = match own_exe() {
        Ok(path) => path.into_os_string(),
        Err(_) if argv0.contains('/') => std::fs::canonicalize(argv0)
            .map(PathBuf::into_os_string)
            .unwrap_or_else(|_| argv0.to_owned()),
        Err(_) => argv0.to_owned(),
    };
    let text = match target {
        Target::Bash => BASH_FUNCTION,
        Target::Zsh => ZSH_FUNCTION,
    };
    let mut body = Vec::new();
    for (i, part) in strip_comments(text).split("@BIN@").enumerate() {
        if i > 0 {
            body.extend_from_slice(&quote(&bin));
        }
        body.extend_from_slice(part.as_bytes());
    }
    // The definitions must be parsed with aliases off. The leading \ stops
    // bash aliasing the surrounding commands; zsh has no such escape.
    let out = match target {
        // A single eval of: shopt -u expand_aliases, the definitions, and a
        // shopt restoring the caller's setting. The $(...) is expanded before
        // eval runs, so it still sees the caller's setting.
        Target::Bash => [
            b"\\builtin eval '\\builtin shopt -u expand_aliases\n' ".as_slice(),
            &quote(OsStr::from_bytes(&body)),
            b" \"\\\\builtin shopt $(\\builtin shopt -q expand_aliases \
              && \\builtin echo -s || \\builtin echo -u) expand_aliases\"\n",
        ]
        .concat(),
        Target::Zsh => [
            b"\\builtin emulate zsh -o no_aliases -c ".as_slice(),
            &ansi_quote(&body),
            b"\n",
        ]
        .concat(),
    };
    print(&out);
}

// TEXT without comment lines and blank lines.
fn strip_comments(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#') && !l.trim().is_empty())
        .flat_map(|l| [l, "\n"])
        .collect()
}

const BASH_FUNCTION: &str = include_str!("shell/load-environ.bash");
const ZSH_FUNCTION: &str = include_str!("shell/load-environ.zsh");

fn print(out: &[u8]) {
    let mut stdout = io::stdout().lock();
    if stdout.write_all(out).and_then(|()| stdout.flush()).is_err() {
        exit(1);
    }
}

fn main() {
    let mut argv = std::env::args_os();
    let argv0 = argv
        .next()
        .filter(|a| !a.is_empty())
        .or_else(|| own_exe().ok().map(PathBuf::into_os_string))
        .unwrap_or_default();
    let args: Vec<OsString> = argv.collect();

    // Shell function modes, recognized only as the first argument:
    // --print-function=SHELL and --__from-function=SPEC (passed by the
    // function itself).
    let first = args.first().map(|a| a.as_os_str());
    if first.is_some_and(|a| a == "--print-function") {
        die(
            1,
            "--print-function=SHELL: SHELL must be given, bash or zsh",
        );
    }
    if let Some(name) = first.and_then(|a| a.strip_prefix("--print-function=")) {
        if args.len() > 1 {
            die(1, "--print-function takes no other arguments");
        }
        let target = match name.to_str() {
            Some("bash") => Target::Bash,
            Some("zsh") => Target::Zsh,
            _ => die(
                1,
                oscat!("--print-function=", name, ": expected bash or zsh"),
            ),
        };
        print_function(target, &argv0);
        exit(0);
    }
    let shell = first
        .and_then(|a| a.strip_prefix("--__from-function="))
        .map(parse_eval);
    let args: Vec<OsString> = args.into_iter().skip(shell.is_some() as usize).collect();
    if args.is_empty() {
        // Under the shell function, nothing may reach stdout, which is eval'd.
        help(HelpTo::Stderr);
        exit(2);
    }

    // Arguments are FILE, then OPS, then CMD.
    enum Op {
        All,
        Clobber,
        Empty,
        Exclude(OsString),
        Include(OsString),
    }
    let mut parser = lexopt::Parser::from_args(args.clone());
    let mut file: Option<OsString> = None;
    let mut delim: Option<char> = None;
    let mut ops = Vec::new();
    let mut cmd: Option<Vec<OsString>> = None;
    loop {
        // lexopt swallows --, so look for it before each argument.
        if let Some(mut raw) = parser.try_raw_args()
            && raw.next_if(|a| a == "--").is_some()
        {
            let rest: Vec<OsString> = raw.collect();
            if rest.is_empty() {
                die(1, "expected command after --");
            }
            cmd = Some(rest);
            break;
        }
        let Some(arg) = parser.next().unwrap_or_else(|err| die(1, err.to_string())) else {
            break;
        };
        let name: OsString = match arg {
            lexopt::Arg::Short(c) => format!("-{c}").into(),
            lexopt::Arg::Long(l) => format!("--{l}").into(),
            lexopt::Arg::Value(ref v) => v.clone(),
        };
        // Rejects joined values on options that take none (-ax, --all=1).
        let flag = |parser: &mut lexopt::Parser| {
            if let Some(joined) = parser.optional_value() {
                die(
                    1,
                    oscat!(
                        "option '",
                        name,
                        "' takes no value, but was given '",
                        joined,
                        "'; use -i to name a variable"
                    ),
                );
            }
        };
        match arg {
            lexopt::Arg::Short('h') | lexopt::Arg::Long("help") => {
                flag(&mut parser);
                if shell.is_some() {
                    rerun(&argv0, &args);
                }
                // Hint for a FILE named like an option.
                if file.is_none() && Path::new(&name).exists() {
                    print(
                        message(oscat!("for the file named '", name, "', write ./", name))
                            .as_bytes(),
                    );
                }
                help(HelpTo::Stdout);
                exit(0);
            }
            lexopt::Arg::Value(v) if file.is_none() => file = Some(v),
            _ if file.is_none() => die(
                1,
                oscat!(
                    "expected FILE before '",
                    name,
                    "'; for a file of that name, write ./",
                    name
                ),
            ),
            lexopt::Arg::Short('0' | 'n') if delim.is_some() => {
                die(1, "only one of -0 or -n may be given")
            }
            lexopt::Arg::Short('0') => {
                flag(&mut parser);
                delim = Some('\0');
            }
            lexopt::Arg::Short('n') => {
                flag(&mut parser);
                delim = Some('\n');
            }
            lexopt::Arg::Short('a') | lexopt::Arg::Long("all") => {
                flag(&mut parser);
                ops.push(Op::All);
            }
            lexopt::Arg::Long("clobber") => {
                flag(&mut parser);
                ops.push(Op::Clobber);
            }
            lexopt::Arg::Long("empty") => {
                flag(&mut parser);
                ops.push(Op::Empty);
            }
            lexopt::Arg::Short('x') | lexopt::Arg::Long("exclude") => {
                let var = parser.value().unwrap_or_else(|err| die(1, err.to_string()));
                ops.push(Op::Exclude(var));
            }
            lexopt::Arg::Short('i') | lexopt::Arg::Long("include") => {
                let var = parser.value().unwrap_or_else(|err| die(1, err.to_string()));
                ops.push(Op::Include(var));
            }
            lexopt::Arg::Value(var) => ops.push(Op::Include(var)),
            _ => die(
                1,
                oscat!("unknown option '", name, "'; use -i to name a variable"),
            ),
        }
    }
    // The function runs the executable directly if any argument is --, so a
    // -- here was not a separator.
    if shell.is_some() && cmd.is_some() {
        die(1, "-- CMD cannot be run under the shell function's eval");
    }
    let delim = delim.unwrap_or('\0');
    let Some(file) = &file else {
        die(
            1,
            "expected FILE before '--'; for a file of that name, write ./--",
        );
    };

    let data = std::fs::read(file)
        .unwrap_or_else(|err| die(1, oscat!("cannot read '", file, "': ", err.to_string())));

    // Records of FILE. Later records override earlier ones with the same KEY.
    let mut records = Vec::new();
    for (n, record) in OsStr::from_bytes(&data).split(delim).enumerate() {
        if record.is_empty() {
            continue;
        }
        // Only possible with a newline-separated FILE.
        if record.contains('\0') {
            die(
                1,
                oscat!(
                    "record ",
                    (n + 1).to_string(),
                    " of '",
                    file,
                    "' contains a NUL byte; is FILE NUL-separated (-0)?"
                ),
            );
        }
        if !record.contains('=') {
            die(
                1,
                oscat!(
                    "record ",
                    (n + 1).to_string(),
                    " of '",
                    file,
                    "' is malformed, missing = separator"
                ),
            );
        }
        records.push(record);
    }

    // Apply OPS. The selection maps KEY to record, keeping the order of first
    // insertion; None marks an exclusion.
    let mode = match (&cmd, &shell) {
        (None, Some(shell)) => Mode::Export(shell.target),
        _ => Mode::Command,
    };
    let mut selection: IndexMap<&OsStr, Option<&OsStr>> = IndexMap::new();
    let mut explicit: HashSet<&OsStr> = HashSet::new();
    // Selected by --all but only filled in where absent.
    let mut fill: HashSet<&OsStr> = HashSet::new();
    for op in &ops {
        match op {
            Op::All => {
                for &record in &records {
                    let key = key_of(record);
                    match all_rule(key, mode) {
                        AllRule::Skip => continue,
                        AllRule::Fill => fill.insert(key),
                        AllRule::Take => fill.remove(key),
                    };
                    selection.insert(key, Some(record));
                }
            }
            Op::Clobber => {
                if cmd.is_none() {
                    die(1, "--clobber requires -- followed by a command");
                }
                for &record in &records {
                    selection.insert(key_of(record), Some(record));
                }
                fill.clear();
            }
            Op::Empty => {
                selection.clear();
                explicit.clear();
                fill.clear();
            }
            Op::Exclude(op) => {
                if op.contains('=') {
                    die(
                        1,
                        oscat!(
                            "cannot exclude '",
                            op,
                            "'; a variable name cannot contain ="
                        ),
                    );
                }
                selection.insert(op, None);
                explicit.remove(op.as_os_str());
                fill.remove(op.as_os_str());
            }
            Op::Include(op) => {
                let key;
                if op.contains('=') {
                    key = key_of(op);
                    selection.insert(key, Some(op));
                } else if let Some(&record) = records.iter().rev().find(|r| key_of(r) == op) {
                    key = op;
                    selection.insert(key, Some(record));
                } else if let Some(Some(_)) = selection.get(op.as_os_str()) {
                    // Not in FILE, but already given a value.
                    continue;
                } else {
                    die(1, oscat!("'", op, "' not found in ", file));
                }
                explicit.insert(key);
            }
        }
    }

    // Exec CMD, searching the ambient PATH (not the selected one) like
    // execvp: missing or non-executable candidates are skipped.
    if let Some(cmd) = &cmd {
        let name = &cmd[0];
        let mut denied = None;
        for path in command_candidates(name) {
            let mut command = Command::new(&path);
            command.arg0(name);
            command.args(&cmd[1..]);
            for &record in selection.values().flatten() {
                if let Some((key, value)) = record.split_once('=') {
                    // Explicitly named variables are always taken.
                    if fill.contains(key)
                        && !explicit.contains(key)
                        && std::env::var_os(key).is_some()
                    {
                        continue;
                    }
                    command.env(key, value);
                }
            }
            let err = command.exec();
            match err.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {}
                io::ErrorKind::PermissionDenied => denied = Some(err),
                _ => die(
                    126,
                    oscat!("cannot execute '", name, "': ", err.to_string()),
                ),
            }
        }
        match denied {
            Some(err) => die(
                126,
                oscat!("cannot execute '", name, "': ", err.to_string()),
            ),
            None if name.contains('/') => {
                die(127, oscat!("cannot execute '", name, "': no such file"))
            }
            None => die(127, oscat!("command '", name, "' not found")),
        }
    }

    let Some(shell) = shell else {
        // Reached under the function only when -- was an option value.
        if args.iter().any(|a| a == "--") {
            die(
                1,
                "no CMD after --; a variable named -- is written joined, as -i-- or -x--",
            );
        }
        die(
            1,
            "no current shell; define the shell function (see --help), or provide -- CMD ARGS...",
        );
    };

    // Drop selected variables that can never be exported: an error if named
    // explicitly, skipped otherwise.
    let mut exports = Vec::new();
    for &record in selection.values().flatten() {
        let key = key_of(record);
        let named = explicit.contains(key);
        let refused = !is_identifier(key)
            || (shell.target == Target::Zsh
                && (ZSH_IDENTITY.iter().any(|&n| key == n)
                    || (!named
                        && (ZSH_UNSEEN.iter().any(|&n| key == n)
                            || ZSH_UNSEEN_PREFIXES.iter().any(|&p| key.starts_with(p))))));
        if refused {
            if named {
                die(1, unexportable(key));
            }
            continue;
        }
        exports.push(Export { key, record, named });
    }
    print(&emit(&shell, &exports));
}

// Error message for a KEY that cannot be exported into the shell.
fn unexportable(key: &OsStr) -> OsString {
    oscat!(
        "'",
        key,
        "' cannot be exported into the invoking shell; provide -- CMD ARGS..."
    )
}

// The invoking shell, parsed from --__from-function=SPEC: "zsh" or
// "bash MAJOR.MINOR BASHOPTS".
struct Shell {
    target: Target,
    // bash 5.3+, which supports ${ ...; } without a fork
    funsub: bool,
    // bash: expand_aliases is on
    aliases: bool,
}

fn parse_eval(value: &OsStr) -> Shell {
    let bad = || -> ! {
        die(
            1,
            oscat!(
                "--__from-function=",
                value,
                ": it is passed by the shell function"
            ),
        )
    };
    if value == "zsh" {
        return Shell {
            target: Target::Zsh,
            funsub: false,
            aliases: false,
        };
    }
    let text = value.to_str().unwrap_or_else(|| bad());
    let mut fields = text.splitn(3, ' ');
    if fields.next() != Some("bash") {
        bad();
    }
    let version = fields.next().unwrap_or_else(|| bad());
    let (major, minor) = version.split_once('.').unwrap_or_else(|| bad());
    let major: u32 = major.parse().unwrap_or_else(|_| bad());
    let minor: u32 = minor.parse().unwrap_or_else(|_| bad());
    let aliases = fields
        .next()
        .unwrap_or("")
        .split(':')
        .any(|o| o == "expand_aliases");
    Shell {
        target: Target::Bash,
        funsub: (major, minor) >= (5, 3),
        aliases,
    }
}

// Prints a command line that reruns this executable with ARGS outside the
// function's output capture, so help reaches the real stdout.
fn rerun(argv0: &OsStr, args: &[OsString]) -> ! {
    let mut out = b"\\command ".to_vec();
    out.extend_from_slice(&quote(argv0));
    for arg in args {
        out.push(b' ');
        out.extend_from_slice(&quote(arg));
    }
    out.push(b'\n');
    print(&out);
    exit(0)
}

struct Export<'a> {
    key: &'a OsStr,
    record: &'a OsStr,
    named: bool,
}

// Whether VALUE is a canonical decimal an integer variable stores as written.
// Excluded: leading 0 (octal in bash), anything evaluated as arithmetic
// (can run commands), -0, and values outside i64 (wraps; i64::MIN overflows
// when negated).
fn is_decimal(value: &[u8]) -> bool {
    let digits = value.strip_prefix(b"-").unwrap_or(value);
    let canonical = digits == b"0" && digits.len() == value.len()
        || (digits.first().is_some_and(|c| (b'1'..=b'9').contains(c))
            && digits.iter().all(u8::is_ascii_digit));
    canonical
        && std::str::from_utf8(digits)
            .ok()
            .and_then(|d| d.parse::<i64>().ok())
            .is_some()
}

// Commands exporting EXPORTS, each guarded by a check that the variable's
// type in the shell accepts a plain string. Named KEYs are checked first so
// a failure happens before anything is exported.
fn emit(shell: &Shell, exports: &[Export]) -> Vec<u8> {
    let mut out = Vec::new();
    // bash aliases apply to eval'd text, so turn them off here and restore
    // before each return. The zsh function already disables aliases.
    let restore: &[u8] = if shell.aliases {
        b"\\builtin shopt -s expand_aliases\n"
    } else {
        b""
    };
    if shell.aliases {
        out.extend_from_slice(b"\\builtin shopt -u expand_aliases\n");
    }
    let fail = |out: &mut Vec<u8>, key: &OsStr| {
        out.extend_from_slice(b"\\builtin printf %s ");
        out.extend_from_slice(&quote(&message(unexportable(key))));
        out.extend_from_slice(b" >&2\n");
        out.extend_from_slice(restore);
        out.extend_from_slice(b"\\builtin return 1\n");
    };
    let case = |out: &mut Vec<u8>, e: &Export| {
        let key = e.key.as_bytes();
        let decimal = is_decimal(
            e.record
                .split_once('=')
                .map_or(&b""[..], |(_, v)| v.as_bytes()),
        );
        out.extend_from_slice(b"case ");
        match shell.target {
            // declare -p prints nothing for an undeclared name.
            Target::Bash => {
                out.extend_from_slice(if shell.funsub { b"${ " } else { b"$(" });
                out.extend_from_slice(b"\\builtin declare -p -- ");
                out.extend_from_slice(key);
                out.extend_from_slice(if shell.funsub {
                    b" 2>/dev/null; }"
                } else {
                    b" 2>/dev/null)"
                });
                out.extend_from_slice(b" in\n(\"\"|\"declare -- \"*|\"declare -x \"*");
                if decimal {
                    out.extend_from_slice(b"|\"declare -i \"*|\"declare -ix \"*");
                }
            }
            // The type minus attributes that don't affect assignment; empty
            // if unset. Specials are exported only when named explicitly or
            // allowed under --all, since assigning them affects the shell.
            Target::Zsh => {
                out.extend_from_slice(b"${${(t)");
                out.extend_from_slice(key);
                out.extend_from_slice(
                    b"-}//-(local|export|unique|tied|tag|hideval|hide)/} in\n(\"\"|scalar",
                );
                let special = e.named || zsh_special_allowed(e.key);
                if decimal {
                    out.extend_from_slice(b"|integer");
                }
                if special {
                    out.extend_from_slice(b"|scalar-special");
                }
                if special && decimal {
                    out.extend_from_slice(b"|integer-special");
                }
            }
        }
        out.extend_from_slice(b")");
    };
    for e in exports.iter().filter(|e| e.named) {
        case(&mut out, e);
        out.extend_from_slice(b" ;;\n(*)\n");
        fail(&mut out, e.key);
        out.extend_from_slice(b";;\nesac\n");
    }
    for e in exports {
        case(&mut out, e);
        out.push(b'\n');
        // zsh: the always block stops a failed export from aborting the eval.
        out.extend_from_slice(match shell.target {
            Target::Bash => b"\\builtin export ".as_slice(),
            Target::Zsh => b"{ \\builtin export ",
        });
        out.extend_from_slice(&quote(e.record));
        out.extend_from_slice(match shell.target {
            Target::Bash => b" 2>/dev/null".as_slice(),
            Target::Zsh => b"; } always { TRY_BLOCK_ERROR=0; } 2>/dev/null",
        });
        if e.named {
            out.extend_from_slice(b" || {\n");
            fail(&mut out, e.key);
            out.extend_from_slice(b"}");
        }
        out.extend_from_slice(b"\n;;\nesac\n");
    }
    out.extend_from_slice(restore);
    out
}

// Length of S with each - escaped as \-.
const fn escaped_len(s: &str) -> usize {
    let s = s.as_bytes();
    let mut len = s.len();
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'-' {
            len += 1;
        }
        i += 1;
    }
    len
}

// S with each - escaped as \-, so man renders an ASCII minus that copies
// correctly. A real hyphen is written \(hy.
const fn escape_dashes<const N: usize>(s: &str) -> [u8; N] {
    let s = s.as_bytes();
    let mut out = [0; N];
    let (mut i, mut o) = (0, 0);
    while i < s.len() {
        if s[i] == b'-' {
            out[o] = b'\\';
            o += 1;
        }
        out[o] = s[i];
        o += 1;
        i += 1;
    }
    out
}

// A roff string literal with dashes escaped at compile time.
macro_rules! roff {
    ($s:expr) => {{
        const SRC: &str = $s;
        const BYTES: [u8; escaped_len(SRC)] = escape_dashes(SRC);
        match std::str::from_utf8(&BYTES) {
            Ok(s) => s,
            Err(_) => panic!("roff is not UTF-8"),
        }
    }};
}

// A manual example: CODE verbatim, then an indented description.
macro_rules! example {
    ($code:expr, $text:expr) => {
        concat!(".EX\n", $code, "\n.EE\n.RS\n", $text, "\n.RE\n.PP\n")
    };
}

// the manual, roff for man -l
const PAGE: &str = roff!(concat!(
    r##".\" no header or footer when LE is set
.if \n[LE] \{\
.de PT
..
.de BT
..
.\}
.\" left aligned and unhyphenated; groff man resets .ad and .nh per paragraph
.ds AD l
.nr HY 0
.TH LOAD-ENVIRON 1
.SH NAME
load-environ - Imports variables from environ(7) files
.SH SYNOPSIS
.B load-environ
.I FILE
.RB [ -0 " | " -n ]
.RI [ OPS ...]
.RB [ --
.IR "CMD ARGS" ...]
.br
.B load-environ
.BI --print-function= SHELL
.SH OPTIONS
.TP
.BR -h ", " --help
Show this message; without arguments, it is shown as an error
.TP
.BI --print-function= SHELL
Print the shell function for SHELL, bash or zsh, as shell code to evaluate in
its startup file (see EXECUTION AND EXPORT); it must be the only argument
.TP
.B -0
FILE is split on NUL bytes (default)
.TP
.B -n
FILE is split on newlines; each line is a KEY=VALUE record taken as it is,
with no comments, quoting, or export keyword, as a dotenv file would have
.PP
FILE may not begin with a dash; a file whose name does must be given as ./-name.
.PP
FILE must be an environ(7) file.
.SH ENVIRONMENT SELECTION
The selected environment starts empty.
OPS are applied to it from left to right:
.TP
.BR -a ", " --all
Includes all variables in FILE but those of the running process's own state,
and, with CMD, of the terminal and session that are already set; exported into
the shell, it also leaves out the shell's terminal, session, and user, and the
variables of bash and zsh (see FILTERING)
.TP
.B --clobber
Includes all variables in FILE, replacing those already set; CMD must be
provided
.TP
.B --empty
Excludes all variables selected so far
.TP
.I VAR
Includes VAR from FILE
.TP
.IB VAR = VAL
Includes VAR with the value VAL
.TP
.BR -i ", " --include " \fIVAR\fR"
Includes VAR from FILE, even when VAR resembles an OP; a variable named --
must be joined, as -i-- or --include=--, as the shell function takes a
separate -- as the start of CMD
.TP
.BR -x ", " --exclude " \fIVAR\fR"
Excludes VAR
.PP
VAR and -i VAR fail when VAR is absent from FILE, unless VAR is already
selected; VAR=VAL VAR therefore gives VAR a default value.
.PP
The VAR of -i and -x may also be joined to the option, as in -xVAR or
--exclude=VAR.
.PP
OPS beginning with - that are not listed above are rejected; such variables
must be given with -i, as in -i -VAR or -i -VAR=VAL.
.PP
OPS act on the environment read from FILE, not on the ambient environment: a
variable that is excluded, or never selected, is still inherited by CMD when
the ambient environment has it.
.SH EXECUTION AND EXPORT
If CMD is provided, it is executed with the selected environment added to the
ambient environment.
CMD is looked up along the ambient PATH, whatever PATH is selected.
When the shell function is in use, CMD is handled by the load-environ
executable it was defined for.
.PP
If CMD is omitted, the selected environment is exported into the invoking
shell, which requires the shell function; when load-environ is run as a
command, CMD must be provided.
The function is defined by evaluating the output of --print-function in the
shell's startup file:
.PP
.RS
.EX
eval "$(load-environ --print-function=bash)"
eval "$(load-environ --print-function=zsh)"
.EE
.RE
.PP
Shells treat environment and shell variables as a unified namespace, so
exported variables are subject to the shell's restrictions on names and values:
variables whose names are not valid shell identifiers, or that conflict with
existing shell variables of an incompatible type (such as arrays, read-only
variables, or integers given anything other than a plain decimal number),
cannot be exported.
zsh special parameters other than PATH, MANPATH, LANG, and LC_* are likewise
not exported unless named explicitly; UID, EUID, GID, EGID, and USERNAME are
never exported in zsh, where assigning to them changes the user or group of the
shell.
Such variables are skipped when selected by --all, and cause an error when
named explicitly via VAR, VAR=VAL, or -i, in which case nothing is exported.
CMD must be used when such variables are required.
.PP
The exit status is that of CMD when CMD is run.
Otherwise it is 0 on success, 1 on error, 2 when no arguments are given,
127 when CMD is not found, and 126 when CMD cannot be executed.
.SH FILTERING
--all always leaves out the state of the process FILE came from: _, PWD,
OLDPWD, SHLVL, COLUMNS, and LINES.
.PP
With CMD, --all includes the rest of FILE, as when returning to an environment
saved before entering a namespace through sudo, but does not replace a terminal
or session variable that is already set, even to an empty value: TERM,
TERMINFO, TERMINFO_DIRS, TERMCAP, COLORTERM, TERM_PROGRAM,
TERM_PROGRAM_VERSION, VTE_VERSION, GPG_TTY, TMUX, TMUX_PANE, STY, WINDOW,
WINDOWID, SSH_TTY, SSH_CONNECTION, SSH_CLIENT, EMACS, INSIDE_EMACS,
XDG_SESSION_ID, XDG_SEAT, XDG_VTNR, and those beginning with ALACRITTY_,
ITERM_, KITTY_, KONSOLE_, or WEZTERM_.
--clobber replaces those, and includes the process's state as well.
.PP
Exported into the invoking shell, --all keeps from clobbering an interactive
shell, and leaves out its terminal and session, as above, whether set or not,
as where one is unset it does not apply to the shell; its user: HOME, USER,
LOGNAME, SHELL, and MAIL; and the variables of both bash and zsh, as the shell
passes them to its children of either: prompts, history, IFS, CDPATH,
SHELLOPTS, ZDOTDIR, and the like.
In zsh, special parameters are left out by their type as well (see EXECUTION
AND EXPORT).
.PP
A FILE from another terminal or session is best used with its variables named,
as --all takes that terminal's variables where they are unset here.
.PP
This filtering is a best-effort convenience against accidental clobbering and
must not be relied upon for security.
Variables named explicitly via VAR, VAR=VAL, or -i are not filtered.
.SH SECURITY
The shell function guards against the invoking shell's aliases, options, and
inherited traps, not against functions of its own named builtin or command,
nor, in zsh, aliases of the words of the line that defines it.
.PP
When crossing security boundaries, use --all and --clobber with caution.
A process with lower privileges should not control the environment of a
process with higher privileges, because variables such as LD_PRELOAD or
BASH_ENV can cause arbitrary code to run.
To carry an environment across a privilege change, drop privileges first (e.g.\&
runuser) and then load the environment.
.SH EXAMPLES
"##,
    example!(
        "load-environ ./env --all",
        "All variables are exported, but for those of the shell's own state."
    ),
    example!(
        "load-environ ./env PATH CC CFLAGS",
        "Only the three specified variables are exported."
    ),
    example!(
        "load-environ ./env --all --exclude SECRET",
        "As above, but for SECRET as well."
    ),
    example!(
        "load-environ ./vars -n --all -- make",
        "make is executed with the variables of a file of KEY=VALUE lines."
    ),
    example!(
        "load-environ ./env --clobber -- bash",
        "A shell is executed with every variable, PWD and SHLVL included."
    ),
    example!(
        r"load-environ /proc/PID/environ \e
        DISPLAY WAYLAND_DISPLAY XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS",
        r"The session variables of another process are adopted, e.g.\& over ssh."
    ),
    example!(
        r#"3< <(env --null) sudo --close-from=4 nsenter --target=PID --all -- \e
        runuser --user="$USER" -- load-environ /proc/self/fd/3 --all -- CMD"#,
        "A privilege boundary is crossed safely: FILE is opened by the caller, so it
remains readable inside the target's namespaces, and superuser is shed before
it is read.
sudo --close-from requires closefrom_override in sudoers(5)."
    ),
    example!(
        r#"cat /proc/self/environ >"$XDG_RUNTIME_DIR"/environ
sudo systemd-nspawn --directory=DIR --user="$USER" \e
        --bind-ro="$XDG_RUNTIME_DIR"/environ:/run/host-environ \e
        --bind-ro=/usr/local/bin/load-environ -- \e
        load-environ /run/host-environ DISPLAY XAUTHORITY TERM -- CMD"#,
        "A container is started with selected variables of the caller, which
systemd-nspawn does not pass through.
Variables are listed explicitly because paths such as PATH and HOME may not be
valid in the container; sockets and files they refer to must be bound
separately."
    ),
    example!(
        "systemctl --user set-environment SESSION_PID=$$
exec systemctl --user --wait start UNIT",
        "A user service is started with the environment of the login session, which
systemd does not pass to user services.
The lines are run from the session command started by the display manager; the
PID survives exec, so the environment remains readable while UNIT runs, given
the following drop-in (systemctl --user edit UNIT):
.PP
.EX
[Service]
ExecStart=
ExecStart=load-environ /proc/${SESSION_PID}/environ --all -- CMD
.EE
.PP
The Leader reported by loginctl(1) cannot be used instead: the display manager
builds the session environment for its child, not the leader."
    ),
));
