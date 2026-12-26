//! pmap(1) formats and exit statuses. Addresses and offsets are hexadecimal
//! per proc_pid_maps(5). Memory figures use proc_pid_smaps(5) KiB units.
#![forbid(unsafe_code)]
use bu_bytes::{Charset, Unit};
use bu_opt::{Arg, Spec};
use bu_proc::{Mapping, Proc};
use std::{
    ffi::OsString,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
};

mod config;
use config::Config;

const OPTIONS: &[Spec] = &[
    Spec::new("extended", Some('x'), Arg::Flag),
    Spec::short_only("more", 'X'),
    Spec::new("device", Some('d'), Arg::Flag),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("show-path", Some('p'), Arg::Flag),
    Spec::new("use-kernel-name", Some('k'), Arg::Flag),
    Spec::new("range", Some('A'), Arg::Required),
    Spec::new("read-rc", Some('c'), Arg::Flag),
    Spec::new("read-rc-from", Some('C'), Arg::Required),
    Spec::new("create-rc", Some('n'), Arg::Flag),
    Spec::new("create-rc-to", Some('N'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: pmap [-x | -d | -X | -XX | -c | -C FILE] [-kpq] [-A LOW[,HIGH]] PID...
       pmap -n | -N FILE
List the memory mappings of each process.

  -x, --extended            resident and dirty memory of each mapping
  -d, --device              offset and device of each mapping
  -X                        counters of each mapping
  -XX                       everything that the kernel tells
  -c, --read-rc             the fields that ~/.pmaprc names
  -C, --read-rc-from=FILE   the fields that FILE names
  -n, --create-rc           write a ~/.pmaprc to edit
  -N, --create-rc-to=FILE   write such a FILE
  -q, --quiet               no headings and totals
  -p, --show-path           the whole path of each file
  -k, --use-kernel-name     names such as [heap], not [ anon ]
  -A, --range=LOW[,HIGH]    only the mappings in a range of addresses
  -h, --help                show this help
  -V, --version             show the version
";

#[derive(Default, PartialEq, Clone)]
enum Mode {
    #[default]
    Basic,
    Device,
    Extended,
    Detail,
    All,
    Chosen(Config),
}
#[derive(Default)]
struct Options {
    mode: Mode,
    quiet: bool,
    path: bool,
    kernel: bool,
    low: u64,
    high: Option<u64>,
}
/// Text without what would move the cursor of a terminal. In the line of a command, a space
/// stands for a newline.
fn shown(text: &[u8], is_command: bool) -> Vec<u8> {
    if text.iter().all(|b| matches!(b, b' '..=b'~')) {
        return text.to_vec();
    }
    let charset = Charset::of_locale();
    let mut out = Vec::with_capacity(text.len());
    for (at, unit) in charset.unit_indices(text) {
        let own = &text[at..at + unit.width()];
        match unit {
            Unit::Scalar('\n') if is_command => out.push(b' '),
            Unit::Scalar(c) if is_command && charset == Charset::Bytes && c.is_ascii_control() => {
                out.push(b'.')
            }
            Unit::Scalar(c) if bu_locale::wcwidth(c) >= 0 && c != '\0' => out.extend(own),
            _ => out.resize(out.len() + own.len(), b'?'),
        }
    }
    out
}
fn address(s: &[u8]) -> Option<u64> {
    std::str::from_utf8(s.strip_prefix(b"0x").unwrap_or(s))
        .ok()
        .and_then(|s| u64::from_str_radix(s, 16).ok())
}
impl Options {
    fn range(&mut self, s: &[u8]) -> io::Result<()> {
        // The Linux reference quotes the whole -A argument.
        let unparsed = || {
            let value = bu_diag::option_value(std::os::unix::ffi::OsStrExt::from_bytes(s));
            io::Error::other(format!("failed to parse argument: '{value}'"))
        };
        let mut nums = s.splitn(2, |&b| b == b',');
        let low = nums.next().unwrap_or_default();
        self.low = if low.is_empty() {
            0
        } else {
            address(low).ok_or_else(unparsed)?
        };
        self.high = match nums.next() {
            None => Some(self.low),
            Some(b"") => None,
            Some(high) => Some(address(high).ok_or_else(unparsed)?),
        };
        Ok(())
    }
    fn name(&self, m: &Mapping) -> Vec<u8> {
        match m.path.as_slice() {
            b"" => b"  [ anon ]".to_vec(),
            b"[stack]" => b"  [ stack ]".to_vec(),
            v if v.starts_with(b"[") && !self.kernel => b"  [ anon ]".to_vec(),
            v if v.starts_with(b"/SYSV") => format!("  [ shmid={:#x} ]", m.inode).into_bytes(),
            v => self.file(v),
        }
    }
    fn file(&self, path: &[u8]) -> Vec<u8> {
        let last = path.rsplit(|&b| b == b'/').next();
        shown(last.filter(|_| !self.path).unwrap_or(path), false)
    }
    fn display(&self, p: &Proc, pid: u32, out: &mut dyn Write) -> io::Result<()> {
        let cmd = match p.cmdline(pid) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(e),
            cmd => cmd.unwrap_or_default().join(&b' '),
        };
        let cmd = match cmd.is_empty() {
            true => p.stat(pid).map(|stat| stat.comm).unwrap_or_default(),
            false => cmd,
        };
        let head = [format!("{pid}:   ").as_bytes(), &shown(&cmd, true), b"\n"].concat();
        // What an error says comes after the line of its process.
        let mut columns = Vec::new();
        let maps = self.maps(p, pid, &mut columns);
        if !matches!(&maps, Err(e) if e.kind() == io::ErrorKind::NotFound) {
            out.write_all(&head)?;
        }
        self.table(&maps?, columns, out)
    }

    fn maps(&self, p: &Proc, pid: u32, columns: &mut Vec<Vec<u8>>) -> io::Result<Vec<Mapping>> {
        let mut maps = match self.mode {
            Mode::Basic | Mode::Device => p.maps(pid)?,
            // macOS exposes regions without smaps counters. Detailed
            // output can still show all available mapping fields.
            _ if p.native() => {
                p.stat(pid)?;
                p.maps(pid)?
            }
            Mode::Extended => p.smaps(pid)?,
            _ => p.smaps_columns(pid, columns)?,
        };
        maps.retain(|m| m.end > self.low && self.high.is_none_or(|h| m.start <= h));
        if p.native() && self.mode == Mode::Extended && !maps.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "per-region resident and dirty counts are unavailable",
            ));
        }
        Ok(maps)
    }

    fn table(
        &self,
        maps: &[Mapping],
        columns: Vec<Vec<u8>>,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        if matches!(self.mode, Mode::Detail | Mode::All | Mode::Chosen(_)) {
            return self.detail(maps, columns, out);
        }
        if !self.quiet {
            match self.mode {
                Mode::Extended => writeln!(
                    out,
                    "Address           Kbytes     RSS   Dirty Mode  Mapping"
                )?,
                Mode::Device => writeln!(
                    out,
                    "Address           Kbytes Mode  Offset           Device    Mapping"
                )?,
                _ => (),
            }
        }
        let (mut size, mut rss, mut dirty, mut writable, mut shared) =
            (0u128, 0u128, 0u128, 0u128, 0u128);
        for m in maps {
            let kb = u128::from(m.end.saturating_sub(m.start)) / 1024;
            size += kb;
            let mut mode = m.permissions.clone();
            if mode.last() == Some(&b's') {
                shared += kb
            } else {
                if mode.get(1) == Some(&b'w') {
                    writable += kb
                }
                if mode.last() == Some(&b'p') {
                    mode.pop();
                    mode.push(b'-')
                }
            }
            mode.push(b'-');
            let mode = std::str::from_utf8(&mode).map_err(io::Error::other)?;
            let (major, minor) = m.device;
            write!(out, "{:016x} ", m.start)?;
            match self.mode {
                Mode::Basic => write!(out, "{kb:6}K {mode} ")?,
                Mode::Device => write!(
                    out,
                    "{kb:7} {mode} {:016x} {major:03x}:{minor:05x} ",
                    m.offset
                )?,
                Mode::Extended => {
                    let r = metric(m, b"Rss");
                    let d = metric(m, b"Shared_Dirty") + metric(m, b"Private_Dirty");
                    rss += r;
                    dirty += d;
                    write!(out, "{kb:7} {r:7} {d:7} {mode} ")?
                }
                Mode::Detail | Mode::All | Mode::Chosen(_) => unreachable!(),
            }
            out.write_all(&self.name(m))?;
            writeln!(out)?;
        }
        if !self.quiet {
            match self.mode {
                Mode::Basic => writeln!(out, " total {size:16}K")?,
                Mode::Device => writeln!(
                    out,
                    "mapped: {size}K    writeable/private: {writable}K    shared: {shared}K"
                )?,
                Mode::Extended => {
                    // procps 4.0.4 in the pinned image ends this line with a space.
                    writeln!(out, "---------------- ------- ------- ------- ")?;
                    writeln!(out, "total kB         {size:7} {rss:7} {dirty:7}")?
                }
                _ => unreachable!(),
            }
        }
        Ok(())
    }

    fn detail(&self, maps: &[Mapping], keys: Vec<Vec<u8>>, out: &mut dyn Write) -> io::Result<()> {
        let is_shown = |name: &[u8]| match &self.mode {
            Mode::Chosen(config) => config.has(name),
            Mode::All => true,
            _ => !DETAIL_LACKS.contains(&name),
        };
        let mut columns: Vec<Column> = Vec::new();
        type Cell = fn(&Mapping) -> String;
        let first: [(&str, Cell); 5] = [
            ("Address", |m| format!("{:08x}", m.start)),
            ("Perm", |m| {
                String::from_utf8_lossy(&m.permissions).into_owned()
            }),
            ("Offset", |m| format!("{:08x}", m.offset)),
            ("Device", |m| {
                format!("{:02x}:{:02x}", m.device.0, m.device.1)
            }),
            ("Inode", |m| m.inode.to_string()),
        ];
        for (name, cell) in first {
            if name == "Address" || is_shown(name.as_bytes()) {
                let cells = maps.iter().map(cell).collect();
                columns.push(Column::new(name.to_owned(), cells, None));
            }
        }
        for key in keys.iter().filter(|key| is_shown(key)) {
            let cells = maps.iter().map(|m| {
                let value = m.details.get(key).map_or(&b"-"[..], Vec::as_slice);
                let value = value.strip_suffix(b" kB").unwrap_or(value);
                String::from_utf8_lossy(value).into_owned()
            });
            let total = maps.iter().map(|m| metric(m, key)).sum::<u128>();
            let total = (key != b"VmFlags").then(|| total.to_string());
            columns.push(Column::new(
                String::from_utf8_lossy(key).into_owned(),
                cells.collect(),
                total,
            ));
        }
        for column in &mut columns {
            let cells = column.cells.iter().map(String::len).max();
            let heads = [&column.name, column.total.as_ref().unwrap_or(&column.name)];
            let heads = heads.map(String::len).into_iter().max();
            column.width = cells.max(heads.filter(|_| !self.quiet)).unwrap_or(0);
        }
        let has_names = is_shown(b"Mapping");
        if !self.quiet {
            let name = if has_names { "Mapping" } else { "" };
            writeln!(out, "{}{name}", line(&columns, &|c| c.name.clone()))?;
        }
        for (at, m) in maps.iter().enumerate() {
            let row = line(&columns, &|c| c.cells[at].clone());
            if has_names {
                out.write_all(row.as_bytes())?;
                out.write_all(&match m.path.starts_with(b"[") {
                    true => shown(&m.path, false),
                    false => self.file(&m.path),
                })?;
            } else {
                out.write_all(row.trim_end().as_bytes())?;
            }
            writeln!(out)?;
        }
        if !self.quiet && columns.iter().any(|c| c.total.is_some()) {
            // The flags are the last field, and have no place below them.
            columns.retain(|c| c.name != "VmFlags");
            let total = |c: &Column| c.total.clone().unwrap_or_default();
            writeln!(
                out,
                "{}",
                line(&columns, &|c| "=".repeat(total(c).len().min(1) * c.width))
            )?;
            writeln!(out, "{}KB ", line(&columns, &total))?;
        }
        Ok(())
    }
}

fn line(columns: &[Column], cell: &dyn Fn(&Column) -> String) -> String {
    let cells = columns.iter();
    cells
        .map(|c| format!("{:>1$} ", cell(c), c.width))
        .collect()
}

/// What -XX has more than -X.
const DETAIL_LACKS: &[&[u8]] = &[
    b"KernelPageSize",
    b"MMUPageSize",
    b"Shared_Clean",
    b"Shared_Dirty",
    b"Private_Clean",
    b"Private_Dirty",
    b"AnonHugePages",
    b"VmFlags",
];

/// A field of -X, -XX, or a configuration file.
struct Column {
    name: String,
    cells: Vec<String>,
    /// For a field that is a number.
    total: Option<String>,
    width: usize,
}
impl Column {
    fn new(name: String, cells: Vec<String>, total: Option<String>) -> Self {
        Self {
            name,
            cells,
            total,
            width: 0,
        }
    }
}
fn metric(m: &Mapping, key: &[u8]) -> u128 {
    m.details
        .get(key)
        .and_then(|v| v.split(u8::is_ascii_whitespace).next())
        .and_then(|s| std::str::from_utf8(s).ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0)
        .into()
}

/// Which problem ends the command, and whether that is in how it was called.
enum Failure {
    Usage(OsString),
    Other(io::Error),
}
impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Other(error)
    }
}

fn run(
    p: &Proc,
    args: &[OsString],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<u8, Failure> {
    let usage = |text: &str| Failure::Usage(text.into());
    let parsed = bu_opt::getopt_native(OPTIONS, args).map_err(Failure::Usage)?;
    let mut o = Options::default();
    let mut forms = Vec::new();
    for option in &parsed.options {
        match option.name {
            "help" => {
                bu_diag::stdout(|out| write!(out, "{HELP}"))?;
                return Ok(0);
            }
            "version" => {
                let version = bu_diag::version_line("pmap", env!("CARGO_PKG_VERSION"));
                bu_diag::stdout(|out| writeln!(out, "{version}"))?;
                return Ok(0);
            }
            "quiet" => o.quiet = true,
            "show-path" => o.path = true,
            "use-kernel-name" => o.kernel = true,
            "range" => o.range(option.value.unwrap_or_default().as_bytes())?,
            _ => {
                if forms.iter().any(|&(name, _)| name != option.name) {
                    let text = "options -c, -C, -d, -n, -N, -x, and -X exclude each other";
                    return Err(io::Error::other(text).into());
                }
                forms.push((option.name, option.value));
            }
        }
    }
    o.mode = match forms.last() {
        None => Mode::Basic,
        Some(("extended", _)) => Mode::Extended,
        Some(("device", _)) => Mode::Device,
        Some(("more", _)) if forms.len() > 1 => Mode::All,
        Some(("more", _)) => Mode::Detail,
        Some((name, file)) => {
            if name.starts_with("create") {
                if !parsed.operands.is_empty() {
                    return Err(usage("a process ID cannot be given with -n or -N"));
                }
                let name = config::create(*file)?;
                writeln!(err, "pmap: wrote {name}, which can be edited now")?;
                return Ok(0);
            }
            let (config, problem) = config::read(*file)?;
            if let Some(problem) = problem {
                writeln!(err, "pmap: {problem}")?;
            }
            o.path |= config.path;
            Mode::Chosen(config)
        }
    };
    if parsed.operands.is_empty() {
        return Err(usage("expected a process ID"));
    }
    let mut ids = Vec::new();
    for word in &parsed.operands {
        let id = word.as_bytes();
        let id = std::str::from_utf8(id.strip_prefix(b"/proc/").unwrap_or(id)).ok();
        let id = id
            .and_then(|id| id.parse::<u32>().ok())
            .filter(|&id| id > 0);
        ids.push(id.ok_or_else(|| {
            usage(&format!(
                "invalid process ID: {}",
                bu_diag::option_value(word)
            ))
        })?);
    }
    let mut status = 0;
    for pid in ids {
        match o.display(p, pid, out) {
            Ok(()) => (),
            // A process that ended has no maps left.
            Err(e) if e.kind() == io::ErrorKind::NotFound => status |= 42,
            Err(e) if bu_diag::is_write_error(&e) => return Err(e.into()),
            Err(e) => {
                out.flush()?;
                writeln!(err, "pmap: {pid}: {}", bu_diag::file_error(&e))?;
                status |= 1;
            }
        }
    }
    Ok(status)
}
pub fn main(argv: impl Iterator<Item = OsString>) -> std::process::ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    let diag = bu_diag::Diagnostics("pmap");
    let mut usage = None;
    let mut status = 0;
    let done = bu_diag::stdout(|out| {
        match run(&Proc::new("/"), &args, out, &mut bu_sys::messages()) {
            Ok(result) => status = result,
            Err(Failure::Usage(text)) => usage = Some(text),
            Err(Failure::Other(e)) => return Err(e),
        }
        Ok(())
    });
    match usage {
        Some(text) => diag.usage_os(&text, 1),
        None => diag.finish(done, status),
    }
}
#[cfg(test)]
mod tests;
