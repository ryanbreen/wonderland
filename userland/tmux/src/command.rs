//! The commands: what each takes, their arguments, and lists of them.
use crate::text;
use std::{collections::BTreeMap, fmt::Write, rc::Rc};

pub struct Spec {
    pub name: &'static str,
    /// A short name.
    pub alias: &'static str,
    /// The arguments, as `list-commands` shows them. The flags are read from this.
    pub usage: &'static str,
    pub least: usize,
    pub most: usize,
}

const MANY: usize = usize::MAX;

const fn spec(
    name: &'static str,
    alias: &'static str,
    usage: &'static str,
    least: usize,
    most: usize,
) -> Spec {
    Spec {
        name,
        alias,
        usage,
        least,
        most,
    }
}

#[rustfmt::skip]
pub const SPECS: &[Spec] = &[
    spec("attach-session", "attach", "[-dErx] [-c working-directory] [-f flags] [-t target-session]", 0, 0),
    spec("bind-key", "bind", "[-nr] [-T key-table] [-N note] key [command [arguments]]", 1, MANY),
    spec("break-pane", "breakp", "[-abdP] [-F format] [-n window-name] [-s src-pane] [-t dst-window]", 0, 0),
    spec("capture-pane", "capturep", "[-aCeJNpPqT] [-b buffer-name] [-E end-line] [-S start-line] [-t target-pane]", 0, 0),
    spec("choose-buffer", "", "[-NrZ] [-F format] [-f filter] [-K key-format] [-O sort-order] [-t target-pane] [template]", 0, 1),
    spec("choose-client", "", "[-NrZ] [-F format] [-f filter] [-K key-format] [-O sort-order] [-t target-pane] [template]", 0, 1),
    spec("choose-tree", "", "[-GNrswZ] [-F format] [-f filter] [-K key-format] [-O sort-order] [-t target-pane] [template]", 0, 1),
    spec("clear-history", "clearhist", "[-H] [-t target-pane]", 0, 0),
    spec("clear-prompt-history", "clearphist", "[-T type]", 0, 0),
    spec("clock-mode", "", "[-t target-pane]", 0, 0),
    spec("command-prompt", "", "[-1bFkiN] [-I inputs] [-p prompts] [-t target-client] [-T type] [template]", 0, 1),
    spec("confirm-before", "confirm", "[-by] [-c confirm_key] [-p prompt] [-t target-client] command", 1, 1),
    spec("copy-mode", "", "[-deHMuq] [-s src-pane] [-t target-pane]", 0, 0),
    spec("customize-mode", "", "[-NZ] [-F format] [-f filter] [-t target-pane]", 0, 0),
    spec("delete-buffer", "deleteb", "[-b buffer-name]", 0, 0),
    spec("detach-client", "detach", "[-aP] [-E shell-command] [-s target-session] [-t target-client]", 0, 0),
    spec("display-menu", "menu", "[-MO] [-b border-lines] [-c target-client] [-C starting-choice] [-H selected-style] [-s style] [-S border-style] [-t target-pane][-T title] [-x position] [-y position] name key command ...", 1, MANY),
    spec("display-message", "display", "[-aIlNpv] [-c target-client] [-d delay] [-F format] [-t target-pane] [message]", 0, 1),
    spec("display-popup", "popup", "[-BCE] [-b border-lines] [-c target-client] [-d start-directory] [-e environment] [-h height] [-s style] [-S border-style] [-t target-pane][-T title] [-w width] [-x position] [-y position] [shell-command]", 0, MANY),
    spec("display-panes", "displayp", "[-bN] [-d duration] [-t target-client] [template]", 0, 1),
    spec("find-window", "findw", "[-CiNrTZ] [-t target-pane] match-string", 1, 1),
    spec("has-session", "has", "[-t target-session]", 0, 0),
    spec("if-shell", "if", "[-bF] [-t target-pane] shell-command command [command]", 2, 3),
    spec("join-pane", "joinp", "[-bdfhv] [-l size] [-s src-pane] [-t dst-pane]", 0, 0),
    spec("kill-pane", "killp", "[-a] [-t target-pane]", 0, 0),
    spec("kill-server", "", "", 0, 0),
    spec("kill-session", "", "[-aC] [-t target-session]", 0, 0),
    spec("kill-window", "killw", "[-a] [-t target-window]", 0, 0),
    spec("last-pane", "lastp", "[-deZ] [-t target-window]", 0, 0),
    spec("last-window", "last", "[-t target-session]", 0, 0),
    spec("link-window", "linkw", "[-abdk] [-s src-window] [-t dst-window]", 0, 0),
    spec("list-buffers", "lsb", "[-F format] [-f filter]", 0, 0),
    spec("list-clients", "lsc", "[-F format] [-f filter] [-t target-session]", 0, 0),
    spec("list-commands", "lscm", "[-F format] [command]", 0, 1),
    spec("list-keys", "lsk", "[-1aN] [-P prefix-string] [-T key-table] [key]", 0, 1),
    spec("list-panes", "lsp", "[-as] [-F format] [-f filter] [-t target-window]", 0, 0),
    spec("list-sessions", "ls", "[-F format] [-f filter]", 0, 0),
    spec("list-windows", "lsw", "[-a] [-F format] [-f filter] [-t target-session]", 0, 0),
    spec("load-buffer", "loadb", "[-b buffer-name] [-t target-client] path", 1, 1),
    spec("lock-client", "lockc", "[-t target-client]", 0, 0),
    spec("lock-server", "lock", "", 0, 0),
    spec("lock-session", "locks", "[-t target-session]", 0, 0),
    spec("move-pane", "movep", "[-bdfhv] [-l size] [-s src-pane] [-t dst-pane]", 0, 0),
    spec("move-window", "movew", "[-abdkr] [-s src-window] [-t dst-window]", 0, 0),
    spec("new-session", "new", "[-AdDEPX] [-c start-directory] [-e environment] [-F format] [-f flags] [-n window-name] [-s session-name] [-t target-session] [-x width] [-y height] [shell-command]", 0, MANY),
    spec("new-window", "neww", "[-abdkPS] [-c start-directory] [-e environment] [-F format] [-n window-name] [-t target-window] [shell-command]", 0, MANY),
    spec("next-layout", "nextl", "[-t target-window]", 0, 0),
    spec("next-window", "next", "[-a] [-t target-session]", 0, 0),
    spec("paste-buffer", "pasteb", "[-dpr] [-s separator] [-b buffer-name] [-t target-pane]", 0, 0),
    spec("pipe-pane", "pipep", "[-IOo] [-t target-pane] [shell-command]", 0, 1),
    spec("previous-layout", "prevl", "[-t target-window]", 0, 0),
    spec("previous-window", "prev", "[-a] [-t target-session]", 0, 0),
    spec("refresh-client", "refresh", "[-cDlLRSU] [-A pane:state] [-B name:what:format] [-C XxY] [-f flags] [-r pane:report][-t target-client] [adjustment]", 0, 1),
    spec("rename-session", "rename", "[-t target-session] new-name", 1, 1),
    spec("rename-window", "renamew", "[-t target-window] new-name", 1, 1),
    spec("resize-pane", "resizep", "[-DLMRTUZ] [-x width] [-y height] [-t target-pane] [adjustment]", 0, 1),
    spec("resize-window", "resizew", "[-aADLRU] [-x width] [-y height] [-t target-window] [adjustment]", 0, 1),
    spec("respawn-pane", "respawnp", "[-k] [-c start-directory] [-e environment] [-t target-pane] [shell-command]", 0, MANY),
    spec("respawn-window", "respawnw", "[-k] [-c start-directory] [-e environment] [-t target-window] [shell-command]", 0, MANY),
    spec("rotate-window", "rotatew", "[-DUZ] [-t target-window]", 0, 0),
    spec("run-shell", "run", "[-bC] [-c start-directory] [-d delay] [-t target-pane] [shell-command]", 0, 2),
    spec("save-buffer", "saveb", "[-a] [-b buffer-name] path", 1, 1),
    spec("select-layout", "selectl", "[-Enop] [-t target-pane] [layout-name]", 0, 1),
    spec("select-pane", "selectp", "[-DdeLlMmRUZ] [-T title] [-t target-pane]", 0, 0),
    spec("select-window", "selectw", "[-lnpT] [-t target-window]", 0, 0),
    spec("send-keys", "send", "[-FHKlMRX] [-c target-client] [-N repeat-count] [-t target-pane] key ...", 0, MANY),
    spec("send-prefix", "", "[-2] [-t target-pane]", 0, 0),
    spec("server-access", "", "[-adlrw] [-t target-pane] [user]", 0, 1),
    spec("set-buffer", "setb", "[-aw] [-b buffer-name] [-n new-buffer-name] [-t target-client] data", 0, 1),
    spec("set-environment", "setenv", "[-Fhgru] [-t target-session] name [value]", 1, 2),
    spec("set-hook", "", "[-agpRuw] [-t target-pane] hook [command]", 1, 2),
    spec("set-option", "set", "[-aFgopqsuUw] [-t target-pane] option [value]", 1, 2),
    spec("set-window-option", "setw", "[-aFgoqu] [-t target-window] option [value]", 1, 2),
    spec("show-buffer", "showb", "[-b buffer-name]", 0, 0),
    spec("show-environment", "showenv", "[-hgs] [-t target-session] [name]", 0, 1),
    spec("show-hooks", "", "[-gpw] [-t target-pane]", 0, 1),
    spec("show-messages", "showmsgs", "[-JT] [-t target-client]", 0, 0),
    spec("show-options", "show", "[-AgHpqsvw] [-t target-pane] [option]", 0, 1),
    spec("show-prompt-history", "showphist", "[-T type]", 0, 0),
    spec("show-window-options", "showw", "[-gv] [-t target-window] [option]", 0, 1),
    spec("source-file", "source", "[-Fnqv] [-t target-pane] path ...", 1, MANY),
    spec("split-window", "splitw", "[-bdefhIPvZ] [-c start-directory] [-e environment] [-F format] [-l size] [-t target-pane][shell-command]", 0, MANY),
    spec("start-server", "start", "", 0, 0),
    spec("suspend-client", "suspendc", "[-t target-client]", 0, 0),
    spec("swap-pane", "swapp", "[-dDUZ] [-s src-pane] [-t dst-pane]", 0, 0),
    spec("swap-window", "swapw", "[-d] [-s src-window] [-t dst-window]", 0, 0),
    spec("switch-client", "switchc", "[-ElnprZ] [-c target-client] [-t target-session] [-T key-table]", 0, 0),
    spec("unbind-key", "unbind", "[-anq] [-T key-table] key", 0, 1),
    spec("unlink-window", "unlinkw", "[-k] [-t target-window]", 0, 0),
    spec("wait-for", "wait", "[-L|-S|-U] channel", 1, 1),
];

/// Which arguments may be commands in braces: all from this one on, or one of three.
enum Blocks {
    From(usize),
    Third,
    None,
}

fn blocks(name: &str) -> Blocks {
    match name {
        "bind-key" | "if-shell" | "set-option" | "set-window-option" | "set-hook" => {
            Blocks::From(1)
        }
        "choose-buffer" | "choose-client" | "choose-tree" | "command-prompt" | "confirm-before"
        | "display-panes" => Blocks::From(0),
        "display-menu" => Blocks::Third,
        _ => Blocks::None,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Flag {
    Alone,
    Value,
    Unknown,
}

impl Spec {
    fn flag(&self, flag: char) -> Flag {
        let mut alone = Flag::Unknown;
        for part in self
            .usage
            .split('[')
            .skip(1)
            .filter_map(|part| part.split(']').next())
        {
            for part in part.split('|') {
                let Some(letters) = part.strip_prefix('-') else {
                    continue;
                };
                match letters.split_once(' ') {
                    Some((letter, _)) if letter.chars().eq([flag]) => return Flag::Value,
                    None if letters.contains(flag) => alone = Flag::Alone,
                    _ => {}
                }
            }
        }
        // A part in percent has a way of its own, which no list of commands shows.
        if flag == 'p' && matches!(self.name, "split-window" | "join-pane" | "move-pane")
            || flag == 'w' && self.name == "load-buffer"
        {
            return if flag == 'p' {
                Flag::Value
            } else {
                Flag::Alone
            };
        }
        alone
    }
}

/// Find a command by its name, its short name, or the start of one name only.
pub fn find(name: &str) -> Result<&'static Spec, String> {
    if let Some(spec) = SPECS
        .iter()
        .find(|spec| spec.name == name || !name.is_empty() && spec.alias == name)
    {
        return Ok(spec);
    }
    let like: Vec<&Spec> = SPECS
        .iter()
        .filter(|spec| spec.name.starts_with(name))
        .collect();
    match like[..] {
        [] => Err(format!("unknown command: {name}")),
        [one] => Ok(one),
        _ => Err(format!(
            "ambiguous command: {name}, could be: {}",
            like.iter()
                .map(|spec| spec.name)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[derive(Clone, Debug)]
pub enum Arg {
    Text(String),
    List(Rc<List>),
}

/// The file and the line that a command is from.
pub type Origin = Option<(Rc<str>, usize)>;

impl Arg {
    /// The text, or that of the commands.
    pub fn text(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::List(list) => list.text(false),
        }
    }
}

#[derive(Clone)]
pub struct Command {
    pub spec: &'static Spec,
    pub flags: BTreeMap<char, Vec<Option<Arg>>>,
    pub args: Vec<Arg>,
    /// Where it was read.
    pub place: Origin,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text())
    }
}

impl Command {
    pub fn new(words: Vec<Arg>, place: Origin) -> Result<Self, String> {
        let mut words = words.into_iter();
        let name = words.next().map(|name| name.text()).unwrap_or_default();
        let spec = find(&name)?;
        let bad = |what: &str| Err(format!("command {}: {what}", spec.name));
        let mut flags: BTreeMap<char, Vec<Option<Arg>>> = BTreeMap::new();
        let mut args = Vec::new();
        while let Some(word) = words.next() {
            let Arg::Text(text) = &word else {
                args.push(word);
                break;
            };
            if text == "--" {
                break;
            }
            let Some(letters) = text.strip_prefix('-').filter(|letters| !letters.is_empty()) else {
                args.push(word);
                break;
            };
            let mut letters = letters.chars();
            while let Some(letter) = letters.next() {
                if !letter.is_ascii_alphanumeric() && letter != '?' {
                    return bad(&format!("invalid flag -{letter}"));
                }
                match spec.flag(letter) {
                    Flag::Unknown => return bad(&format!("unknown flag -{letter}")),
                    Flag::Alone => flags.entry(letter).or_default().push(None),
                    Flag::Value => {
                        let rest = letters.as_str();
                        let value = if rest.is_empty() {
                            words.next()
                        } else {
                            Some(Arg::Text(rest.to_owned()))
                        };
                        let Some(value) = value else {
                            return bad(&format!("-{letter} expects an argument"));
                        };
                        if matches!(value, Arg::List(_)) {
                            return bad(&format!("-{letter} argument must be a string"));
                        }
                        flags.entry(letter).or_default().push(Some(value));
                        break;
                    }
                }
            }
        }
        args.extend(words);
        // Where the next item of a menu starts. A line between two items is one empty word.
        let mut item = 0;
        for (at, arg) in args.iter().enumerate() {
            if at == item + 3 || at == item + 1 && args[item].text().is_empty() {
                item = at;
            }
            if !matches!(arg, Arg::List(_)) {
                continue;
            }
            let fits = match blocks(spec.name) {
                Blocks::From(first) => at >= first,
                Blocks::Third => at == item + 2,
                Blocks::None => spec.name == "run-shell" && flags.contains_key(&'C'),
            };
            if !fits {
                return bad(&format!("argument {} must be \"string\"", at + 1));
            }
        }
        if args.len() < spec.least {
            return bad(&format!("too few arguments (need at least {})", spec.least));
        }
        if args.len() > spec.most {
            return bad(&format!("too many arguments (need at most {})", spec.most));
        }
        Ok(Self {
            spec,
            flags,
            args,
            place,
        })
    }

    /// Take the values in the arguments for what they are. An argument that is itself the text of commands keeps them
    /// as they are until it is read.
    pub fn settle(&mut self) {
        let is_hook = |name: &Arg| {
            crate::options::complete(crate::options::index(&name.text()).0)
                .ok()
                .and_then(|name| crate::options::find(&name))
                .is_some_and(|spec| spec.kind == crate::options::Kind::Hook)
        };
        let first = match blocks(self.spec.name) {
            Blocks::From(first)
                if !matches!(self.spec.name, "set-option" | "set-window-option")
                    || self.args.first().is_some_and(is_hook) =>
            {
                first
            }
            // The name and the key of an item are no commands, but where they are depends on the lines between items.
            Blocks::Third => 0,
            Blocks::None if self.spec.name == "run-shell" && self.has('C') => 0,
            _ => usize::MAX,
        };
        let args = self
            .args
            .iter_mut()
            .enumerate()
            .filter(|&(at, _)| at < first)
            .map(|(_, arg)| arg);
        for arg in args.chain(self.flags.values_mut().flatten().flatten()) {
            if let Arg::Text(text) = arg {
                *text = text::with_values(text);
            }
        }
    }

    pub fn name(&self) -> &'static str {
        self.spec.name
    }
    pub fn has(&self, flag: char) -> bool {
        self.flags.contains_key(&flag)
    }
    pub fn count(&self, flag: char) -> usize {
        self.flags.get(&flag).map_or(0, Vec::len)
    }

    /// The value of a flag, the last one given.
    pub fn value(&self, flag: char) -> Option<&str> {
        match self.flags.get(&flag)?.last()? {
            Some(Arg::Text(text)) => Some(text),
            _ => None,
        }
    }

    pub fn values(&self, flag: char) -> impl Iterator<Item = &str> {
        self.flags
            .get(&flag)
            .into_iter()
            .flatten()
            .filter_map(|value| match value {
                Some(Arg::Text(text)) => Some(&text[..]),
                _ => None,
            })
    }

    /// An operand, or nothing.
    pub fn arg(&self, at: usize) -> Option<String> {
        self.args.get(at).map(Arg::text)
    }

    /// All operands from one on, which are words for a shell or a program.
    pub fn rest(&self, from: usize) -> Vec<String> {
        self.args.iter().skip(from).map(Arg::text).collect()
    }

    pub fn text(&self) -> String {
        let mut out = self.spec.name.to_owned();
        let alone: String = self
            .flags
            .iter()
            .filter(|(_, all)| all.iter().any(Option::is_none))
            .map(|(flag, all)| flag.to_string().repeat(all.len()))
            .collect();
        if !alone.is_empty() {
            let _ = write!(out, " -{alone}");
        }
        for (flag, all) in &self.flags {
            for value in all.iter().flatten() {
                let _ = write!(out, " -{flag} {}", text::quoted(&value.text()));
            }
        }
        // This text is read again for a hook, where such an operand would become flags.
        if matches!(self.args.first(), Some(Arg::Text(text)) if text.len() > 1 && text.starts_with('-'))
        {
            out.push_str(" --");
        }
        for arg in &self.args {
            let _ = match arg {
                Arg::Text(text) => write!(out, " {}", text::quoted(text)),
                Arg::List(list) => write!(out, " {{ {} }}", list.text(false)),
            };
        }
        out
    }
}

/// Commands in groups. When one of a group fails, the rest of the group does not run.
#[derive(Clone, Debug, Default)]
pub struct List(pub Vec<Vec<Rc<Command>>>);

impl List {
    /// The commands as text. `escaped` is for commands that are arguments of `bind-key`.
    pub fn text(&self, escaped: bool) -> String {
        let (one, two) = if escaped {
            (" \\; ", " \\;\\; ")
        } else {
            (" ; ", " ;; ")
        };
        let groups = self.0.iter().map(|group| {
            group
                .iter()
                .map(|command| command.text())
                .collect::<Vec<_>>()
                .join(one)
        });
        groups.collect::<Vec<_>>().join(two)
    }
}
