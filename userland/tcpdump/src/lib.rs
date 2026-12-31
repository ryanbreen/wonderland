//! tcpdump(8): show the packets of an interface or a file as text, or keep them in a file.
//!
//! A packet comes from [`capture`] or [`savefile`], passes the [`filter`], and goes to [`show`]
//! or into a file. What the program prints follows Debian's tcpdump 4.99.5 as observed.
#![forbid(unsafe_code)]
#[macro_use]
mod out;
mod bpf;
mod capture;
mod filter;
mod host;
mod links;
mod options;
mod rotate;
mod savefile;
mod show;

use options::{Asked, Settings, Wrong};
use savefile::{Header, Reader};
use show::{link_is_known, Keys, Lookup, Packet, Show, Stamp};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Seek, Write},
    os::fd::AsFd,
    process::ExitCode,
};

const NAME: &str = "tcpdump";
/// The longest packet that is taken. It is the original's default, and its limit.
pub const MAX_LENGTH: usize = 262_144;

/// Why the program ends early.
enum Stop {
    /// With a message.
    Say(String),
    /// All was said.
    Quiet(u8),
}
impl From<String> for Stop {
    fn from(text: String) -> Self {
        Stop::Say(text)
    }
}
impl From<&str> for Stop {
    fn from(text: &str) -> Self {
        Stop::Say(text.into())
    }
}
type Run<T = ()> = Result<T, Stop>;

fn tell(text: std::fmt::Arguments<'_>) {
    let _ = writeln!(bu_sys::messages(), "{text}");
}
fn reason(error: &io::Error) -> String {
    bu_sys::errno::reason(error)
}

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<OsString> = args.skip(1).collect();
    let diag = bu_diag::Diagnostics(NAME);
    let settings = match options::read(&args) {
        Ok(Asked::Help) => return diag.report_help(&[options::USAGE, options::HELP].concat(), 0),
        Ok(Asked::Version) => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
        Ok(Asked::Run(settings)) => *settings,
        Err(wrong) => {
            let mut to = bu_sys::messages();
            let _ = match wrong {
                Wrong::Usage(text) => writeln!(
                    to,
                    "{NAME}: {}\n{}",
                    text.to_string_lossy(),
                    options::USAGE.trim_end()
                ),
                Wrong::Value(text) => writeln!(to, "{NAME}: {text}"),
            };
            return 1.into();
        }
    };
    match run(&settings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop::Say(text)) => {
            tell(format_args!("{NAME}: {text}"));
            1.into()
        }
        Err(Stop::Quiet(status)) => status.into(),
    }
}

fn run(s: &Settings) -> Run {
    // Every file that is read, by any name, is noted here, so that `-w` never empties it.
    let mut inputs = Vec::new();
    inputs.extend(rotate::identity(io::stdin()));
    let expression = expression(s, &mut inputs)?;
    if s.list_interfaces {
        return capture::list();
    }
    if s.list.is_some() || s.read.is_some() {
        return read_files(s, &expression, inputs);
    }
    if s.dump > 0 && s.interface.is_none() {
        let link = s.link.unwrap_or_else(|| {
            tell(format_args!("Warning: assuming Ethernet"));
            links::ETHERNET
        });
        let setting = filter::Setting {
            link,
            swapped: cfg!(target_endian = "little") && link == links::NULL,
            netmask: Some(0),
            live: false,
            kernel: false,
        };
        let filter = filter::compile(&expression, &setting, take(s), !s.plain_filter)?;
        return dump(s, &filter.program);
    }
    capture::run(s, &expression, inputs)
}

/// How much of a packet to take.
fn take(s: &Settings) -> u32 {
    s.snap.unwrap_or(MAX_LENGTH) as u32
}

/// The words of the filter, from the command line or from a file.
fn expression(s: &Settings, inputs: &mut Vec<rotate::Identity>) -> Run<String> {
    let Some(name) = &s.from_file else {
        return Ok(String::from_utf8_lossy(&s.expression).into_owned());
    };
    let wrong = |what, e| format!("{what} {}: {}", bu_diag::option_value(name), reason(&e));
    let mut text = Vec::new();
    let mut file = File::open(name).map_err(|e| wrong("can't open", e))?;
    inputs.extend(rotate::identity(&file));
    file.read_to_end(&mut text).map_err(|e| wrong("read", e))?;
    // What follows a # is a comment.
    let lines: Vec<_> = text
        .split(|b| *b == b'\n')
        .map(|line| line.split(|b| *b == b'#').next().unwrap_or_default())
        .collect();
    Ok(String::from_utf8_lossy(&lines.join(&b' ')).into_owned())
}

/// Show the program of a filter, for `-d`.
fn dump(s: &Settings, program: &[bpf::Insn]) -> Run {
    let text = match s.dump {
        1 => bpf::listing(program),
        2 => bpf::fragment(program),
        _ => bpf::numbers(program),
    };
    bu_sys::Stdout
        .write_all(text.as_bytes())
        .map_err(|e| Stop::Say(format!("Unable to write output: {}", reason(&e))))
}

/// Where packets go: to standard output as text, into a file, or both.
struct Sink {
    show: Option<Show>,
    file: Option<rotate::Files>,
    count: u64,
    most: Option<u64>,
    /// Write the text of each packet at once.
    each: bool,
}
impl Sink {
    /// `inputs` are all files that are read.
    fn new(
        s: &Settings,
        look: show::Options,
        inputs: Vec<rotate::Identity>,
        header: Header,
    ) -> Run<Self> {
        let shown = match s.write {
            Some(_) => s.print,
            None => !s.only_count,
        };
        // A live capture prints its count on standard error alone.
        let talks = shown || s.only_count && (s.read.is_some() || s.list.is_some());
        let mut file = s
            .write
            .as_ref()
            .map(|name| rotate::Files::new(name, header, s, inputs, talks));
        let keys = s.keys.as_deref().filter(|_| shown).map(Keys::new).unwrap_or_default();
        give_up_root(s, file.as_mut())?;
        if let Some(file) = &mut file {
            file.open()?;
        }
        let show = shown.then(|| {
            let zone = bu_time::Zone::load(std::env::var("TZ").ok().as_deref()).ok();
            let stamp = Stamp::new(look.times, look.nano, zone);
            let lookup = if look.numeric > 0 {
                Lookup::default()
            } else {
                Lookup::new(bu_dns::names::asker(std::time::Duration::from_secs(5)))
            };
            Show::new(look, stamp, lookup, keys)
        });
        Ok(Sink {
            show,
            file,
            count: 0,
            most: s.count,
            each: s.line_by_line || s.packet_by_packet,
        })
    }
    /// `false` when there are enough.
    fn take(&mut self, link: u16, record: &savefile::Record<'_>) -> Run<bool> {
        self.count += 1;
        if let Some(file) = &mut self.file {
            if !file.write(record)? {
                return Ok(false);
            }
        }
        if let Some(show) = &mut self.show {
            show.packet(
                link,
                &Packet {
                    seconds: record.seconds,
                    fraction: record.fraction,
                    length: record.length,
                    data: record.data,
                },
            );
            if let Some((status, text)) = show.fatal.take() {
                self.flush()?;
                tell(format_args!("{NAME}: {text}"));
                return Err(Stop::Quiet(status));
            }
            if self.each || show.o.0.len() > 1 << 16 {
                self.flush()?;
            }
        }
        Ok(self.most.is_none_or(|most| self.count < most))
    }
    fn flush(&mut self) -> Run {
        let Some(show) = &mut self.show else {
            return Ok(());
        };
        let text = std::mem::take(&mut show.o.0);
        let written = bu_sys::Stdout.write_all(&text);
        show.o.0 = text;
        show.o.0.clear();
        written.map_err(|e| Stop::Say(format!("Unable to write output: {}", reason(&e))))
    }
    /// The last words, and the last bytes.
    fn finish(&mut self, s: &Settings) -> Run {
        self.flush()?;
        if s.only_count {
            let text = format!(
                "{} packet{}\n",
                self.count,
                if self.count == 1 { "" } else { "s" }
            );
            bu_sys::Stdout
                .write_all(text.as_bytes())
                .map_err(|e| Stop::Say(format!("Unable to write output: {}", reason(&e))))?;
        }
        self.finish_capture()
    }
    fn finish_capture(&mut self) -> Run {
        self.flush()?;
        match &mut self.file {
            Some(file) => file.close(),
            None => Ok(()),
        }
    }
}

/// Give up root's rights, once all is open that needs them. The original's packages make a user
/// for it. Where there is none, it is nobody.
fn give_up_root(s: &Settings, file: Option<&mut rotate::Files>) -> Run {
    use bu_sys::accounts;
    if bu_sys::user_ids().1 != 0 {
        return Ok(());
    }
    use std::os::unix::ffi::OsStrExt;
    let user = match &s.user {
        Some(name) => match accounts::user(name.as_bytes()) {
            Some(user) => user,
            None => {
                return Err(format!("Couldn't find user '{}'", bu_diag::option_value(name)).into())
            }
        },
        None => match accounts::user(b"tcpdump").or_else(|| accounts::user(b"nobody")) {
            Some(user) => user,
            None => return Ok(()),
        },
    };
    if user.uid == 0 {
        return Ok(());
    }
    if let Some(file) = file {
        file.open_as_root(user.uid, user.gid)?;
    }
    let name = String::from_utf8_lossy(&user.name).into_owned();
    accounts::session::take_identity(&name, user.uid, user.gid, &user.group_ids()).map_err(|e| {
        Stop::Say(format!(
            "Couldn't change to '{name}' uid={} gid={}: {e}",
            user.uid, user.gid
        ))
    })
}

fn open(name: &OsStr) -> io::Result<File> {
    if name == "-" {
        return Ok(File::from(io::stdin().as_fd().try_clone_to_owned()?));
    }
    File::open(name)
}

/// A file whose turn has not come yet: which one it is, and its snapshot length. Neither is
/// known of what can be read only once. What is wrong with a file is said when it is its turn.
fn look_ahead(name: &OsStr) -> (Option<rotate::Identity>, Option<usize>) {
    let there = std::fs::metadata(name).ok();
    let there = there.as_ref().and_then(rotate::regular);
    if name != "-" && there.is_none() {
        return (None, None);
    }
    let Ok(mut file) = open(name) else {
        return (there, None);
    };
    // Its name can be that of a descriptor, such as /dev/stdin, so ask the open file.
    let Some(identity) = rotate::identity(&file) else {
        return (None, None);
    };
    let snap = file.stream_position().ok().and_then(|at| {
        let reader = Reader::new(Box::new(file.try_clone().ok()?), false).ok();
        // A descriptor shares its place with the one that the packets will come from.
        file.seek(io::SeekFrom::Start(at)).ok()?;
        reader.map(|reader| reader.snap())
    });
    (Some(identity), snap)
}

fn read_files(s: &Settings, expression: &str, mut inputs: Vec<rotate::Identity>) -> Run {
    let mut names = Vec::new();
    if let Some(list) = &s.list {
        let mut text = Vec::new();
        open(list)
            .and_then(|mut file| {
                inputs.extend(rotate::identity(&file));
                file.read_to_end(&mut text)
            })
            .map_err(|e| format!("Unable to open file: {}", reason(&e)))?;
        names.extend(
            text.split(|b| *b == b'\n')
                .filter(|line| !line.is_empty())
                .map(|line| {
                    use std::os::unix::ffi::OsStrExt;
                    OsStr::from_bytes(line).to_os_string()
                }),
        );
        if names.is_empty() {
            return Err("Nothing in list".into());
        }
    }
    names.extend(s.read.clone());
    let mut sink: Option<Sink> = None;
    let mut first = None;
    for name in &names {
        if let Some(Sink { show: Some(_), .. }) = &mut sink {
            sink.as_mut().map_or(Ok(()), Sink::flush)?;
        }
        let file =
            open(name).map_err(|e| format!("{}: {}", bu_diag::option_value(name), reason(&e)))?;
        if let Some(file) = rotate::identity(&file) {
            match &mut sink {
                Some(Sink { file: Some(to), .. }) => to.reads(file)?,
                Some(_) => {}
                None => inputs.push(file),
            }
        }
        let mut reader = Reader::new(Box::new(file), s.look.nano)?;
        let link = reader.link();
        // One file holds packets of a single kind.
        if *first.get_or_insert(link) != link && s.write.is_some() {
            return Err(format!(
                "{}: new dlt does not match original",
                bu_diag::option_value(name)
            )
            .into());
        }
        let text = match links::name(link) {
            Some((name, words)) => format!("{name} ({words})"),
            None => link.to_string(),
        };
        tell(format_args!(
            "reading from file {}, link-type {text}, snapshot length {}",
            bu_diag::option_value(name),
            reader.snap()
        ));
        if link == links::COOKED2 {
            tell(format_args!("Warning: interface names might be incorrect"));
        }
        let setting = filter::Setting {
            link,
            swapped: link == links::NULL && reader.is_little(),
            netmask: Some(0),
            live: false,
            kernel: false,
        };
        let filter = filter::compile(expression, &setting, reader.snap() as u32, !s.plain_filter)?;
        if s.dump > 0 {
            return dump(s, &filter.program);
        }
        if s.write.is_none() && !link_is_known(link) {
            let name = links::name(link).map_or(link.to_string(), |(name, _)| name.to_string());
            return Err(
                format!("packet printing is not supported for link type {name}: use -w").into(),
            );
        }
        let sink = match &mut sink {
            Some(sink) => sink,
            None => {
                // Who reads the new file cuts off or refuses packets that are longer than its
                // header says, so it says the greatest length that can come.
                let mut snap = reader.snap();
                if s.write.is_some() {
                    for name in &names[1..] {
                        let (file, its) = look_ahead(name);
                        inputs.extend(file);
                        snap = snap.max(its.unwrap_or_else(|| savefile::longest(link)));
                    }
                }
                let header = Header {
                    link: u32::from(link) | reader.link_bits(),
                    snap,
                    nano: s.look.nano,
                };
                let inputs = std::mem::take(&mut inputs);
                sink.insert(Sink::new(s, s.look.clone(), inputs, header)?)
            }
        };
        loop {
            match reader.next() {
                Ok(None) => break,
                Ok(Some(record)) => {
                    if !filter.takes(record.data, record.length) {
                        continue;
                    }
                    if !sink.take(link, &record)? {
                        return sink.finish(s);
                    }
                }
                Err(problem) => {
                    sink.finish(s)?;
                    return Err(format!("pcap_loop: {problem}").into());
                }
            }
        }
    }
    sink.map_or(Ok(()), |mut sink| sink.finish(s))
}
