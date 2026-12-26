//! Files to convert: what is skipped, how a result takes the place of its file, and
//! the messages about both.
use crate::{
    convert::{convert, Break, Encoding, High, How, Report, Stop, PAGES},
    info::Columns,
    Job, Level, Links, Mode,
};
use bu_sys::{DataOutput, OpenFlags};
use std::{
    ffi::OsStr,
    fmt::Display,
    fs::{self, File, FileTimes, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

/// A result: what is left to say, or that all has been said.
enum Failure {
    /// A file that was left alone, which is no error.
    Skipped,
    /// There is no such file, which is no error when quiet. Any other failure is one.
    Missing(u8),
    Status(u8),
    /// The reason, which a line about the file that it kept from its end follows.
    Problem(String, u8),
}

fn errno(e: &io::Error) -> u8 {
    e.raw_os_error()
        .and_then(|code| u8::try_from(code).ok())
        .unwrap_or(1)
}

fn problem(what: impl Display, e: &io::Error) -> Failure {
    Failure::Problem(format!("{what}: {}", bu_diag::file_error(e)), errno(e))
}

pub(crate) struct Session<'a> {
    name: &'a str,
    status: u8,
    /// Whether the header of `-i` is on standard output.
    has_header: bool,
}

impl<'a> Session<'a> {
    pub(crate) fn new(name: &'a str) -> Self {
        Self {
            name,
            status: 0,
            has_header: false,
        }
    }
    pub(crate) fn status(&self) -> u8 {
        self.status
    }

    fn say(&self, mode: &Mode, pieces: &[&[u8]]) {
        if mode.level == Level::Quiet {
            return;
        }
        let mut line = [self.name.as_bytes(), b": "].concat();
        pieces
            .iter()
            .for_each(|piece| line.extend_from_slice(piece));
        line.push(b'\n');
        let _ = bu_sys::messages().lock().write_all(&line);
    }

    /// Standard input to standard output, or the report of `-i` on it.
    pub(crate) fn filter(&mut self, mode: &Mode) -> u8 {
        let input = io::stdin().lock();
        self.say_assumed(mode);
        if let Some(columns) = mode.info {
            let (found, result) = inspect(&mode.how, input);
            if let Err(e) = result {
                self.unreadable(mode, &e);
                return errno(&e);
            }
            return self.print(columns, mode, &found, None);
        }
        let (report, result) = convert(&mode.how, input, &mut DataOutput);
        let name = OsStr::new("stdin");
        match result {
            Ok(()) => {
                self.say_report(mode, name, &report);
                0
            }
            Err(Stop::Read(e)) => {
                self.unreadable(mode, &e);
                errno(&e)
            }
            Err(Stop::Write(e)) => self.unwritable(&e),
            Err(stop) => {
                // Quiet or not, the text on standard output is not all of it.
                self.say_stop(mode, name, &report, &stop);
                1
            }
        }
    }

    fn unreadable(&self, mode: &Mode, e: &io::Error) {
        let reason = bu_diag::file_error(e).to_string();
        self.say(
            mode,
            &[b"can not read from input file: ", reason.as_bytes()],
        );
    }

    /// Standard output that took less than the text is an error, quiet or not.
    fn unwritable(&self, e: &io::Error) -> u8 {
        let reason = bu_diag::file_error(e);
        bu_diag::Diagnostics(self.name).error(format_args!("write error: {reason}"), 1);
        1
    }

    pub(crate) fn run(&mut self, job: &Job) {
        let mode = &job.mode;
        self.status = match self.job(job) {
            Ok(()) | Err(Failure::Skipped) => return,
            Err(Failure::Missing(_)) if mode.level == Level::Quiet => return,
            Err(Failure::Missing(status) | Failure::Status(status)) => status,
            Err(Failure::Problem(reason, status)) => {
                self.say(mode, &[reason.as_bytes()]);
                let name = job.from.as_os_str().as_bytes();
                let start: [&[u8]; 2] = [b"problems converting file ", name];
                match job.to {
                    Some(to) => {
                        let to = to.as_os_str().as_bytes();
                        self.say(mode, &[start[0], start[1], b" to file ", to]);
                    }
                    None => self.say(mode, &start),
                }
                status
            }
        };
    }

    fn job(&mut self, job: &Job) -> Result<(), Failure> {
        let mode = &job.mode;
        let name = job.from.as_os_str();
        let bytes = name.as_bytes();
        let is_link = job.from.is_symlink();
        let reads_through =
            mode.info.is_some() || job.to.is_some() || mode.to_stdout || mode.links != Links::Skip;
        if is_link && !reads_through {
            self.say(mode, &[b"Skipping symbolic link ", bytes, b"."]);
            return Err(Failure::Skipped);
        }
        let skipped = |session: &Self| {
            if is_link {
                let end = b", target is not a regular file.";
                session.say(mode, &[b"Skipping symbolic link ", bytes, end]);
            } else {
                session.say(mode, &[b"Skipping ", bytes, b", not a regular file."]);
            }
        };
        let missing = |session: &Self, e: &io::Error| {
            let reason = bu_diag::file_error(e).to_string();
            session.say(mode, &[bytes, b": ", reason.as_bytes()]);
        };
        let meta = match fs::metadata(job.from) {
            Ok(meta) => meta,
            Err(e) => {
                missing(self, &e);
                skipped(self);
                return Err(if e.kind() == io::ErrorKind::NotFound {
                    Failure::Missing(errno(&e))
                } else {
                    Failure::Status(errno(&e))
                });
            }
        };
        if !meta.is_file() {
            skipped(self);
            return Err(Failure::Skipped);
        }
        // The name may lead to another file by now, so all that the result gets from its
        // file, such as the owner, is asked of the open one.
        let open = || {
            let link = if reads_through {
                0
            } else {
                OpenFlags::NOFOLLOW
            };
            let input = OpenOptions::new()
                .read(true)
                .custom_flags((OpenFlags::NONBLOCK | link) as i32)
                .open(job.from)?;
            let meta = input.metadata()?;
            Ok((input, meta))
        };
        // With -n too, no file is written here.
        if let Some(columns) = mode.info {
            let (input, _) = open().map_err(|e| {
                missing(self, &e);
                Failure::Status(errno(&e))
            })?;
            self.say_assumed(mode);
            let (found, result) = inspect(&mode.how, input);
            if let Err(e) = result {
                missing(self, &e);
                return Err(Failure::Status(errno(&e)));
            }
            return match self.print(columns, mode, &found, Some(bytes)) {
                0 => Ok(()),
                status => Err(Failure::Status(status)),
            };
        }
        let place = if mode.to_stdout && job.to.is_none() {
            None
        } else {
            Some(self.place(job)?)
        };
        let (input, meta) = open().map_err(|e| problem(bu_diag::option_value(name), &e))?;
        if !meta.is_file() {
            skipped(self);
            return Err(Failure::Skipped);
        }
        self.say_assumed(mode);
        let (report, result) = match &place {
            None => convert(&mode.how, input, &mut DataOutput),
            Some(to) => self.replace(job, &meta, input, to)?,
        };
        match result {
            Ok(()) => {
                self.say_report(mode, name, &report);
                self.say_done(job, &report);
                Ok(())
            }
            Err(Stop::Read(e)) => Err(problem(bu_diag::option_value(name), &e)),
            Err(Stop::Write(e)) if place.is_none() => {
                self.unwritable(&e);
                Err(Failure::Status(1))
            }
            Err(Stop::Write(e)) => Err(problem("can not write to output file", &e)),
            Err(stop) => {
                self.say_stop(mode, name, &report, &stop);
                let is_partial = place.is_none() || matches!(stop, Stop::Wide(..));
                Err(if is_partial {
                    Failure::Status(1)
                } else {
                    Failure::Skipped
                })
            }
        }
    }

    /// The file that the result becomes, which is not the name if that is a link to follow.
    fn place(&self, job: &Job) -> Result<PathBuf, Failure> {
        let target = job.to.unwrap_or(job.from);
        let mode = &job.mode;
        if target.is_symlink() && mode.links != Links::Replace {
            if mode.links == Links::Skip && job.to.is_some() {
                let from = job.from.as_os_str().as_bytes();
                let to = target.as_os_str().as_bytes();
                let end = b" is a symbolic link.";
                self.say(mode, &[b"Skipping ", from, b", output file ", to, end]);
                return Err(Failure::Skipped);
            }
            let found = target
                .canonicalize()
                .and_then(|to| Ok((fs::metadata(&to)?.is_file(), to)));
            let status = match found {
                Ok((true, to)) => return Ok(to),
                Ok((false, _)) => 1,
                Err(e) => {
                    let reason = bu_diag::file_error(&e).to_string();
                    let name = target.as_os_str().as_bytes();
                    self.say(mode, &[name, b": ", reason.as_bytes()]);
                    errno(&e)
                }
            };
            let from = job.from.as_os_str().as_bytes();
            let to = target.as_os_str().as_bytes();
            let start = b", target of symbolic link ";
            let end = b" is not a regular file.";
            self.say(mode, &[b"Skipping ", from, start, to, end]);
            return Err(Failure::Status(status));
        }
        // To rename over a device or a folder would take it away or fail at the end.
        if job.to.is_some()
            && fs::symlink_metadata(target).is_ok_and(|m| !m.is_file() && !m.is_symlink())
        {
            let from = job.from.as_os_str().as_bytes();
            let to = target.as_os_str().as_bytes();
            let end = b" is not a regular file.";
            self.say(mode, &[b"Skipping ", from, b", output file ", to, end]);
            let is_folder = target.is_dir();
            return Err(Failure::Status(if is_folder { 21 } else { 1 }));
        }
        Ok(target.to_owned())
    }

    /// Write the result beside `to`, and rename it when it is whole.
    fn replace(
        &self,
        job: &Job,
        meta: &fs::Metadata,
        input: File,
        to: &Path,
    ) -> Result<(Report, Result<(), Stop>), Failure> {
        let mode = &job.mode;
        let temporary = to.with_file_name(format!(".d2u-{}", std::process::id()));
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(|e| problem("Failed to open temporary output file", &e))?;
        let result = (|| {
            let converted = convert(&mode.how, input, &mut output);
            if converted.1.is_err() {
                return Ok(converted);
            }
            // A copy is the caller's own. A file in place stays its owner's.
            let mut is_kept = false;
            if job.to.is_none() {
                let new = output
                    .metadata()
                    .map_err(|e| problem("Failed to read temporary output file", &e))?;
                is_kept = (new.uid(), new.gid()) == (meta.uid(), meta.gid());
                if !is_kept {
                    match fchown(&output, Some(meta.uid()), Some(meta.gid())) {
                        Ok(()) => is_kept = true,
                        Err(_) if mode.allow_chown => {
                            let name = job.from.as_os_str().as_bytes();
                            let start = b"The user and/or group ownership of file ";
                            self.say(mode, &[start, name, b" is not preserved."]);
                        }
                        Err(e) => {
                            let what = "Failed to keep the owner and group of the file";
                            return Err(problem(what, &e));
                        }
                    }
                }
            }
            let mut permissions = meta.mode() & 0o777;
            if !is_kept {
                let mask = bu_sys::replace_umask(0o777);
                bu_sys::replace_umask(mask);
                permissions &= !mask;
            }
            output
                .set_permissions(Permissions::from_mode(permissions))
                .map_err(|e| problem("Failed to set the permissions of the file", &e))?;
            if mode.keep_date {
                let times = || {
                    let times = FileTimes::new().set_accessed(meta.accessed()?);
                    output.set_times(times.set_modified(meta.modified()?))
                };
                times().map_err(|e| problem("Failed to keep the times of the file", &e))?;
            }
            fs::rename(&temporary, to).map_err(|e| {
                let to = bu_diag::option_value(to.as_os_str());
                problem(format_args!("problems renaming to '{to}'"), &e)
            })?;
            Ok(converted)
        })();
        if !matches!(result, Ok((_, Ok(())))) {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    fn print(
        &mut self,
        mut columns: Columns,
        mode: &Mode,
        found: &Report,
        name: Option<&[u8]>,
    ) -> u8 {
        let mut text = Vec::new();
        let result = (|| {
            if !std::mem::replace(&mut self.has_header, true) {
                columns.header(name.is_some(), &mut text)?;
            }
            columns.print(&mode.how, found, name, &mut text)?;
            DataOutput.write_all(&text)
        })();
        match result {
            Ok(()) => 0,
            Err(e) => self.unwritable(&e),
        }
    }

    /// The encoding that a file without a mark is read in, which comes before all else.
    fn say_assumed(&self, mode: &Mode) {
        if let (Level::Verbose, Some(wide)) = (mode.level, mode.how.assume) {
            self.say(mode, &[b"Assuming ", wide.name().as_bytes(), b" encoding."]);
        }
    }

    fn say_mark(&self, mode: &Mode, name: &OsStr, report: &Report) {
        if let (High::Page(page), None) = (mode.how.high, report.wide) {
            let page = PAGES[page].as_bytes();
            self.say(mode, &[b"using code page ", page, b"."]);
        }
        if mode.level != Level::Verbose {
            return;
        }
        if let Some(mark) = report.mark {
            let mark = mark.name().as_bytes();
            self.say(
                mode,
                &[b"Input file ", name.as_bytes(), b" has ", mark, b" BOM."],
            );
        }
        if let Some(mark) = report.wrote {
            self.say(mode, &[b"Writing ", mark.name().as_bytes(), b" BOM."]);
        }
    }

    fn say_report(&self, mode: &Mode, name: &OsStr, report: &Report) {
        self.say_mark(mode, name, report);
        if mode.level != Level::Verbose {
            return;
        }
        if report.added {
            self.say(mode, &[b"Added line break to last line."]);
        }
        let how = &mode.how;
        let is_mac = how.from == Break::Mac || how.to == Break::Mac;
        let all = report.dos + report.unix + if is_mac { report.mac } else { 0 };
        let done = report.count(how.from);
        let line = format!("Converted {done} out of {all} line breaks.");
        self.say(mode, &[line.as_bytes()]);
    }

    fn say_stop(&self, mode: &Mode, name: &OsStr, report: &Report, stop: &Stop) {
        self.say_mark(mode, name, report);
        let name = name.as_bytes();
        match stop {
            Stop::Binary { symbol, wide, line } => {
                let width = if *wide { 4 } else { 2 };
                let found = format!("Binary symbol 0x{symbol:0width$X} found at line {line}");
                self.say(mode, &[found.as_bytes()]);
                self.say(mode, &[b"Skipping binary file ", name]);
            }
            Stop::Wide(reason, line) => {
                // Text would be lost, so this one is said even when quiet.
                bu_diag::Diagnostics(self.name).error(format_args!("error: {reason}"), 1);
                let end = format!(", an UTF-16 conversion error occurred on line {line}.");
                self.say(mode, &[b"Skipping UTF-16 file ", name, end.as_bytes()]);
            }
            Stop::Read(_) | Stop::Write(_) => {}
        }
    }

    fn say_done(&self, job: &Job, report: &Report) {
        let mode = &job.mode;
        let mut line = b"converting ".to_vec();
        let mut target = "";
        if let Some(wide) = report.wide {
            line.extend_from_slice(wide.name().as_bytes());
            line.push(b' ');
            let kept = if mode.how.keep_wide {
                wide
            } else {
                Encoding::Utf8
            };
            target = kept.name();
        }
        line.extend_from_slice(b"file ");
        line.extend_from_slice(job.from.as_os_str().as_bytes());
        line.extend_from_slice(b" to ");
        line.extend_from_slice(target.as_bytes());
        if !target.is_empty() {
            line.push(b' ');
        }
        if let Some(to) = job.to {
            line.extend_from_slice(b"file ");
            line.extend_from_slice(to.as_os_str().as_bytes());
            line.extend_from_slice(b" in ");
        }
        let format = match mode.how.to {
            Break::Dos => "DOS",
            Break::Unix => "Unix",
            Break::Mac => "Mac",
        };
        line.extend_from_slice(format.as_bytes());
        line.extend_from_slice(b" format...");
        self.say(mode, &[&line]);
    }
}

/// Count what a file has, whatever is in it.
fn inspect(how: &How, input: impl Read) -> (Report, io::Result<()>) {
    let how = How {
        force: true,
        keep_wide: true,
        add_eol: false,
        add_mark: false,
        high: High::Keep,
        ..*how
    };
    let (report, result) = convert(&how, input, &mut io::sink());
    let result = match result {
        Err(Stop::Read(e) | Stop::Write(e)) => Err(e),
        _ => Ok(()),
    };
    (report, result)
}
