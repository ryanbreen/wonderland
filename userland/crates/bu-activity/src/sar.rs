//! sar(1): the text of the reports, and those of this moment.
use super::*;
use activity::{Activity, Interval, Row, Table, ACTIVITIES};
use args::Args;
use history::Record;
use look::{Ink, Kind, Look};
use source::{processors, Live, Source};

/// What the readings of one item say together.
struct Total {
    kind: &'static str,
    row: Row,
    /// The names of the columns. Those of the interrupts change with the processors.
    columns: Vec<String>,
    sums: Vec<f64>,
    least: Vec<f64>,
    most: Vec<f64>,
    count: u32,
}
/// The writer of the text reports.
pub(super) struct Text<'a> {
    o: &'a Args,
    pub look: Look,
    /// The items of all readings, in the order that they came.
    totals: Vec<Total>,
    /// How many lines may follow a heading, and how many have.
    page: u32,
    lines: u32,
}
/// Whether a column is what the counters gained, which has an average over the whole time.
/// The others are of one moment, and have the mean of the readings.
pub(super) fn rate(kind: &str, column: &str) -> bool {
    let named = [
        "%ifutil", "%scpu", "%sio", "%fio", "%smem", "%fmem", "cap/min",
    ];
    column.ends_with("/s")
        || matches!(
            kind,
            "CPU" | "io" | "DEV" | "intr" | "cpu-weighted-frequency"
        )
        || named.contains(&column)
}
/// These say what the system has. The last reading stands for the others.
fn lasting(kind: &str) -> bool {
    matches!(kind, "usb-devices" | "filesystems")
}
/// kB with the unit that suits it. A disk counts in units of 512 bytes, so it has no bytes.
fn size(kb: f64, dec: usize, disk: bool) -> String {
    let dec = dec.min(1);
    if kb < 1. && !disk {
        return format!("{:.dec$}B", kb * 1024.);
    }
    let mut units = "kMGTP".chars();
    let (mut n, mut unit) = (kb, units.next().unwrap());
    while n >= 1024. {
        let Some(next) = units.next() else { break };
        (n, unit) = (n / 1024., next);
    }
    format!("{n:.dec$}{unit}")
}
impl<'a> Text<'a> {
    pub fn new(o: &'a Args) -> Self {
        let page = env::var("S_REPEAT_HEADER")
            .ok()
            .and_then(|n| n.parse().ok());
        let page = match page.filter(|&n: &u32| n > 0) {
            Some(lines) if !io::stdout().is_terminal() => lines,
            _ => readings_per_heading(),
        };
        Self {
            o,
            look: Look::new(),
            totals: Vec::new(),
            page,
            lines: 0,
        }
    }
    /// Whether a page of lines has followed the last heading.
    pub fn full(&self) -> bool {
        self.lines >= self.page
    }
    /// Forgets the readings, after a restart.
    pub fn clear(&mut self) {
        self.totals.clear();
    }
    fn heading(&self, w: &mut impl Write, time: &str, table: &Table) -> Result<()> {
        write!(w, "\n{time:<11}")?;
        let item = table.activity.item;
        if !item.is_empty() && !self.moved(table.activity) {
            write!(w, "{item:>width$}", width = width(table.activity))?;
        }
        for column in table.columns.split_whitespace() {
            write!(w, " {column:>9}")?;
        }
        match table.tail {
            "status" => write!(w, "    status")?,
            _ if self.moved(table.activity) => write!(w, " {item}")?,
            "" => (),
            tail => write!(w, " {tail}")?,
        }
        writeln!(w)
    }
    /// Whether the names of the items are at the end, for --pretty.
    fn moved(&self, activity: &Activity) -> bool {
        self.o.pretty && matches!(activity.item, "DEV" | "IFACE" | "INTR")
    }
    fn row(
        &self,
        w: &mut impl Write,
        time: &str,
        table: &Table,
        row: &Row,
        end: bool,
    ) -> Result<()> {
        let average = matches!(time, "Average:" | "Last:");
        let look = &self.look;
        write!(w, "{time:<11}")?;
        let moved = self.moved(table.activity);
        if !table.activity.item.is_empty() && !moved {
            look.item(w, width(table.activity), &row.label)?;
        }
        for (column, &value) in table.columns.split_whitespace().zip(&row.values) {
            self.value(w, column, value, average)?;
        }
        let tail = if moved { &row.label } else { &row.tail };
        match table.activity.kind {
            // A battery's state is of one moment.
            "battery" if end => (),
            "battery" => {
                let state = String::from_utf8_lossy(tail);
                let text = format!(" {state:>9}");
                match &state[..] {
                    "↑" | "↗" => look.code(w, "32;1", text.as_bytes())?,
                    "→" | "↘" => look.paint(w, Ink::Highest, text.as_bytes())?,
                    _ => w.write_all(text.as_bytes())?,
                }
            }
            "usb-devices" => {
                let (maker, device) = row.usb_names();
                let (maker, device) = (clean(maker), clean(device));
                let gap = b" ".repeat(23_usize.saturating_sub(maker.len()));
                look.paint(w, Ink::Number, &[b" ", &maker[..], &gap].concat())?;
                return look.paint(w, Ink::Number, &[b" ", &device[..], b"\n"].concat());
            }
            _ if moved => look.paint(w, Ink::Item, &[b" ", &clean(tail)[..]].concat())?,
            _ if !table.tail.is_empty() => {
                return look.paint(w, Ink::Item, &[b" ", &clean(tail)[..], b"\n"].concat());
            }
            _ => (),
        }
        writeln!(w)
    }
    fn value(&self, w: &mut impl Write, column: &str, value: f64, average: bool) -> Result<()> {
        let (dec, human) = (self.o.dec, self.o.human);
        let mut kind = Kind::Number;
        let text = match column {
            // What the system does not count.
            _ if value.is_nan() => "-".into(),
            "idvendor" | "idprod" => {
                let text = format!(" {:>9x}", value as u32);
                let ink = if value > 0. { Ink::Number } else { Ink::Zero };
                return self.look.paint(w, ink, text.as_bytes());
            }
            "cap/min" => {
                let text = format!(" {:>9}", format!("{value:+.dec$}"));
                let ink = match value {
                    n if n <= -10. => Ink::Highest,
                    n if n <= -5. => Ink::High,
                    n if n.abs() < 0.005 => Ink::Zero,
                    _ => Ink::Number,
                };
                return self.look.paint(w, ink, text.as_bytes());
            }
            "%cap" => {
                let dec = if average { dec } else { 0 };
                match human {
                    true => format!("{value:.*}%", dec.min(1)),
                    false => format!("{value:.dec$}"),
                }
            }
            _ if human && (column.starts_with("kb") || column.contains("xkB/s")) => {
                size(value, dec, false)
            }
            _ if human && (column.contains("kB/s") || column == "areq-sz") => {
                size(value, dec, true)
            }
            _ if human && column.starts_with("MB") => size(value * 1024., dec, false),
            _ if whole(column) => format!("{value:.0}"),
            _ if column.starts_with('%') => {
                kind = if column == "%idle" {
                    Kind::Free
                } else {
                    Kind::Percent
                };
                match human {
                    true => format!("{value:.*}%", dec.min(1)),
                    false => format!("{value:.dec$}"),
                }
            }
            _ => format!("{value:.dec$}"),
        };
        self.look.value(w, kind, value, &format!(" {text:>9}"))
    }
    /// A reading's report. `heading` asks for a heading in any case, and otherwise it comes
    /// again only after a page of lines.
    pub fn show(
        &mut self,
        w: &mut impl Write,
        times: [&str; 2],
        table: &Table,
        heading: bool,
    ) -> Result<()> {
        if heading || self.full() {
            self.heading(w, times[0], table)?;
            self.lines = 0;
        }
        let usb = table.activity.kind == "usb-devices";
        for (at, row) in table.rows.iter().enumerate() {
            self.row(w, times[1], table, row, false)?;
            self.lines += 1;
            // Two USB devices can be alike in all that is known of them.
            let alike = |other: &&Row| {
                (&other.label, &other.tail, &other.values) == (&row.label, &row.tail, &row.values)
            };
            let before = &table.rows[..if usb { at } else { 0 }];
            self.add(table, row, before.iter().filter(alike).count());
        }
        Ok(())
    }
    /// Adds a reading of an item, which comes after `before` others that are like it.
    fn add(&mut self, table: &Table, row: &Row, before: usize) {
        let kind = table.activity.kind;
        let same = |t: &&mut Total| {
            t.kind == kind
                && t.row.label == row.label
                && match kind {
                    // Its state changes, and it stays the same battery.
                    "battery" => true,
                    // Its label is only that of its bus.
                    "usb-devices" => t.row.tail == row.tail && t.row.values == row.values,
                    _ => t.row.tail == row.tail,
                }
        };
        let columns = table.columns.split_whitespace();
        match self.totals.iter_mut().filter(same).nth(before) {
            Some(total) => {
                for (at, (name, &n)) in columns.zip(&row.values).enumerate() {
                    let i = match total.columns.get(at) {
                        Some(own) if own == name => Some(at),
                        _ => total.columns.iter().position(|own| own == name),
                    };
                    let i = i.unwrap_or_else(|| {
                        // The interrupts of a processor that came.
                        total.columns.push(name.into());
                        total.sums.push(0.);
                        total.least.push(n);
                        total.most.push(n);
                        total.sums.len() - 1
                    });
                    total.sums[i] += n;
                    total.least[i] = total.least[i].min(n);
                    total.most[i] = total.most[i].max(n);
                }
                total.count += 1;
                total.row.values.clone_from(&row.values);
            }
            None => self.totals.push(Total {
                kind,
                row: Row {
                    label: row.label.clone(),
                    values: row.values.clone(),
                    tail: row.tail.clone(),
                },
                columns: columns.map(String::from).collect(),
                sums: row.values.clone(),
                least: row.values.clone(),
                most: row.values.clone(),
                count: 1,
            }),
        }
    }
    /// The averages at the end, or the extremes too for -x. `table` is the whole time as
    /// one interval.
    pub fn end(&mut self, w: &mut impl Write, mut table: Table, heading: bool) -> Result<()> {
        let kind = table.activity.kind;
        if lasting(kind) {
            table.rows.clear();
        }
        let columns = table.columns.clone();
        for total in self.totals.iter().filter(|total| total.kind == kind) {
            if lasting(kind) {
                table.rows.push(Row {
                    label: total.row.label.clone(),
                    values: total.row.values.clone(),
                    tail: total.row.tail.clone(),
                });
                continue;
            }
            let same = |row: &&mut Row| row.label == total.row.label && row.tail == total.row.tail;
            let found = match table.activity.tail {
                // The state of a battery changes, and the battery stays.
                "status" => table
                    .rows
                    .iter_mut()
                    .find(|row| row.label == total.row.label),
                _ => table.rows.iter_mut().find(same),
            };
            if let Some(row) = found {
                let columns = columns.split_whitespace().zip(&total.sums);
                for ((column, sum), value) in columns.zip(&mut row.values) {
                    if !rate(kind, column) {
                        // The sum of numbers with two decimals has two.
                        *value = (sum * 1e6).round() / 1e6 / f64::from(total.count);
                    }
                }
            }
        }
        let name = if lasting(kind) {
            "Summary:"
        } else {
            "Average:"
        };
        if !self.o.has(b'x') || kind == "usb-devices" {
            if heading && (lasting(kind) || !table.rows.is_empty()) {
                self.heading(w, name, &table)?;
            }
            for row in &table.rows {
                self.row(w, name, &table, row, true)?;
            }
            return Ok(());
        }
        for row in &table.rows {
            let named = |t: &&Total| t.kind == kind && t.row.label == row.label;
            let same = |t: &&Total| named(t) && (kind == "battery" || t.row.tail == row.tail);
            self.heading(w, "Summary:", &table)?;
            if let Some(total) = self.totals.iter().find(same) {
                for (name, values) in [("Minimum:", &total.least), ("Maximum:", &total.most)] {
                    let value = |column: &str| {
                        let at = total.columns.iter().position(|own| own == column);
                        at.map_or(f64::NAN, |at| values[at])
                    };
                    let row = Row {
                        label: row.label.clone(),
                        values: columns.split_whitespace().map(value).collect(),
                        tail: row.tail.clone(),
                    };
                    self.row(w, name, &table, &row, true)?;
                }
            }
            let name = if lasting(kind) { "Last:" } else { "Average:" };
            self.row(w, name, &table, row, true)?;
        }
        Ok(())
    }
}
fn width(activity: &Activity) -> usize {
    if matches!(activity.item, "CPU" | "BUS") {
        8
    } else {
        10
    }
}
/// The columns that have no decimals.
pub(super) fn whole(column: &str) -> bool {
    column.starts_with("kb")
        || column.starts_with("MB")
        || column.ends_with("sck")
        || column.ends_with("-nr")
        || matches!(
            column,
            "runq-sz"
                | "plist-sz"
                | "blocked"
                | "dentunusd"
                | "blg_len"
                | "maxpower"
                | "Ifree"
                | "Iused"
                | "ip-frag"
                | "ip6-frag"
                | "tcp-tw"
        )
}
/// The reports that this system has. One that an option names and that is missing gets an
/// error, and those that -A or ALL adds are left out.
fn available(o: &Args, first: &Record) -> Vec<&'static Activity> {
    let nothing = Record::new(0);
    let interval = Interval {
        choice: &o.choice,
        old: &nothing,
        now: first,
        dt: 1.,
        whole: false,
    };
    let mut list = o.choice.list();
    list.retain(|activity| {
        let read = |source: &&str| first.fields.contains_key(source.as_bytes());
        let rows = interval.table(activity).rows;
        let counted =
            rows.is_empty() || rows.iter().flat_map(|row| &row.values).any(|n| !n.is_nan());
        let found = activity.sources.iter().any(read) && counted;
        if !found && o.choice.asked.contains(activity.option) {
            bu_sys::eprintln!("sar: {}", source::missing(&root(), activity.option));
        }
        found
    });
    list
}

/// The reports of this moment, which -o also saves.
pub(super) fn live(
    o: &Args,
    w: &mut impl Write,
    save: impl FnMut(&Record) -> Result<()>,
) -> Result<u8> {
    let mut source = Live::new(o.interval())?;
    report(o, Text::new(o), &mut source, w, save)
}
pub(super) fn report(
    o: &Args,
    mut text: Text,
    source: &mut dyn Source,
    w: &mut impl Write,
    mut save: impl FnMut(&Record) -> Result<()>,
) -> Result<u8> {
    let sources: BTreeSet<_> = match o.has(b'o') {
        true => ACTIVITIES.iter().flat_map(|a| a.sources).copied().collect(),
        false => o
            .choice
            .list()
            .iter()
            .flat_map(|a| a.sources)
            .copied()
            .collect(),
    };
    let read = |source: &dyn Source| Record::sample(source.proc(), source.now()?, &sources);
    let first = read(source)?;
    let list = available(o, &first);
    if list.is_empty() {
        return Ok(3);
    }
    let system = first.system().map_or_else(live_system, Ok)?;
    header(
        w,
        &text.look.date(first.time)?,
        processors(source.proc())?,
        &system,
    )?;
    w.flush()?;
    save(&first)?;
    let choice = &o.choice;
    if o.interval() == 0 {
        let (old, time) = (Record::new(0), stamp(first.time, "%T")?);
        let dt = first.uptime()?;
        for activity in list {
            let interval = Interval {
                choice,
                old: &old,
                now: &first,
                dt,
                whole: false,
            };
            text.show(w, [&time, &time], &interval.table(activity), true)?;
        }
        return w.flush().map(|_| 0);
    }
    let mut last: Option<Record> = None;
    let mut repeated = true;
    for reading in 0..o.count() {
        if !source.next()? {
            write!(w, "\n\n")?;
            break;
        }
        let mut now = read(source)?;
        save(&now)?;
        let old = last.as_ref().unwrap_or(&first);
        now.follow(old);
        let dt = now.since(old)?;
        let times = [stamp(old.time, "%T")?, stamp(now.time, "%T")?];
        let interval = Interval {
            choice,
            old,
            now: &now,
            dt,
            whole: false,
        };
        let tables: Vec<_> = list
            .iter()
            .map(|activity| interval.table(activity))
            .collect();
        // One row without an item to look for needs its heading only once.
        repeated = tables.len() > 1
            || tables[0].rows.len() != 1
            || !matches!(tables[0].activity.item, "" | "CPU")
            || !tables[0].tail.is_empty();
        for table in &tables {
            text.show(w, [&times[0], &times[1]], table, repeated || reading == 0)?;
        }
        w.flush()?;
        last = Some(now);
    }
    if let Some(last) = &last {
        let dt = last.since(&first)?;
        let interval = Interval {
            choice,
            old: &first,
            now: last,
            dt,
            whole: true,
        };
        for activity in list {
            text.end(w, interval.table(activity), repeated)?;
        }
    }
    w.flush().map(|_| 0)
}
