//! Lists of units, sockets, timers, paths, mounts on demand, jobs, and machines, and the short
//! questions about units.
use super::{
    init::SILENT, manager::refused, manager::Manager, manager::Row, page, times, Did, Options,
};
use crate::{list::table, safe};
use bu_dbus::Value;
use bu_json::Json;
use std::{cmp::Ordering, fmt::Write, time::Duration};

/// The states of loading, which --type takes as well.
pub const LOADS: &[&str] = &[
    "stub",
    "loaded",
    "not-found",
    "bad-setting",
    "error",
    "merged",
    "masked",
];

/// The states of each kind, by --state=help.
const STATES: &[(&str, &[&str])] = &[
    ("unit load", LOADS),
    (
        "unit active",
        &[
            "active",
            "reloading",
            "inactive",
            "failed",
            "activating",
            "deactivating",
            "maintenance",
            "refreshing",
        ],
    ),
    (
        "unit file",
        &[
            "enabled",
            "enabled-runtime",
            "linked",
            "linked-runtime",
            "alias",
            "masked",
            "masked-runtime",
            "static",
            "disabled",
            "indirect",
            "generated",
            "transient",
            "bad",
        ],
    ),
    (
        "automount unit sub",
        &["dead", "waiting", "running", "failed"],
    ),
    ("device unit sub", &["dead", "tentative", "plugged"]),
    (
        "mount unit sub",
        &[
            "dead",
            "mounting",
            "mounting-done",
            "mounted",
            "remounting",
            "unmounting",
            "remounting-sigterm",
            "remounting-sigkill",
            "unmounting-sigterm",
            "unmounting-sigkill",
            "failed",
            "cleaning",
        ],
    ),
    ("path unit sub", &["dead", "waiting", "running", "failed"]),
    (
        "scope unit sub",
        &[
            "dead",
            "start-chown",
            "running",
            "abandoned",
            "stop-sigterm",
            "stop-sigkill",
            "failed",
        ],
    ),
    (
        "service unit sub",
        &[
            "dead",
            "condition",
            "start-pre",
            "start",
            "start-post",
            "running",
            "exited",
            "reload",
            "reload-signal",
            "reload-notify",
            "mounting",
            "stop",
            "stop-watchdog",
            "stop-sigterm",
            "stop-sigkill",
            "stop-post",
            "final-watchdog",
            "final-sigterm",
            "final-sigkill",
            "failed",
            "dead-before-auto-restart",
            "failed-before-auto-restart",
            "dead-resources-pinned",
            "auto-restart",
            "auto-restart-queued",
            "cleaning",
        ],
    ),
    ("slice unit sub", &["dead", "active"]),
    (
        "socket unit sub",
        &[
            "dead",
            "start-pre",
            "start-chown",
            "start-post",
            "listening",
            "running",
            "stop-pre",
            "stop-pre-sigterm",
            "stop-pre-sigkill",
            "stop-post",
            "final-sigterm",
            "final-sigkill",
            "failed",
            "cleaning",
        ],
    ),
    (
        "swap unit sub",
        &[
            "dead",
            "activating",
            "activating-done",
            "active",
            "deactivating",
            "deactivating-sigterm",
            "deactivating-sigkill",
            "failed",
            "cleaning",
        ],
    ),
    ("target unit sub", &["dead", "active"]),
    (
        "timer unit sub",
        &["dead", "waiting", "running", "elapsed", "failed"],
    ),
];

pub fn states() {
    let mut text = String::new();
    for (kind, states) in STATES {
        let gap = if text.is_empty() { "" } else { "\n" };
        // "substates" is one word, and the others are two.
        let word = if kind.ends_with("sub") {
            "states"
        } else {
            " states"
        };
        text += &format!("{gap}Available {kind}{word}:\n{}\n", states.join("\n"));
    }
    bu_sys::print!("{text}");
}

/// By type, and then by name.
pub fn order(a: &Row, b: &Row) -> Ordering {
    by_name(&a.name, &b.name)
}
pub fn by_name(a: &str, b: &str) -> Ordering {
    let key = |name: &str| {
        let kind = name.rsplit('.').next().unwrap_or_default().to_owned();
        (kind, name.to_ascii_lowercase(), name.to_owned())
    };
    key(a).cmp(&key(b))
}

/// Whether a list has the unit: of a wanted type, and running, or with something to do.
pub fn shown(o: &Options, row: &Row) -> bool {
    let kind = o.types.is_empty() || o.types.iter().any(|kind| kind == row.kind());
    let all = o.all || !o.states.is_empty();
    let lives = row.active != "inactive" || row.job > 0;
    kind && (all || (lives && row.following.is_empty()))
}

fn json(o: &Options) -> bool {
    o.output.starts_with("json")
}
fn legend(o: &Options) -> bool {
    o.legend.unwrap_or(!o.quiet)
}

/// Rows of names and values as JSON: on one line, or with -o json-pretty each on its own.
pub fn print_json(o: &Options, rows: &[Vec<(&str, Json)>]) -> Did<u8> {
    let pretty = o.output == "json-pretty";
    let [line, deep, deeper, colon] = if pretty {
        ["\n", "\t", "\t\t", " : "]
    } else {
        ["", "", "", ":"]
    };
    let object = |row: &Vec<(&str, Json)>| {
        let fields = row
            .iter()
            .map(|(name, value)| format!("{deeper}\"{name}\"{colon}{value}"));
        let fields: Vec<_> = fields.collect();
        format!(
            "{deep}{{{line}{}{line}{deep}}}",
            fields.join(&format!(",{line}"))
        )
    };
    let rows: Vec<_> = rows.iter().map(object).collect();
    let text = if rows.is_empty() {
        "[]\n".into()
    } else {
        format!("[{line}{}{line}]\n", rows.join(&format!(",{line}")))
    };
    page(o, &text)?;
    Ok(0)
}

/// Names with values, as one object.
pub fn print_object(o: &Options, pairs: &[(&str, Json)]) -> Did<u8> {
    let (line, deep, colon) = match &*o.output {
        "json-pretty" => ("\n", "\t", " : "),
        _ => ("", "", ":"),
    };
    let pairs = pairs
        .iter()
        .map(|(name, value)| format!("{deep}{}{colon}{value}", Json::from(*name)));
    let pairs = pairs.collect::<Vec<_>>().join(&format!(",{line}"));
    page(o, &format!("{{{line}{pairs}{line}}}\n"))?;
    Ok(0)
}

/// A table with the count below it, and what else there is.
fn show(o: &Options, heads: &[&str], right: &[usize], rows: &[Vec<String>], what: &str) -> Did<u8> {
    let mut out = Vec::new();
    let written = table(&mut out, legend(o).then_some(heads), right, rows);
    if written.is_err() {
        return Err(1);
    }
    let mut text = String::from_utf8_lossy(&out).into_owned();
    if legend(o) {
        text += &format!("\n{} {what} listed.\n", rows.len());
        if !o.all {
            text += &format!("Pass --all to see loaded but inactive {what}, too.\n");
        }
    }
    page(o, &text)?;
    Ok(0)
}

fn dash(text: String) -> String {
    if text.is_empty() {
        "-".into()
    } else {
        text
    }
}

pub fn units(o: &Options, words: &[&str]) -> Did<u8> {
    let mut found = Vec::new();
    for (within, mut manager) in Manager::all(o)? {
        let patterns: Vec<_> = if o.with_dependencies {
            let names = manager.names(o, words, "service")?;
            manager.with_dependencies(o, names)?
        } else {
            words.iter().map(|&word| word.to_owned()).collect()
        };
        let mut rows = manager.units(&o.states, &patterns)?;
        rows.retain(|row| shown(o, row));
        rows.sort_by(order);
        rows.iter_mut()
            .for_each(|row| row.name.insert_str(0, &within));
        found.extend(rows);
    }
    let jobs = found.iter().any(|row| row.job > 0);
    if json(o) {
        let row = |row: &Row| {
            let mut fields = vec![
                ("unit", Json::from(&*row.name)),
                ("load", Json::from(&*row.load)),
                ("active", Json::from(&*row.active)),
                ("sub", Json::from(&*row.sub)),
            ];
            if jobs {
                fields.push(("job", Json::from(&*row.job_type)));
            }
            fields.push(("description", Json::from(&*row.description)));
            fields
        };
        return print_json(o, &found.iter().map(row).collect::<Vec<_>>());
    }
    let paint = super::status::Paint::new();
    let mark = |row: &Row| {
        let bad = ["not-found", "bad-setting", "error", "masked"].contains(&&*row.load);
        let color = match &*row.active {
            _ if o.plain => return String::new(),
            _ if bad => "failed",
            state @ ("failed" | "activating" | "deactivating" | "reloading" | "refreshing"
            | "maintenance") => state,
            _ => return "  ".into(),
        };
        paint.state(color, super::dot()) + " "
    };
    let rows = found.iter().map(|row| {
        let mut cells = vec![safe(&row.name), row.load.clone(), row.active.clone()];
        cells.push(row.sub.clone());
        if jobs {
            cells.push(row.job_type.clone());
        }
        cells.push(safe(&row.description));
        cells
    });
    let mut rows: Vec<_> = rows.collect();
    let heads = ["UNIT", "LOAD", "ACTIVE", "SUB", "JOB", "DESCRIPTION"];
    let mut heads: Vec<_> = heads
        .iter()
        .copied()
        .filter(|h| jobs || *h != "JOB")
        .collect();
    let edge = if o.plain { "" } else { "  " };
    let first = format!("{edge}UNIT");
    fit(o, &mut rows, &heads, edge.len());
    for (row, cells) in found.iter().zip(&mut rows) {
        // The marks may have colors, whose bytes take no column of the terminal.
        let mark = mark(row);
        if paint.on() {
            cells[0] = format!(
                "{}{}",
                if mark.trim().is_empty() {
                    &*mark
                } else {
                    "\u{1}\u{1}"
                },
                cells[0]
            );
        } else {
            cells[0] = mark + &cells[0];
        }
    }
    heads[0] = &first;
    let mut out = Vec::new();
    if table(&mut out, legend(o).then_some(&heads[..]), &[], &rows).is_err() {
        return Err(1);
    }
    let mut text = String::from_utf8_lossy(&out).into_owned();
    if paint.on() {
        text = colored(&text, legend(o), &found, mark);
    }
    if legend(o) {
        if !rows.is_empty() {
            let arrow = super::arrow();
            let _ = write!(
                text,
                "
Legend: LOAD   {arrow} Reflects whether the unit definition was properly loaded.
        ACTIVE {arrow} The high-level unit activation state, i.e. generalization of SUB.
        SUB    {arrow} The low-level unit activation state, values depend on unit type.
"
            );
            if jobs {
                let _ = writeln!(text, "        JOB    {arrow} Pending job for the unit.");
            }
        }
        let every = !o.all && o.states.is_empty();
        let hint = if every {
            " Pass --all to see loaded but inactive units, too."
        } else {
            ""
        };
        let _ = writeln!(text, "\n{} loaded units listed.{hint}", rows.len());
        if o.states.is_empty() {
            text += "To show all installed unit files use 'systemctl list-unit-files'.\n";
        }
    }
    page(o, &text)?;
    Ok(0)
}

/// Puts the colored marks where two signs hold their place, and a line under the headings.
fn colored(text: &str, legend: bool, rows: &[Row], mark: impl Fn(&Row) -> String) -> String {
    let mut out = String::new();
    let mut rows = rows.iter();
    for (n, line) in text.lines().enumerate() {
        if n == 0 && legend {
            let _ = writeln!(out, "\x1b[4m{line}\x1b[0m");
            continue;
        }
        let mark = rows.next().map(&mark).unwrap_or_default();
        let _ = writeln!(out, "{}", line.replacen("\u{1}\u{1}", &mark, 1));
    }
    out
}

/// Cuts the last column at the edge of the terminal.
fn fit(o: &Options, rows: &mut [Vec<String>], heads: &[&str], edge: usize) {
    let terminal = crate::list::terminal() && !o.full;
    let Some(columns) = bu_page::columns().filter(|_| terminal) else {
        return;
    };
    let last = heads.len() - 1;
    let wide = |column: usize| {
        let cells = rows.iter().map(|row| row[column].chars().count());
        cells.chain([heads[column].len()]).max().unwrap_or(0) + 1
    };
    let used: usize = (0..last).map(wide).sum::<usize>() + edge;
    for row in rows {
        row[last] = crate::list::shorter(&row[last], columns.saturating_sub(used).max(11));
    }
}

/// A unit for the lists of what they do: its name there, its properties, and which manager has it.
type Unit = (String, super::manager::Properties, usize);

/// The units of one type.
fn typed(o: &Options, words: &[&str], kind: &str) -> Did<(Vec<Manager>, Vec<Unit>)> {
    let meant = words.iter().map(|&word| match super::is_glob(word) {
        true => word.to_owned(),
        false => super::meant(o, word, kind),
    });
    let meant = meant.collect::<Vec<_>>();
    let mut managers = Vec::new();
    let mut found = Vec::new();
    for (within, mut manager) in Manager::all(o)? {
        let mut rows = manager.units(&o.states, &meant)?;
        rows.retain(|row| row.kind() == kind && shown(o, row));
        rows.sort_by(order);
        for row in rows {
            if let Ok(own) = manager.properties(&row.path) {
                found.push((within.clone() + &row.name, own, managers.len()));
            }
        }
        managers.push(manager);
    }
    Ok((managers, found))
}

fn listed(value: &[Value]) -> Vec<(String, String)> {
    let pair = |value: &Value| {
        let [first, second] = value.items() else {
            return None;
        };
        Some((first.text()?.to_owned(), second.text()?.to_owned()))
    };
    value.iter().filter_map(pair).collect()
}

fn joined(words: &[&str]) -> String {
    dash(safe(&words.join(", ")))
}

fn or_null(text: &str) -> Json {
    if text == "-" {
        Json::Null
    } else {
        text.into()
    }
}

/// Rows for what sockets listen on, and for what paths wait for.
fn watched(o: &Options, words: &[&str], kind: &str, property: &str) -> Did<Vec<[String; 4]>> {
    let (_, found) = typed(o, words, kind)?;
    let mut rows = Vec::new();
    for (unit, properties, _) in &found {
        let triggers = joined(&properties.words("Triggers"));
        for (how, what) in listed(properties.items(property)) {
            rows.push([safe(&what), how, safe(unit), triggers.clone()]);
        }
    }
    // Paths come after everything else, in the order of their parts.
    let key = |row: &[String; 4]| {
        let parts = row[0].split('/').map(str::to_owned).collect::<Vec<_>>();
        (
            row[0].starts_with('/'),
            parts,
            row[1].clone(),
            row[2].clone(),
        )
    };
    rows.sort_by_key(key);
    Ok(rows)
}

pub fn sockets(o: &Options, words: &[&str]) -> Did<u8> {
    let rows = watched(o, words, "socket", "Listen")?;
    if json(o) {
        let row = |[listen, kind, unit, triggers]: &[String; 4]| {
            let mut fields = vec![("listen", Json::from(&**listen))];
            if o.show_types {
                fields.push(("type", Json::from(&**kind)));
            }
            fields.push(("unit", Json::from(&**unit)));
            fields.push(("activates", or_null(triggers)));
            fields
        };
        return print_json(o, &rows.iter().map(row).collect::<Vec<_>>());
    }
    let mut heads = vec!["LISTEN", "TYPE", "UNIT", "ACTIVATES"];
    let mut rows: Vec<_> = rows.into_iter().map(Vec::from).collect();
    if !o.show_types {
        heads.remove(1);
        for row in &mut rows {
            row.remove(1);
        }
    }
    show(o, &heads, &[], &rows, "sockets")
}

pub fn paths(o: &Options, words: &[&str]) -> Did<u8> {
    let rows = watched(o, words, "path", "Paths")?;
    if json(o) {
        let row = |[path, condition, unit, triggers]: &[String; 4]| {
            vec![
                ("path", Json::from(&**path)),
                ("condition", Json::from(&**condition)),
                ("unit", Json::from(&**unit)),
                ("activates", or_null(triggers)),
            ]
        };
        return print_json(o, &rows.iter().map(row).collect::<Vec<_>>());
    }
    let rows: Vec<_> = rows.into_iter().map(Vec::from).collect();
    let heads = ["PATH", "CONDITION", "UNIT", "ACTIVATES"];
    show(o, &heads, &[], &rows, "paths")
}

pub fn automounts(o: &Options, words: &[&str]) -> Did<u8> {
    let (mut managers, found) = typed(o, words, "automount")?;
    let mut rows = Vec::new();
    for (unit, own, manager) in &found {
        let place = own.text("Where").to_owned();
        let idle = own.number("TimeoutIdleUSec");
        let stem = own.text("Id").trim_end_matches("automount");
        let mount = managers[*manager].unit_properties(&format!("{stem}mount"));
        let mount = mount.unwrap_or_default();
        let what = mount.text("What").to_owned();
        let mounted = mount.text("ActiveState") == "active";
        rows.push((place, what, mounted, idle, unit.clone()));
    }
    rows.sort();
    if json(o) {
        let row =
            |(place, what, mounted, idle, unit): &(String, String, bool, Option<u64>, String)| {
                vec![
                    ("what", or_null(&dash(what.clone()))),
                    ("where", Json::from(&**place)),
                    ("mounted", Json::Bool(*mounted)),
                    ("idle_timeout", idle.map_or(Json::Null, Json::number)),
                    ("unit", Json::from(&**unit)),
                ]
            };
        return print_json(o, &rows.iter().map(row).collect::<Vec<_>>());
    }
    let rows = rows.into_iter().map(|(place, what, mounted, idle, unit)| {
        vec![
            dash(safe(&what)),
            safe(&place),
            if mounted { "yes" } else { "no" }.into(),
            idle.map_or("-".into(), |us| times::span(us, times::SECOND)),
            safe(&unit),
        ]
    });
    let heads = ["WHAT", "WHERE", "MOUNTED", "IDLE TIMEOUT", "UNIT"];
    show(o, &heads, &[], &rows.collect::<Vec<_>>(), "automounts")
}

/// When a timer elapses next: by the calendar, or by the clock that began with the system.
pub fn next(properties: &super::manager::Properties) -> Option<u64> {
    let real = properties.time("NextElapseUSecRealtime");
    let since = properties.time("NextElapseUSecMonotonic");
    let since = since.map(|at| {
        let (now, clock) = (times::now(), times::monotonic());
        (now + at).saturating_sub(clock)
    });
    match (real, since) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

pub fn timers(o: &Options, words: &[&str]) -> Did<u8> {
    let (managers, found) = typed(o, words, "timer")?;
    let mut rows = Vec::new();
    for (unit, own, _) in &found {
        let triggers = joined(&own.words("Triggers"));
        let next = next(own);
        // A timer without a time comes last.
        let key = next.unwrap_or(u64::MAX);
        let last = own.time("LastTriggerUSec");
        // For a program, a timer that never elapses again has no next time, and one that has no
        // time yet has 0. How long it is since the last time counts from the start of the system.
        let ends = own.get("NextElapseUSecMonotonic") == Some(&u64::MAX.into());
        let since = own.time("LastTriggerUSecMonotonic");
        rows.push((key, unit.clone(), next, last, triggers, ends, since));
    }
    rows.sort();
    if json(o) {
        let mut all = Vec::new();
        for (_, unit, next, last, triggers, ends, since) in &rows {
            let next = match next {
                None if *ends => Json::Null,
                at => Json::number(at.unwrap_or(0)),
            };
            all.push(vec![
                ("next", next.clone()),
                ("left", next),
                ("last", Json::number(last.unwrap_or(0))),
                ("passed", Json::number(since.unwrap_or(0))),
                ("unit", Json::from(&**unit)),
                ("activates", or_null(triggers)),
            ]);
        }
        return print_json(o, &all);
    }
    if managers[0].is_init() {
        // For people, the jobs of cron are among them.
        for (next, table, command) in crate::timers::cron(o.all, words) {
            let next = next.map(|at| at * times::SECOND);
            let key = next.unwrap_or(u64::MAX);
            rows.push((key, table, next, None, command, false, None));
        }
        rows.sort();
    }
    let now = times::now();
    let stamp = |at: Option<u64>| at.map_or("-".into(), |at| times::Stamp::Pretty.show(at));
    let rows = rows.into_iter().map(|(_, unit, next, last, triggers, ..)| {
        let left = match next {
            Some(at) if at > now => times::distance(at, now),
            _ => "-".into(),
        };
        vec![
            stamp(next),
            left,
            stamp(last),
            last.map_or("-".into(), |at| times::away(at, now)),
            safe(&unit),
            triggers,
        ]
    });
    let heads = ["NEXT", "LEFT", "LAST", "PASSED", "UNIT", "ACTIVATES"];
    show(o, &heads, &[1, 3], &rows.collect::<Vec<_>>(), "timers")
}

/// A job, as ListJobs has it: number, unit, type, and state.
fn job_rows(found: &[Value]) -> Vec<(u64, String, String, String)> {
    let rows = found.first().map(Value::items).unwrap_or_default();
    let row = |row: &Value| {
        let text = |n: usize| Some(row.items().get(n)?.text()?.to_owned());
        let number = row.items().first()?.number()?;
        Some((number, text(1)?, text(2)?, text(3)?))
    };
    rows.iter().filter_map(row).collect()
}

pub fn jobs(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let mut found = match manager.call("ListJobs", vec![]) {
        Ok(found) => job_rows(&found),
        Err(e) => return refused("Failed to list jobs", &e),
    };
    let wanted = |unit: &str| words.iter().any(|pattern| super::matches(pattern, unit));
    let which = if found.is_empty() {
        "running"
    } else {
        "listed"
    };
    found.retain(|(_, unit, ..)| words.is_empty() || wanted(unit));
    found.sort();

    if found.is_empty() {
        if legend(o) && !json(o) {
            bu_sys::println!("No jobs {which}.");
        }
        return Ok(0);
    }
    /// Takes the columns of a tab, until the table has its widths.
    const TAB: &str = "\u{1}\u{1}\u{1}\u{1}\u{1}\u{1}\u{1}\u{1}";
    let mut rows = Vec::new();
    for (id, unit, kind, state) in &found {
        rows.push(vec![
            id.to_string(),
            safe(unit),
            kind.clone(),
            state.clone(),
        ]);
        for (wanted, method, word) in [
            (o.before, "GetJobBefore", "waiting for job"),
            (o.after, "GetJobAfter", "blocking job"),
        ] {
            if !wanted {
                continue;
            }
            let id = u32::try_from(*id).unwrap_or(0);
            let others = manager.call(method, vec![id.into()]).unwrap_or_default();
            for (id, unit, kind, _) in job_rows(&others) {
                let branch = if super::unicode() { "└─" } else { "`-" };
                let what = format!("{TAB}{word} {id} ({}/{kind})", safe(&unit));
                rows.push(vec![branch.into(), what, "-".into(), "-".into()]);
            }
        }
    }
    let mut out = Vec::new();
    let heads = ["JOB", "UNIT", "TYPE", "STATE"];
    // As JSON is asked for, only the head and the count are left out.
    let legend = legend(o) && !json(o);
    if table(&mut out, legend.then_some(&heads), &[], &rows).is_err() {
        return Err(1);
    }
    let mut all = String::from_utf8_lossy(&out).replace(TAB, "\t");
    if legend {
        all += &format!("\n{} jobs listed.\n", found.len());
    }
    page(o, &all)?;
    Ok(0)
}

pub fn machines(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let own = match manager.own() {
        Ok(own) => own,
        Err(e) => return refused("Failed to query machine state", &e),
    };
    let host = o.host().map_or_else(super::status::hostname, str::to_owned);
    let mut found = vec![(host.clone(), format!("{host} (host)"), own)];
    let mut silent = false;
    for (name, manager) in Manager::containers(o) {
        // Without the right to ask, all that is known is that it is there.
        let own = manager.and_then(|mut manager| manager.own());
        silent |= own.is_err();
        found.push((name.clone(), name, own.unwrap_or_default()));
    }
    let wanted = |name: &str| words.is_empty() || words.iter().any(|w| super::matches(w, name));
    found.retain(|(name, ..)| wanted(name));
    let count = |own: &super::manager::Properties, name| own.number(name).unwrap_or(0);
    let state = |own: &super::manager::Properties| match own.text("SystemState") {
        "" => "n/a".to_owned(),
        state => state.to_owned(),
    };
    if json(o) {
        let row = |(_, name, own): &(String, String, super::manager::Properties)| {
            vec![
                ("name", Json::from(&**name)),
                ("state", Json::from(state(own))),
                ("failed", Json::number(count(own, "NFailedUnits"))),
                ("jobs", Json::number(count(own, "NJobs"))),
            ]
        };
        return print_json(o, &found.iter().map(row).collect::<Vec<_>>());
    }
    let paint = super::status::Paint::new();
    let rows = found.iter().map(|(_, name, own)| {
        let state = state(own);
        // Only a machine where something is wrong has a sign.
        let mark = match () {
            () if o.plain => "",
            () if state == "running" => "  ",
            () => &format!("{} ", super::dot()),
        };
        vec![
            format!("{mark}{}", safe(name)),
            state,
            count(own, "NFailedUnits").to_string(),
            count(own, "NJobs").to_string(),
        ]
    });
    let rows: Vec<_> = rows.collect();
    let first = if o.plain { "NAME" } else { "  NAME" };
    let mut out = Vec::new();
    let heads = [first, "STATE", "FAILED", "JOBS"];
    if table(&mut out, legend(o).then_some(&heads), &[], &rows).is_err() {
        return Err(1);
    }
    let mut text = String::from_utf8_lossy(&out).into_owned();
    if paint.on() {
        let dot = super::dot();
        let lines = text.lines().map(|line| match line.strip_prefix(dot) {
            Some(rest) => paint.state("failed", dot) + rest + "\n",
            None => format!("{line}\n"),
        });
        text = lines.collect();
    }
    if legend(o) {
        text += &format!("\n{} machines listed.\n", rows.len());
    }
    page(o, &text)?;
    if silent && !o.quiet && bu_sys::user_ids().1 != 0 {
        bu_sys::eprintln!("{}: only root can ask a container how it is", crate::NAME);
    }
    Ok(0)
}

/// is-active and is-failed: a word for each unit, and a status for scripts.
pub fn is(o: &Options, words: &[&str], good: &[&str], bad: u8) -> Did<u8> {
    // A manager that refuses a name has no such unit. One that does not answer has said nothing.
    fn known<T>(found: bu_dbus::Result<T>) -> Did<Option<T>> {
        match found {
            Ok(found) => Ok(Some(found)),
            Err(e @ bu_dbus::Error::Says(..)) if !["NoReply", SILENT].contains(&e.name()) => {
                Ok(None)
            }
            Err(e) => refused("Failed to retrieve unit state", &e),
        }
    }
    let mut manager = Manager::open(o)?;
    let names = manager.names(o, words, "service")?;
    manager.look(&names);
    let mut any = false;
    let mut some = false;
    for name in names {
        let path = known(manager.unit(&name))?;
        let mut ask = |property: &str| -> Did<Option<String>> {
            let Some(path) = &path else { return Ok(None) };
            let value = known(manager.get(path, property))?;
            Ok(value.and_then(|v| v.text().map(str::to_owned)))
        };
        let state = ask("ActiveState")?.unwrap_or("inactive".into());
        some |= ask("LoadState")?.is_some_and(|load| load != "not-found");
        if !o.quiet {
            bu_sys::println!("{}", safe(&state));
        }
        any |= good.contains(&&*state);
    }
    Ok(match (any, some) {
        (true, _) => 0,
        (_, true) => bad,
        _ => 4,
    })
}

/// is-failed for the whole system.
pub fn any_failed(o: &Options) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let state = match manager.property("SystemState") {
        Ok(state) => state.text().unwrap_or_default().to_owned(),
        Err(e) => return refused("Failed to query system state", &e),
    };
    if !o.quiet {
        bu_sys::println!("{}", safe(&state));
    }
    Ok(u8::from(state != "degraded"))
}

/// is-system-running, which has an answer even where no manager runs.
pub fn running(o: &Options) -> Did<u8> {
    let say = |state: &str| {
        if !o.quiet {
            bu_sys::println!("{}", safe(state));
        }
        Ok(u8::from(state != "running"))
    };
    if o.root().is_some() || o.here() && !o.user() && !super::booted() {
        return say("offline");
    }
    let mut manager = Manager::open(o)?;
    if o.wait && !manager.is_init() {
        // First the signals, and then the state, so that none is missed.
        let asked = manager.listen(false);
        if let Err(e) = asked.and_then(|()| manager.call("Subscribe", vec![])) {
            return refused("Failed to subscribe to the manager", &e);
        }
    }
    loop {
        let state = match manager.property("SystemState") {
            Ok(state) => state.text().unwrap_or_default().to_owned(),
            Err(e) => {
                let _ = say("unknown");
                return refused("Failed to query system state", &e);
            }
        };
        if !o.wait || !["initializing", "starting"].contains(&&*state) {
            return say(&state);
        }
        if manager.is_init() {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        loop {
            match manager.bus().and_then(|bus| bus.signal(None)) {
                Ok(Some(signal)) if signal.member.as_deref() == Some("StartupFinished") => break,
                // A manager that begins anew has another state.
                Ok(Some(signal)) if bu_dbus::lost(&signal) => break,
                Ok(_) => {}
                Err(e) => return refused("Failed to wait for the manager", &e),
            }
        }
    }
}
