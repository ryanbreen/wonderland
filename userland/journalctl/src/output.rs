//! What journalctl prints: messages, those that come while it waits, and what there is to ask for.
use crate::{Do, Lines, Options};
use bu_journal::{Entry, Format, Journal, Look};
use bu_json::Json;
use std::{
    io::{self, IsTerminal, Write},
    ops::Range,
    time::Duration,
};

/// How often to look for more with -f.
const PAUSE: Duration = Duration::from_millis(250);

/// Which of the starts the word means: 0 is the last one, -1 the one before it, and 1 the first.
fn boot(journal: &Journal, word: &str) -> Option<usize> {
    let boots = &journal.boots;
    let id = |id: &str| boots.iter().position(|boot| boot.id.as_deref() == Some(id));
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

/// The messages that are asked for.
fn chosen(o: &Options, journal: &mut Journal) -> io::Result<Result<Vec<Entry>, String>> {
    let word = o
        .boot
        .as_deref()
        .or(o.kernel.then_some("0"))
        .filter(|word| *word != "all");
    let only = match word {
        None => None,
        Some(word) => match boot(journal, word) {
            Some(index) => Some(index),
            None => {
                let shown = word
                    .parse::<i64>()
                    .map_or_else(|_| format!("{word}+0"), |n| format!("{n:+}"));
                return Ok(Err(format!(
                    "No journal boot entry found for the specified boot ({shown})."
                )));
            }
        },
    };
    let start = only.map(|index| journal.boots[index].start);
    let mut entries = journal.read(&|name| o.logs(name), o.since.max(start))?;
    entries.retain(|entry| {
        only.is_none_or(|index| entry.boot == Some(index)) && o.takes(entry, journal)
    });
    Ok(Ok(entries))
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
    let entries = match chosen(o, journal)? {
        Ok(entries) => entries,
        Err(text) => {
            bu_sys::eprintln!("{text}");
            return Ok(1);
        }
    };
    match &o.what {
        Do::Show | Do::Usage => messages(o, journal, entries),
        Do::Boots => boots(o, journal, &entries),
        Do::Fields => {
            let mut names: Vec<_> = entries
                .iter()
                .flat_map(|e| e.fields(&journal.boots))
                .map(|(name, _)| name)
                .collect();
            names.sort_unstable();
            names.dedup();
            let all = names
                .iter()
                .map(|name| format!("{name}\n"))
                .collect::<String>();
            page(o, |out| out.write_all(all.as_bytes()))
        }
        Do::Values(field) => {
            let fields = entries.iter().flat_map(|e| e.fields(&journal.boots));
            let mut values: Vec<_> = fields
                .filter(|(name, _)| name == field)
                .map(|(_, value)| value)
                .collect();
            values.sort_unstable();
            values.dedup();
            page(o, |out| {
                for value in &values {
                    out.write_all(&bu_journal::visible(value, io::stdout().is_terminal()))?;
                    out.write_all(b"\n")?;
                }
                Ok(())
            })
        }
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

/// Which of so many messages -n leaves.
fn part(lines: Option<Lines>, count: usize) -> Range<usize> {
    match lines {
        Some(Lines::Last(wanted)) => count.saturating_sub(wanted)..count,
        Some(Lines::First(wanted)) => 0..wanted.min(count),
        _ => 0..count,
    }
}

fn messages(o: &Options, journal: &mut Journal, entries: Vec<Entry>) -> io::Result<u8> {
    let mut look = look(o);
    let entries = &entries[part(o.lines, entries.len())];
    if o.follow {
        return follow(o, journal, &mut look, entries);
    }
    let words = !matches!(
        o.format,
        Format::Cat | Format::Json | Format::JsonPretty | Format::JsonSse | Format::JsonSeq
    );
    if entries.is_empty() {
        if words && !o.quiet {
            bu_sys::println!("-- No entries --");
        }
        return Ok(u8::from(o.pattern.is_some()));
    }
    page(o, |out| {
        let mut one = |entry: &Entry| look.show(out, entry, &journal.boots);
        match o.reverse {
            true => entries.iter().rev().try_for_each(&mut one),
            false => entries.iter().try_for_each(&mut one),
        }
    })
}

/// Show what comes, until somebody ends this.
fn follow(
    o: &Options,
    journal: &mut Journal,
    look: &mut Look,
    entries: &[Entry],
) -> io::Result<u8> {
    let mut out = io::BufWriter::new(bu_sys::stdout());
    entries
        .iter()
        .try_for_each(|entry| look.show(&mut out, entry, &journal.boots))?;
    out.flush()?;
    loop {
        std::thread::sleep(PAUSE);
        for entry in journal.more(&|name| o.logs(name))? {
            if o.takes(&entry, journal) {
                look.show(&mut out, &entry, &journal.boots)?;
            }
        }
        out.flush()?;
    }
}

fn boots(o: &Options, journal: &Journal, entries: &[Entry]) -> io::Result<u8> {
    let count = journal.boots.len();
    // Since when, and until when, each has messages.
    let mut times: Vec<Option<(i64, i64)>> = vec![None; count];
    for entry in entries {
        if let Some((boot, at)) = entry.boot.zip(entry.at) {
            let (first, last) = times[boot].unwrap_or((at, at));
            times[boot] = Some((first.min(at), last.max(at)));
        }
    }
    let rows = times
        .iter()
        .enumerate()
        .filter_map(|(boot, times)| times.map(|times| (boot, times)));
    let mut rows: Vec<_> = rows.collect();
    rows = rows[part(o.lines, rows.len())].to_vec();
    if o.reverse {
        rows.reverse();
    }
    let id = |boot: usize| journal.boots[boot].id.as_deref().unwrap_or("-").to_owned();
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
