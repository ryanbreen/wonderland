//! list-timers: the jobs of cron(8), which starts by the clock what systemd has timers for.
use crate::{list, safe, Options, NAME};
use bu_cron::spool;
use bu_service::System;
use std::{
    io,
    path::{Path, PathBuf},
};

struct Timer {
    next: Option<i64>,
    table: String,
    command: String,
}

/// The jobs of a table, or a line on standard error about one that cannot be read. cron does not
/// use such a table either.
fn jobs(path: &Path, personal: Option<u32>, now: i64) -> Vec<Timer> {
    let name = path.display().to_string();
    let data = match personal {
        Some(uid) => spool::read_personal(path, uid),
        None => spool::read_system(path),
    };
    let found = data.and_then(|data| bu_cron::valid(&data, personal.is_none(), true));
    let found = found.unwrap_or_else(|e| {
        bu_sys::eprintln!("{NAME}: {}: {}", safe(&name), bu_sys::errno::reason(&e));
        Vec::new()
    });
    // cron looks for the next time in the next eight years.
    let next = |job: &bu_cron::Job| job.next_after(now, 8 * 366 * 1440).ok().flatten();
    let timer = |job: bu_cron::Job| Timer {
        next: next(&job).filter(|_| !job.reboot()),
        table: safe(&name),
        command: safe(&String::from_utf8_lossy(&job.text)),
    };
    found.into_iter().map(timer).collect()
}

/// The jobs in all of the tables that this user can read, the next one first.
fn all(everything: bool, patterns: &[&str], seconds: i64) -> Vec<Timer> {
    let mut tables = vec![(PathBuf::from("/etc/crontab"), None)];
    tables.retain(|(path, _)| path.exists());
    tables.extend(
        spool::folder("/etc/cron.d")
            .into_iter()
            .map(|path| (path, None)),
    );
    for path in spool::folder(spool::ROOT) {
        let name = path.file_name().unwrap_or_default().as_encoded_bytes();
        if let Some(user) = bu_sys::accounts::user(name) {
            tables.push((path, Some(user.uid)));
        }
    }
    let mut timers: Vec<_> = tables
        .iter()
        .flat_map(|(path, uid)| jobs(path, *uid, seconds))
        .collect();
    let pattern = |p: &&str| bu_glob::Pattern::plain(p.as_bytes(), bu_glob::Charset::Utf8);
    let patterns: Vec<_> = patterns.iter().map(pattern).collect();
    timers
        .retain(|t| patterns.is_empty() || patterns.iter().any(|p| p.matches(t.table.as_bytes())));
    timers.retain(|t| everything || t.next.is_some());
    timers.sort_by_key(|t| t.next.unwrap_or(i64::MAX));
    timers
}

/// The jobs among the timers of init: the next time in seconds, the table, and the command.
pub fn cron(everything: bool, patterns: &[&str]) -> Vec<(Option<u64>, String, String)> {
    let found = all(everything, patterns, (bu_service::now() / 1000) as i64);
    let row = |t: Timer| (t.next.and_then(|at| at.try_into().ok()), t.table, t.command);
    found.into_iter().map(row).collect()
}

pub fn list(options: &Options, system: &System, patterns: &[&str]) -> io::Result<u8> {
    if options.root.is_some() {
        bu_sys::eprintln!(
            "{NAME}: no list-timers with --root: it reads the tables of this system's cron"
        );
        return Ok(1);
    }
    let now = bu_service::now();
    let timers = all(options.all, patterns, (now / 1000) as i64);
    let rows = timers.iter().map(|t| {
        let at = t.next.map(|at| at as u64 * 1000);
        let when = at.map_or("-".into(), |at| options.stamp(at));
        let left = at.map_or("-".into(), |at| bu_service::left(at.saturating_sub(now)));
        vec![when, left, t.table.clone(), t.command.clone()]
    });
    let rows: Vec<_> = rows.collect();
    bu_page::show(options.pager, |out| {
        let headings = ["NEXT", "LEFT", "UNIT", "ACTIVATES"];
        list::table(out, options.legend.then_some(&headings), &[1], &rows)?;
        if options.legend {
            writeln!(out, "\n{} timers listed.", rows.len())?;
            if !options.all {
                writeln!(out, "Pass --all to see loaded but inactive timers, too.")?;
            }
        }
        Ok(())
    })?;
    if system
        .find("cron")
        .is_none_or(|cron| cron.active().active != "active")
    {
        bu_sys::eprintln!(
            "{NAME}: cron does not run, so none of these start: 'systemctl start cron'"
        );
    }
    Ok(0)
}
