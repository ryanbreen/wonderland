//! logread: show the log that `syslogd -C` keeps in its buffer. Written from
//! the help and the output of the capture image's BusyBox, run as a black box.
#![forbid(unsafe_code)]
use bu_diag::{file_error, Diagnostics};
use bu_opt::{Arg, Spec};
use bu_syslog::ring::{Reader, PATH};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};

const HELP: &str = "Usage: logread [-fF]
Show the messages in the buffer of a syslogd that runs with -C.
  -f  show only new messages, as they come
  -F  show the messages in the buffer, and then new ones as they come
";
const TABLE: &[Spec] = &[
    Spec::short_only("new", 'f'),
    Spec::short_only("follow", 'F'),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
/// How often to look for new messages.
const PAUSE: Duration = Duration::from_millis(250);

fn show(log: &mut Reader, follow: bool, mut out: impl Write) -> io::Result<()> {
    loop {
        out.write_all(&log.read()?)?;
        out.flush()?;
        if !follow {
            return Ok(());
        }
        std::thread::sleep(PAUSE);
        // What the old buffer got last comes before a new one's messages.
        out.write_all(&log.read()?)?;
        log.renew()?;
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("logread");
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(TABLE, &args) {
        Ok(parsed) => parsed,
        Err(e) => return diag.usage_os(&e, 1),
    };
    let (mut follow, mut new) = (false, false);
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "new" => new = true,
            _ => follow = true,
        }
    }
    if let Some(extra) = parsed.operands.first() {
        return diag.usage(format_args!("extra operand '{}'", extra.display()), 1);
    }
    let opened = Reader::open(Path::new(PATH)).and_then(|mut log| {
        // -F asks for the old messages, whether or not -f is there too.
        if new && !follow {
            log.skip()?;
        }
        Ok(log)
    });
    match opened {
        Ok(mut log) => bu_sys::finish("logread", show(&mut log, new || follow, io::stdout())),
        Err(e) => diag.error(
            format_args!("can't find syslogd buffer: {}", file_error(&e)),
            1,
        ),
    }
}
