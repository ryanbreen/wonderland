//! tones(1): play notes, or a scale, on the sound device of Breenix. It is a command
//! of our own. /dev/sound takes samples of 16 bits, left and right in turn, 48,000 of
//! each a second, in the order of the machine's bytes. write(2) waits for room, and
//! fsync(2) for the end of what was written.
#![forbid(unsafe_code)]
mod notes;
#[cfg(test)]
mod tests;

use notes::{Note, Stop, FRAME};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Write},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

const DEVICE: &str = "/dev/sound";
/// The frames of one write, which is 5 ms. More would only make the first note late.
const BLOCK: usize = 256;

const HELP: &str = "Usage: tones [NOTE] [-n NOTE]... [-t]
Play notes on the sound device of Breenix, or a scale if there is no -p.
NOTE is any of -p, -l, and -L.

  -p, --pitch=HZ          the pitch of the note, from 1 to 20000 Hertz (440)
  -l, --length=MS         its length in milliseconds (1000)
  -L, --loudness=PERCENT  how loud it is, from 0 to 100 (25)
  -n, --new               another note, which is like the last one until an
                          option says otherwise

  -t, --time              print when the first sample was written, in
                          nanoseconds since 1970
  -h, --help              show this help
  -V, --version           show the version
";

/// Play a note, and set `start` to the time of the first write of all.
fn play(device: &mut File, note: &Note, start: &mut Option<SystemTime>) -> io::Result<()> {
    let mut block = Vec::with_capacity(BLOCK * FRAME);
    let mut frames = note.frames().peekable();
    while frames.peek().is_some() {
        block.clear();
        for sample in frames.by_ref().take(BLOCK) {
            let bytes = sample.to_ne_bytes();
            block.extend(bytes.into_iter().chain(bytes));
        }
        start.get_or_insert_with(SystemTime::now);
        device.write_all(&block)?;
    }
    Ok(())
}

fn run(notes: &[Note], time: bool) -> Result<(), String> {
    let failed = |e: io::Error| format!("{DEVICE}: {}", bu_diag::file_error(&e));
    if !cfg!(target_os = "breenix") {
        return Err("this needs Breenix and its sound device".into());
    }
    let mut device = OpenOptions::new()
        .write(true)
        .open(DEVICE)
        .map_err(failed)?;
    let mut start = None;
    for note in notes {
        play(&mut device, note, &mut start).map_err(failed)?;
    }
    // What was not played yet would go with the device.
    device.sync_all().map_err(failed)?;
    // Notes without a length have no first sample.
    if let Some(start) = start.filter(|_| time) {
        let start = start.duration_since(UNIX_EPOCH);
        let start = start.map_err(|e| e.to_string())?.as_nanos();
        writeln!(bu_sys::stdout(), "{start}")
            .map_err(|e| format!("write error: {}", bu_diag::file_error(&e)))?;
    }
    Ok(())
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = bu_diag::Diagnostics("tones");
    let args: Vec<OsString> = argv.skip(1).collect();
    let result = match notes::parse(&args) {
        Ok(line) => run(&line.notes, line.time),
        Err(Stop::Help) => return diag.report_help(HELP, 0),
        Err(Stop::Version) => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
        Err(Stop::Usage(reason)) => Err(format!(
            "{reason}\nTry 'tones --help' for more information."
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            bu_sys::eprintln!("tones: {reason}");
            ExitCode::FAILURE
        }
    }
}
