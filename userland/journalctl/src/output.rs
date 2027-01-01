//! What journalctl prints: messages, those that come while it waits, and what there is to ask for.
use crate::{cursors, Do, Failed, Lines, Options, Wrong};
use bu_journal::{Ask, Cursor, Entry, Format, Journal, Look};
use bu_json::Json;
use std::{
    collections::BTreeSet,
    io::{self, IsTerminal, Write},
    rc::Rc,
    time::Duration,
};

/// How often to look for more with -f.
const PAUSE: Duration = Duration::from_millis(250);

/// Which of the starts the word means: 0 is the last one, -1 the one before it, and 1 the first. An
/// identifier can have its hyphens or not: hostnamectl shows none.
pub(crate) fn boot(boots: &[&str], word: &str) -> Option<usize> {
    let plain = |id: &str| id.replace('-', "");
    let id = |id: &str| boots.iter().position(|boot| plain(boot) == plain(id));
    let place = |from: usize, offset: i64| {
        let index = i64::try_from(from).ok()? + offset;
        usize::try_from(index)
            .ok()
            .filter(|&index| index < boots.len())
    };
    if let Some(index) = id(word) {
        return Some(index);
    }
    if let Ok(number) = word.parse::<i64>() {
        return if number > 0 {
            place(0, number - 1)
        } else {
            place(boots.len().checked_sub(1)?, number)
        };
    }
    let split = word.rfind(['+', '-'])?;
    place(id(&word[..split])?, word[split..].parse().ok()?)
}

/// The start of the system that is asked for, if it is one, or what is wrong with it.
fn start(o: &Options, journal: &Journal) -> Result<Option<Rc<str>>, String> {
    let word = o.boot.as_deref().or(o.kernel.then_some("0"));
    let Some(word) = word.filter(|word| *word != "all") else {
        return Ok(None);
    };
    let boots: Vec<&str> = journal.boots.iter().map(|boot| &*boot.id).collect();
    if let Some(index) = boot(&boots, word) {
        return Ok(Some(journal.boots[index].id.clone()));
    }
    let shown = word
        .parse::<i64>()
        .map_or_else(|_| format!("{word}+0"), |n| format!("{n:+}"));
    Err(format!(
        "No journal boot entry found for the specified boot ({shown})."
    ))
}

/// Where to begin: the text of a cursor, and whether its message is asked for too.
fn place(o: &Options) -> Result<Option<(String, bool)>, Wrong> {
    match &o.cursor_file {
        Some(path) => Ok(cursors::stored(path)?.map(|text| (text, false))),
        None => Ok(o.from.clone()),
    }
}

pub fn show(o: &Options, journal: &mut Journal) -> Result<u8, Failed> {
    if matches!(o.what, Do::Usage) {
        let size = bu_table::size(journal.size);
        bu_sys::println!("Archived and active journals take up {size} in the file system.");
        return Ok(0);
    }
    if let Do::Values(field) = &o.what {
        if let Err(crate::Wrong::Says(text)) = crate::known(field) {
            bu_sys::eprintln!("{text}");
            return Ok(1);
        }
    }
    let start = match start(o, journal) {
        Ok(start) => start,
        Err(text) => {
            bu_sys::eprintln!("{text}");
            return Ok(1);
        }
    };
    let (logs, takes) = (|name: &str| o.logs(name), |entry: &Entry| o.takes(entry));
    let ask = |back, most| Ask {
        logs: &logs,
        takes: &takes,
        boot: start.clone(),
        back,
        most,
        from: None,
    };
    let status = match &o.what {
        Do::Show | Do::Usage | Do::Keep => messages(o, journal, &ask),
        Do::Boots => boots(o, journal, &ask).map_err(Failed::from),
        Do::Fields => {
            let mut names = BTreeSet::new();
            for entry in journal.read(ask(false, usize::MAX))? {
                names.extend(entry.fields().into_iter().map(|(name, _)| name));
            }
            let write =
                |out: &mut dyn Write| names.iter().try_for_each(|name| writeln!(out, "{name}"));
            page(o, write).map_err(Failed::from)
        }
        Do::Values(field) => {
            let mut values = BTreeSet::new();
            for entry in journal.read(ask(false, usize::MAX))? {
                let fields = entry.fields().into_iter();
                values.extend(fields.filter(|(name, _)| name == field).map(|(_, v)| v));
            }
            page(o, |out| {
                for value in &values {
                    out.write_all(&bu_journal::visible(value, io::stdout().is_terminal()))?;
                    out.write_all(b"\n")?;
                }
                Ok(())
            })
            .map_err(Failed::from)
        }
    };
    tell(journal);
    status
}

/// Say what is wrong with logs, once.
fn tell(journal: &mut Journal) {
    for text in journal.wrong.drain(..) {
        bu_sys::eprintln!("{}: {}", crate::NAME, crate::safe(&text));
    }
}

fn page(o: &Options, write: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<u8> {
    bu_page::show_from(o.pager, o.end, write).map(|()| 0)
}

fn look(o: &Options) -> Look {
    let mut look = Look::new(o.format, crate::zone(o.utc));
    look.terminal = io::stdout().is_terminal();
    look.colors = bu_page::colors();
    look.all = o.all;
    look.width = o.cut.then(|| bu_page::columns().unwrap_or(80));
    look.host = o.host;
    look.fields.clone_from(&o.fields);
    look
}

/// The messages that -n leaves in the order in which they are shown. Only those that wait for their turn are in memory:
/// the last ones are read from the end. From a cursor on, the first ones are counted.
fn chosen<'b, 'a: 'b>(
    o: &Options,
    journal: &'b mut Journal,
    ask: &dyn Fn(bool, usize) -> Ask<'a>,
    from: Option<(&'a Cursor, bool)>,
) -> io::Result<Box<dyn Iterator<Item = Entry> + 'b>> {
    let (back, most) = match o.lines {
        Some(Lines::Last(wanted) | Lines::First(wanted)) if from.is_some() => (o.reverse, wanted),
        Some(Lines::Last(wanted)) => (true, wanted),
        Some(Lines::First(wanted)) => (false, wanted),
        _ => (o.reverse, usize::MAX),
    };
    let found = journal.read(Ask {
        from,
        ..ask(back, most)
    })?;
    if back == o.reverse {
        return Ok(Box::new(found));
    }
    let found: Vec<_> = found.collect();
    Ok(Box::new(found.into_iter().rev()))
}

fn messages<'a>(
    o: &Options,
    journal: &mut Journal,
    ask: &dyn Fn(bool, usize) -> Ask<'a>,
) -> Result<u8, Failed> {
    let mut look = look(o);
    let place = place(o)?;
    let wrong = || Wrong::Says("Failed to seek to cursor: Invalid argument".into());
    let cursor = place
        .as_ref()
        .map(|(text, _)| Cursor::read(text).ok_or_else(wrong));
    let cursor = cursor.transpose()?;
    let from = cursor
        .as_ref()
        .zip(place.as_ref().map(|(_, inclusive)| *inclusive));
    // The last message that was shown.
    let mut last = None;
    if o.follow {
        return follow(o, journal, &mut look, ask, from, &mut last);
    }
    let words = !matches!(
        o.format,
        Format::Cat
            | Format::Json
            | Format::JsonPretty
            | Format::JsonSse
            | Format::JsonSeq
            | Format::Export
    );
    let ask = |back, most| {
        let ask = ask(back, most);
        Ask { from: None, ..ask }
    };
    let mut found = chosen(o, journal, &ask, from)?.peekable();
    let some = found.peek().is_some();
    page(o, |out| {
        if !some && words && !o.quiet {
            writeln!(out, "-- No entries --")?;
        }
        for entry in found {
            look.show(out, &entry)?;
            last = Some(entry);
        }
        // Where nothing is new, the place is still the one that was given.
        let last = last.as_ref().map(Entry::cursor);
        let last = last.or_else(|| place.as_ref().map(|(text, _)| text.clone()));
        if let Some(cursor) = last.filter(|_| o.show_cursor) {
            writeln!(out, "-- cursor: {}", crate::safe(&cursor))?;
        }
        Ok(())
    })?;
    keep(o, last.as_ref())?;
    Ok(u8::from(!some && o.pattern.is_some()))
}

/// Leaves the place for the next call.
fn keep(o: &Options, last: Option<&Entry>) -> Result<(), Wrong> {
    match o.cursor_file.as_ref().zip(last) {
        Some((path, last)) => cursors::store(path, &last.cursor()),
        None => Ok(()),
    }
}

/// Show what comes, until somebody ends this.
fn follow<'a>(
    o: &Options,
    journal: &mut Journal,
    look: &mut Look,
    ask: &dyn Fn(bool, usize) -> Ask<'a>,
    from: Option<(&Cursor, bool)>,
    last: &mut Option<Entry>,
) -> Result<u8, Failed> {
    let mut out = io::BufWriter::new(bu_sys::stdout());
    let mut show = |entry: Entry, out: &mut dyn Write| {
        look.show(out, &entry)?;
        *last = Some(entry);
        io::Result::Ok(())
    };
    if from.is_some() {
        // All that came since then, whatever -n says: nobody would see the others.
        let ask = Ask {
            from,
            ..ask(false, usize::MAX)
        };
        journal
            .read(ask)?
            .try_for_each(|entry| show(entry, &mut out))?;
    } else {
        chosen(o, journal, ask, None)?.try_for_each(|entry| show(entry, &mut out))?;
    }
    out.flush()?;
    // Whoever ends this ends it at once, so the place is left after each step.
    keep(o, last.take().as_ref())?;
    loop {
        tell(journal);
        std::thread::sleep(PAUSE);
        for entry in journal.more(&ask(false, 0))? {
            look.show(&mut out, &entry)?;
            *last = Some(entry);
        }
        out.flush()?;
        keep(o, last.take().as_ref())?;
    }
}

fn boots<'a>(
    o: &Options,
    journal: &mut Journal,
    ask: &dyn Fn(bool, usize) -> Ask<'a>,
) -> io::Result<u8> {
    let ids: Vec<_> = journal.boots.iter().map(|boot| boot.id.clone()).collect();
    let count = ids.len();
    // Since when, and until when, each has messages.
    let mut times: Vec<Option<(i64, i64)>> = vec![None; count];
    for entry in journal.read(ask(false, usize::MAX))? {
        let boot = ids.iter().rposition(|id| Some(id) == entry.boot.as_ref());
        if let Some((boot, at)) = boot.zip(entry.at) {
            let first = times[boot].map_or(at, |(first, _)| first);
            times[boot] = Some((first, at));
        }
    }
    let rows = times
        .iter()
        .enumerate()
        .filter_map(|(boot, times)| times.map(|times| (boot, times)));
    let mut rows: Vec<_> = rows.collect();
    match o.lines {
        Some(Lines::Last(wanted)) => drop(rows.drain(..rows.len().saturating_sub(wanted))),
        Some(Lines::First(wanted)) => rows.truncate(wanted),
        _ => {}
    }
    if o.reverse {
        rows.reverse();
    }
    let id = |boot: usize| ids[boot].to_string();
    let index = |boot: usize| boot as i64 + 1 - count as i64;
    if matches!(o.format, Format::Json | Format::JsonPretty) {
        // A tab at each step, and the fields in this order, as systemd prints them.
        let pretty = o.format == Format::JsonPretty;
        let rows = rows.iter().map(|&(boot, (first, last))| {
            let id = Json::from(id(boot));
            match pretty {
                true => format!("\t{{\n\t\t\"index\" : {},\n\t\t\"boot_id\" : {id},\n\t\t\"first_entry\" : {first},\n\t\t\"last_entry\" : {last}\n\t}}", index(boot)),
                false => format!("{{\"index\":{},\"boot_id\":{id},\"first_entry\":{first},\"last_entry\":{last}}}", index(boot)),
            }
        });
        let rows: Vec<_> = rows.collect();
        let text = if pretty {
            format!("[\n{}\n]", rows.join(",\n"))
        } else {
            format!("[{}]", rows.join(","))
        };
        return page(o, |out| writeln!(out, "{text}"));
    }
    let stamp = |at: i64| bu_service::stamp((at / 1000).max(0) as u64, &look(o).zone);
    let rows = rows.iter().map(|&(boot, (first, last))| {
        [index(boot).to_string(), id(boot), stamp(first), stamp(last)]
    });
    let mut rows: Vec<_> = rows.collect();
    if !o.quiet {
        rows.insert(
            0,
            ["IDX", "BOOT ID", "FIRST ENTRY", "LAST ENTRY"].map(str::to_owned),
        );
    }
    let wide = |column: usize| rows.iter().map(|row| row[column].len()).max().unwrap_or(0);
    let [a, b, c] = [wide(0), wide(1), wide(2)];
    page(o, |out| {
        rows.iter().try_for_each(|[index, id, first, last]| {
            writeln!(out, "{index:>a$} {id:<b$} {first:<c$} {last}")
        })
    })
}
