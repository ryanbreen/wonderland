//! sudoreplay(8): list and play the sessions that sudo(8) logged. Written from
//! the manual and from what the original does with logs of both.
#![forbid(unsafe_code)]
mod play;
mod search;

use bu_iolog::{directory, seconds, sessions, word, Info, Reader, Stream};
use bu_opt::{Arg, Spec};
use bu_time::{Timestamp, Zone};
use play::Stop;
use search::{Clock, Search};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const NAME: &str = "sudoreplay";
/// The usual `iolog_dir` of a policy.
const LOGS: &str = "/var/log/sudo-io";
const HELP: &str = "\
Usage: sudoreplay [OPTION]... ID[@OFFSET]
   or: sudoreplay [-d DIR] -l [EXPRESSION]
Play the session that sudo logged as ID, or list sessions.

  -d, --directory=DIR          read logs from DIR, not /var/log/sudo-io
  -f, --filter=LIST            show only these: stdin, stdout, stderr, ttyin,
                                 ttyout; the default is stdout,stderr,ttyout
  -F, --follow                 go on until the log of a session is complete
  -l, --list                   list the sessions that match EXPRESSION
  -m, --max-wait=SECONDS       wait no longer than this for the next output
  -n, --non-interactive        read no keys, and do not resize the terminal
  -R, --no-resize              do not resize the terminal
  -s, --speed=FACTOR           play so many times as fast
  -S, --suspend-wait           wait while the command was suspended
  -h, --help                   show this help and exit
  -V, --version                show version information and exit

ID is what a record of sudo has as TSID, or the path of a log. OFFSET is in
seconds. EXPRESSION has these terms, joined by 'and', 'or', '!', '(', and ')':
  command PATTERN, cwd DIR, fromdate DATE, group GROUP, host HOST,
  runas USER, todate DATE, tty TERMINAL, user USER
Keys: Space pauses, Enter ends a wait, and '<' and '>' change the speed.
";
const SPECS: &[Spec] = &[
    Spec::new("directory", Some('d'), Arg::Required),
    Spec::new("filter", Some('f'), Arg::Required),
    Spec::new("follow", Some('F'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("max-wait", Some('m'), Arg::Required),
    Spec::new("no-resize", Some('R'), Arg::Flag),
    Spec::new("non-interactive", Some('n'), Arg::Flag),
    Spec::new("speed", Some('s'), Arg::Required),
    Spec::new("suspend-wait", Some('S'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// One line on standard error, with the operands' own bytes.
fn say(parts: &[&[u8]]) -> u8 {
    let line = [b"sudoreplay: ", &parts.concat()[..], b"\n"].concat();
    let _ = io::stderr().lock().write_all(&line);
    1
}
/// `PATH: REASON`, with something before it.
fn failed(before: &str, path: &Path, e: &io::Error) -> u8 {
    say(&[
        before.as_bytes(),
        path.as_os_str().as_bytes(),
        b": ",
        bu_diag::file_error(e).as_bytes(),
    ])
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let diag = bu_diag::Diagnostics(NAME);
    let parsed = match bu_opt::getopt_native(SPECS, &args) {
        Ok(parsed) => parsed,
        Err(why) => return diag.usage_os(&why, 1),
    };
    let has = |name| parsed.options.iter().any(|option| option.name == name);
    if has("help") {
        return diag.report_help(HELP, 0);
    }
    if has("version") {
        return diag.report_version(env!("CARGO_PKG_VERSION"), 0);
    }
    let mut root = Path::new(LOGS);
    let mut options = play::Options {
        shown: [false, true, true, false, true],
        follow: has("follow"),
        longest: f64::INFINITY,
        speed: 1.0,
        offset: Duration::ZERO,
        stopped: has("suspend-wait"),
        resize: !has("no-resize"),
        interactive: !has("non-interactive"),
    };
    let mut still = false;
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        let bad = |what: &str| say(&[b"invalid ", what.as_bytes(), b": ", value.as_bytes()]);
        let number = value.to_str().and_then(|text| text.parse::<f64>().ok());
        let number = number.filter(|number| number.is_finite());
        match option.name {
            "directory" => root = Path::new(value),
            "filter" => {
                options.shown = [false; 5];
                let names = value.as_bytes().split(|&b| b == b',');
                for name in names.filter(|name| !name.is_empty()) {
                    let known = Stream::ALL.iter().find(|s| s.name().as_bytes() == name);
                    let Some(&stream) = known else {
                        return say(&[b"invalid filter option: ", name]).into();
                    };
                    options.shown[stream as usize] = true;
                }
            }
            "max-wait" => match number {
                Some(number) => options.longest = number.max(0.0),
                None => return bad("max wait").into(),
            },
            "speed" => match number {
                // The original does not wait with a negative factor.
                Some(number) if number != 0.0 => {
                    still = number < 0.0;
                    options.speed = number.abs();
                }
                _ => return bad("speed factor").into(),
            },
            _ => (),
        }
    }
    if still {
        options.longest = 0.0;
    }
    if has("list") {
        return list(root, &parsed.operands).into();
    }
    let named = match parsed.operands[..] {
        [named] => named.as_bytes(),
        [] => return diag.usage("missing session ID", 1),
        [_, extra, ..] => {
            let why = [b"extra operand '", extra.as_bytes(), b"'"].concat();
            return diag.usage_os(OsStr::from_bytes(&why), 1);
        }
    };
    let (named, offset) = match named.iter().rposition(|&b| b == b'@') {
        Some(at) => (&named[..at], &named[at + 1..]),
        None => (named, &b"0"[..]),
    };
    options.offset = match std::str::from_utf8(offset).ok().and_then(seconds) {
        Some(offset) => offset,
        None => return say(&[b"invalid time offset ", offset]).into(),
    };
    play(&directory(root, named), options).into()
}

fn play(dir: &Path, options: play::Options) -> u8 {
    if let Err(e) = std::fs::read_dir(dir) {
        return failed("", dir, &e);
    }
    let (info, log) = loop {
        let info = match Info::read(dir) {
            Ok(info) => info,
            Err(why) => return say(&[why.as_bytes()]),
        };
        let log = match Reader::open(dir, options.follow) {
            Ok(log) => log,
            Err(e) => return failed("unable to open ", &dir.join("timing"), &e),
        };
        // Whoever puts a new log here removes the text of the old one first. So
        // while that is there, all of the open files are the old ones.
        if Info::read(dir).as_ref() == Ok(&info) {
            break (info, log);
        }
    };
    match play::play(&info, log, options) {
        Ok(()) => 0,
        Err(Stop::Empty) => 1,
        Err(Stop::Log(why)) => say(&[why.as_bytes()]),
        Err(Stop::Output(e)) if e.kind() == io::ErrorKind::BrokenPipe => 1,
        Err(Stop::Output(e)) => say(&[b"write error: ", bu_diag::file_error(&e).as_bytes()]),
    }
}

/// The name of a session's terminal, as its record has it.
fn terminal(info: &Info) -> Option<&[u8]> {
    let tty = info.tty.as_deref()?;
    Some(tty.strip_prefix(b"/dev/").unwrap_or(tty))
}

fn list(root: &Path, words: &[&OsStr]) -> u8 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_secs() as i64);
    let tz = std::env::var("TZ").ok();
    let clock = Clock {
        zone: Zone::load(tz.as_deref()).unwrap_or_else(|_| Zone::utc()),
        now: Timestamp::new(now, 0).expect("a time with no fraction"),
    };
    let search = match Search::parse(words, &clock) {
        Ok(search) => search,
        Err(why) => return say(&[&why]),
    };
    let found = match sessions(root) {
        Ok(found) => found,
        Err(e) => return failed("unable to open ", root, &e),
    };
    let wrote = bu_diag::stdout(|out| {
        for (dir, id) in &found {
            match Info::read(dir) {
                Ok(info) if search.matches(&info) => out.write_all(&line(&info, id, &clock.zone))?,
                Ok(_) => (),
                // The other sessions are still there to see.
                Err(why) => {
                    out.flush()?;
                    say(&[why.as_bytes()]);
                }
            }
        }
        Ok(())
    });
    match wrote {
        Ok(()) => 0,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => 1,
        Err(e) => say(&[bu_diag::file_error(&e).as_bytes()]),
    }
}

/// The record of a session, as in the log file of sudo.
fn line(info: &Info, id: &[u8], zone: &Zone) -> Vec<u8> {
    let time = Timestamp::new(info.time.0, 0).and_then(|t| zone.format(t, "%b %e %T %Y"));
    let time = time.unwrap_or_else(|_| info.time.0.to_string());
    let mut out = [time.as_bytes(), b" : ", &word(&info.user), b" : "].concat();
    let fields = [
        ("HOST", info.host.as_deref()),
        ("TTY", terminal(info)),
        ("CHROOT", info.root.as_deref()),
        ("CWD", info.dir.as_deref()),
        ("USER", Some(&info.target[..])),
        ("GROUP", info.group.as_deref()),
        ("TSID", Some(id)),
    ];
    for (name, value) in fields {
        if let Some(value) = value {
            out.extend([name.as_bytes(), b"=", &word(value), b" ; "].concat());
        }
    }
    out.extend(b"COMMAND=");
    if info.words.is_empty() {
        // Nothing says where a word ends.
        for byte in &info.command {
            if byte.is_ascii_control() {
                out.extend(format!("#{byte:03o}").bytes());
            } else {
                out.push(*byte);
            }
        }
    } else {
        let words = info.words.iter().skip(1);
        let words: Vec<_> = words.map(|text| word(text)).collect();
        out.extend([&[word(&info.command)][..], &words].concat().join(&b' '));
    }
    out.push(b'\n');
    out
}

#[test]
fn help_lists_every_option() {
    assert_eq!(bu_opt::unlisted(SPECS, HELP), Vec::<String>::new());
}
#[test]
fn lines_of_the_list() {
    let mut info = Info {
        time: (1_000_000_000, 5),
        user: b"al".to_vec(),
        target: b"root".to_vec(),
        command: b"/bin/a b\tc'd".to_vec(),
        tty: Some(b"/dev/pts/1".to_vec()),
        ..Info::default()
    };
    let line = |info: &Info| String::from_utf8(line(info, b"000001", &Zone::utc())).unwrap();
    let head = "Sep  9 01:46:40 2001 : al : TTY=pts/1 ; USER=root ; TSID=000001 ; COMMAND=";
    assert_eq!(line(&info), format!("{head}/bin/a b#011c'd\n"));
    info.words = [&b"a"[..], b"b\tc'd", b"e f ; USER=x"].map(<[u8]>::to_vec).to_vec();
    info.command = b"/bin/a".to_vec();
    assert_eq!(line(&info), format!("{head}/bin/a b#011c\\'d 'e f ; USER=x'\n"));
}
