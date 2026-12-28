//! The command line.
use crate::{
    app::Asked,
    fields,
    list::Selection,
    settings::{Opt, Settings},
};
use bu_opt::{
    Arg::{Flag, Optional, Required},
    Spec,
};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

const OPTIONS: [Spec; 15] = [
    Spec::new("help", Some('h'), Flag),
    Spec::new("version", Some('V'), Flag),
    Spec::new("delay", Some('d'), Required),
    Spec::new("max-iterations", Some('n'), Required),
    Spec::new("sort-key", Some('s'), Required),
    Spec::new("user", Some('u'), Optional),
    Spec::new("no-color", Some('C'), Flag),
    Spec::new("no-colour", None, Flag),
    Spec::new("no-mouse", Some('M'), Flag),
    Spec::new("no-unicode", Some('U'), Flag),
    Spec::new("tree", Some('t'), Flag),
    Spec::new("pid", Some('p'), Required),
    Spec::new("filter", Some('F'), Required),
    Spec::new("highlight-changes", Some('H'), Optional),
    Spec::new("readonly", None, Flag),
];

pub const HELP: &str = "\
Usage: htop [OPTION]...
Show the processes and the meters of the system on one screen.

-C --no-color                   Show no colors
-d --delay=DELAY                Refresh every DELAY tenths of a second
-F --filter=FILTER              Show the processes with FILTER in their command
-h --help                       Print this help
-H --highlight-changes[=DELAY]  Mark processes that begin and end, for DELAY seconds
-M --no-mouse                   Leave the mouse to the terminal
-n --max-iterations=NUMBER      Quit after NUMBER refreshes
-p --pid=PID[,PID,PID...]       Show these processes only
   --readonly                   Turn off all keys that change a process
-s --sort-key=COLUMN            Sort by COLUMN (--sort-key=help lists them)
-t --tree                       Show the processes as a tree, also with -s
-u --user[=USERNAME]            Show the processes of one user, or your own
-U --no-unicode                 Draw with ASCII alone
-V --version                    Print the version

F1 in the program shows its keys, and 'man htop' tells more.
";

/// What to do in place of the screen, or with it.
pub enum Run {
    Help,
    Version,
    Columns,
    Screen(Box<Wanted>),
}
/// What the options ask for.
#[derive(Default)]
pub struct Wanted {
    delay: Option<i32>,
    highlight: Option<Option<i32>>,
    sort: Option<u16>,
    tree: bool,
    no_color: bool,
    no_mouse: bool,
    pub asked: Asked,
}
impl Wanted {
    /// The options go over the settings of the file. They do not have the file written, but when
    /// something else does, they are in it, as Debian's htop has them.
    pub fn apply(&self, settings: &mut Settings) {
        let changed = settings.changed;
        let mut set = |option, value: Option<i32>| {
            if let Some(value) = value {
                settings.set(option, value);
            }
        };
        set(Opt::Delay, self.delay);
        set(Opt::HighlightChanges, self.highlight.map(|_| 1));
        set(Opt::HighlightDelay, self.highlight.flatten());
        set(Opt::ColorScheme, self.no_color.then_some(1));
        set(Opt::EnableMouse, self.no_mouse.then_some(0));
        let screen = settings.screen_mut();
        screen.tree |= self.tree;
        if let Some(column) = self.sort {
            // An order asked for is that of the list, unless the tree is asked for too.
            screen.tree = self.tree;
            screen.sort_by(column);
        }
        settings.changed = changed;
    }
}

/// The two options whose value is optional take the next word too, if it is none itself.
fn join(args: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let mut words: Vec<OsString> = Vec::new();
    let mut args = args.peekable();
    while let Some(mut word) = args.next() {
        let bytes = word.as_bytes();
        if bytes == b"--" {
            words.push(word);
            words.extend(args);
            break;
        }
        let (mut takes, mut joint) = (Flag, "");
        if let Some(name) = bytes.strip_prefix(b"--") {
            joint = "=";
            if !name.contains(&b'=') {
                takes = bu_opt::long_option(&OPTIONS, name).map_or(Flag, |o| o.1);
            }
        } else if let Some(letters) = bytes.strip_prefix(b"-") {
            let kind = |b: &u8| match b {
                b'd' | b'n' | b's' | b'p' | b'F' => Required,
                b'u' | b'H' => Optional,
                _ => Flag,
            };
            let first = letters.iter().position(|b| kind(b) != Flag);
            if let Some(last) = first.filter(|&n| n + 1 == letters.len()) {
                takes = kind(&letters[last]);
            }
        }
        match takes {
            Flag => (),
            Required => {
                words.push(word);
                words.extend(args.next());
                continue;
            }
            Optional => {
                let value = |v: &OsString| !v.is_empty() && !v.as_bytes().starts_with(b"-");
                if let Some(value) = args.next_if(value) {
                    word.push(joint);
                    word.push(value);
                }
            }
        }
        words.push(word);
    }
    words
}

/// A number as scanf(3) reads it: what follows its digits does not count.
fn number(text: &str) -> Option<i64> {
    let text = text.trim_start();
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    let value = digits[..end].bytes().try_fold(0i64, |n, d| {
        Some(n.saturating_mul(10).saturating_add(i64::from(d - b'0')))
    });
    let value = value.filter(|_| end > 0)?;
    Some(if text.starts_with('-') { -value } else { value })
}
fn invalid(what: &str, value: &OsStr) -> OsString {
    let mut text = OsString::from(format!("Error: invalid {what} \""));
    text.push(value);
    text.push("\".");
    text
}

/// Read the options in order: the first that is wrong, or that only asks for information,
/// decides.
pub fn read(args: impl Iterator<Item = OsString>, proc: &bu_proc::Proc) -> Result<Run, OsString> {
    let args = join(args);
    let (parsed, end) = bu_opt::getopt_partial(&OPTIONS, &args);
    let mut wanted = Wanted::default();
    let mut selection = Selection::default();
    for option in parsed.options {
        let value = option.value.unwrap_or_default();
        let text = value.to_string_lossy();
        let within = |what, least, most: i64| match number(&text) {
            Some(n) => Ok(n.clamp(least, most)),
            None => Err(invalid(what, value)),
        };
        match option.name {
            "help" => return Ok(Run::Help),
            "version" => return Ok(Run::Version),
            "delay" => wanted.delay = Some(within("delay value", 1, 255)? as i32),
            "max-iterations" => match within("maximum iteration count", i64::MIN, i64::MAX)? {
                count @ 1.. => wanted.asked.iterations = Some(count as u64),
                _ => return Err("Error: maximum iteration count must be positive.".into()),
            },
            "sort-key" if value == "help" => return Ok(Run::Columns),
            "sort-key" => {
                let column = fields::named(&text).ok_or_else(|| invalid("column", value))?;
                wanted.sort = Some(column);
            }
            "user" => {
                let own = bu_sys::user_ids().1;
                let user = match value.is_empty() {
                    true => Some(own),
                    false => proc.user_id(value.as_bytes()).ok().flatten(),
                };
                selection.user = Some(user.ok_or_else(|| invalid("user", value))?);
            }
            "tree" => wanted.tree = true,
            "pid" => {
                let list = text.split(',').filter(|word| !word.is_empty());
                selection.pids.extend(list.map(|word| {
                    number(word)
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or(0)
                }));
            }
            "filter" => selection.filter = text.into_owned(),
            "highlight-changes" => {
                wanted.highlight = Some(match value.is_empty() {
                    true => None,
                    false => Some(within("highlight delay value", 1, 86400)? as i32),
                });
            }
            "no-color" | "no-colour" => wanted.no_color = true,
            "no-mouse" => wanted.no_mouse = true,
            "no-unicode" => wanted.asked.no_unicode = true,
            _ => wanted.asked.readonly = true,
        }
    }
    end.map_err(|message| {
        let mut text = OsString::from("htop: ");
        text.push(message);
        text
    })?;
    if !parsed.operands.is_empty() {
        let mut text = OsString::from("Error: unsupported non-option ARGV-elements:");
        for word in parsed.operands {
            text.push(" ");
            text.push(word);
        }
        return Err(text);
    }
    wanted.asked.selection = selection;
    Ok(Run::Screen(Box::new(wanted)))
}

/// The columns, for `--sort-key=help`.
pub fn columns(native: bool) -> String {
    fields::offered(native)
        .map(|f| format!("{:>19} {}\n", f.name, f.about))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(words: &[&str]) -> Vec<OsString> {
        join(words.iter().map(OsString::from))
    }

    #[test]
    fn a_word_after_an_optional_value_belongs_to_it() {
        assert_eq!(joined(&["-u", "root", "-t"]), ["-uroot", "-t"]);
        assert_eq!(joined(&["--user", "root", "x"]), ["--user=root", "x"]);
        assert_eq!(joined(&["-tH", "7"]), ["-tH7"]);
        assert_eq!(joined(&["-u", "-t"]), ["-u", "-t"]);
        assert_eq!(joined(&["-u", ""]), ["-u", ""]);
        assert_eq!(joined(&["-s", "-u", "root"]), ["-s", "-u", "root"]);
        assert_eq!(joined(&["--", "-u", "root"]), ["--", "-u", "root"]);
    }
    #[test]
    fn the_help_lists_every_option() {
        // The other spelling of a color is for those who expect it.
        assert_eq!(bu_opt::unlisted(&OPTIONS, HELP), ["--no-colour"]);
    }
}
