//! What journalctl prints: messages, those that come while it waits, and what there is to ask for.
use crate::{Do, Lines, Options};
use bu_journal::{Ask, Entry, Format, Journal, Look};
use bu_json::Json;
use std::{
    collections::BTreeSet,
    io::{self, IsTerminal, Write},
    rc::Rc,
    time::Duration,
};

/// How often to look for more with -f.
const PAUSE: Duration = Duration::from_millis(250);

/// Which of the starts the word means: 0 is the last one, -1 the one before it, and 1 the first.
fn boot(journal: &Journal, word: &str) -> Option<usize> {
    let boots = &journal.boots;
    let id = |id: &str| boots.iter().position(|boot| &*boot.id == id);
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
    if let Some(index) = boot(journal, word) {
        return Ok(Some(journal.boots[index].id.clone()));
    }
    let shown = word
        .parse::<i64>()
        .map_or_else(|_| format!("{word}+0"), |n| format!("{n:+}"));
    Err(format!(
        "No journal boot entry found for the specified boot ({shown})."
    ))
}

pub fn show(o: &Options, journal: &mut Journal) -> io::Result<u8> {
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
    };
    let status = match &o.what {
        Do::Show | Do::Usage => messages(o, journal, &ask),
        Do::Boots => boots(o, journal, &ask),
        Do::Fields => {
            let mut names = BTreeSet::new();
            for entry in journal.read(ask(false, usize::MAX))? {
                names.extend(entry?.fields().into_iter().map(|(name, _)| name));
            }
            page(o, |out| {
                names.iter().try_for_each(|name| writeln!(out, "{name}"))
            })
        }
        Do::Values(field) => {
            let mut values = BTreeSet::new();
            for entry in journal.read(ask(false, usize::MAX))? {
                let fields = entry?.fields().into_iter();
                values.extend(fields.filter(|(name, _)| name == field).map(|(_, v)| v));
            }
            page(o, |out| {
                for value in &values {
                    out.write_all(&bu_journal::visible(value, io::stdout().is_terminal()))?;
                    out.write_all(b"\n")?;
                }
                Ok(())
            })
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
/// the last ones are read from the end.
fn chosen<'b, 'a: 'b>(
    o: &Options,
    journal: &'b mut Journal,
    ask: &dyn Fn(bool, usize) -> Ask<'a>,
) -> io::Result<Box<dyn Iterator<Item = io::Result<Entry>> + 'b>> {
    let (back, most) = match o.lines {
        Some(Lines::Last(wanted)) => (true, wanted),
        Some(Lines::First(wanted)) => (false, wanted),
        _ => (o.reverse, usize::MAX),
    };
    let found = journal.read(ask(back, most))?;
    if back == o.reverse {
        return Ok(Box::new(found));
    }
    let found = found.collect::<io::Result<Vec<_>>>()?;
    Ok(Box::new(found.into_iter().rev().map(Ok)))
}

fn messages<'a>(
    o: &Options,
    journal: &mut Journal,
    ask: &dyn Fn(bool, usize) -> Ask<'a>,
) -> io::Result<u8> {
    let mut look = look(o);
    if o.follow {
        return follow(o, journal, &mut look, ask);
    }
    let words = !matches!(
        o.format,
        Format::Cat | Format::Json | Format::JsonPretty | Format::JsonSse | Format::JsonSeq
    );
    let mut found = chosen(o, journal, ask)?.peekable();
    if found.peek().is_none() {
        if words && !o.quiet {
            bu_sys::println!("-- No entries --");
        }
        return Ok(u8::from(o.pattern.is_some()));
    }
    page(o, |out| found.try_for_each(|entry| look.show(out, &entry?)))
}

/// Show what comes, until somebody ends this.
fn follow<'a>(
    o: &Options,
    journal: &mut Journal,
    look: &mut Look,
    ask: &dyn Fn(bool, usize) -> Ask<'a>,
) -> io::Result<u8> {
    let mut out = io::BufWriter::new(bu_sys::stdout());
    match o.lines {
        // The others are read too: what comes is after them.
        Some(Lines::First(wanted)) => {
            for (index, entry) in journal.read(ask(false, usize::MAX))?.enumerate() {
                let entry = entry?;
                if index < wanted {
                    look.show(&mut out, &entry)?;
                }
            }
        }
        _ => chosen(o, journal, ask)?.try_for_each(|entry| look.show(&mut out, &entry?))?,
    }
    out.flush()?;
    loop {
        tell(journal);
        std::thread::sleep(PAUSE);
        for entry in journal.more(&|name| o.logs(name))? {
            if o.takes(&entry) {
                look.show(&mut out, &entry)?;
            }
        }
        out.flush()?;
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
        let entry = entry?;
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
