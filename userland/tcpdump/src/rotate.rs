//! The file that packets are written to, and the next ones when it is full or old.
use crate::{
    options::Settings,
    reason,
    savefile::{Header, Record},
    tell, Run, Stop, NAME,
};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufWriter, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    process::{Child, Command},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// What a file holds in memory before it is written.
const BUFFER: usize = 1 << 18;

enum To {
    File(BufWriter<File>),
    Output(BufWriter<bu_sys::Stdout>),
}
impl Write for To {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            To::File(file) => file.write(bytes),
            To::Output(file) => file.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            To::File(file) => file.flush(),
            To::Output(file) => file.flush(),
        }
    }
}

pub struct Files {
    pattern: OsString,
    name: OsString,
    to: Option<To>,
    header: Header,
    /// The bytes in the present file.
    size: u64,
    most: Option<u64>,
    /// The number of the present file, in one second's name.
    number: u32,
    files: Option<u32>,
    seconds: Option<u64>,
    since: Instant,
    /// How many files time has ended.
    ended: u32,
    each: bool,
    command: Option<OsString>,
    running: Vec<Child>,
}

impl Files {
    pub fn open(pattern: &OsStr, header: Header, s: &Settings) -> Run<Self> {
        let mut files = Files {
            pattern: pattern.into(),
            name: pattern.into(),
            to: None,
            header,
            size: 0,
            most: s.file_size,
            number: 0,
            files: s.files,
            seconds: s.seconds,
            since: Instant::now(),
            ended: 0,
            each: s.packet_by_packet,
            command: s.command.clone(),
            running: Vec::new(),
        };
        files.start()?;
        Ok(files)
    }
    fn wrong(&self, error: &io::Error) -> Stop {
        Stop::Say(format!(
            "{}: {}",
            bu_diag::option_value(&self.name),
            reason(error)
        ))
    }
    /// The name of the next file: the pattern with the time in it, and a number.
    fn next_name(&self) -> OsString {
        let mut name = self.pattern.as_bytes().to_vec();
        if self.seconds.is_some() {
            use bu_time::{Timestamp, Zone};
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let text = Zone::load(std::env::var("TZ").ok().as_deref())
                .ok()
                .and_then(|zone| {
                    zone.strftime(
                        Timestamp::new(now as i64, 0).ok()?,
                        &name,
                        &bu_nls::times::C,
                    )
                    .ok()
                });
            name = text.filter(|text| !text.is_empty()).unwrap_or(name);
        }
        if self.most.is_some() {
            if let Some(files) = self.files {
                let width = files.saturating_sub(1).max(1).ilog10() as usize + 1;
                name.extend(format!("{:0width$}", self.number).bytes());
            } else if self.number > 0 {
                name.extend(self.number.to_string().bytes());
            }
        }
        OsString::from_vec(name)
    }
    fn start(&mut self) -> Run {
        if self.pattern == "-" {
            self.to = Some(To::Output(BufWriter::with_capacity(BUFFER, bu_sys::Stdout)));
        } else {
            self.name = self.next_name();
            let file = File::create(&self.name).map_err(|e| self.wrong(&e))?;
            self.to = Some(To::File(BufWriter::with_capacity(BUFFER, file)));
        }
        self.size = Header::LENGTH;
        if let Some(to) = &mut self.to {
            let written =
                self.header
                    .write(to)
                    .and_then(|()| if self.each { to.flush() } else { Ok(()) });
            written.map_err(|e| self.wrong(&e))?;
        }
        Ok(())
    }
    /// Give the file to the user that this program becomes.
    pub fn give(&self, uid: u32, gid: u32) {
        if let Some(To::File(file)) = &self.to {
            // The file is open already, so that all goes on without this.
            let _ = std::os::unix::fs::fchown(file.get_ref(), Some(uid), Some(gid));
        }
    }

    /// Put a packet at the end. `false` when the last file that was asked for is done.
    pub fn write(&mut self, record: &Record<'_>) -> Run<bool> {
        if self.pattern != "-" && !self.rotated()? {
            return Ok(false);
        }
        let Some(to) = &mut self.to else {
            return Ok(false);
        };
        let written = record.write(to).and_then(|n| {
            if self.each {
                to.flush()?;
            }
            Ok(n)
        });
        self.size += written.map_err(|e| self.wrong(&e))?;
        Ok(true)
    }
    fn rotated(&mut self) -> Run<bool> {
        if self
            .seconds
            .is_some_and(|n| self.since.elapsed().as_secs() >= n)
        {
            self.ended += 1;
            self.finish()?;
            if self.most.is_none() && self.files.is_some_and(|files| self.ended >= files) {
                tell(format_args!("Maximum file limit reached: {}", self.ended));
                return Ok(false);
            }
            self.since = Instant::now();
            self.number = 0;
            self.start()?;
        } else if self.most.is_some_and(|most| self.size > most) {
            self.finish()?;
            self.number += 1;
            if self.files.is_some_and(|files| self.number >= files) {
                self.number = 0;
            }
            self.start()?;
        }
        Ok(true)
    }
    /// Close a file that is done, and start the user's command with it.
    fn finish(&mut self) -> Run {
        self.close()?;
        self.running
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
        let Some(command) = &self.command else {
            return Ok(());
        };
        match Command::new(command).arg(&self.name).spawn() {
            Ok(child) => {
                // The packets are more urgent.
                let _ =
                    bu_sys::process::setpriority(bu_sys::process::Scope::Process, child.id(), 19);
                self.running.push(child);
            }
            Err(e) => tell(format_args!(
                "compress_savefile: execlp({}, {}) failed: {}",
                bu_diag::option_value(command),
                bu_diag::option_value(self.name.as_os_str()),
                reason(&e)
            )),
        }
        Ok(())
    }
    pub fn flush(&mut self) -> Run {
        let Some(to) = &mut self.to else {
            return Ok(());
        };
        to.flush().map_err(|e| self.wrong(&e))
    }
    pub fn close(&mut self) -> Run {
        self.flush()?;
        self.to = None;
        Ok(())
    }
}
