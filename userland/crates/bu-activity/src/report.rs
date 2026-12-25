//! The reports of saved records: those of sar -f and sa2, and the exports of sadf.
use super::*;
use activity::{Interval, Table};
use args::Args;
use export::{at, Document, Moment};
use history::Record;
use look::Ink;
use sar::Text;

struct Printer<'a, W> {
    w: &'a mut W,
    format: u8,
    options: &'a Args,
    text: Text<'a>,
    document: Document,
    recorded: Option<System>,
}
impl<'a, W: Write> Printer<'a, W> {
    fn new(w: &'a mut W, format: u8, options: &'a Args) -> Self {
        Self {
            w,
            format,
            text: Text::new(options),
            document: Document::new(format == b'j', options.dec),
            options,
            recorded: None,
        }
    }
    /// The system that recorded the latest sample. Restart and comment
    /// records do not name one, and a file with no recorded system names
    /// this one.
    fn system(&mut self, r: &Record) -> Result<System> {
        if let Some(s) = r.system() {
            self.recorded = Some(s)
        }
        self.recorded.clone().map_or_else(live_system, Ok)
    }
    /// The time of a record in the zone where it was taken.
    fn local(&self, r: &Record, form: &str) -> Result<String> {
        at(r.time.saturating_add_signed(r.offset().unwrap_or(0)), form)
    }
    /// The time of a record in the zone that -T, -t, or -U asks for.
    fn moment(&self, r: &Record) -> Result<Moment> {
        let text = |form| {
            if self.options.has(b't') {
                self.local(r, form)
            } else if self.format == 0 || self.options.has(b'T') {
                stamp(r.time, form)
            } else {
                at(r.time, form)
            }
        };
        Ok(Moment {
            date: text("%Y-%m-%d")?,
            clock: text("%T")?,
            zone: match r.zone() {
                Some(zone) if self.options.has(b't') => zone,
                _ if self.options.has(b'T') => text("%Z")?,
                _ => "UTC".into(),
            },
        })
    }
    /// The time of a record for the text and for the lines of -d, -p, and -J.
    fn clock(&self, r: &Record) -> Result<String> {
        let Moment { date, clock, zone } = self.moment(r)?;
        Ok(match self.format {
            0 => clock,
            _ if self.options.has(b'U') => r.time.to_string(),
            b'J' => format!("{date} {clock}"),
            _ => format!("{date} {clock} {zone}"),
        })
    }
    /// The host, the interval, and the time, which start a line of -d or -p.
    fn lead(&mut self, r: &Record, interval: &str) -> Result<Vec<u8>> {
        let [_, host, _, _] = self.system(r)?;
        let time = clean(self.clock(r)?.as_bytes());
        let sep = if self.format == b'd' { ";" } else { "\t" };
        let middle = format!("{sep}{interval}{sep}");
        Ok([&clean(&host), middle.as_bytes(), &time].concat())
    }
    /// A restart or comment line among the rows of a text or database report.
    fn note(&mut self, r: &Record, text: &[u8], ink: Ink) -> Result<()> {
        if self.format == 0 {
            write!(self.w, "{:<11}", self.clock(r)?)?;
            self.text.look.paint(self.w, ink, &[b"  ", text].concat())?;
        } else {
            let lead = self.lead(r, "-1")?;
            let sep = if self.format == b'd' { b";" } else { b"\t" };
            self.w.write_all(&[&lead, &sep[..], text].concat())?;
        }
        writeln!(self.w)
    }
    /// A restart line, with a CPU count only when one was recorded.
    fn restart(&mut self, r: &Record, cpus: Option<usize>) -> Result<()> {
        let (text, gap) = if self.format == 0 {
            ("LINUX RESTART", "\n")
        } else {
            ("LINUX-RESTART", "")
        };
        write!(self.w, "{gap}")?;
        let count = cpus.map_or_else(String::new, |n| format!("\t({n} CPU)"));
        self.note(r, format!("{text}{count}").as_bytes(), Ink::Restart)
    }
    /// The readings of a segment as fields, report by report, or with -h all of them on a line.
    fn fields(&mut self, segment: &[Entry], reports: &[&str]) -> Result<()> {
        let dec = self.options.dec;
        let together = self.format == b'd' && self.options.has(b'h');
        let reports = if together {
            vec![reports]
        } else {
            reports.chunks(1).collect()
        };
        for kinds in reports {
            let mut headed = self.format != b'd';
            for entry in segment {
                let (r, dt, tables) = match entry {
                    Entry::Interval { r, dt, tables, .. } => (r, dt, tables),
                    Entry::Comment(r, text) => {
                        self.note(r, text, Ink::Comment)?;
                        continue;
                    }
                };
                let tables: Vec<_> = tables
                    .iter()
                    .filter(|t| kinds.contains(&t.activity.kind))
                    .collect();
                if tables.is_empty() {
                    continue;
                }
                if !headed {
                    export::heading(self.w, &tables, together)?;
                    headed = true;
                }
                let lead = self.lead(r, &format!("{dt:.0}"))?;
                if together {
                    self.w.write_all(&lead)?;
                }
                for table in tables {
                    for row in &table.rows {
                        match self.format {
                            b'p' => export::pattern(
                                self.w,
                                &[&lead[..], b"\t"].concat(),
                                table,
                                row,
                                dec,
                            )?,
                            _ if together => export::database(self.w, b"", table, row, dec)?,
                            _ => {
                                export::database(self.w, &lead, table, row, dec)?;
                                writeln!(self.w)?;
                            }
                        }
                    }
                }
                if together {
                    writeln!(self.w)?;
                }
            }
        }
        Ok(())
    }
    /// A line of JSON for a restart or a comment, for -J.
    fn event(&mut self, r: &Record, name: &[u8]) -> Result<()> {
        let time = self.clock(r)?;
        write!(
            self.w,
            "{{\"timestamp\":\"{time}\",\"type\":\"event\",\"name\":\""
        )?;
        self.w.write_all(&quoted(name))?;
        writeln!(self.w, "\"}}")
    }
    /// A line of JSON for each row of an interval, for -J.
    fn objects(&mut self, r: &Record, tables: &[Table]) -> Result<()> {
        let time = self.clock(r)?;
        let (w, dec) = (&mut *self.w, self.options.dec);
        for table in tables {
            for row in &table.rows {
                let name = if row.label.is_empty() {
                    &row.tail
                } else {
                    &row.label
                };
                write!(
                    w,
                    "{{\"timestamp\":\"{time}\",\"type\":\"{}\",\"name\":\"",
                    table.activity.kind
                )?;
                w.write_all(&quoted(name))?;
                write!(w, "\"")?;
                for (key, v) in table.columns.split_whitespace().zip(&row.values) {
                    if !v.is_nan() {
                        write!(w, ",\"{key}\":{v:.dec$}")?;
                    }
                }
                writeln!(w, "}}")?;
            }
        }
        w.flush()
    }
}
/// The day that -1, -2, and so on ask for.
fn day(o: &Args, now: u64) -> Result<u64> {
    now.checked_sub(u64::from(o.days.unwrap_or(0)) * 86400)
        .ok_or_else(bad)
}
fn source(o: &Args, now: u64) -> Result<PathBuf> {
    let now = day(o, now)?;
    let path = o
        .value(b'f')
        .map(|v| PathBuf::from(OsStr::from_bytes(v)))
        .or_else(|| o.operands.first().map(PathBuf::from))
        .unwrap_or_else(history::dir);
    if path.is_dir() || o.value(b'f').is_none() && o.operands.is_empty() {
        let long = history::daily(&path, now, true)?;
        let short = history::daily(&path, now, false)?;
        if long.exists()
            && (!short.exists() || long.metadata()?.modified()? > short.metadata()?.modified()?)
        {
            return Ok(long);
        }
        return Ok(short);
    }
    Ok(path)
}
fn cpus(r: &Record) -> usize {
    lines(r.get(b"stat"))
        .filter(|l| l.starts_with(b"cpu"))
        .count()
        .saturating_sub(1)
}
/// A replayed interval, or a comment among them.
enum Entry {
    Interval {
        r: Record,
        /// The time of the reading before it.
        start: String,
        dt: f64,
        tables: Vec<Table>,
    },
    Comment(Record, Vec<u8>),
}
/// Text and the database formats show the samples between two restarts
/// activity by activity: each activity under its own heading, its comments
/// among its rows, and in text its own average over the whole span.
fn flush(
    o: &Args,
    printer: &mut Printer<'_, impl Write>,
    segment: &mut Vec<Entry>,
    span: Option<(&Record, &Record)>,
) -> Result<()> {
    let list = o.choice.list();
    let shown: Vec<_> = list
        .into_iter()
        .filter(|activity| {
            segment.iter().any(|entry| {
                matches!(entry, Entry::Interval { tables, .. }
                    if tables.iter().any(|table| table.activity.kind == activity.kind))
            })
        })
        .collect();
    if shown.is_empty() {
        for entry in segment.iter() {
            if let Entry::Comment(r, text) = entry {
                printer.note(r, text, Ink::Comment)?
            }
        }
    }
    if printer.format != 0 {
        let kinds: Vec<_> = shown.iter().map(|activity| activity.kind).collect();
        printer.fields(segment, &kinds)?;
        segment.clear();
        return Ok(());
    }
    for activity in shown {
        let mut heading = true;
        for entry in segment.iter() {
            match entry {
                Entry::Interval {
                    r, start, tables, ..
                } => {
                    let mut own = tables
                        .iter()
                        .filter(|table| table.activity.kind == activity.kind);
                    let Some(table) = own.next() else {
                        continue;
                    };
                    let time = printer.clock(r)?;
                    printer
                        .text
                        .show(printer.w, [start, &time], table, heading)?;
                    // The columns of interrupts are the processors of the moment.
                    heading = table.activity.item == "INTR";
                }
                Entry::Comment(r, text) => printer.note(r, text, Ink::Comment)?,
            }
        }
        if let Some((old, now)) = span {
            let dt = now.since(old)?;
            let interval = Interval {
                choice: &o.choice,
                old,
                now,
                dt,
                whole: true,
            };
            let heading =
                o.numbers.get(1) == Some(&1) || activity.item == "INTR" || printer.text.full();
            printer
                .text
                .end(printer.w, interval.table(activity), heading)?;
        }
    }
    printer.text.clear();
    segment.clear();
    Ok(())
}
/// Whether -s and -e take a record of the `time` that the report shows as `clock`. A time of
/// day before that of -s is of the next day.
fn chosen(o: &Args, time: u64, clock: &str) -> Result<bool> {
    const EPOCH: u64 = 1_000_000_000;
    let day = clock.split(':').try_fold(0, |sum, part| {
        Ok::<_, io::Error>(sum * 60 + parse::<u64>(part.as_bytes())?)
    })?;
    let after = |start: u64| {
        if start >= EPOCH {
            time >= start
        } else {
            day >= start
        }
    };
    let before = |end: u64| {
        if end >= EPOCH {
            time <= end
        } else {
            day <= end
        }
    };
    Ok(match (o.from, o.until) {
        (Some(start), Some(end)) if end < start && start < EPOCH => after(start) || before(end),
        (start, end) => start.is_none_or(after) && end.is_none_or(before),
    })
}
/// The records of a file, up to its end or to the first that is damaged.
struct Records {
    file: fs::File,
    ahead: VecDeque<Record>,
    failed: Option<io::Error>,
}
impl Records {
    fn open(path: &Path) -> Result<Self> {
        let mut records = Self {
            file: history::open(path)?,
            ahead: VecDeque::new(),
            failed: None,
        };
        // Older comments and restarts do not say which system they are from.
        while let Some(r) = records.read() {
            let named = r.system().is_some() || r.fields.contains_key(b"stat".as_slice());
            records.ahead.push_back(r);
            if named {
                break;
            }
        }
        if let [first, .., named] = records.ahead.make_contiguous() {
            first.complete(named, count(named));
        }
        Ok(records)
    }
    fn read(&mut self) -> Option<Record> {
        if self.failed.is_some() {
            return None;
        }
        Record::read(&mut self.file).unwrap_or_else(|e| {
            self.failed = Some(e);
            None
        })
    }
}
impl Iterator for Records {
    type Item = Record;
    fn next(&mut self) -> Option<Record> {
        self.ahead.pop_front().or_else(|| self.read())
    }
}
/// How many processors a record says that its system has.
fn count(r: &Record) -> Option<usize> {
    r.cpus().or(Some(cpus(r)).filter(|&n| n > 0))
}
fn playback(o: &Args, path: &Path, printer: &mut Printer<'_, impl Write>) -> Result<()> {
    let mut records = Records::open(path)?;
    if records.ahead.is_empty() {
        if let Some(e) = records.failed {
            return Err(e);
        }
    }
    let mut prev: Option<Record> = None;
    let mut baseline: Option<Record> = None;
    let mut remaining = o.numbers.get(1).copied().unwrap_or(u32::MAX);
    let spacing = o
        .value(b'i')
        .map(parse::<u64>)
        .transpose()?
        .unwrap_or(o.interval() as u64);
    let grouped = matches!(printer.format, 0 | b'd' | b'p');
    let mut headed = false;
    let mut segment = Vec::new();
    // A restart line names the CPU count its record holds. Restarts written
    // before they held one take the count of the sample after them, if any.
    let mut restart: Option<Record> = None;
    let document = matches!(printer.format, b'j' | b'x');
    // -H is the start of the document alone.
    let statistics = !o.has(b'H');
    for mut r in records.by_ref() {
        let restarted = r.is_restart();
        // A comment without -C comes first in some files, and says which system it is.
        printer.system(&r)?;
        let chosen = chosen(o, r.time, &printer.moment(&r)?.clock)?;
        if document {
            printer
                .document
                .start(printer.w, &r, count(&r), statistics)?;
            if !statistics {
                return printer.document.finish(printer.w, false, false);
            }
        }
        if restarted || r.fields.contains_key(b"comment".as_slice()) {
            if restarted {
                if grouped {
                    // The header comes before the first line printed. A
                    // restart without its own count leaves the header to the
                    // next sample unless other lines are waiting to print.
                    let first = restart.as_ref().unwrap_or(&r);
                    if first.cpus().is_some() || restart.is_some() || !segment.is_empty() {
                        heading(printer, &mut headed, first, first.cpus())?;
                    }
                    flush(
                        o,
                        printer,
                        &mut segment,
                        baseline.as_ref().zip(prev.as_ref()),
                    )?;
                    if let Some(old) = restart.take() {
                        printer.restart(&old, old.cpus())?
                    }
                    restart = chosen.then_some(r);
                    baseline = None;
                    prev = None;
                    continue;
                }
                baseline = None;
                prev = None
            }
            if !chosen {
                continue;
            }
            if document && restarted {
                let time = printer.moment(&r)?;
                printer.document.restart(&time, r.cpus());
            } else if restarted {
                printer.event(&r, b"LINUX RESTART")?;
            } else if o.has(b'C') {
                let text = r.get(b"comment").to_vec();
                if grouped {
                    let text = [b"COM ".as_slice(), &clean(&text)].concat();
                    segment.push(Entry::Comment(r, text));
                } else if document {
                    let time = printer.moment(&r)?;
                    printer.document.comment(&time, &text);
                } else {
                    printer.event(&r, &text)?;
                }
            }
            continue;
        }
        let count = cpus(&r);
        heading(printer, &mut headed, &r, Some(count))?;
        if let Some(old) = restart.take() {
            printer.restart(&old, old.cpus().or(Some(count)))?
        }
        if !chosen {
            continue;
        }
        if let Some(ref old) = prev {
            let dt = r.uptime()? - old.uptime()?;
            if dt > 0. && dt + 0.5 < spacing as f64 {
                continue;
            }
            if dt > 0. {
                let interval = Interval {
                    choice: &o.choice,
                    old,
                    now: &r,
                    dt,
                    whole: false,
                };
                let mut tables: Vec<_> = o
                    .choice
                    .list()
                    .into_iter()
                    .map(|a| interval.table(a))
                    .collect();
                // What a record does not have was not collected.
                tables.retain(|table| {
                    let sources = table.activity.sources.iter();
                    sources
                        .into_iter()
                        .any(|source| r.fields.contains_key(source.as_bytes()))
                });
                if grouped {
                    let start = printer.clock(old)?;
                    segment.push(Entry::Interval {
                        r: r.clone(),
                        start,
                        dt,
                        tables,
                    })
                } else if document {
                    let time = printer.moment(&r)?;
                    printer.document.reading(printer.w, &time, dt, &tables)?;
                } else {
                    printer.objects(&r, &tables)?;
                }
                r.follow(old);
                if baseline.is_none() {
                    baseline = prev.take()
                }
                prev = Some(r);
                remaining -= 1;
                if remaining == 0 {
                    break;
                }
                continue;
            } else if grouped {
                flush(
                    o,
                    printer,
                    &mut segment,
                    baseline.as_ref().zip(prev.as_ref()),
                )?;
                baseline = None;
            } else {
                baseline = None;
            }
        }
        prev = Some(r)
    }
    if grouped {
        if let Some(old) = &restart {
            heading(printer, &mut headed, old, old.cpus())?;
        }
        flush(
            o,
            printer,
            &mut segment,
            baseline.as_ref().zip(prev.as_ref()),
        )?;
        if let Some(old) = restart.take() {
            printer.restart(&old, old.cpus())?
        }
    }
    if document {
        // A file without a record names this system.
        printer
            .document
            .start(printer.w, &Record::new(seconds()?), None, statistics)?;
        printer
            .document
            .finish(printer.w, statistics, o.has(b'C'))?;
    }
    // What comes before the damage is in the report.
    records.failed.map_or(Ok(()), Err)
}
/// The text report's system line, once, before its first row or restart.
fn heading(
    printer: &mut Printer<'_, impl Write>,
    headed: &mut bool,
    r: &Record,
    cpus: Option<usize>,
) -> Result<()> {
    if !*headed && printer.format == 0 {
        let system = printer.system(r)?;
        let look = &printer.text.look;
        let date = match printer.options.has(b't') {
            true => printer.local(r, look.form())?,
            false => look.date(r.time)?,
        };
        header(printer.w, &date, cpus, &system)?;
        *headed = true
    }
    Ok(())
}
fn summarize(o: &Args, path: &Path, now: u64) -> Result<()> {
    // A day with no activity file leaves sa2 no samples to summarize: it
    // then writes no report and succeeds, as the reference does.
    if !path.try_exists()? {
        return Ok(());
    }
    let dir = history::dir();
    let mut buf = vec![];
    // What a damaged file has before the damage is worth a report too.
    let played = playback(o, path, &mut Printer::new(&mut buf, 0, o));
    if played.is_err() && buf.is_empty() {
        return played;
    }
    let long = path.file_name().is_some_and(|s| s.as_bytes().len() == 10);
    let form = if long { "sar%Y%m%d" } else { "sar%d" };
    let report = dir.join(stamp(day(o, now)?, form)?);
    let tmp = dir.join(format!(".sar-{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)?;
    let written = file.write_all(&buf).and_then(|_| fs::rename(&tmp, report));
    if written.is_err() {
        let _ = fs::remove_file(tmp);
    }
    written?;
    let days = env::var("HISTORY")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(7);
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(suffix) = name.as_bytes().strip_prefix(b"sar") else {
            continue;
        };
        if !matches!(suffix.len(), 2 | 8)
            || !suffix.iter().all(u8::is_ascii_digit)
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        if entry
            .metadata()?
            .modified()?
            .elapsed()
            .is_ok_and(|age| age.as_secs() / 86400 > days)
        {
            fs::remove_file(entry.path())?
        }
    }
    played
}
pub(super) fn run(name: &str, o: &Args, w: &mut impl Write) -> Result<u8> {
    let now = seconds()?;
    if o.operands.len() > usize::from(name == "sadf") || o.has(b'i') && !o.numbers.is_empty() {
        return Err(bad());
    }
    if o.has(b'f') && o.has(b'o') {
        return Err(io::Error::other("-f and -o exclude one another"));
    }
    if name == "sa2" {
        return summarize(o, &source(o, now)?, now).map(|_| 0);
    }
    if name == "sadf" || o.has(b'f') || o.days.is_some() || o.numbers.is_empty() {
        let path = source(o, now)?;
        let format = if name == "sadf" {
            o.format.unwrap_or(b'p')
        } else {
            0
        };
        return playback(o, &path, &mut Printer::new(w, format, o)).map(|_| 0);
    }
    if o.has(b's') || o.has(b'e') || o.has(b'i') {
        return Err(io::Error::other(
            "-s, -e, and -i choose from a file: use -f",
        ));
    }
    sar::live(o, w, |r| {
        if !o.has(b'o') {
            return Ok(());
        }
        let path = o
            .value(b'o')
            .map(|v| PathBuf::from(OsStr::from_bytes(v)))
            .unwrap_or_else(history::dir);
        let daily = path.is_dir();
        let path = if daily {
            history::daily(&path, r.time, o.has(b'D'))?
        } else {
            path
        };
        history::append(&path, daily, r.time, o, history::EVERY, |_| Ok(r.clone()))
    })
}
