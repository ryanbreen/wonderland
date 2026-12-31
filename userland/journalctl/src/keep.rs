//! --rotate, --vacuum-size, --vacuum-files, and --vacuum-time over the logs of Breenix. blogd and init open a log for each
//! line, so its file only needs another name. syslogd begins the next file of the journal when SIGHUP asks it to.
use crate::{systemd, Failed, Options, Wrong};
use bu_journal::Journal;
use std::{
    fs, io,
    path::Path,
    time::{Duration, Instant},
};

const WRITER: &str = "/run/syslog.pid";
/// How long syslogd may take to begin a file.
const TURN: Duration = Duration::from_secs(10);

pub fn keep(o: &Options, journal: &mut Journal, folder: &Path) -> Result<u8, Failed> {
    let failed = |what: &str, e: &io::Error| {
        let e = bu_sys::errno::reason(e);
        Wrong::Says(format!("Failed to {what}: {e}"))
    };
    if o.rotate {
        if folder != Path::new(bu_journal::LOGS) {
            let text = "--rotate is for the journal of the running system.";
            return Err(Wrong::Says(text.into()).into());
        }
        // What stands in the way is told before anything has changed. Then syslogd: without its answer nothing has
        // changed yet either.
        let what = "rotate the journal";
        journal.rows().map_err(|e| failed(what, &e))?;
        begin(journal).map_err(|e| failed(what, &e))?;
        journal.rotate().map_err(|e| failed(what, &e))?;
    }
    if o.limits.none() {
        return Ok(0);
    }
    let old = journal.archived()?;
    Ok(systemd::vacuum(&o.limits, old, journal.folder(), o.quiet))
}

/// Has syslogd begin a new file, if it runs, and waits for that.
fn begin(journal: &Journal) -> io::Result<()> {
    let pid = fs::read_to_string(WRITER).unwrap_or_default();
    let pid = pid.trim().parse::<i32>().ok().filter(|pid| *pid > 1);
    let proc = bu_proc::Proc::new("/");
    let is_writer = |pid: &i32| {
        let stat = proc.stat(*pid as u32).ok();
        stat.is_some_and(|stat| stat.comm == b"syslogd")
    };
    // Without it nobody writes to the newest file.
    let Some(pid) = pid.filter(is_writer) else {
        return Ok(());
    };
    let before = journal.newest();
    bu_sys::signal::kill(pid, bu_sys::signal::SIGHUP)?;
    let asked = Instant::now();
    while journal.newest() == before {
        if asked.elapsed() > TURN {
            return Err(io::Error::other("syslogd did not begin a new file"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}
