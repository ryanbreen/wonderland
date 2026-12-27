//! The words that a person gives a command for its completion, which bash(1) describes under
//! Programmable Completion, and the built-ins `complete` and `compopt`.
use crate::{commands::Said, programmed::Completes, quote};
use std::{collections::BTreeMap, rc::Rc};

type Bytes = Vec<u8>;

/// A kind of words that the shell knows, with the letter of its option.
/// `complete -p` writes those with a letter first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Alias,
    Builtin,
    Command,
    Directory,
    Export,
    File,
    Group,
    Job,
    Keyword,
    Service,
    User,
    Variable,
    ArrayVar,
    Binding,
    Disabled,
    Enabled,
    Function,
    HelpTopic,
    HostName,
    Running,
    SetOpt,
    Shopt,
    Signal,
    Stopped,
}
use Action::*;

const ACTIONS: [(Action, u8, &str); 24] = [
    (Alias, b'a', "alias"),
    (Builtin, b'b', "builtin"),
    (Command, b'c', "command"),
    (Directory, b'd', "directory"),
    (Export, b'e', "export"),
    (File, b'f', "file"),
    (Group, b'g', "group"),
    (Job, b'j', "job"),
    (Keyword, b'k', "keyword"),
    (Service, b's', "service"),
    (User, b'u', "user"),
    (Action::Variable, b'v', "variable"),
    (ArrayVar, 0, "arrayvar"),
    (Binding, 0, "binding"),
    (Disabled, 0, "disabled"),
    (Enabled, 0, "enabled"),
    (Function, 0, "function"),
    (HelpTopic, 0, "helptopic"),
    (HostName, 0, "hostname"),
    (Running, 0, "running"),
    (SetOpt, 0, "setopt"),
    (Shopt, 0, "shopt"),
    (Signal, 0, "signal"),
    (Stopped, 0, "stopped"),
];

/// The order in which the kinds give their words.
const ORDER: [Action; 24] = [
    Alias,
    ArrayVar,
    Binding,
    Builtin,
    Disabled,
    Enabled,
    Export,
    Function,
    Group,
    HelpTopic,
    HostName,
    Job,
    Keyword,
    Running,
    Service,
    SetOpt,
    Shopt,
    Signal,
    Stopped,
    User,
    Action::Variable,
    Command,
    File,
    Directory,
];

/// What `-o` can ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    BashDefault,
    Default,
    DirNames,
    FileNames,
    NoQuote,
    NoSort,
    NoSpace,
    PlusDirs,
}

const OPTIONS: [&str; 8] = [
    "bashdefault",
    "default",
    "dirnames",
    "filenames",
    "noquote",
    "nosort",
    "nospace",
    "plusdirs",
];

/// The options with a text, in the order in which `complete -p` has them.
const TEXTS: &[u8; 7] = b"GWPSXCF";

/// How the words for a command come about.
#[derive(Clone, Debug, Default)]
pub struct Spec {
    /// A bit for each of `ACTIONS`, and one for each of `OPTIONS`.
    actions: u32,
    options: u8,
    texts: [Option<Bytes>; TEXTS.len()],
    /// The function of `-F`, if the shell has one that no name finds.
    mark: Option<u32>,
}

impl Spec {
    pub fn is(&self, how: How) -> bool {
        self.options & 1 << how as u8 != 0
    }
    fn makes(&self, action: Action) -> bool {
        self.actions & 1 << action as u32 != 0
    }
    pub fn text(&self, letter: u8) -> Option<&Bytes> {
        let place = TEXTS.iter().position(|own| *own == letter)?;
        self.texts[place].as_ref()
    }
    pub fn options(&self) -> u8 {
        self.options
    }
    pub fn marked(&self) -> Option<u32> {
        self.mark
    }
    /// The kinds of words that it asks for, in the order in which they come.
    pub fn actions(&self) -> impl Iterator<Item = Action> + '_ {
        ORDER.into_iter().filter(|own| self.makes(*own))
    }
    /// Whether it asks for nothing.
    pub fn is_empty(&self) -> bool {
        self.actions == 0 && self.options == 0 && self.texts.iter().all(Option::is_none)
    }
    /// Whether its words can be files from the start.
    pub fn has_files(&self) -> bool {
        let files = [File, Directory, Command];
        files.into_iter().any(|own| self.makes(own)) || self.text(b'G').is_some()
    }

    /// The command that makes this again.
    fn written(&self, name: &[u8]) -> Bytes {
        let mut text = b"complete".to_vec();
        for (index, name) in OPTIONS.iter().enumerate() {
            if self.options & 1 << index != 0 {
                text.extend(format!(" -o {name}").as_bytes());
            }
        }
        for (action, letter, name) in ACTIONS {
            if self.makes(action) {
                text.extend(match letter {
                    0 => format!(" -A {name}").into_bytes(),
                    _ => vec![b' ', b'-', letter],
                });
            }
        }
        for (letter, value) in TEXTS.iter().zip(&self.texts) {
            let Some(value) = value else { continue };
            text.extend([b' ', b'-', *letter, b' ']);
            text.extend(match letter {
                b'F' => value.clone(),
                _ => quote::single(value),
            });
        }
        text.push(b' ');
        text.extend(written_name(name));
        text.push(b'\n');
        text
    }
}

/// The names that stand for a command without a rule, for an empty
/// line, and for the first word of a command, with their letters.
pub const DEFAULT: &[u8] = b"_DefaultCmD_";
pub const EMPTY: &[u8] = b"_EmptycmD_";
pub const INITIAL: &[u8] = b"_InitialWorD_";
const SPECIAL: [(u8, &[u8]); 3] = [(b'D', DEFAULT), (b'E', EMPTY), (b'I', INITIAL)];

fn written_name(name: &[u8]) -> Bytes {
    match SPECIAL.iter().find(|(_, own)| *own == name) {
        Some((letter, _)) => vec![b'-', *letter],
        None if name.is_empty() => b"''".to_vec(),
        None => quote::word(name),
    }
}

/// The words that a function makes for the line of the editor now.
pub struct Now {
    /// The command, and the options that `compopt` changes.
    pub name: Bytes,
    pub options: u8,
    /// The quote that is open at the cursor.
    pub quote: Option<u8>,
}

/// The rules of all commands.
#[derive(Default)]
pub struct Specs {
    all: BTreeMap<Bytes, Rc<Spec>>,
    pub now: Option<Now>,
    /// Whether a message was written while the editor had a line.
    pub complained: bool,
}

impl Specs {
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
    /// The rule for a command as it is typed, or for the name after
    /// its last slash.
    pub fn find(&self, name: &[u8]) -> Option<Rc<Spec>> {
        let short = name.rsplit(|&b| b == b'/').next().unwrap_or(name);
        let own = self.all.get(name).or_else(|| self.all.get(short));
        own.cloned()
    }
    pub fn get(&self, name: &[u8]) -> Option<Rc<Spec>> {
        self.all.get(name).cloned()
    }
    /// Give the rule of a command, or of an option such as `-D`, a mark, by which the shell knows
    /// its function.
    pub fn mark(&mut self, name: &[u8], mark: u32) {
        let special = SPECIAL.iter().find(|(letter, _)| name == [b'-', *letter]);
        if let Some(spec) = self.all.get_mut(special.map_or(name, |(_, own)| own)) {
            Rc::make_mut(spec).mark = Some(mark);
        }
    }
    /// The marks that some rule has.
    pub fn marks(&self) -> Vec<u32> {
        self.all.values().filter_map(|spec| spec.mark).collect()
    }
}

const LETTERS: &[u8] = b"abcdefgjksuv";
const COMPLETE: &str = "[-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] \
                        [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] \
                        [-S suffix] [name ...]";
const COMPGEN: &str = "[-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] \
                       [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]";
const COMPOPT: &str = "[-o|+o option] [-DEI] [name ...]";

/// The status of a wrong use.
const TROUBLE: i32 = 2;

/// The options of a built-in: a rule, the letters without a value, and the operands.
struct Parsed<'a> {
    spec: Spec,
    flags: Bytes,
    names: &'a [Bytes],
}

/// Why arguments are wrong, and the synopsis that goes with it.
type Wrong = (Said, Option<&'static str>);

fn about(command: &str, parts: &[&[u8]], reason: &str) -> Said {
    let subject = [command.as_bytes(), b": ", &parts.concat()].concat();
    Said::About(subject, reason.into())
}
/// Say why arguments are wrong. The result is the status.
fn refuse<S: Completes>(
    shell: &mut S,
    command: &'static str,
    wrong: Wrong,
) -> Result<i32, S::Stop> {
    shell.say(wrong.0)?;
    if let Some(synopsis) = wrong.1 {
        shell.say(Said::Usage(command, synopsis))?;
    }
    Ok(TROUBLE)
}

fn option_index(command: &str, name: &[u8]) -> Result<usize, Wrong> {
    let place = OPTIONS.iter().position(|own| own.as_bytes() == name);
    place.ok_or_else(|| (about(command, &[name], "invalid option name"), None))
}

fn parse<'a>(
    command: &'static str,
    args: &'a [Bytes],
    flags: &[u8],
    synopsis: &'static str,
    lacks: &dyn Fn(Action) -> bool,
) -> Result<Parsed<'a>, Wrong> {
    let refuse = |letter: u8, reason: &str| {
        let said = about(command, &[b"-", &[letter]], reason);
        Err((said, Some(synopsis)))
    };
    let lacking = |name: &[u8]| {
        let reason = "this shell has no words of that kind";
        Err((about(command, &[name], reason), None))
    };
    let mut parsed = Parsed {
        spec: Spec::default(),
        flags: Vec::new(),
        names: args,
    };
    while let Some((word, rest)) = parsed.names.split_first() {
        let Some(mut group) = word.strip_prefix(b"-").filter(|group| !group.is_empty()) else {
            break;
        };
        parsed.names = rest;
        if group == b"-" {
            break;
        }
        while let Some((&letter, after)) = group.split_first() {
            group = after;
            if let Some(place) = LETTERS.iter().position(|own| *own == letter) {
                parsed.spec.actions |= 1 << place;
                continue;
            }
            if flags.contains(&letter) {
                parsed.flags.push(letter);
                continue;
            }
            if !b"oA".contains(&letter) && !TEXTS.contains(&letter) {
                return refuse(letter, "invalid option");
            }
            let value = if !group.is_empty() {
                std::mem::take(&mut group).to_vec()
            } else if let Some((value, rest)) = parsed.names.split_first() {
                parsed.names = rest;
                value.clone()
            } else {
                return refuse(letter, "option requires an argument");
            };
            match letter {
                b'o' => {
                    let index = option_index(command, &value)?;
                    parsed.spec.options |= 1 << index;
                }
                b'A' => {
                    let place = ACTIONS.iter().position(|(.., own)| own.as_bytes() == value);
                    let Some(place) = place else {
                        return Err((about(command, &[&value], "invalid action name"), None));
                    };
                    if lacks(ACTIONS[place].0) {
                        return lacking(&value);
                    }
                    parsed.spec.actions |= 1 << place;
                }
                _ => {
                    // Text that is not a name could mean more in `complete -p`.
                    let strange = |b: &u8| b"|&;()<>$`\\\"' \t\n".contains(b);
                    if letter == b'F' && value.iter().any(strange) {
                        let said = about(command, &[b"`", &value, b"'"], "not a valid identifier");
                        return Err((said, None));
                    }
                    let place = TEXTS.iter().position(|own| *own == letter);
                    parsed.spec.texts[place.unwrap_or(0)] = Some(value);
                }
            }
        }
    }
    Ok(parsed)
}

/// The name that `-D`, `-E`, or `-I` asks for.
fn special_name(flags: &[u8]) -> Option<Bytes> {
    let found = SPECIAL.iter().find(|(letter, _)| flags.contains(letter));
    found.map(|(_, name)| name.to_vec())
}

fn missing<S: Completes>(shell: &mut S, command: &str, name: &[u8]) -> Result<i32, S::Stop> {
    shell.say(about(command, &[name], "no completion specification"))?;
    Ok(1)
}

/// Whether `complete` with these arguments only shows rules.
pub fn only_shows(args: &[Bytes]) -> bool {
    let shows = |arg: &Bytes| arg.starts_with(b"-") && arg.contains(&b'p');
    args.first().is_none_or(shows)
}

/// `complete`, with the arguments after its name. The result is the status.
pub fn complete<S: Completes>(shell: &mut S, args: &[Bytes]) -> Result<i32, S::Stop> {
    let parsed = parse("complete", args, b"prDEI", COMPLETE, &|own| {
        shell.lacks(own)
    });
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(wrong) => return refuse(shell, "complete", wrong),
    };
    let own = special_name(&parsed.flags).map(|name| vec![name]);
    let names = own.as_deref().unwrap_or(parsed.names);
    let mut status = 0;
    if parsed.flags.contains(&b'p') || args.is_empty() {
        let mut text = Vec::new();
        if names.is_empty() {
            text = shell.with_specs(|specs| {
                let all = specs.all.iter();
                all.flat_map(|(name, spec)| spec.written(name)).collect()
            });
        }
        for name in names {
            match shell.with_specs(|specs| specs.get(name)) {
                Some(spec) => text.extend(spec.written(name)),
                None => status = missing(shell, "complete", name)?,
            }
        }
        return Ok(shell.say(Said::Text("complete", text))?.max(status));
    }
    if parsed.flags.contains(&b'r') {
        if names.is_empty() || shell.with_specs(|specs| specs.is_empty()) {
            shell.with_specs(|specs| specs.all.clear());
            return Ok(0);
        }
        for name in names {
            if shell.with_specs(|specs| specs.all.remove(name)).is_none() {
                status = missing(shell, "complete", name)?;
            }
        }
        return Ok(status);
    }
    if names.is_empty() {
        shell.say(Said::Usage("complete", COMPLETE))?;
        return Ok(TROUBLE);
    }
    let spec = Rc::new(parsed.spec);
    for name in names {
        shell.with_specs(|specs| specs.all.insert(name.clone(), spec.clone()));
    }
    Ok(0)
}

/// `compgen`, with the arguments after its name: the words, and the status.
pub fn compgen<S: Completes>(shell: &mut S, args: &[Bytes]) -> Result<(Vec<Bytes>, i32), S::Stop> {
    let parsed = match parse("compgen", args, b"", COMPGEN, &|own| shell.lacks(own)) {
        Ok(parsed) => parsed,
        Err(wrong) => return Ok((Vec::new(), refuse(shell, "compgen", wrong)?)),
    };
    if args.is_empty() {
        return Ok((Vec::new(), 0));
    }
    for letter in *b"FC" {
        if parsed.spec.text(letter).is_some() {
            let option = format!("-{} option may not work as you expect", letter as char);
            shell.say(Said::About(b"compgen: warning".to_vec(), option))?;
        }
    }
    let word = parsed.names.first().cloned().unwrap_or_default();
    let (names, failed) = shell.compgen_words(&parsed.spec, word)?;
    Ok((names, failed.into()))
}

/// `compopt`, with the arguments after its name.
pub fn compopt<S: Completes>(shell: &mut S, args: &[Bytes]) -> Result<i32, S::Stop> {
    let (mut on, mut off, mut flags) = (0, 0, Vec::new());
    let mut rest = args;
    while let Some((word, after)) = rest.split_first() {
        let sign = word.first().copied().unwrap_or(0);
        if !b"-+".contains(&sign) || word.len() < 2 {
            break;
        }
        rest = after;
        if word == b"--" {
            break;
        }
        let mut group = &word[1..];
        while let Some((&letter, after)) = group.split_first() {
            group = after;
            if b"DEI".contains(&letter) && sign == b'-' {
                flags.push(letter);
                continue;
            }
            let value = if letter != b'o' {
                Err("invalid option")
            } else if !group.is_empty() {
                Ok(std::mem::take(&mut group))
            } else if let Some((value, after)) = rest.split_first() {
                rest = after;
                Ok(&value[..])
            } else {
                Err("option requires an argument")
            };
            let index = match value {
                Ok(value) => option_index("compopt", value),
                Err(reason) => Err((about("compopt", &[&[sign, letter]], reason), Some(COMPOPT))),
            };
            let index = match index {
                Ok(index) => index,
                Err(wrong) => return refuse(shell, "compopt", wrong),
            };
            *(if sign == b'-' { &mut on } else { &mut off }) |= 1 << index;
        }
    }
    let own = special_name(&flags).map(|name| vec![name]);
    let names = own.as_deref().unwrap_or(rest);
    let line = |options: u8, name: &[u8]| {
        let mut text = b"compopt".to_vec();
        for (index, own) in OPTIONS.iter().enumerate() {
            let sign = if options & 1 << index != 0 { '-' } else { '+' };
            text.extend(format!(" {sign}o {own}").as_bytes());
        }
        text.push(b' ');
        text.extend(written_name(name));
        text.push(b'\n');
        text
    };
    let shows = on | off == 0;
    let mut text = Vec::new();
    let mut status = 0;
    if names.is_empty() {
        let now = shell.with_specs(|specs| {
            let now = specs.now.as_mut()?;
            now.options = (now.options | on) & !off;
            Some((now.options, now.name.clone()))
        });
        let Some((options, name)) = now else {
            let reason = "not currently executing completion function";
            shell.say(Said::About(b"compopt".to_vec(), reason.into()))?;
            return Ok(1);
        };
        if shows {
            text = line(options, &name);
        }
    }
    for name in names {
        let options = shell.with_specs(|specs| {
            let spec = specs.all.get_mut(name)?;
            if !shows {
                let spec = Rc::make_mut(spec);
                spec.options = (spec.options | on) & !off;
            }
            Some(spec.options)
        });
        let Some(options) = options else {
            shell.say(Said::Text("compopt", std::mem::take(&mut text)))?;
            status = missing(shell, "compopt", name)?;
            continue;
        };
        if shows {
            text.extend(line(options, name));
        }
    }
    Ok(shell.say(Said::Text("compopt", text))?.max(status))
}
