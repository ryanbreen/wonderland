//! Lists of services, and the short questions about them.
use crate::{matches, named, Named, Options};
use bu_service::{Service, System};
use std::io::{self, Write};

/// Rows below headings, each column as wide as its widest cell. The last one has no end to fill.
pub fn table(
    out: &mut dyn Write,
    headings: Option<&[&str]>,
    right: &[usize],
    rows: &[Vec<String>],
) -> io::Result<()> {
    let headings = headings.map(|h| h.iter().map(|&cell| cell.to_owned()).collect::<Vec<_>>());
    let rows: Vec<_> = headings.iter().chain(rows).collect();
    let count = rows.iter().map(|row| row.len()).max().unwrap_or(0);
    let wide = |column: usize| {
        rows.iter()
            .map(|row| row[column].chars().count())
            .max()
            .unwrap_or(0)
    };
    let widths: Vec<_> = (0..count).map(wide).collect();
    for row in rows {
        let mut line = String::new();
        for (index, cell) in row.iter().enumerate() {
            let width = widths[index];
            match () {
                () if right.contains(&index) => line += &format!("{cell:>width$}"),
                () if index + 1 < count => line += &format!("{cell:<width$}"),
                () => line += cell,
            }
            if index + 1 < count {
                line.push(' ');
            }
        }
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// The states that --state and --type ask for.
fn asked(options: &Options, service: &Service) -> bool {
    let active = service.active();
    let is = |state: &String| state == active.active || state == active.sub || state == "loaded";
    options.states.is_empty() || options.states.iter().any(is)
}

const LEGEND: &str = "
Legend: LOAD   → Reflects whether the unit definition was properly loaded.
        ACTIVE → The high-level unit activation state, i.e. generalization of SUB.
        SUB    → The low-level unit activation state, values depend on unit type.
";

/// What init has, but for those that do not run.
pub fn units(options: &Options, system: &System, patterns: &[&str]) -> io::Result<u8> {
    let hides = !options.all && options.states.is_empty();
    let mut found: Vec<_> = system
        .services
        .iter()
        .filter(|s| s.run.is_some() && asked(options, s))
        .collect();
    found.retain(|s| !hides || s.active().active != "inactive");
    found.retain(|s| patterns.is_empty() || patterns.iter().any(|p| matches(p, s)));
    found.sort_by(|a, b| a.name.cmp(&b.name));
    let mark = |s: &Service| match s.active().sub {
        _ if options.plain => "",
        "failed" | "auto-restart" => "● ",
        _ => "  ",
    };
    let rows = found.iter().map(|s| {
        let active = s.active();
        let load = if s.definition.is_some() {
            "loaded"
        } else {
            "not-found"
        };
        let command = if s.command().is_empty() {
            s.unit()
        } else {
            crate::safe(s.command())
        };
        vec![
            mark(s).to_owned() + &s.unit(),
            load.into(),
            active.active.into(),
            active.sub.into(),
            command,
        ]
    });
    let mut rows: Vec<_> = rows.collect();
    if let Some(columns) = bu_page::columns().filter(|_| !options.full && terminal()) {
        let used: usize = (0..4)
            .map(|i| {
                rows.iter()
                    .map(|r| r[i].chars().count() + 1)
                    .max()
                    .unwrap_or(0)
            })
            .sum();
        for row in &mut rows {
            row[4] = shorter(&row[4], columns.saturating_sub(used).max(11));
        }
    }
    let first = if options.plain { "UNIT" } else { "  UNIT" };
    let headings = [first, "LOAD", "ACTIVE", "SUB", "DESCRIPTION"];
    bu_page::show(options.pager, |out| {
        table(out, options.legend.then_some(&headings), &[], &rows)?;
        if !options.legend {
            return Ok(());
        }
        if !rows.is_empty() {
            write!(out, "{LEGEND}")?;
        }
        let hint = if hides {
            " Pass --all to see loaded but inactive units, too."
        } else {
            ""
        };
        writeln!(out, "\n{} loaded units listed.{hint}", rows.len())?;
        if options.states.is_empty() {
            writeln!(
                out,
                "To show all installed unit files use 'systemctl list-unit-files'."
            )?;
        }
        Ok(())
    })?;
    Ok(0)
}

pub fn terminal() -> bool {
    io::IsTerminal::is_terminal(&io::stdout())
}

/// The text in so many columns, with a sign that there is more.
pub fn shorter(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.into();
    }
    text.chars().take(width - 1).chain(['…']).collect()
}

/// What the tables have.
pub fn files(options: &Options, system: &System, patterns: &[&str]) -> io::Result<u8> {
    let mut found: Vec<_> = system
        .services
        .iter()
        .filter(|s| s.definition.is_some())
        .collect();
    let state = |s: &Service| options.states.iter().any(|state| state == s.enablement());
    found.retain(|s| options.states.is_empty() || state(s));
    found.retain(|s| patterns.is_empty() || patterns.iter().any(|p| matches(p, s)));
    found.sort_by(|a, b| a.name.cmp(&b.name));
    // Init starts each service that nobody has disabled.
    let rows: Vec<_> = found
        .iter()
        .map(|s| vec![s.unit(), s.enablement().into(), "enabled".into()])
        .collect();
    bu_page::show(options.pager, |out| {
        table(
            out,
            options.legend.then_some(&["UNIT FILE", "STATE", "PRESET"]),
            &[],
            &rows,
        )?;
        if options.legend {
            writeln!(out, "\n{} unit files listed.", rows.len())?;
        }
        Ok(())
    })?;
    Ok(u8::from(rows.is_empty() && !patterns.is_empty()))
}

/// is-active, is-failed, and is-enabled: a word for each name, and a status for scripts.
pub fn is(options: &Options, system: &System, verb: &str, names: &[&str]) -> u8 {
    let say = |word: &str| {
        if !options.quiet {
            bu_sys::println!("{word}");
        }
    };
    if names.is_empty() {
        let (word, failed) = crate::overall(system);
        say(word);
        return u8::from(failed == 0);
    }
    let found = named(system, names);
    let some = found.iter().any(|name| matches!(name, Named::Found(_)));
    let mut good = false;
    for name in &found {
        let word = match (name, verb) {
            (Named::Found(service), "is-enabled") => service.enablement(),
            (Named::Found(service), _) => service.active().active,
            (Named::Missing(_), "is-enabled") => "not-found",
            (Named::Missing(_), _) => "inactive",
        };
        say(word);
        good |= match verb {
            "is-active" => word == "active",
            "is-failed" => word == "failed",
            _ => word.starts_with("enabled"),
        };
    }
    match verb {
        _ if good => 0,
        _ if !some => 4,
        "is-active" => 3,
        _ => 1,
    }
}

/// The lines of one service in the table of this system, below the name of the file.
pub fn stanza(name: &str) -> io::Result<String> {
    let system = System::read(std::path::Path::new("/"))?;
    let found = system
        .find(name)
        .and_then(|service| service.definition.as_ref());
    let definition = found.ok_or(io::ErrorKind::NotFound)?;
    Ok(format!("# {}\n{}", definition.file, definition.text))
}

/// The lines of each service in its table.
pub fn cat(options: &Options, system: &System, names: &[&str]) -> io::Result<u8> {
    let mut text = String::new();
    for name in named(system, names) {
        let definition = match &name {
            Named::Found(Service {
                definition: Some(definition),
                ..
            }) => definition,
            Named::Found(service) => {
                bu_sys::eprintln!("No files found for {}.", service.unit());
                return Ok(1);
            }
            Named::Missing(unit) => {
                bu_sys::eprintln!("No files found for {unit}.");
                return Ok(1);
            }
        };
        let space = if text.is_empty() { "" } else { "\n" };
        text += &format!("{space}# {}\n{}", definition.file, definition.text);
    }
    let terminal = terminal();
    bu_page::show(options.pager, |out| {
        for line in text.lines() {
            out.write_all(&bu_journal::visible(line.as_bytes(), terminal))?;
            out.write_all(b"\n")?;
        }
        Ok(())
    })?;
    Ok(0)
}
