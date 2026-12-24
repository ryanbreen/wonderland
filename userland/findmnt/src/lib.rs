#![forbid(unsafe_code)]
mod columns;
mod tags;

use bu_diag::Diagnostics;
use bu_mount::Mount;
use bu_opt::{Arg, Parsed, Spec};
use bu_table::{Column, Format, Table, Tree};
use columns::Show;
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::ExitCode,
};

const OPTIONS: &[Spec] = &[
    Spec::new("tab-file", Some('F'), Arg::Required),
    Spec::new("fstab", Some('s'), Arg::Flag),
    Spec::new("kernel", Some('k'), Arg::Optional),
    Spec::new("mtab", Some('m'), Arg::Flag),
    Spec::new("task", Some('N'), Arg::Required),
    Spec::new("types", Some('t'), Arg::Required),
    Spec::new("options", Some('O'), Arg::Required),
    Spec::new("source", Some('S'), Arg::Required),
    Spec::new("target", Some('T'), Arg::Required),
    Spec::new("mountpoint", Some('M'), Arg::Required),
    Spec::new("id", None, Arg::Required),
    Spec::new("real", None, Arg::Flag),
    Spec::new("pseudo", None, Arg::Flag),
    Spec::new("shadowed", None, Arg::Flag),
    Spec::new("uniq", Some('U'), Arg::Flag),
    Spec::new("invert", Some('i'), Arg::Flag),
    Spec::new("all", Some('A'), Arg::Flag),
    Spec::new("direction", Some('d'), Arg::Required),
    Spec::new("first-only", Some('f'), Arg::Flag),
    Spec::new("submounts", Some('R'), Arg::Flag),
    Spec::new("nocanonicalize", Some('C'), Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("output-all", None, Arg::Flag),
    Spec::new("df", Some('D'), Arg::Flag),
    Spec::new("dfi", Some('I'), Arg::Flag),
    Spec::new("bytes", Some('b'), Arg::Flag),
    Spec::new("canonicalize", Some('c'), Arg::Flag),
    Spec::new("evaluate", Some('e'), Arg::Flag),
    Spec::new("nofsroot", Some('v'), Arg::Flag),
    Spec::new("notruncate", Some('u'), Arg::Flag),
    Spec::new("tree", None, Arg::Flag),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("ascii", Some('a'), Arg::Flag),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("pairs", Some('P'), Arg::Flag),
    Spec::new("raw", Some('r'), Arg::Flag),
    Spec::new("shell", Some('y'), Arg::Flag),
    Spec::new("noheadings", Some('n'), Arg::Flag),
    Spec::new("list-columns", Some('H'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: findmnt [OPTIONS] [SOURCE | TARGET]
       findmnt [OPTIONS] SOURCE TARGET
Display the mount tree or selected records.
Where to look:
  -k, --kernel         Read what the kernel has mounted, as without this
  -m, --mtab           The same, as a list
  -N, --task ID        Read what process ID has mounted
  -s, --fstab          Read /etc/fstab
  -F, --tab-file FILE  Read a mount table or an fstab from FILE
Which ones:
  -t, --types LIST     Include types, or exclude with a leading no
  -O, --options LIST   Those with all these options, or without them after no
  -S, --source NAME    Match the source, a device number, or a tag such as LABEL=
  -T, --target PATH    Find the file system containing PATH
  -M, --mountpoint DIR  Match a mount point exactly
      --id NUMBER      Match the number of the mount
      --real           Leave out the file systems that have no storage
      --pseudo         Show only those
      --shadowed       Show only what another mount covers
  -U, --uniq           Show only the last one of a mount point
  -i, --invert         Show those that do not match
  -A, --all            Leave out none with -D
  -d, --direction WORD  Look forward or backward
  -f, --first-only     Stop at the first match
  -R, --submounts      Show all that is mounted below as well
  -C, --nocanonicalize  Compare paths as they are given
What to show:
  -o, --output LIST    Choose columns, or add them after a +
      --output-all     Show every column
  -H, --list-columns   List the columns
  -D, --df             Show the columns of df
  -I, --dfi            Show the columns of df -i
  -b, --bytes          Show sizes as bytes
  -c, --canonicalize   Resolve the links in paths
  -e, --evaluate       Show the device for a tag
  -v, --nofsroot       Leave out the directory after a source
  -u, --notruncate     Show whole lines, which this findmnt always does
How to show it:
      --tree           Draw a tree
  -l, --list           Omit tree branches
  -a, --ascii          Draw branches in ASCII
  -J, --json           Print JSON
  -P, --pairs          Print NAME=\"value\" pairs
  -r, --raw            Escape field separators
  -y, --shell          Use names that a shell can take for columns
  -n, --noheadings     Omit the heading row
  -h, --help       Show this guide
  -V, --version    Show the version
";
const EXCLUSIVE: &[&[(&str, &str)]] = &[
    &[("json", "--json"), ("pairs", "--pairs"), ("raw", "--raw")],
    &[("pseudo", "--pseudo"), ("real", "--real")],
    &[("mountpoint", "--mountpoint"), ("target", "--target")],
    &[
        ("task", "--task"),
        ("kernel", "--kernel"),
        ("mtab", "--mtab"),
        ("fstab", "--fstab"),
    ],
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("findmnt");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let p = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &p.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let mut out = io::stdout().lock();
    match run(&p, &mut out) {
        Ok(found) => match out.flush() {
            Ok(()) => ExitCode::from(u8::from(!found)),
            Err(e) => diag.error(bu_diag::file_error(&e), 1),
        },
        Err(Some(message)) => {
            let _ = io::stderr().write_all(&[b"findmnt: ", &message[..], b"\n"].concat());
            ExitCode::from(1)
        }
        Err(None) => ExitCode::from(1),
    }
}

/// The message, or None where there is nothing to say but the status.
type Failure = Option<Vec<u8>>;

fn failure(e: io::Error) -> Failure {
    Some(bu_diag::file_error(&e).into_bytes())
}

/// The command line, by name.
struct Given<'a>(&'a Parsed<'a>);
impl<'a> Given<'a> {
    fn has(&self, name: &str) -> bool {
        self.0.options.iter().any(|o| o.name == name)
    }
    fn value(&self, name: &str) -> Option<&'a OsStr> {
        let mut options = self.0.options.iter().rev();
        options.find(|o| o.name == name)?.value
    }
    fn number(&self, name: &str, what: &str) -> Result<Option<u64>, Failure> {
        let Some(value) = self.value(name) else {
            return Ok(None);
        };
        let number = value.to_str().and_then(|v| v.parse().ok());
        let bad = [
            b"invalid ",
            what.as_bytes(),
            b" argument: '",
            value.as_bytes(),
            b"'",
        ]
        .concat();
        number.map(Some).ok_or(Some(bad))
    }
}

fn run(p: &Parsed<'_>, out: &mut dyn Write) -> Result<bool, Failure> {
    let given = Given(p);
    for group in EXCLUSIVE {
        if group.iter().filter(|(name, _)| given.has(name)).count() > 1 {
            let names: Vec<_> = group.iter().map(|(_, name)| *name).collect();
            let names = names.join(" ");
            return Err(Some(
                format!("mutually exclusive arguments: {names}").into(),
            ));
        }
    }
    let format = match () {
        () if given.has("json") => Format::Json,
        () if given.has("pairs") => Format::Pairs,
        () if given.has("raw") => Format::Raw,
        () => Format::Table,
    };
    if given.has("list-columns") {
        list_columns(out, format).map_err(failure)?;
        return Ok(true);
    }
    let named = given.has("source") || given.has("target") || given.has("mountpoint");
    if named && !p.operands.is_empty() {
        let what = "options --target and --source can't be used together with command line \
                    element that is not an option";
        return Err(Some(what.into()));
    }
    let mut chosen = chosen(&given)?;
    let backward = match given.value("direction").map(OsStr::as_bytes) {
        None | Some(b"forward") => false,
        Some(b"backward") => true,
        Some(word) => return Err(Some([b"unknown direction '", word, b"'"].concat())),
    };

    if let Some(method) = given.value("kernel").filter(|&m| m != "mountinfo") {
        let method = method.as_bytes();
        return Err(Some([b"unknown --kernel method: ", method].concat()));
    }
    let mounts = read(&given)?;
    if mounts.is_empty() {
        return Ok(false);
    }
    let mut finder = Finder::new(&given, &mounts)?;
    let mut rows = match p.operands[..] {
        [] => finder.rows(given.value("source"), given.value("mountpoint")),
        [either] => {
            let rows = finder.rows(Some(either), None);
            if rows.is_empty() {
                finder.rows(None, Some(either))
            } else {
                rows
            }
        }
        [source, target] => finder.rows(Some(source), Some(target)),
        _ => return Err(None),
    };
    if backward {
        rows.reverse();
    }
    if given.has("first-only") {
        rows.truncate(1);
    }
    let below = given.has("submounts");
    if below {
        rows = with_submounts(&mounts, &rows);
    }

    let lookup = named || !p.operands.is_empty();
    let column = chosen.iter().position(|c| c.name == "TARGET");
    let flat = given.has("list") || given.has("mtab") || given.has("df") || given.has("dfi");
    let shaped = matches!(format, Format::Table | Format::Json);
    let tree = (shaped && !flat && (!lookup || below) || given.has("tree"))
        && mounts.iter().any(|m| m.id.is_some());
    let column = column.filter(|_| tree && format != Format::Pairs);
    if rows.is_empty() && (lookup || !tree) {
        return Ok(false);
    }
    if column.is_some() {
        rows.sort_unstable_by_key(|&i| (mounts[i].id.is_none(), mounts[i].id, i));
    }
    let show = Show {
        bytes: given.has("bytes"),
        padded: format == Format::Table,
        no_root: given.has("nofsroot"),
        canonical: given.has("canonicalize"),
        evaluate: given.has("evaluate"),
    };
    let cells = |&row: &usize| -> Vec<Vec<u8>> {
        let mut cells = Vec::with_capacity(chosen.len());
        cells.extend(chosen.iter().map(|c| show.cell(c.name, &mounts[row])));
        cells
    };
    let cells = rows.iter().map(cells).collect();
    for c in &mut chosen {
        let size = matches!(c.name, "SIZE" | "USED" | "AVAIL");
        if show.bytes && size {
            c.kind = bu_table::Kind::Number;
        }
        if given.has("shell") {
            c.name = match c.name {
                "FS-OPTIONS" => "FS_OPTIONS",
                "VFS-OPTIONS" => "VFS_OPTIONS",
                "MAJ:MIN" => "MAJ_MIN",
                "USE%" => "USE_PCT",
                "INO.TOTAL" => "INO_TOTAL",
                "INO.USED" => "INO_USED",
                "INO.AVAIL" => "INO_AVAIL",
                "INO.USE%" => "INO_USE_PCT",
                name => name,
            };
        }
    }
    let table = Table {
        name: "filesystems",
        columns: chosen,
        rows: cells,
        tree: column.map(|column| Tree {
            column,
            parents: parents(&mounts, &rows),
            ascii: given.has("ascii") || bu_table::ascii_only(),
        }),
    };
    table
        .print(out, format, !given.has("noheadings"))
        .map_err(failure)?;
    Ok(true)
}

fn chosen(given: &Given) -> Result<Vec<Column>, Failure> {
    const DF: &str = "SOURCE,FSTYPE,SIZE,USED,AVAIL,USE%,TARGET";
    const DFI: &str = "SOURCE,FSTYPE,INO.TOTAL,INO.USED,INO.AVAIL,INO.USE%,TARGET";
    let usual = match () {
        () if given.has("df") => DF,
        () if given.has("dfi") => DFI,
        () => "TARGET,SOURCE,FSTYPE,OPTIONS",
    };
    if given.has("output-all") {
        return Ok(columns::COLUMNS.iter().map(|(c, _)| *c).collect());
    }
    let list =
        |text: &[u8]| bu_table::list(text, columns::find).map_err(|e| e.map(String::into_bytes));
    let Some(text) = given.value("output") else {
        return list(usual.as_bytes());
    };
    match text.as_bytes().strip_prefix(b"+") {
        Some(more) => Ok([list(usual.as_bytes())?, list(more)?].concat()),
        None => list(text.as_bytes()),
    }
}

fn list_columns(out: &mut dyn Write, format: Format) -> io::Result<()> {
    let rows = columns::COLUMNS.iter().map(|(column, what)| {
        let kind = match column.name {
            "SIZE" | "USED" | "AVAIL" => "<string|number>",
            _ if column.kind == bu_table::Kind::Number => "<integer>",
            _ => "<string>",
        };
        [column.name, kind, what].map(|cell| cell.into()).to_vec()
    });
    let holder = Column {
        right: true,
        ..Column::text("HOLDER")
    };
    Table {
        name: "findmnt-columns",
        columns: vec![holder, Column::text("TYPE"), Column::text("DESCRIPTION")],
        rows: rows.collect(),
        tree: None,
    }
    .print(out, format, false)
}

fn read(given: &Given) -> Result<Vec<Mount>, Failure> {
    let cannot = |file: &OsStr, e: io::Error| {
        let reason = bu_diag::file_error(&e);
        Some([b"can't read ", file.as_bytes(), b": ", reason.as_bytes()].concat())
    };
    if let Some(id) = given.number("task", "task ID")? {
        let file = OsString::from(format!("/proc/{id}/mountinfo"));
        return bu_mount::read(&file, true).map_err(|e| cannot(&file, e));
    }
    let fstab = given.has("fstab");
    let files = given.0.options.iter().filter(|o| o.name == "tab-file");
    let mut files: Vec<_> = files.filter_map(|o| o.value).collect();
    if files.is_empty() {
        if !fstab {
            return bu_mount::mounts().map_err(failure);
        }
        files.push(OsStr::new("/etc/fstab"));
    }
    let mut mounts = Vec::new();
    for file in files {
        let kernel = !fstab && is_kernel_table(file).map_err(|e| cannot(file, e))?;
        let mut ignored = |line: usize| {
            let what = format!(": parse error at line {line} -- ignored\n");
            let line = [b"findmnt: ", file.as_bytes(), what.as_bytes()].concat();
            let _ = io::stderr().write_all(&line);
        };
        mounts.extend(
            if kernel {
                bu_mount::read(file, true)
            } else {
                bu_mount::read_fstab_with(file, &mut ignored)
            }
            .map_err(|e| cannot(file, e))?,
        );
    }
    Ok(mounts)
}

/// Whether a file is laid out like /proc/self/mountinfo and not like fstab.
fn is_kernel_table(file: &OsStr) -> io::Result<bool> {
    let mut start = Vec::new();
    std::fs::File::open(file)?
        .take(65536)
        .read_to_end(&mut start)?;
    let line = start
        .split(|&b| b == b'\n')
        .map(<[u8]>::trim_ascii)
        .find(|line| !line.is_empty() && !line.starts_with(b"#"));
    let mut words = line.unwrap_or_default().split(u8::is_ascii_whitespace);
    let digits = |word: Option<&[u8]>| word.is_some_and(|w| w.iter().all(u8::is_ascii_digit));
    Ok(digits(words.next()) && digits(words.next()))
}

/// A source to compare with, in every form that a table may hold it.
struct Source<'a> {
    name: &'a OsStr,
    device: Option<PathBuf>,
    number: Option<(u64, u64)>,
}

struct Finder<'a> {
    given: &'a Given<'a>,
    mounts: &'a [Mount],
    /// The mount point of -T.
    holder: Option<OsString>,
    missing: bool,
    id: Option<u64>,
    shadowed: HashSet<usize>,
    last: HashMap<&'a OsStr, usize>,
}

impl<'a> Finder<'a> {
    fn new(given: &'a Given<'a>, mounts: &'a [Mount]) -> Result<Self, Failure> {
        let mut finder = Self {
            given,
            mounts,
            holder: None,
            missing: false,
            id: given.number("id", "id")?,
            shadowed: HashSet::new(),
            last: HashMap::new(),
        };
        if let Some(path) = given.value("target") {
            let full = finder.full(path);
            let holds = |m: &&Mount| match (&full, m.id) {
                (None, _) => false,
                (Some(full), None) if given.has("fstab") || given.has("tab-file") => {
                    full == Path::new(&m.target)
                }
                (Some(full), _) => full.starts_with(&m.target),
            };
            let holder = mounts.iter().filter(holds).max_by_key(|m| m.target.len());
            finder.holder = holder.map(|m| m.target.clone());
            finder.missing = finder.holder.is_none();
        }
        if given.has("shadowed") {
            let ids: HashMap<_, _> = (0..mounts.len())
                .filter_map(|i| Some((mounts[i].id?, i)))
                .collect();
            for m in mounts {
                let below = m.parent.and_then(|id| ids.get(&id));
                if let Some(&i) = below.filter(|&&i| mounts[i].target == m.target) {
                    finder.shadowed.insert(i);
                }
            }
        }
        if given.has("uniq") {
            for (i, m) in mounts.iter().enumerate() {
                finder.last.insert(&m.target, i);
            }
        }
        Ok(finder)
    }

    fn full(&self, path: &OsStr) -> Option<PathBuf> {
        if self.given.has("nocanonicalize") {
            std::path::absolute(path).ok()
        } else {
            std::fs::canonicalize(path).ok()
        }
    }

    fn rows(&mut self, source: Option<&OsStr>, target: Option<&OsStr>) -> Vec<usize> {
        if self.missing {
            return Vec::new();
        }
        let given = self.given;
        let source = source.map(|name| Source {
            name,
            device: match tags::split(name) {
                Some(_) => tags::device(name),
                None if Path::new(name).is_absolute() => self.full(name),
                None => None,
            },
            number: name.to_str().and_then(|name| {
                let (major, minor) = name.split_once(':')?;
                Some((major.parse().ok()?, minor.parse().ok()?))
            }),
        });
        let point = target.map(|path| (Path::new(path), self.full(path)));
        let types = given.value("types");
        let options = given.value("options").map(OsStr::as_bytes);
        let bare = given.has("df") || given.has("dfi");
        let bare = bare && !given.has("all");
        let fits = |i: &usize| {
            let m = &self.mounts[*i];
            types.is_none_or(|types| bu_mount::matches(types, &m.kind))
                && options.is_none_or(|list| options_match(list, m.options.as_bytes()))
                && source.as_ref().is_none_or(|source| source.fits(m))
                && point.as_ref().is_none_or(|(path, full)| {
                    *path == Path::new(&m.target) || full.as_deref() == Some(Path::new(&m.target))
                })
                && self
                    .holder
                    .as_ref()
                    .is_none_or(|holder| *holder == m.target)
                && self.id.is_none_or(|id| m.id == Some(id))
                && (!given.has("real") || !is_pseudo(&m.kind))
                && (!given.has("pseudo") || is_pseudo(&m.kind))
                && (!given.has("shadowed") || self.shadowed.contains(i))
        };
        let invert = given.has("invert");
        (0..self.mounts.len())
            .filter(|i| fits(i) != invert)
            .filter(|&i| {
                let m = &self.mounts[i];
                let last = self.last.get(&*m.target).is_none_or(|&last| last == i);
                last && !(bare && is_pseudo(&m.kind) && m.kind != "tmpfs" && m.kind != "devtmpfs")
            })
            .collect()
    }
}

impl Source<'_> {
    fn fits(&self, m: &Mount) -> bool {
        if m.source == self.name || self.number.is_some_and(|n| m.device == Some(n)) {
            return true;
        }
        let Some(device) = &self.device else {
            return false;
        };
        let name = Path::new(&m.source);
        name == device
            || tags::device(&m.source).is_some_and(|d| d == *device)
            || (name.starts_with("/dev") && name.canonicalize().is_ok_and(|d| d == *device))
    }
}

/// Whether the options have each one in the list. One after "no" must be
/// absent, and one after "+" is taken as it is.
fn options_match(list: &[u8], options: &[u8]) -> bool {
    let has = |wanted: &[u8]| {
        options.split(|&b| b == b',').any(|option| {
            option == wanted
                || (!wanted.contains(&b'=')
                    && option
                        .strip_prefix(wanted)
                        .is_some_and(|v| v.starts_with(b"=")))
        })
    };
    let mut words = list.split(|&b| b == b',').filter(|word| !word.is_empty());
    words.all(
        |word| match (word.strip_prefix(b"+"), word.strip_prefix(b"no")) {
            (Some(word), _) => has(word),
            (_, Some(word)) => !has(word),
            _ => has(word),
        },
    )
}

/// The file systems that keep nothing on a device or a server.
fn is_pseudo(kind: &OsStr) -> bool {
    const KINDS: &str = "anon_inodefs autofs bdev binder binfmt_misc bpf cgroup cgroup2 configfs cpuset \
        debugfs devfs devpts devtmpfs dlmfs dmabuf drm efivarfs fuse fuse.archivemount fuse.dumpfs fuse.encfs \
        fuse.gvfs-fuse-daemon fuse.gvfsd-fuse fuse.lxcfs fuse.portal fuse.rofiles-fuse \
        fuse.vmware-vmblock fuse.xwmfs fusectl hugetlbfs ipathfs mqueue nfsd none nsfs overlay \
        pidfs pipefs proc pstore ramfs resctrl rootfs rpc_pipefs securityfs selinuxfs smackfs sockfs \
        spufs sysfs tmpfs tracefs vboxsf virtiofs";
    KINDS.split_ascii_whitespace().any(|name| kind == name)
}

/// The rows, and everything mounted below them, in the order of the table.
fn with_submounts(mounts: &[Mount], rows: &[usize]) -> Vec<usize> {
    let mut children = HashMap::<u64, Vec<usize>>::new();
    for (i, m) in mounts.iter().enumerate() {
        if let Some(parent) = m.parent {
            children.entry(parent).or_default().push(i);
        }
    }
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for &row in rows {
        let mut stack = vec![row];
        while let Some(i) = stack.pop() {
            if !seen.insert(i) {
                continue;
            }
            found.push(i);
            if let Some(list) = mounts[i].id.and_then(|id| children.get(&id)) {
                stack.extend(list.iter().rev());
            }
        }
    }
    found
}

/// For each row the one it hangs from: the nearest mount above that is shown.
fn parents(mounts: &[Mount], rows: &[usize]) -> Vec<Option<usize>> {
    let ids = rows.iter().enumerate();
    let ids: HashMap<_, _> = ids
        .filter_map(|(at, &row)| Some((mounts[row].id?, at)))
        .collect();
    let above: HashMap<_, _> = mounts
        .iter()
        .filter_map(|m| Some((m.id?, m.parent?)))
        .collect();
    let parent = |&row: &usize| {
        let mut id = mounts[row].parent?;
        // Bound the walk on cyclic mountinfo input.
        for _ in 0..mounts.len() {
            if let Some(&at) = ids.get(&id) {
                return Some(at);
            }
            id = *above.get(&id)?;
        }
        None
    };
    rows.iter().map(parent).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_lists() {
        let options = b"rw,nosuid,size=1024k";
        for (list, fits) in [
            (&b"rw"[..], true),
            (b"nosuid", true),
            (b"+nosuid", true),
            (b"nonosuid", false),
            (b"size", true),
            (b"size=1024k", true),
            (b"size=1", false),
            (b"nosize", false),
            (b"rw,ro", false),
            (b"", true),
        ] {
            let name = String::from_utf8_lossy(list);
            assert_eq!(options_match(list, options), fits, "{name}");
        }
    }

    #[test]
    fn a_cycle_of_parents_ends() {
        let text = b"1 2 0:1 / /a rw - x x rw\n2 1 0:2 / /b rw - x x rw\n";
        let mounts = bu_mount::parse(text, true).unwrap();
        assert_eq!(with_submounts(&mounts, &[0]), [0, 1]);
        assert_eq!(parents(&mounts, &[0]), [Some(0)]);
    }

    #[test]
    fn help_lists_every_option() {
        assert_eq!(bu_opt::unlisted(OPTIONS, HELP), Vec::<String>::new());
    }
}
