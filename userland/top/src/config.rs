//! top(1) §6: where the settings are, and their file, which has the form that the
//! reference writes, so that either program reads what the other wrote.
use super::{
    columns::FIELDS, delay, number, parse_with, window::Style, Options, Predicate, Window,
};
use bu_sys::accounts::{self, session};
use std::{
    collections::BTreeSet,
    env,
    ffi::OsString,
    fs,
    io::{self, Write as _},
    os::unix::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

const TITLE: &str = "top's Config File (Linux processes with windows)";
const BEGIN: &str = "begin: saved other filter data -------------------";
const END: &str = "end  : saved other filter data -------------------";
/// A field is this and its number, twice, and 1 more if it is shown.
const FIRST: usize = 37;
/// The codes of a window, some of which are for no field.
const CODES: usize = 100;

// Each is a bit of winflags.
const FOREST: u32 = 0x2;
const DESCENDING: u32 = 0x4;
const NO_BOLD: u32 = 0x8;
const VISIBLE: u32 = 0x10;
const IDLE: u32 = 0x20;
const CUMULATIVE: u32 = 0x40;
const ARGS: u32 = 0x80;
const MARK_RUNNING: u32 = 0x100;
const MARK_SORT: u32 = 0x200;
const EMPHASIS: u32 = 0x400;
const COLOR: u32 = 0x800;
const MEMORY: u32 = 0x1000;
const CPU: u32 = 0x2000;
const LOAD: u32 = 0x4000;
const ONE_CPU: u32 = 0x8000;
const NUMBERS_RIGHT: u32 = 0x20000;
const TEXT_RIGHT: u32 = 0x40000;
const COORDINATES: u32 = 0x80000;
const NODES: u32 = 0x40_0000;

/// The file of a user: the older place if there is one, and else the newer.
fn personal() -> Option<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    // Without an absolute HOME, the home that the account names.
    let account = || {
        let user = accounts::user_by_id(session::real_uid())?;
        Some(PathBuf::from(OsString::from_vec(user.home)))
    };
    let home = absolute("HOME").or_else(account);
    let old = home.as_ref().map(|p| p.join(".toprc"));
    old.filter(|p| p.is_file()).or_else(|| {
        let config = absolute("XDG_CONFIG_HOME").or_else(|| Some(home?.join(".config")))?;
        Some(config.join("procps/toprc"))
    })
}

impl Options {
    pub(super) fn defaults() -> Self {
        Self {
            windows: std::array::from_fn(Window::new),
            summary_scale: 1,
            delay: Duration::from_secs(3),
            ..Self::default()
        }
    }

    pub fn startup(args: &[&[u8]], privileged: bool) -> Result<Self, Vec<u8>> {
        Self::load(args, personal(), Path::new("/etc"), privileged)
    }
    pub(super) fn load(
        args: &[&[u8]],
        personal: Option<PathBuf>,
        etc: &Path,
        privileged: bool,
    ) -> Result<Self, Vec<u8>> {
        let mut o = Self::defaults();
        if !matches!(args, [b"-A" | b"--apply-defaults"]) {
            let default = etc.join("topdefaultrc");
            for source in personal.iter().chain([&default]) {
                if let Ok(bytes) = fs::read(source) {
                    o = Self::decode(&bytes).map_err(|what| {
                        let (what, end) = (what.as_bytes(), b"'".as_slice());
                        [what, source.as_os_str().as_encoded_bytes(), end].concat()
                    })?;
                    break;
                }
            }
        }
        o.path = personal;
        if !privileged {
            if let Ok(raw) = fs::read(etc.join("toprc")) {
                // top(1) §6d permits trailing comments on both lines.
                let mut lines = raw.split(|&b| b == b'\n').map(|line| {
                    line.split(|&b| b == b'#')
                        .next()
                        .unwrap_or(line)
                        .trim_ascii()
                });
                if lines.next() == Some(b"s") {
                    o.secure = true;
                    if let Some(d) = lines.next().and_then(|v| delay(v).ok()) {
                        o.delay = d;
                    }
                }
            }
        }
        parse_with(args, o)
    }

    /// Write the settings, and return where they are.
    pub fn save(&self, root: bool) -> io::Result<&Path> {
        let path = self.path.as_deref().ok_or(io::ErrorKind::NotFound)?;
        // The file that a link leads to is the one to replace, also if there is none yet.
        // As many links in a row as Linux follows, path_resolution(7).
        let mut real = path.to_path_buf();
        for _ in 0..40 {
            let Ok(to) = fs::read_link(&real) else { break };
            // Root may have another user's HOME, whose link could name any file.
            if root && fs::symlink_metadata(&real)?.uid() != 0 {
                return Err(io::Error::other("The link belongs to another user"));
            }
            real = real.parent().unwrap_or(Path::new("")).join(to);
        }
        // A device such as /dev/null stays.
        match fs::metadata(&real) {
            Ok(old) if !old.is_file() => return Err(io::Error::other("Not a regular file")),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => (),
        }
        let dir = real.parent().ok_or(io::ErrorKind::NotFound)?;
        fs::create_dir_all(dir)?;
        let temp = dir.join(format!(".toprc.{}", std::process::id()));
        // open(2): replace the old settings only after a complete write.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&temp)?;
        let written = file
            .write_all(&self.encode())
            .and_then(|_| match fs::metadata(&real) {
                Ok(old) => file.set_permissions(old.permissions()),
                Err(_) => Ok(()),
            })
            .and_then(|_| fs::rename(&temp, &real));
        if let Err(e) = written {
            let _ = fs::remove_file(temp);
            return Err(e);
        }
        Ok(path)
    }

    fn encode(&self) -> Vec<u8> {
        let seconds = self.delay.as_secs_f64();
        let delay = if self.delay.subsec_nanos() == 0 {
            format!("{seconds:.1}")
        } else {
            format!("{seconds:.3}")
        };
        let mut out = format!(
            "{TITLE}\nId:k, Mode_altscr={}, Mode_irixps={}, Delay_time={delay}, Curwin={}\n",
            u8::from(self.alternate),
            u8::from(!self.solaris),
            self.current
        )
        .into_bytes();
        for w in &self.windows {
            w.encode(&mut out);
        }
        out.extend(
            format!(
                "Fixed_widest={}, Summ_mscale={}, Task_mscale={}, Zero_suppress={}, Tics_scaled={}\n",
                self.extra_width,
                self.summary_scale,
                self.task_scale,
                u8::from(self.suppress_zero),
                self.task_time
            )
            .bytes(),
        );
        if self.windows.iter().any(|w| !w.predicates.is_empty()) {
            out.extend(format!("\n{BEGIN}\n").bytes());
            for (i, w) in self.windows.iter().enumerate() {
                if w.predicates.is_empty() {
                    continue;
                }
                let count = w.predicates.len();
                out.extend(format!("window #{i}, osel_tot={count}\n").bytes());
                // The newest is first.
                for p in w.predicates.iter().rev() {
                    let kind = if p.exact { b'O' } else { b'o' };
                    out.extend(format!("\ttype={kind},\tfilter=").bytes());
                    out.extend(&p.raw);
                    out.push(b'\n');
                }
            }
            out.extend(format!("{END}\n").bytes());
        }
        if !self.entries.is_empty() {
            out.push(b'\n');
        }
        for entry in &self.entries {
            out.extend(entry);
            out.push(b'\n');
        }
        out
    }

    /// The settings in a file, or what is wrong with it, before its name.
    fn decode(raw: &[u8]) -> Result<Self, String> {
        let other = || "incompatible rcfile, you should delete '".to_owned();
        let mut o = Self::defaults();
        let mut lines = raw.split(|&b| b == b'\n').peekable();
        lines.next();
        let line = lines.next().ok_or_else(other)?;
        o.global(line).ok_or_else(other)?;
        for (i, w) in o.windows.iter_mut().enumerate() {
            w.decode(&mut lines)
                .ok_or_else(|| format!("window entry #{} corrupt, please delete '", i + 1))?;
        }
        lines
            .next()
            .and_then(|line| {
                let number = |name| value::<i32>(line, name);
                o.extra_width = number("Fixed_widest").filter(|n| (-1..=512).contains(n))?;
                let level = |name, most| {
                    number(name)
                        .and_then(|n| usize::try_from(n).ok())
                        .filter(|n| *n <= most)
                };
                o.summary_scale = level("Summ_mscale", 5)?;
                o.task_scale = level("Task_mscale", 4)?;
                o.suppress_zero = level("Zero_suppress", 1)? == 1;
                o.task_time = level("Tics_scaled", 4)?;
                Some(())
            })
            .ok_or_else(other)?;
        let mut window = None;
        let mut filters = false;
        for line in lines {
            if line == BEGIN.as_bytes() {
                filters = true;
            } else if line == END.as_bytes() {
                filters = false;
            } else if !filters {
                // Lines for `Y` are written by hand. All are kept for the next W.
                if !(line.is_empty() && o.entries.is_empty()) {
                    o.entries.push(line.to_vec());
                }
            } else if let Some(rest) = line.strip_prefix(b"window #") {
                window = rest
                    .split(|&b| b == b',')
                    .next()
                    .and_then(number::<usize>)
                    .filter(|&i| i < 4);
            } else {
                // One that names a field of another version is dropped.
                let kind = value::<u8>(line, "type");
                let at = line.windows(7).position(|s| s == b"filter=");
                if let (Some(i), Some(at)) = (window, at) {
                    if let Ok(p) = Predicate::parse(&line[at + 7..], kind == Some(b'O')) {
                        o.windows[i].predicates.insert(0, p);
                    }
                }
            }
        }
        // What follows the last end of a line is not a line.
        if o.entries.last().is_some_and(Vec::is_empty) {
            o.entries.pop();
        }
        Ok(o)
    }
    fn global(&mut self, line: &[u8]) -> Option<()> {
        line.starts_with(b"Id:k,").then_some(())?;
        self.alternate = value::<u8>(line, "Mode_altscr")? != 0;
        self.solaris = value::<u8>(line, "Mode_irixps")? == 0;
        self.delay = delay(text(line, "Delay_time")?).ok()?;
        self.current = value(line, "Curwin").filter(|n| *n < 4)?;
        Some(())
    }
}

/// What follows "name=" up to a comma or a blank.
fn text<'a>(line: &'a [u8], name: &str) -> Option<&'a [u8]> {
    line.split(|b| b", \t".contains(b))
        .find_map(|word| word.strip_prefix(name.as_bytes())?.strip_prefix(b"="))
}
fn value<T: std::str::FromStr>(line: &[u8], name: &str) -> Option<T> {
    number(text(line, name)?)
}

const STYLES: [Style; 3] = [Style::Text, Style::Bars, Style::Blocks];

impl Window {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend(&self.name);
        out.extend(b"\tfieldscur=");
        let shown = self
            .fields
            .iter()
            .map(|&(field, shown)| 2 * (FIRST + field) + usize::from(shown));
        let spare = (FIELDS.len()..CODES).map(|i| 2 * (FIRST + i));
        for (i, code) in shown.chain(spare).enumerate() {
            if i > 0 && i % 20 == 0 {
                out.extend(b"\n\t\t  ");
            }
            out.extend(format!("{code:4} ").bytes());
        }
        let flags = [
            (self.forest, FOREST),
            (!self.ascending, DESCENDING),
            (self.no_bold, NO_BOLD),
            (!self.off, VISIBLE),
            (!self.active, IDLE),
            (self.cumulative, CUMULATIVE),
            (self.args, ARGS),
            (self.mark_running, MARK_RUNNING),
            (self.mark_sort, MARK_SORT),
            (self.emphasis, EMPHASIS),
            (self.color, COLOR),
            (!self.hide_memory, MEMORY),
            (!self.hide_cpu, CPU),
            (!self.hide_load, LOAD),
            (!self.cores, ONE_CPU),
            (!self.numeric_left, NUMBERS_RIGHT),
            (self.text_right, TEXT_RIGHT),
            (self.coordinates, COORDINATES),
            (self.nodes, NODES),
        ];
        let flags: u32 = flags.iter().filter(|f| f.0).map(|f| f.1).sum();
        let style = |now| STYLES.iter().position(|s| *s == now).unwrap_or(0);
        let [summary, message, head, task] = self.colors;
        out.extend(
            format!(
                "\n\twinflags={flags}, sortindx={}, maxtasks={}, graph_cpus={}, graph_mems={}, \
                 double_up={}, combine_cpus={}, core_types={}\n\
                 \tsummclr={summary}, msgsclr={message}, headclr={head}, taskclr={task}\n",
                self.order,
                self.limit,
                style(self.cpu_style),
                style(self.memory_style),
                self.adjacent - 1,
                if self.combine == 1 { 0 } else { self.combine },
                self.kinds
            )
            .bytes(),
        );
    }
    fn decode<'a>(&mut self, lines: &mut impl Iterator<Item = &'a [u8]>) -> Option<()> {
        let line = lines.next()?;
        let tab = line.iter().position(|&b| b == b'\t')?;
        self.name = super::line::cells(&line[..tab], 3).0;
        let mut codes = line[tab + 1..].strip_prefix(b"fieldscur=")?.to_vec();
        // The codes go on until the line of the flags.
        let line = loop {
            let line = lines.next()?;
            if line.trim_ascii_start().starts_with(b"winflags=") {
                break line;
            }
            codes.push(b' ');
            codes.extend(line);
        };
        self.fields.clear();
        let mut seen = BTreeSet::new();
        for code in codes
            .split(u8::is_ascii_whitespace)
            .filter(|s| !s.is_empty())
        {
            let code = number::<usize>(code)?;
            let (field, shown) = ((code / 2).checked_sub(FIRST)?, code % 2 == 1);
            if field < FIELDS.len() {
                if !seen.insert(field) {
                    return None;
                }
                self.fields.push((field, shown));
            } else if shown || field >= CODES {
                return None;
            }
        }
        if self.fields.len() != FIELDS.len() {
            return None;
        }
        let flags = value::<u32>(line, "winflags")?;
        let set = |bit| flags & bit != 0;
        self.forest = set(FOREST);
        self.ascending = !set(DESCENDING);
        self.no_bold = set(NO_BOLD);
        self.off = !set(VISIBLE);
        self.active = !set(IDLE);
        self.cumulative = set(CUMULATIVE);
        self.args = set(ARGS);
        self.mark_running = set(MARK_RUNNING);
        self.mark_sort = set(MARK_SORT);
        self.emphasis = set(EMPHASIS);
        self.color = set(COLOR);
        self.hide_memory = !set(MEMORY);
        self.hide_cpu = !set(CPU);
        self.hide_load = !set(LOAD);
        self.cores = !set(ONE_CPU);
        self.numeric_left = !set(NUMBERS_RIGHT);
        self.text_right = set(TEXT_RIGHT);
        self.coordinates = set(COORDINATES);
        self.nodes = set(NODES);
        let count = |name| value::<usize>(line, name);
        self.order = count("sortindx").filter(|n| *n < FIELDS.len())?;
        self.limit = count("maxtasks").filter(|n| *n <= i32::MAX as usize)?;
        self.cpu_style = *STYLES.get(count("graph_cpus")?)?;
        self.memory_style = *STYLES.get(count("graph_mems")?)?;
        self.adjacent = count("double_up").filter(|n| *n < 8)? + 1;
        self.combine = match count("combine_cpus")? {
            0 => 1,
            n => Some(n).filter(|n| n.is_power_of_two() && *n <= 16)?,
        };
        self.kinds = value(line, "core_types").filter(|n| *n < 4)?;
        let line = lines.next()?;
        let names = ["summclr", "msgsclr", "headclr", "taskclr"];
        for (color, name) in self.colors.iter_mut().zip(names) {
            *color = value(line, name)?;
        }
        Some(())
    }
}
