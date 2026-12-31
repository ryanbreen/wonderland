//! Messages: which of them, in which order, and those that come while this waits.
use super::{catalog::Catalog, fail, filter, Did, Error, Options};
use crate::Lines;
use bu_sdjournal::{show::value, Ask, Cursor, Form, Found, From, Journal, Look, Names};
use std::{
    fs,
    io::{self, IsTerminal, Write},
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    rc::Rc,
    time::Duration,
};

/// How often to look for more with -f.
const PAUSE: Duration = Duration::from_millis(200);

fn look(o: &Options) -> Look<'_> {
    let mut look = Look::new(o.form, crate::zone(o.utc));
    look.terminal = io::stdout().is_terminal();
    look.colors = bu_page::colors();
    look.all = o.all;
    look.width = o.cut.then(|| bu_page::columns().unwrap_or(80));
    look.host = !o.no_host;
    look.first_line = o.first_line;
    look.fields.clone_from(&o.fields);
    if o.explain && look.talks() && o.form != Form::Verbose {
        let catalog = Catalog::load(o.root());
        look.explain = Some(Box::new(move |get| catalog.explain(get)));
    }
    if let Some(pattern) = &o.pattern {
        look.mark = Some(Box::new(|text| {
            let found = pattern.find_bytes(text).ok()??;
            Some((found.start, found.end))
        }));
    }
    look
}

/// Which messages are left out by their name or their text, and which fields the others need.
struct Sieve<'a> {
    o: &'a Options,
    few: Rc<Names>,
    all: Rc<Names>,
}
impl<'a> Sieve<'a> {
    fn new(o: &'a Options, look: &Look) -> Self {
        let few = ["MESSAGE", "SYSLOG_IDENTIFIER"].map(str::to_owned);
        Self {
            o,
            few: Names::some(few.into()),
            all: look.needs(&[]),
        }
    }
    fn filters(&self) -> bool {
        !self.o.not.is_empty() || self.o.pattern.is_some()
    }
    fn takes(&self, journal: &mut Journal, found: &Found) -> bool {
        if !self.filters() {
            return true;
        }
        let fields = journal.fields(found, &self.few);
        let named = value(&fields, "SYSLOG_IDENTIFIER");
        if named.is_some_and(|name| self.o.not.iter().any(|not| not.as_bytes() == name)) {
            return false;
        }
        self.o.pattern.as_ref().is_none_or(|pattern| {
            let text = value(&fields, "MESSAGE");
            text.is_some_and(|text| pattern.is_match_bytes(text).unwrap_or(false))
        })
    }
}

fn cursor(text: &str) -> Did<Cursor> {
    Cursor::read(text).map_or_else(|| fail("Failed to seek to cursor: Invalid argument"), Ok)
}

/// The cursor that an earlier call left. There can be none yet.
fn stored(path: &Path) -> Did<Option<Cursor>> {
    let what = || {
        let path = crate::safe(&path.display().to_string());
        format!("Failed to read cursor file {path}")
    };
    let mut text = Vec::new();
    let read = fs::File::open(path).and_then(|file| {
        // A cursor has some 150 bytes.
        io::Read::read_to_end(&mut io::Read::take(file, 4096), &mut text)
    });
    match read {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return super::failed(&what(), &e),
        Ok(_) => {}
    }
    match String::from_utf8_lossy(&text).trim() {
        "" => Ok(None),
        text => cursor(text).map(Some),
    }
}

/// Puts the cursor in the place of the one before, whole or not at all.
fn store(path: &Path, cursor: &str) -> Did<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let staged = path.with_file_name(format!(".{name}.{}", std::process::id()));
    let mode = fs::metadata(path).map_or(0o644, |data| data.permissions().mode() & 0o777);
    // What is no regular file, as /dev/stdout, is written to as it is.
    let write = || {
        if fs::metadata(path).is_ok_and(|data| !data.is_file()) {
            return fs::write(path, format!("{cursor}\n"));
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&staged)?;
        writeln!(file, "{cursor}")?;
        file.sync_all()?;
        fs::rename(&staged, path)
    };
    write().or_else(|e| {
        let _ = fs::remove_file(&staged);
        let path = crate::safe(&path.display().to_string());
        super::failed(&format!("Failed to write new cursor to {path}"), &e)
    })
}

/// What is found so far: how many messages to go, and the last one's cursor.
struct Tally {
    left: usize,
    shown: usize,
    last: Option<String>,
}

pub fn messages(o: &Options, journal: &mut Journal) -> Result<u8, Error> {
    let stored = match &o.cursor_file {
        Some(path) => stored(path)?,
        None => None,
    };
    let given = o.cursor.as_deref().map(cursor).transpose()?;
    let after = o.after.as_deref().map(cursor).transpose()?.or(stored);
    let start = given.clone().or(after.clone());
    let mut ask = Ask {
        wants: filter::wants(o, journal)?,
        until: o.until,
        back: o.reverse,
        ..Ask::default()
    };
    match &start {
        // The other way, a cursor is where this ends.
        Some(cursor) if o.reverse => ask.last = Some(cursor.clone()),
        Some(cursor) => ask.from = From::Cursor(cursor.clone()),
        None => ask.from = o.since.map_or(From::End, From::Time),
    }
    // From a cursor, the first ones are counted.
    let last = match o.lines {
        Some(Lines::Last(most)) if start.is_none() && !o.reverse => Some(most),
        _ => None,
    };
    let left = match o.lines {
        Some(Lines::Last(most) | Lines::First(most)) => most,
        _ => usize::MAX,
    };
    // `+N` with -r: the first ones, and the newest of them first.
    let first = match o.lines {
        Some(Lines::First(most)) if o.reverse && start.is_none() => Some(most),
        _ => None,
    };
    ask.back = (o.reverse && first.is_none()) || last.is_some();
    let mut look = look(o);
    let sieve = Sieve::new(o, &look);
    let mut tally = Tally {
        left,
        shown: 0,
        last: None,
    };
    // With -f and `+N`, what comes is after all that is there.
    journal.ask(&ask);
    let skip = after;
    let mut next = |journal: &mut Journal| loop {
        let found = journal.next()?;
        if skip.as_ref().is_none_or(|cursor| !cursor.is(&found.entry)) {
            return Some(found);
        }
    };
    if let Some(most) = last.or(first) {
        // Only those that wait for their turn are in memory.
        let mut some = Vec::new();
        while some.len() < most {
            let Some(found) = next(journal) else { break };
            if sieve.takes(journal, &found) {
                some.push(found);
            }
        }
        some.reverse();
        let mut some = some.into_iter();
        write(&sieve, &mut look, journal, &mut tally, &mut |_| some.next())?;
    } else if left > 0 {
        write(&sieve, &mut look, journal, &mut tally, &mut next)?;
    }
    if o.follow {
        ask.until = None;
        follow(&sieve, &mut look, journal, &mut tally, &ask)?;
    }
    if let Some(path) = &o.cursor_file {
        if let Some(cursor) = &tally.last {
            store(path, cursor)?;
        }
    }
    Ok(u8::from(tally.shown == 0 && o.pattern.is_some()))
}

/// Shows a message if it is one of those that are asked for.
fn one(
    sieve: &Sieve,
    look: &mut Look,
    journal: &mut Journal,
    out: &mut dyn Write,
    tally: &mut Tally,
    found: &Found,
) -> io::Result<()> {
    let o = sieve.o;
    look.boot(out, &found.entry)?;
    if !sieve.takes(journal, found) {
        return Ok(());
    }
    let fields = journal.fields(found, &sieve.all);
    look.show(out, &found.entry, &fields)?;
    tally.shown += 1;
    tally.left = tally.left.saturating_sub(1);
    if o.show_cursor || o.cursor_file.is_some() {
        tally.last = Some(found.entry.cursor());
    }
    Ok(())
}

fn write(
    sieve: &Sieve,
    look: &mut Look,
    journal: &mut Journal,
    tally: &mut Tally,
    next: &mut dyn FnMut(&mut Journal) -> Option<Found>,
) -> io::Result<()> {
    let o = sieve.o;
    let mut all = |out: &mut dyn Write| {
        while tally.left > 0 {
            let Some(found) = next(journal) else { break };
            one(sieve, look, journal, out, tally, &found)?;
        }
        if tally.shown == 0 && !o.quiet && !o.follow {
            writeln!(out, "-- No entries --")?;
        }
        if o.show_cursor && !o.follow {
            // Where nothing is new, the place is still the one that was given.
            let given = tally
                .last
                .as_ref()
                .or(o.after.as_ref())
                .or(o.cursor.as_ref());
            if let Some(cursor) = given {
                writeln!(out, "-- cursor: {cursor}")?;
            }
        }
        Ok(())
    };
    if o.follow {
        let mut out = io::BufWriter::new(bu_sys::stdout());
        all(&mut out)?;
        return out.flush();
    }
    o.page(all)
}

/// Shows what comes, until somebody ends this.
fn follow(
    sieve: &Sieve,
    look: &mut Look,
    journal: &mut Journal,
    tally: &mut Tally,
    ask: &Ask,
) -> Result<(), Error> {
    let o = sieve.o;
    let mut out = io::BufWriter::new(bu_sys::stdout());
    let output = io::stdout();
    let pipe = output.as_fd().try_clone_to_owned().map(fs::File::from);
    let pipe = pipe.and_then(|file| file.metadata());
    let pipe = pipe.is_ok_and(|data| data.file_type().is_fifo());
    loop {
        let more = journal.more(ask);
        for found in &more {
            tally.left = usize::MAX;
            one(sieve, look, journal, &mut out, tally, found)?;
        }
        if !more.is_empty() {
            out.flush()?;
            if let Some((path, cursor)) = o.cursor_file.as_ref().zip(tally.last.as_ref()) {
                store(path, cursor)?;
            }
        }
        if pipe && bu_sys::terminal::poll_inputs(&[output.as_fd()], 0).is_ok_and(|ready| ready[0]) {
            // Nobody reads the pipe any more: there is never input here, and so it is this.
            return Ok(());
        }
        std::thread::sleep(PAUSE);
    }
}
