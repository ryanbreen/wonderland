//! Messages: which of them, in which order, and those that come while this waits.
use super::{catalog::Catalog, fail, filter, Did, Error, Options};
use crate::Lines;
use bu_sdjournal::{show::value, Ask, Cursor, Form, Found, From, Journal, Look, Names};
use std::{
    fs,
    io::{self, IsTerminal, Write},
    os::{fd::AsFd, unix::fs::FileTypeExt},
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

/// What is found so far: how many messages to go, and the last one's cursor.
struct Tally {
    left: usize,
    shown: usize,
    last: Option<String>,
}

pub fn messages(o: &Options, journal: &mut Journal) -> Result<u8, Error> {
    let stored = match &o.cursor_file {
        Some(path) => crate::cursors::stored(path)?
            .as_deref()
            .map(cursor)
            .transpose()?,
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
    // From a cursor, the first ones are counted. With -f all of them are shown, for nobody would see the others.
    let last = match o.lines {
        Some(Lines::Last(most)) if start.is_none() && !o.reverse => Some(most),
        _ => None,
    };
    let left = match o.lines {
        _ if o.follow && start.is_some() => usize::MAX,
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
        if let Some((path, cursor)) = o.cursor_file.as_ref().zip(tally.last.as_ref()) {
            crate::cursors::store(path, cursor)?;
        }
        follow(&sieve, &mut look, journal, &mut tally, &ask)?;
    }
    if let Some(path) = &o.cursor_file {
        if let Some(cursor) = &tally.last {
            crate::cursors::store(path, cursor)?;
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
                crate::cursors::store(path, cursor)?;
            }
        }
        if pipe && bu_sys::terminal::poll_inputs(&[output.as_fd()], 0).is_ok_and(|ready| ready[0]) {
            // Nobody reads the pipe any more: there is never input here, and so it is this.
            return Ok(());
        }
        std::thread::sleep(PAUSE);
    }
}
