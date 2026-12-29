//! The file that packets are written to, and the next ones when it is full or old.
use crate::{
    options::Settings,
    reason,
    savefile::{Header, Record},
    tell, Run, Stop,
};
use std::{
    ffi::{OsStr, OsString},
    fs::{File, Metadata, OpenOptions},
    io::{self, BufWriter, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::MetadataExt,
        },
    },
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

/// What tells one file from all others.
pub type Identity = (u64, u64);
/// The identity of an open file, if it is one that can be emptied.
pub fn identity(file: impl AsFd) -> Option<Identity> {
    status(file).ok().as_ref().and_then(regular)
}
pub fn regular(file: &Metadata) -> Option<Identity> {
    file.is_file().then(|| (file.dev(), file.ino()))
}
/// What is known of an open file, such as standard output.
fn status(file: impl AsFd) -> io::Result<Metadata> {
    File::from(file.as_fd().try_clone_to_owned()?).metadata()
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
    /// The files that are read.
    inputs: Vec<Identity>,
    /// The file that is written now.
    output: Option<Identity>,
    /// Text goes to standard output.
    talks: bool,
}

impl Files {
    /// Nothing is opened yet. `inputs` are the files that are read, and with `talks`
    /// text goes to standard output meanwhile.
    pub fn new(
        pattern: &OsStr,
        header: Header,
        s: &Settings,
        inputs: Vec<Identity>,
        talks: bool,
    ) -> Self {
        Files {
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
            inputs,
            output: None,
            talks,
        }
    }
    /// One more file is read. Its packets would never end if they went into the same file.
    pub fn reads(&mut self, input: Identity) -> Run {
        if self.output == Some(input) {
            return Err(self.same());
        }
        self.inputs.push(input);
        Ok(())
    }
    fn same(&self) -> Stop {
        let name = bu_diag::option_value(&self.name);
        Stop::Say(format!("{name}: input file is output file"))
    }
    /// Open the file before root's rights are given up for those of this user, where that is
    /// safe. What cannot be opened here is left for [`Files::open`].
    pub fn open_as_root(&mut self, uid: u32, gid: u32) -> Run {
        // Files that follow each other all have to be opened with the same rights.
        if self.pattern == "-" || self.most.is_some() || self.seconds.is_some() {
            return Ok(());
        }
        let mut options = OpenOptions::new();
        options.write(true);
        // These are descriptors that this program was started with.
        let name = self.name.as_bytes();
        let own = [&b"/dev/fd/"[..], b"/proc/self/fd/"]
            .iter()
            .any(|start| name.starts_with(start))
            || matches!(name, b"/dev/stdout" | b"/dev/stderr");
        let file = if own {
            options.open(&self.name)
        } else {
            match options.clone().create_new(true).open(&self.name) {
                Ok(file) => {
                    // The file is open already, so that all goes on without this.
                    let _ = std::os::unix::fs::fchown(&file, Some(uid), Some(gid));
                    Ok(file)
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    match self.open_there(&options, uid) {
                        Some(file) => Ok(file),
                        None => return Ok(()),
                    }
                }
                Err(e) => Err(e),
            }
        };
        let file = file.map_err(|e| self.wrong(&e))?;
        self.begin(file)
    }
    /// Open something that is there already. Somebody could have made a link, so that root
    /// writes over a file of the system: a name that leads elsewhere is only good for a file of
    /// the user that this program becomes. Its owner stays the same.
    fn open_there(&self, options: &OpenOptions, uid: u32) -> Option<File> {
        let link = std::fs::symlink_metadata(&self.name).ok()?;
        let there = std::fs::metadata(&self.name).ok()?;
        let direct = !link.file_type().is_symlink() && there.nlink() == 1;
        if there.is_dir() || !(direct || there.uid() == uid) {
            return None;
        }
        let file = options.open(&self.name).ok()?;
        let now = file.metadata().ok()?;
        let same = (now.dev(), now.ino(), now.uid()) == (there.dev(), there.ino(), there.uid());
        same.then_some(file)
    }
    /// Open the first file, if that is not done.
    pub fn open(&mut self) -> Run {
        match self.to {
            Some(_) => Ok(()),
            None => self.start(),
        }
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
            if let Ok(output) = status(io::stdout()) {
                self.check(&output)?;
            }
            return self.head(To::Output(BufWriter::with_capacity(BUFFER, bu_sys::Stdout)));
        }
        self.name = self.next_name();
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            // Not before it is known that it is no input.
            .truncate(false)
            .open(&self.name)
            .map_err(|e| self.wrong(&e))?;
        self.begin(file)
    }
    /// The packets must not go where they come from, nor in between text.
    fn check(&mut self, file: &Metadata) -> Run {
        let name = bu_diag::option_value(&self.name);
        self.output = regular(file);
        if self.output.is_some_and(|file| self.inputs.contains(&file)) {
            return Err(self.same());
        }
        use std::os::unix::fs::FileTypeExt;
        let kind = file.file_type();
        if self.talks && (kind.is_file() || kind.is_fifo()) {
            let output = status(io::stdout()).ok();
            if output.is_some_and(|o| (o.dev(), o.ino()) == (file.dev(), file.ino())) {
                return Err(format!(
                    "{name}: this is standard output, which --print and --count write to"
                )
                .into());
            }
        }
        Ok(())
    }
    /// Empty a file that was just opened, and start it.
    fn begin(&mut self, file: File) -> Run {
        let there = file.metadata().map_err(|e| self.wrong(&e))?;
        self.check(&there)?;
        if there.is_file() && there.len() > 0 {
            file.set_len(0).map_err(|e| self.wrong(&e))?;
        }
        self.head(To::File(BufWriter::with_capacity(BUFFER, file)))
    }
    fn head(&mut self, to: To) -> Run {
        self.to = Some(to);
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
