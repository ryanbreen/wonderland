//! sa1(8) and sa2(8): the daily files, their reports, and the settings of sysstat(5).
use super::*;
use args::Args;
use std::{fs::OpenOptions, process::Command};

const FILE: &str = "/etc/sysstat/sysstat";
/// What the settings may export for the programs that sa1 and sa2 stand for.
const EXPORTED: [&str; 3] = ["TZ", "S_TIME_DEF_TIME", "S_TIME_FORMAT"];
/// The settings that a file changes, with what they are without it.
const NAMES: [(&str, &str); 9] = [
    ("HISTORY", "7"),
    ("COMPRESSAFTER", "10"),
    ("ZIP", "xz"),
    ("SA_DIR", ""),
    ("UMASK", "0022"),
    ("DELAY_RANGE", "0"),
    ("YESTERDAY", ""),
    ("REPORTS", ""),
    ("REPEAT_HEADER", ""),
];
/// The file is a shell script to the original, which reads it as one, so a value may have a
/// variable or a command in it. A shell reads it here too, and prints the settings with a
/// zero byte after each: those of NAMES, the mode of UMASK, what a program that it starts
/// has of EXPORTED, and the words of SADC_OPTIONS.
const READ: &str = r#"
. "$0" >&2
umask "${UMASK:-0022}" || exit
for name in HISTORY COMPRESSAFTER ZIP SA_DIR UMASK DELAY_RANGE YESTERDAY REPORTS REPEAT_HEADER; do
    eval 'printf "%s\0" "$'$name'"'
done
printf '%s\0' "$(umask)"
/bin/sh -c 'printf "%s\0" "${TZ-}" "${S_TIME_DEF_TIME-}" "${S_TIME_FORMAT-}"'
set -- $SADC_OPTIONS
printf '%s\0' "$@" end
"#;

pub(super) struct Settings {
    /// The folder, where the file names one.
    pub dir: Option<PathBuf>,
    /// After how many days a file goes, and after how many it is compressed.
    pub history: Option<u64>,
    pub compress: Option<u64>,
    pub zip: OsString,
    pub options: Vec<OsString>,
    pub umask: u32,
    pub delay: u64,
    /// Whether sa2 reports the day before.
    pub yesterday: bool,
    pub reports: bool,
    pub header: OsString,
    pub exported: Vec<(&'static str, OsString)>,
}
impl Settings {
    pub fn read(file: &Path) -> Result<Self> {
        // The environment gives these to the original too, or its manual says that it does.
        let own = ["HISTORY", "YESTERDAY", "REPORTS", "REPEAT_HEADER"];
        let first = NAMES.map(|(name, value)| {
            let given = own.contains(&name).then(|| env::var_os(name)).flatten();
            given.unwrap_or_else(|| value.into())
        });
        // A system without the file keeps the counters of the disks, as Debian's file asks.
        let mut words: Vec<OsString> = first.to_vec();
        words.push("0022".into());
        words.extend(EXPORTED.map(|name| env::var_os(name).unwrap_or_default()));
        words.extend(["-S", "DISK"].map(OsString::from));
        if file.try_exists()? {
            // One that cannot be read is an error, and not a system without settings.
            fs::File::open(file)?;
            let mut shell = Command::new("/bin/sh");
            shell.arg("-c").arg(READ).arg(file);
            shell.envs(NAMES.iter().map(|(name, _)| name).zip(&first));
            shell.env("SADC_OPTIONS", "");
            let out = shell.stderr(std::process::Stdio::inherit()).output()?;
            words = out
                .stdout
                .split(|&b| b == 0)
                .map(|word| OsStr::from_bytes(word).to_owned())
                .collect();
            // After the last zero there is nothing.
            words.pop();
            if !out.status.success() || words.pop().is_none_or(|word| word != "end") {
                let text = format!("{}: cannot read the settings", file.display());
                return Err(io::Error::other(text));
            }
        }
        let mut words = words.into_iter();
        let mut next = || words.next().unwrap_or_default();
        let days = |name: &str, value: OsString| {
            let days = parse(value.as_bytes().trim_ascii()).ok();
            if days.is_none() {
                let value = value.to_string_lossy();
                bu_sys::eprintln!("{}: {name}={value}: not a number of days", file.display());
            }
            days
        };
        let history = days("HISTORY", next());
        let compress = days("COMPRESSAFTER", next());
        let zip = next();
        let dir = Some(next()).filter(|dir| !dir.is_empty());
        next();
        let delay = parse(next().as_bytes()).unwrap_or(0);
        let yesterday = next() != "no";
        let reports = next() != "false";
        let header = next();
        let umask = next();
        let umask = umask.to_str().and_then(|n| u32::from_str_radix(n, 8).ok());
        let exported = EXPORTED.map(|name| (name, next())).to_vec();
        Ok(Self {
            dir: dir.map(PathBuf::from),
            history,
            compress,
            zip,
            options: words.collect(),
            umask: umask.ok_or_else(invalid)?,
            delay,
            yesterday,
            reports,
            header,
            exported,
        })
    }
    /// The daily files. SA_DIR of the environment chooses them for sar too, and comes first.
    fn folder(&self) -> PathBuf {
        match &self.dir {
            Some(dir) if env::var_os("SA_DIR").is_none() => dir.clone(),
            _ => history::dir(),
        }
    }
    /// Whether the names of the files have the year and the month. A day alone comes again
    /// after a month.
    fn long(&self) -> bool {
        self.history.is_some_and(|days| days > 28)
    }
    /// Sets what the rest of this program takes from its environment.
    fn enter(&self) {
        bu_sys::replace_umask(self.umask);
        for (name, value) in &self.exported {
            if !value.is_empty() {
                env::set_var(name, value);
            }
        }
        if !self.header.is_empty() {
            env::set_var("S_REPEAT_HEADER", &self.header);
        }
    }
}
/// The arguments of sadc that sa1 stands for, and whether they are for the file of yesterday.
pub(super) fn collector(settings: &Settings, args: Vec<OsString>) -> (Vec<OsString>, bool) {
    let mut words = settings.options.clone();
    // Only one collector at a time writes to a file.
    words.push("-L".into());
    if settings.long() {
        words.push("-D".into());
    }
    let mut args = args.into_iter().peekable();
    let mode = args.next_if(|arg| ["--boot", "--sleep", "--rotate"].iter().any(|m| arg == *m));
    let mode = mode.as_ref().and_then(|mode| mode.to_str()).unwrap_or("");
    if mode == "--sleep" {
        let why = args.collect::<Vec<_>>().join(OsStr::new(" "));
        let text = [b"LINUX SLEEP MODE (", why.as_bytes(), b")"].concat();
        words.extend(["-C", ""].map(OsString::from));
        *words.last_mut().unwrap() = OsStr::from_bytes(&text).to_owned();
        return (words, false);
    }
    if mode == "--rotate" && args.next_if(|arg| arg == "iso").is_some() {
        words.push("-D".into());
    }
    if mode != "--boot" && args.peek().is_none() {
        words.extend(["1", "1"].map(OsString::from));
    }
    words.extend(args);
    (words, mode == "--rotate")
}
pub(super) fn sa1(args: Vec<OsString>, w: &mut impl Write) -> Result<u8> {
    let settings = Settings::read(Path::new(FILE))?;
    settings.enter();
    let (words, yesterday) = collector(&settings, args);
    let o = Args::parse("sadc", words)?;
    history::collect(&o, Some((settings.folder(), yesterday)), w)?;
    Ok(0)
}
pub(super) fn sa2(args: Vec<OsString>) -> Result<u8> {
    // The dates of the reports are in the form of ISO 8601, unless the settings change it.
    env::set_var("S_TIME_FORMAT", "ISO");
    let settings = Settings::read(Path::new(FILE))?;
    settings.enter();
    let o = Args::parse("sa2", args)?;
    if settings.delay > 0 {
        let mut bytes = [0; 8];
        bu_sys::random_bytes(&mut bytes)?;
        let delay = u64::from_le_bytes(bytes) % settings.delay.saturating_add(1);
        std::thread::sleep(std::time::Duration::from_secs(delay));
    }
    let now = seconds()?;
    summarize(&o, &settings, &settings.folder(), now)
}
/// Writes the report of a day, and then compresses and removes the old files.
pub(super) fn summarize(o: &Args, settings: &Settings, dir: &Path, now: u64) -> Result<u8> {
    if o.has(b'f') || o.has(b'o') || !o.operands.is_empty() {
        return Err(io::Error::other("sa2 chooses the files itself"));
    }
    let day = history::local(now, o.days.unwrap_or(settings.yesterday.into()))?;
    let mut found = None;
    for long in [settings.long(), !settings.long()] {
        let path = history::daily(dir, day, long)?;
        if found.is_none() && path.try_exists()? {
            found = Some(path);
        }
    }
    // Without activity on that day there is nothing to do, as for the original.
    let Some(path) = found else {
        return Ok(0);
    };
    let reported = if settings.reports {
        report(o, dir, &path)
    } else {
        Ok(())
    };
    let kept = keep(dir, settings);
    reported.and(kept).map(|_| 0)
}
/// Writes the report of the daily file `path` beside it.
fn report(o: &Args, dir: &Path, path: &Path) -> Result<()> {
    let date = path.file_name().unwrap_or_default().as_bytes();
    let date = date.strip_prefix(b"sa").ok_or_else(invalid)?;
    let report = dir.join(OsStr::from_bytes(&[b"sar", date].concat()));
    let tmp = dir.join(format!(".sar-{}", std::process::id()));
    let mut file = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    let mut out = io::BufWriter::new(&mut file);
    let played = report::playback(o, path, &mut out).and_then(|_| out.flush());
    drop(out);
    // What a damaged file has before the damage is worth a report, but not the one of the
    // whole day that an earlier run wrote.
    let worth = played.is_ok() || !report.try_exists()? && file.metadata()?.len() > 0;
    let ended = if worth {
        fs::rename(&tmp, report)
    } else {
        fs::remove_file(&tmp)
    };
    if ended.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    played.and(ended)
}
/// Whether a file is a daily file or a report, and whether it is compressed.
pub(super) fn old_name(name: &[u8]) -> Option<bool> {
    let name = name.strip_prefix(b"sa")?;
    let name = name.strip_prefix(b"r").unwrap_or(name);
    let digits = name.iter().take_while(|b| b.is_ascii_digit()).count();
    let (_, end) = name
        .split_at_checked(digits)
        .filter(|_| (2..=8).contains(&digits))?;
    let known = [&b".Z"[..], b".gz", b".bz2", b".xz", b".lz", b".lzo"];
    match end {
        b"" => Some(false),
        _ => known.contains(&end).then_some(true),
    }
}
/// Removes what is older than HISTORY, and compresses what is older than COMPRESSAFTER. As
/// with find -mtime, whole days count, and the folders in the folder are part of it.
pub(super) fn keep(dir: &Path, settings: &Settings) -> Result<()> {
    // With one of them unknown, what the other asks for may not be what was meant.
    let (Some(history), Some(compress)) = (settings.history, settings.compress) else {
        return Err(io::Error::other(
            "no old file was compressed or removed: HISTORY or COMPRESSAFTER is wrong",
        ));
    };
    let now = SystemTime::now();
    let mut result = Ok(());
    let mut folders = vec![dir.to_owned()];
    let mut whole = vec![];
    while let Some(folder) = folders.pop() {
        let list = match fs::read_dir(&folder) {
            Ok(list) => list,
            Err(e) => {
                result = result.and(Err(e));
                continue;
            }
        };
        for item in list {
            let item = item?;
            let kind = item.file_type()?;
            if kind.is_dir() {
                folders.push(item.path());
                continue;
            }
            let Some(compressed) = old_name(item.file_name().as_bytes()) else {
                continue;
            };
            // Another run may have taken it away.
            let Ok(about) = item.metadata() else { continue };
            // A time to come is no age.
            let age = now.duration_since(about.modified()?).unwrap_or_default();
            let past = |days: u64| age.as_secs() / 86400 > days;
            if !kind.is_file() {
                continue;
            } else if past(history) {
                result = result.and(fs::remove_file(item.path()));
            } else if !compressed && past(compress) {
                whole.push(item.path());
            }
        }
    }
    whole.sort();
    for files in whole.chunks(500) {
        let mut zip = Command::new(&settings.zip);
        let status = zip.args(files).stdout(std::process::Stdio::null()).status();
        let name = settings.zip.to_string_lossy();
        let done = match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(io::Error::other(format!("{name}: {status}"))),
            Err(e) => Err(io::Error::new(e.kind(), format!("ZIP={name}: {e}"))),
        };
        result = result.and(done);
    }
    result
}
