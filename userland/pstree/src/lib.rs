//! Process relationships and display modes from pstree(1).
#![forbid(unsafe_code)]
mod draw;
use bu_opt::{Arg, Spec};
use bu_proc::Proc;
use draw::{Below, Lineart, Lines};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

/// namespaces(7), in the order in which -S names them.
const NAMESPACES: [&str; 8] = ["cgroup", "ipc", "mnt", "net", "pid", "user", "uts", "time"];
/// The process that the tree starts at, and that has those whose parent cannot be seen.
const INIT: u32 = 1;

#[derive(Default)]
struct Options {
    args: bool,
    pids: bool,
    uid: bool,
    parents: bool,
    highlight: Option<u32>,
    /// Color labels by age: the clock ticks since boot, now.
    age: Option<u64>,
    pgids: bool,
    numeric: bool,
    separate: bool,
    names: bool,
    hide: bool,
    context: bool,
    changes: bool,
    by_namespace: Option<&'static str>,
    art: Lineart,
    /// The cells of a line.
    width: Option<usize>,
}

/// A process, or one of its threads.
#[derive(Default)]
struct Node {
    parent: u32,
    name: Vec<u8>,
    thread: bool,
    /// Only its children say that it is there.
    hidden: bool,
    uid: u32,
    group: i128,
    /// The clock ticks since boot at which it started.
    start: u64,
    namespaces: [Option<u64>; NAMESPACES.len()],
}

struct Forest<'a> {
    proc: &'a Proc,
    opt: &'a Options,
    nodes: BTreeMap<u32, Node>,
    children: BTreeMap<u32, Vec<u32>>,
    highlight: BTreeSet<u32>,
    /// Whose processes the first one of a tree is taken for.
    user: u32,
}

/// The effective ID, which owns the directory of the process in /proc.
fn owner(proc: &Proc, pid: u32) -> u32 {
    let field = |status: bu_proc::Status| {
        let mut ids = status
            .get(b"Uid")?
            .split(u8::is_ascii_whitespace)
            .filter(|id| !id.is_empty());
        std::str::from_utf8(ids.nth(1)?).ok()?.parse().ok()
    };
    proc.status(pid).ok().and_then(field).unwrap_or(0)
}

impl<'a> Forest<'a> {
    fn read(proc: &'a Proc, opt: &'a Options) -> io::Result<Self> {
        let mut nodes = BTreeMap::new();
        for s in proc.select(|_| true)? {
            let mut node = Node {
                parent: s.ppid,
                uid: owner(proc, s.pid),
                group: s.field(5).unwrap_or(0), // proc_pid_stat(5)
                start: s.field(22).and_then(|n| u64::try_from(n).ok()).unwrap_or(0),
                name: s.comm,
                ..Node::default()
            };
            let namespaces = |id| {
                if opt.changes || opt.by_namespace.is_some() {
                    NAMESPACES.map(|name| proc.namespace(id, name))
                } else {
                    [None; NAMESPACES.len()]
                }
            };
            node.namespaces = namespaces(s.pid);
            // The IDs of threads on macOS and FreeBSD are not those of processes.
            let threads = if opt.hide || proc.native() {
                Vec::new()
            } else {
                proc.tasks(s.pid).unwrap_or_default()
            };
            for tid in threads.into_iter().filter(|&tid| tid != s.pid) {
                let own = opt.names.then(|| proc.task_stat(s.pid, tid).ok()).flatten();
                let name = own.map_or_else(|| node.name.clone(), |stat| stat.comm);
                let thread = Node {
                    parent: s.pid,
                    name: [b"{", name.as_slice(), b"}"].concat(),
                    thread: true,
                    namespaces: namespaces(tid),
                    ..node
                };
                nodes.insert(tid, thread);
            }
            nodes.insert(s.pid, node);
        }
        // A parent that /proc hides has no name. FreeBSD's process 0, the kernel, is its
        // own parent.
        let mut hidden: Vec<u32> = nodes.values().map(|node: &Node| node.parent).collect();
        hidden.extend([0, INIT]);
        for id in hidden {
            nodes.entry(id).or_insert_with(|| Node {
                parent: if id <= INIT { 0 } else { INIT },
                name: b"?".to_vec(),
                hidden: true,
                start: opt.age.unwrap_or(0),
                ..Node::default()
            });
        }
        let mut forest = Self {
            proc,
            opt,
            nodes,
            children: BTreeMap::new(),
            highlight: BTreeSet::new(),
            user: 0,
        };
        forest.relate();
        Ok(forest)
    }

    /// Put the children of each process in order.
    fn relate(&mut self) {
        for (&id, node) in &self.nodes {
            if id != 0 {
                self.children.entry(node.parent).or_default().push(id);
            }
        }
        if !self.opt.numeric {
            let nodes = &self.nodes;
            for ids in self.children.values_mut() {
                ids.sort_by_key(|id| (&nodes[id].name, nodes[id].uid));
            }
        }
    }

    /// The process with each of its ancestors, itself first. A snapshot can span the reuse
    /// of an ID, so a circle ends the list.
    fn line(&self, id: u32) -> Vec<u32> {
        let mut line = Vec::new();
        let mut seen = BTreeSet::new();
        let mut id = id;
        while let Some(node) = self.nodes.get(&id).filter(|_| seen.insert(id)) {
            line.push(id);
            id = node.parent;
        }
        line
    }

    /// The processes at the top of each tree that an account owns. An ancestor that it owns
    /// shows its whole tree, with the processes of others in between.
    fn owned(&self, uid: u32) -> Vec<u32> {
        self.nodes
            .iter()
            .filter(|(&id, node)| {
                let own = |id: &u32| self.nodes[id].uid == uid && !self.nodes[id].hidden;
                !node.thread && own(&id) && !self.line(id)[1..].iter().any(own)
            })
            .map(|(&id, _)| id)
            .collect()
    }

    fn label(&self, id: u32, root: bool) -> Vec<u8> {
        let node = &self.nodes[&id];
        let opt = self.opt;
        let parent = (!root).then(|| &self.nodes[&node.parent]);
        let command = if opt.args && !node.thread {
            self.proc.cmdline(id).unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut attrs = Vec::new();
        if opt.pids {
            attrs.push(id.to_string().into_bytes())
        }
        if opt.pgids && !node.hidden {
            attrs.push(node.group.to_string().into_bytes())
        }
        if opt.uid && node.uid != parent.map_or(self.user, |parent| parent.uid) {
            let name = self.proc.user(node.uid);
            attrs.push(name.unwrap_or_else(|_| node.uid.to_string().into_bytes()))
        }
        // The user of the first process is told from root, or from the one whose processes were
        // asked for, and its namespaces from its parent.
        let parent = parent.or_else(|| {
            let whole = opt.by_namespace.is_none();
            self.nodes.get(&node.parent).filter(|_| whole)
        });
        if let Some(parent) = parent.filter(|_| opt.changes) {
            let pairs = node.namespaces.iter().zip(parent.namespaces);
            for (name, pair) in NAMESPACES.iter().zip(pairs) {
                if matches!(pair, (Some(own), Some(before)) if *own != before) {
                    attrs.push(name.as_bytes().to_vec())
                }
            }
        }
        if opt.context {
            let mut text = b"`".to_vec();
            let context = self.proc.read(format!("{id}/attr/current"));
            let context = context.unwrap_or_default();
            draw::escape(&mut text, context.trim_ascii_end());
            text.push(b'\'');
            attrs.push(text)
        }
        let mut label = Vec::new();
        draw::escape(&mut label, &node.name);
        let (open, close) = if opt.args { (",", "") } else { ("(", ")") };
        if !attrs.is_empty() {
            label.extend(open.as_bytes());
            label.extend(attrs.join(&b','));
            label.extend(close.as_bytes())
        }
        // A process without a command line is swapped out, a thread of the kernel, or a
        // zombie.
        if opt.args && !node.thread && command.is_empty() && !node.hidden {
            label.insert(0, b'(');
            label.push(b')')
        }
        if self.highlight.contains(&id) {
            label = [b"\x1b[1m".as_slice(), &label, b"\x1b[0m"].concat()
        }
        if let Some(now) = opt.age {
            let color = match now.saturating_sub(node.start) / bu_proc::USER_HZ {
                ..60 => b"\x1b[32m",
                60..3600 => b"\x1b[33m",
                _ => b"\x1b[31m",
            };
            label = [color.as_slice(), &label, b"\x1b[0m"].concat()
        }
        for argument in command.iter().skip(1) {
            draw::argument(&mut label, argument)
        }
        label
    }

    /// The tree from one process on, with only the children that `keep` takes.
    fn tree(&self, root: u32, keep: &dyn Fn(u32, u32) -> bool) -> Lines {
        let opt = self.opt;
        // Explicit postorder also bounds traversal when the snapshot spans PID reuse.
        let mut stack = vec![(root, false)];
        let mut seen = BTreeSet::new();
        let mut done = BTreeMap::<u32, Lines>::new();
        while let Some((id, visited)) = stack.pop() {
            let kids = self.children.get(&id).into_iter().flatten().copied();
            let kids = kids.filter(|&kid| keep(id, kid));
            if !visited {
                if seen.insert(id) {
                    stack.push((id, true));
                    stack.extend(kids.map(|kid| (kid, false)));
                }
                continue;
            }
            let label = self.label(id, id == root);
            let mut groups = Vec::<(usize, bool, Lines)>::new();
            for kid in kids {
                let Some(lines) = done.remove(&kid) else {
                    continue;
                };
                let thread = self.nodes[&kid].thread;
                if !opt.separate && !opt.pids && (thread || !(opt.args || opt.context)) {
                    let same =
                        |group: &&mut (usize, bool, Lines)| group.1 == thread && group.2 == lines;
                    if let Some((n, ..)) = groups.iter_mut().find(same) {
                        *n += 1;
                        continue;
                    }
                }
                groups.push((1, thread, lines));
            }
            let groups = groups.into_iter().map(|(n, _, lines)| (n, lines)).collect();
            let name = self.nodes[&id].name.len().min(2);
            let below = if opt.args {
                Below::Under(name)
            } else if opt.context {
                Below::Under(name.saturating_sub(1))
            } else {
                Below::Beside(draw::cells(&label))
            };
            done.insert(id, draw::join(label, &below, groups, opt.art));
        }
        done.remove(&root).unwrap_or_default()
    }

    fn print(&self, lines: Lines, out: &mut dyn Write) -> io::Result<()> {
        let edge = self.opt.width.unwrap_or(usize::MAX);
        for line in lines.iter().filter(|line| line.branch < edge.max(1)) {
            out.write_all(&draw::fit(&line.text, self.opt.width))?;
            out.write_all(b"\n")?
        }
        Ok(())
    }

    /// A list of trees for each namespace of the `kind`th type. A process whose parent is in
    /// another one starts a tree of its own.
    fn by_namespace(&self, kind: usize, out: &mut dyn Write) -> io::Result<()> {
        let of = |id: u32| self.nodes[&id].namespaces[kind];
        let mut groups = Vec::<(Option<u64>, Vec<u32>)>::new();
        let mut stack = vec![INIT];
        let mut seen = BTreeSet::new();
        while let Some(id) = stack.pop().filter(|&id| seen.insert(id)) {
            if id == INIT || of(id) != of(self.nodes[&id].parent) {
                match groups.iter_mut().find(|group| group.0 == of(id)) {
                    Some((_, roots)) => roots.push(id),
                    None => groups.push((of(id), vec![id])),
                }
            }
            stack.extend(self.children.get(&id).into_iter().flatten().rev())
        }
        for (namespace, roots) in groups {
            writeln!(out, "[{}]", namespace.unwrap_or(0))?;
            for root in roots {
                self.print(self.tree(root, &|id, kid| of(id) == of(kid)), out)?
            }
        }
        Ok(())
    }
}

/// Whether the terminal that TERM names can show bold text, or the reference's words for
/// why that is not known.
fn bold() -> Result<bool, &'static str> {
    let term = std::env::var_os("TERM").filter(|term| !term.is_empty());
    let term = term.ok_or("TERM is not set")?;
    let entry = bu_terminfo::Entry::load(&term).map_err(|_| "Can't get terminal capabilities")?;
    Ok(entry.text("bold").is_some())
}

const SPECS: &[Spec] = &[
    Spec::new("arguments", Some('a'), Arg::Flag),
    Spec::new("ascii", Some('A'), Arg::Flag),
    Spec::new("compact-not", Some('c'), Arg::Flag),
    Spec::new("color", Some('C'), Arg::Required),
    Spec::new("show-pgids", Some('g'), Arg::Flag),
    Spec::new("vt100", Some('G'), Arg::Flag),
    Spec::new("highlight-all", Some('h'), Arg::Flag),
    Spec::new("highlight-pid", Some('H'), Arg::Required),
    Spec::new("long", Some('l'), Arg::Flag),
    Spec::new("numeric-sort", Some('n'), Arg::Flag),
    Spec::new("ns-sort", Some('N'), Arg::Required),
    Spec::new("show-pids", Some('p'), Arg::Flag),
    Spec::new("show-parents", Some('s'), Arg::Flag),
    Spec::new("ns-changes", Some('S'), Arg::Flag),
    Spec::new("thread-names", Some('t'), Arg::Flag),
    Spec::new("hide-threads", Some('T'), Arg::Flag),
    Spec::new("uid-changes", Some('u'), Arg::Flag),
    Spec::new("unicode", Some('U'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
    Spec::new("security-context", Some('Z'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
];
const HELP: &str = "Usage: pstree [OPTION]... [PID | USER]
Show processes as a tree, from PID or init on, or the trees of USER.

  -a, --arguments           show command lines
  -A, --ascii               draw with ASCII characters
  -c, --compact-not         show each of several equal branches
  -C, --color=age           color processes by age
  -g, --show-pgids          show process group IDs
  -G, --vt100               draw with the VT100's line set
  -h, --highlight-all       highlight this process and its ancestors
  -H, --highlight-pid=PID   highlight PID and its ancestors
  -l, --long                do not cut long lines
  -n, --numeric-sort        order by PID
  -N, --ns-sort=TYPE        show the trees of each namespace of TYPE: cgroup, ipc,
                            mnt, net, pid, time, user, or uts
  -p, --show-pids           show PIDs
  -s, --show-parents        show the ancestors of PID
  -S, --ns-changes          show changes of namespace
  -t, --thread-names        show the names of threads
  -T, --hide-threads        leave threads out
  -u, --uid-changes         show changes of user
  -U, --unicode             draw with Unicode characters
  -Z, --security-context    show security labels
      --help                show this help
  -V, --version             show the version
";

/// What ends the program before it has a tree.
enum Stop {
    /// A line for standard error.
    Message(OsString),
    Io(io::Error),
}
impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
/// The reference's words, which do not start with the name of the program.
fn plain(text: impl Into<OsString>) -> Stop {
    Stop::Message(text.into())
}
fn usage(text: impl AsRef<OsStr>) -> Stop {
    let mut message = OsString::from("pstree: ");
    message.push(text);
    Stop::Message(message)
}

fn execute(
    proc: &Proc,
    me: u32,
    args: &[OsString],
    mut opt: Options,
    out: &mut dyn Write,
) -> Result<(), Stop> {
    let parsed = bu_opt::parse_native(SPECS, args, false, |_| false).map_err(usage)?;
    let refused = |text: &str, word: &OsStr| {
        let mut message = OsString::from(format!("{text}: '"));
        message.push(word);
        message.push("'");
        Err(usage(message))
    };
    let number = |word: &OsStr| word.to_str()?.parse::<u32>().ok();
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        match option.name {
            "arguments" => opt.args = true,
            "ascii" => opt.art = Lineart::Ascii,
            "compact-not" => opt.separate = true,
            "color" if value == "age" => {
                let uptime = proc.read("uptime")?;
                let text = String::from_utf8_lossy(&uptime);
                let seconds = text.split_whitespace().next().and_then(|n| n.parse().ok());
                let seconds: f64 = seconds.ok_or_else(|| io::Error::other("invalid uptime"))?;
                opt.age = Some((seconds * bu_proc::USER_HZ as f64) as u64)
            }
            "color" => return refused("unknown color type", value),
            "show-pgids" => opt.pgids = true,
            "vt100" => opt.art = Lineart::Vt100,
            "highlight-all" | "highlight-pid" if opt.highlight.is_some() => {
                return Err(usage("only one of -h and -H can be given"))
            }
            // Only -H needs a terminal that can highlight.
            "highlight-all" => opt.highlight = Some(me),
            "highlight-pid" => match number(value) {
                Some(pid) => {
                    bold().map_err(plain)?;
                    opt.highlight = Some(pid)
                }
                None => return refused("invalid process ID", value),
            },
            "long" => opt.width = None,
            "numeric-sort" => opt.numeric = true,
            "ns-sort" => match NAMESPACES.iter().find(|name| value == **name) {
                Some(name) => opt.by_namespace = Some(name),
                None => return refused("unknown namespace type", value),
            },
            "show-pids" => opt.pids = true,
            "show-parents" => opt.parents = true,
            "ns-changes" => opt.changes = true,
            "thread-names" => opt.names = true,
            "hide-threads" => opt.hide = true,
            "uid-changes" => opt.uid = true,
            "unicode" => opt.art = Lineart::Unicode,
            "security-context" => opt.context = true,
            "help" => {
                bu_diag::stdout(|out| out.write_all(HELP.as_bytes()))?;
                return Ok(());
            }
            _ => {
                bu_diag::print_version("pstree", env!("CARGO_PKG_VERSION"))?;
                return Ok(());
            }
        }
    }
    let (mut root, mut user) = (INIT, None);
    match parsed.operands[..] {
        [] => {}
        [word] if !word.is_empty() && word.as_bytes().iter().all(u8::is_ascii_digit) => {
            match number(word) {
                Some(pid) => root = pid,
                None => return refused("invalid process ID", word),
            }
        }
        [name] => {
            let id = proc.user_id(name.as_bytes())?;
            user = Some(id.ok_or_else(|| {
                let mut message = OsString::from("No such user name: ");
                message.push(name);
                plain(message)
            })?)
        }
        _ => return Err(usage("expected one PID or user")),
    }
    if let Some(name) = opt.by_namespace {
        if proc.namespace(me, name).is_none() {
            let message = format!("procfs file for {name} namespace not available");
            return Err(plain(message));
        }
    }
    let mut forest = Forest::read(proc, &opt)?;
    if let Some(pid) = opt.highlight.filter(|_| bold() == Ok(true)) {
        forest.highlight = forest.line(pid).into_iter().collect();
    }
    if let Some(name) = opt.by_namespace {
        let kind = NAMESPACES.iter().position(|&n| n == name).unwrap_or(0);
        forest.by_namespace(kind, out)?;
        return Ok(());
    }
    let mut roots = vec![root];
    // With -s, the process and then its ancestors, each of which shows only the way down.
    let mut line = Vec::new();
    if let Some(uid) = user {
        roots = forest.owned(uid);
        forest.user = uid;
        if roots.is_empty() {
            return Err(plain("No processes found."));
        }
    } else if opt.parents {
        if !forest.nodes.contains_key(&root) {
            return Err(plain(format!("Process {root} not found.")));
        }
        line = forest.line(root);
        // Process 0 stands above init only where the system has one.
        line.retain(|&id| id == root || id != 0 || !forest.nodes[&0].hidden);
        roots = line.last().copied().into_iter().collect();
    }
    let keep = |id: u32, kid: u32| match line.iter().position(|&above| above == id) {
        Some(place @ 1..) => line[place - 1] == kid,
        _ => true,
    };
    for root in roots.into_iter().filter(|id| forest.nodes.contains_key(id)) {
        forest.print(forest.tree(root, &keep), out)?
    }
    Ok(())
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diagnostics = bu_diag::Diagnostics("pstree");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let stdout = io::stdout();
    let cells = std::env::var("COLUMNS")
        .ok()
        .and_then(|text| text.parse().ok())
        .or_else(|| {
            use std::os::fd::AsFd;
            bu_sys::terminal_columns(stdout.as_fd()).map(usize::from)
        });
    let opt = Options {
        art: if stdout.is_terminal() && !bu_table::ascii_only() {
            Lineart::Unicode
        } else {
            Lineart::Ascii
        },
        width: Some(cells.filter(|&n| n > 0).unwrap_or(132)),
        ..Options::default()
    };
    let mut out = io::BufWriter::new(bu_sys::stdout());
    let result = execute(&Proc::new("/"), std::process::id(), &args, opt, &mut out);
    match result.and_then(|()| Ok(out.flush()?)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop::Io(e)) => diagnostics.error(e, bu_diag::FAILURE),
        Err(Stop::Message(text)) => {
            let message = [text.as_bytes(), b"\n"].concat();
            // Nothing is left to say it with if this fails.
            let _ = io::stderr().write_all(&message);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
