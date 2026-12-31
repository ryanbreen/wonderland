//! The options of dash, for its start, `set`, and `local -`.
use super::NO_CONTROL;
use crate::{
    ast::Bytes,
    builtins::write_out,
    shell::{Flow, Opt, Shell},
};

/// Where the value of an option is.
#[derive(Clone, Copy)]
enum Kept {
    Option(Opt),
    Interactive,
    Stdin,
    Debug,
}

/// The letters and the names, in the order of the table. `$-` has the reverse
/// of it.
const TABLE: [(u8, &str, Kept); 19] = [
    (b'e', "errexit", Kept::Option(Opt::ErrExit)),
    (b'f', "noglob", Kept::Option(Opt::NoGlob)),
    (b'I', "ignoreeof", Kept::Option(Opt::IgnoreEof)),
    (b'i', "interactive", Kept::Interactive),
    (b'm', "monitor", Kept::Option(Opt::Monitor)),
    (b'n', "noexec", Kept::Option(Opt::NoExec)),
    (b's', "stdin", Kept::Stdin),
    (b'x', "xtrace", Kept::Option(Opt::XTrace)),
    (b'v', "verbose", Kept::Option(Opt::Verbose)),
    (b'V', "vi", Kept::Option(Opt::Vi)),
    (b'E', "emacs", Kept::Option(Opt::Emacs)),
    (b'C', "noclobber", Kept::Option(Opt::NoClobber)),
    (b'a', "allexport", Kept::Option(Opt::AllExport)),
    (b'b', "notify", Kept::Option(Opt::Notify)),
    (b'u', "nounset", Kept::Option(Opt::NoUnset)),
    (b'p', "privileged", Kept::Option(Opt::Privileged)),
    (0, "nolog", Kept::Option(Opt::NoLog)),
    (0, "pipefail", Kept::Option(Opt::PipeFail)),
    (0, "debug", Kept::Debug),
];

fn is_on(shell: &Shell, kept: Kept) -> bool {
    match kept {
        Kept::Option(option) => shell.option(option),
        Kept::Interactive => shell.interactive,
        Kept::Stdin => shell.from_stdin,
        Kept::Debug => shell.own.debug,
    }
}

/// The value of `$-`.
pub fn flags(shell: &Shell) -> Bytes {
    let on = TABLE.iter().rev();
    let on = on.filter(|(letter, _, kept)| *letter != 0 && is_on(shell, *kept));
    on.map(|(letter, ..)| *letter).collect()
}

/// What the words before the operands asked for.
#[derive(Default)]
pub struct Chosen {
    /// How many words they are.
    pub used: usize,
    /// `-c` and `-l`, which only the start has.
    pub string: bool,
    pub login: bool,
    /// Whether job control goes on or off.
    pub monitor: Option<bool>,
    /// Whether `--` ended them, which leaves `set` with no parameters.
    ended: bool,
    /// Whether `-o` stands without a name, and that is not `+o`.
    lists: Option<bool>,
}

fn set_one(
    shell: &mut Shell,
    kept: Kept,
    on: bool,
    chosen: &mut Chosen,
) -> Result<(), Bytes> {
    match kept {
        Kept::Option(Opt::Privileged) if !on => {
            // A privilege that `-p` kept ends with it.
            crate::drop_privilege().map_err(|error| Bytes::from(bu_diag::file_error(&error)))?;
            shell.set_option(Opt::Privileged as usize, false);
        }
        Kept::Interactive => shell.interactive = on,
        Kept::Stdin => shell.from_stdin = on,
        Kept::Debug => shell.own.debug = on,
        Kept::Option(Opt::Monitor) => {
            chosen.monitor = Some(on);
            shell.set_option(Opt::Monitor as usize, on);
        }
        Kept::Option(option) => {
            shell.set_option(option as usize, on);
        }
    }
    Ok(())
}

fn read(shell: &mut Shell, words: &[Bytes], starts: bool) -> Result<Chosen, Bytes> {
    let mut chosen = Chosen::default();
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        let (on, letters) = match word.split_first() {
            Some((b'-', letters)) => (true, letters),
            Some((b'+', letters)) => (false, letters),
            _ => break,
        };
        chosen.used += 1;
        if on && letters.is_empty() {
            shell.set_option(Opt::XTrace as usize, false);
            shell.set_option(Opt::Verbose as usize, false);
            break;
        }
        if word == b"--" {
            chosen.ended = true;
            break;
        }
        for &letter in letters {
            match letter {
                b'o' => {
                    let Some(name) = rest.next() else {
                        chosen.lists = Some(on);
                        continue;
                    };
                    chosen.used += 1;
                    let found = TABLE.iter().find(|(_, own, _)| own.as_bytes() == name);
                    let Some((.., kept)) = found else {
                        return Err([b"Illegal option ", &word[..1], b"o ", name].concat());
                    };
                    set_one(shell, *kept, on, &mut chosen)?;
                }
                b'c' if starts => chosen.string = true,
                b'l' if starts => chosen.login = true,
                _ => {
                    let found = TABLE.iter().find(|(own, ..)| *own == letter);
                    let Some((.., kept)) = found.filter(|_| letter != 0) else {
                        return Err([b"Illegal option ", &word[..1], &[letter]].concat());
                    };
                    set_one(shell, *kept, on, &mut chosen)?;
                    // Each letter of an editor turns the other one off, and
                    // the names do not.
                    let other = match letter {
                        b'V' if on => Opt::Emacs,
                        b'E' if on => Opt::Vi,
                        _ => continue,
                    };
                    shell.set_option(other as usize, false);
                }
            }
        }
    }
    Ok(chosen)
}

/// Read the options that the shell starts with.
pub fn start(shell: &mut Shell, words: &[Bytes]) -> Result<Chosen, Bytes> {
    let chosen = read(shell, words, true)?;
    if let Some(table) = chosen.lists {
        let _ = list(shell, table);
    }
    Ok(chosen)
}

/// The `set` built-in.
pub fn set(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if args.len() == 1 {
        return super::builtins::list_variables(shell);
    }
    let chosen = match read(shell, &args[1..], false) {
        Ok(chosen) => chosen,
        Err(message) => {
            shell.error(&message);
            return Err(shell.abort());
        }
    };
    control(shell, chosen.monitor);
    let rest = &args[1 + chosen.used..];
    if chosen.ended || !rest.is_empty() {
        shell.parameters = rest.to_vec().into();
        shell.own.getopts = super::START;
    }
    match chosen.lists {
        Some(table) => list(shell, table),
        None => Ok(0),
    }
}

/// Start or stop job control if an option asked for that.
pub fn control(shell: &mut Shell, monitor: Option<bool>) {
    match monitor {
        Some(false) => shell.stop_control(),
        Some(true) if !shell.start_control() || !shell.has_terminal() => {
            shell.stop_control();
            shell.set_option(Opt::Monitor as usize, false);
            shell.error(NO_CONTROL);
        }
        _ => {}
    }
}

/// List the settings as a table, or as commands that restore them.
fn list(shell: &mut Shell, table: bool) -> Flow<i32> {
    let mut text = String::new();
    if table {
        text += "Current option settings\n";
    }
    for (_, name, kept) in TABLE {
        let on = is_on(shell, kept);
        text += &match (table, on) {
            (true, _) => format!("{name:<16}{}\n", if on { "on" } else { "off" }),
            (_, true) => format!("set -o {name}\n"),
            (_, false) => format!("set +o {name}\n"),
        };
    }
    write_out(shell, b"set", text.as_bytes())
}
