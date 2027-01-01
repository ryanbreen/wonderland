//! top(1) §2 and §4b: the lines above the message line.
use super::{
    line::{Line, Look},
    number,
    sample::{percent, Cpu, Frame},
    topology::Topology,
    window::{Style, HEAD, SUMMARY},
    Options,
};
use std::collections::{BTreeMap, BTreeSet};

/// Between two things on one line, each of which ends with a space: a mark and a space.
const GAP: usize = 2;
/// The cells of a bar.
const LEAST: usize = 10;
const MOST: usize = 100;
/// What a graph has beside its bar: with both of its numbers, and with one.
const LONG: usize = 27;
const SHORT: usize = 14;

struct Processor {
    label: String,
    time: Cpu,
}
impl Processor {
    fn new(kind: char, name: &str, time: Cpu) -> Self {
        Self {
            label: format!("%Cp{kind}{name:<3}:"),
            time,
        }
    }
}

/// How many graphs fit on a line of this width, of the number that `4` asks for, and
/// the width of each.
pub(super) fn fit(wanted: usize, width: usize) -> (usize, usize) {
    for n in (2..=wanted).rev() {
        let least = LEAST + if n == 2 { LONG } else { SHORT };
        if width.saturating_sub((GAP + 1) * (n - 1)) / n + 1 >= least {
            return (n, least.max((width - GAP * (n - 1)) / n));
        }
    }
    (1, width)
}

struct Painter<'a> {
    o: &'a Options,
    width: usize,
}
impl Painter<'_> {
    /// On the screen, the last column stays free beside a graph.
    fn line(&self, style: Style) -> Line {
        let free = !self.o.batch && style != Style::Text;
        Line::new(self.width.saturating_sub(free.into()))
    }
    fn label(&self) -> Look {
        self.o.colored(SUMMARY)
    }
    fn gap(&self, line: &mut Line) {
        let mark = Look {
            reverse: !self.o.batch,
            ..Look::default()
        };
        line.put(mark, " ").put(Look::default(), " ");
    }
    /// Numbers stand out, and what they count does not.
    fn counts<'b>(
        &self,
        line: &mut Line,
        label: &str,
        items: impl IntoIterator<Item = (String, &'b str)>,
    ) {
        line.put(self.label(), label);
        for (number, name) in items {
            line.put(self.o.plain_strong(), number)
                .put(self.label(), name);
        }
    }
    /// A bar of two parts, each given in percent.
    fn bar(&self, line: &mut Line, style: Style, cells: usize, parts: [f64; 2]) {
        let mut left = cells;
        for (i, part) in parts.into_iter().enumerate() {
            let n = (part.clamp(0., 100.) * cells as f64 / 100.).round() as usize;
            let n = n.min(left);
            left -= n;
            let (look, fill) = match (style, i) {
                (Style::Blocks, 0) if !self.o.batch => (self.o.reversed(SUMMARY), " "),
                (Style::Blocks, _) if !self.o.batch => (self.o.reversed(HEAD), " "),
                (_, 0) => (self.o.strong(SUMMARY), "|"),
                _ => (self.o.colored(SUMMARY), "|"),
            };
            line.put(look, fill.repeat(n));
        }
        line.space(Look::default(), left).put(self.label(), "] ");
    }
    fn processor(&self, line: &mut Line, cpu: &Processor, across: usize, room: usize) {
        let total = cpu.time.iter().sum();
        let [us, ni, sy, id, wa, hi, si, st] = cpu.time.map(|n| percent(n, total));
        let style = self.o.cpu_style;
        if style == Style::Text {
            let items = [
                (us, "us,"),
                (sy, "sy,"),
                (ni, "ni,"),
                (id, "id,"),
                (wa, "wa,"),
                (hi, "hi,"),
                (si, "si,"),
                (st, "st "),
            ];
            let items = items.map(|(n, name)| (format!("{n:5.1} "), name));
            self.counts(line, &cpu.label, items);
            return;
        }
        let parts = [us + ni, sy + hi + si];
        let all = parts[0] + parts[1];
        if across > 2 {
            line.put(self.label(), format!("{}{all:3.0}[", cpu.label));
            self.bar(line, style, room.saturating_sub(SHORT).min(MOST), parts);
        } else {
            line.put(self.label(), format!("{} ", cpu.label))
                .put(self.o.plain_strong(), format!("{:5.1}", parts[0]))
                .put(self.label(), format!("/{:<5.1} {all:3.0}[", parts[1]));
            self.bar(line, style, room.saturating_sub(LONG).min(MOST), parts);
        }
    }
    fn processors(&self, all: &[Processor], lines: &mut Vec<Vec<u8>>) {
        let (across, room) = if self.o.cpu_style == Style::Text {
            (self.abreast(), self.width)
        } else {
            fit(self.o.adjacent, self.width)
        };
        for group in all.chunks(across) {
            let mut line = self.line(self.o.cpu_style);
            for (i, cpu) in group.iter().enumerate() {
                if i > 0 {
                    self.gap(&mut line);
                }
                self.processor(&mut line, cpu, across, room);
            }
            lines.push(line.done());
        }
    }
    /// Text has room for two, though the end of the second can be cut off.
    fn abreast(&self) -> usize {
        self.o.adjacent.min(if self.width > 80 { 2 } else { 1 })
    }
    fn memory(&self, frame: &Frame, lines: &mut Vec<Vec<u8>>) {
        let level = self.o.summary_scale;
        let unit = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"][level];
        let scale = |v: u64| v as f64 / 1024f64.powi(level as i32);
        let style = self.o.memory_style;
        // Two graphs on a line, each as wide as up to three of those above.
        let (across, room) = match (self.o.adjacent, style) {
            (_, Style::Text) => (self.abreast(), 0),
            (n, _) => match fit(n, self.width) {
                (n @ (1 | 2), room) => (n, room),
                (n, room) => {
                    let parts = (MOST / room).clamp(1, 3).min(n / 2);
                    (n, parts * (room + GAP) - GAP)
                }
            },
        };
        let mut line = self.line(style);
        for (i, values) in frame.memory.iter().enumerate() {
            let name = ["Mem ", "Swap"][i];
            if i == 1 {
                if across > 1 {
                    self.gap(&mut line);
                } else {
                    lines.push(line.done());
                    line = self.line(style);
                }
            }
            if style == Style::Text {
                let labels = if i == 0 {
                    ["total,", "free,", "used,", "buff/cache     "]
                } else {
                    ["total,", "free,", "used.", "avail Mem "]
                };
                let items = values.iter().zip(labels).map(|(&v, label)| {
                    let number = if level == 0 {
                        format!(" {v:8} ")
                    } else {
                        format!(" {:8.1} ", scale(v))
                    };
                    (number, label)
                });
                self.counts(&mut line, &format!("{unit} {name}:"), items);
                continue;
            }
            let [total, free, used, cached] = *values;
            // What is in use, and what of it can be had back.
            let first = if i == 0 {
                total.saturating_sub(free).saturating_sub(cached)
            } else {
                used
            }
            .min(used);
            let parts = [percent(first, total), percent(used - first, total)];
            let all = percent(used, total);
            if across > 2 {
                line.put(self.label(), format!("{unit} {name}{all:3.0}["));
                self.bar(
                    &mut line,
                    style,
                    room.saturating_sub(SHORT).min(MOST),
                    parts,
                );
            } else {
                line.put(self.label(), format!("{unit} {name}:"))
                    .put(self.o.plain_strong(), format!("{all:5.1}"))
                    .put(self.label(), format!("/{:<9.1}[", scale(total)));
                self.bar(&mut line, style, room.saturating_sub(LONG).min(MOST), parts);
            }
        }
        lines.push(line.done());
    }
}

impl Frame {
    fn processors(&self, o: &Options) -> Vec<Processor> {
        let name = |i: usize| String::from_utf8_lossy(&self.cpus[i].0[3..]).into_owned();
        let summary = || Processor::new('u', "(s)", self.cpus[0].1);
        if self.cpus.len() < 2 {
            return vec![summary()];
        }
        let nodes = if o.nodes {
            self.source.proc.memory_nodes()
        } else {
            BTreeMap::new()
        };
        if !nodes.is_empty() {
            return self.nodes(o, &nodes, summary());
        }
        if !o.cores {
            return vec![summary()];
        }
        let all = 1..self.cpus.len();
        if o.combine > 1 {
            return all
                .clone()
                .step_by(o.combine)
                .map(|first| {
                    let last = (first + o.combine).min(all.end) - 1;
                    let mut time = [0; 8];
                    for (_, cpu) in &self.cpus[first..=last] {
                        for (sum, n) in time.iter_mut().zip(cpu) {
                            *sum += n;
                        }
                    }
                    let label = format!("{:<7}:", format!("{}-{}", name(first), name(last)));
                    Processor { label, time }
                })
                .collect();
        }
        let kinds = if o.kinds == 0 { None } else { self.kinds(o) };
        all.filter_map(|i| {
            let kind = match kinds.as_ref().map(|big| big.contains(&i)) {
                None => 'u',
                Some(true) if o.kinds != 3 => 'P',
                Some(false) if o.kinds != 2 => 'E',
                _ => return None,
            };
            Some(Processor::new(kind, &name(i), self.cpus[i].1))
        })
        .collect()
    }
    /// Each memory node, or one node and its processors.
    fn nodes(
        &self,
        o: &Options,
        nodes: &BTreeMap<usize, BTreeSet<usize>>,
        summary: Processor,
    ) -> Vec<Processor> {
        let of = |cpus: &BTreeSet<usize>| {
            let mut found = Vec::new();
            for (name, time) in &self.cpus[1..] {
                if number(&name[3..]).is_some_and(|id: usize| cpus.contains(&id)) {
                    found.push((String::from_utf8_lossy(&name[3..]).into_owned(), *time));
                }
            }
            found
        };
        let total = |node: &usize, cpus: &[(String, Cpu)]| Processor {
            label: format!("%Node{node:<2}:"),
            time: std::array::from_fn(|i| cpus.iter().map(|(_, time)| time[i]).sum()),
        };
        if let Some((node, cpus)) = o.node.and_then(|n| nodes.get_key_value(&n)) {
            let cpus = of(cpus);
            let each = cpus.iter().map(|(id, time)| Processor::new('u', id, *time));
            return std::iter::once(total(node, &cpus)).chain(each).collect();
        }
        let each = nodes.iter().map(|(node, cpus)| total(node, &of(cpus)));
        std::iter::once(summary).chain(each).collect()
    }
    /// The processors of cores that have more than one, if some have and some do not.
    fn kinds(&self, o: &Options) -> Option<Vec<usize>> {
        let ids = self.cpus[1..].iter().filter_map(|(id, _)| number(&id[3..]));
        let cores = Topology::read(&self.source.proc, o.smt_shift, ids).filter(|t| t.hybrid)?;
        let big = cores.groups.into_values().filter(|core| core.len() > 1);
        Some(big.flatten().collect())
    }
    pub(super) fn mixed(&self, o: &Options) -> bool {
        self.kinds(o).is_some()
    }

    /// The lines of the current window, to the message line and without it.
    pub(super) fn summary(&self, o: &Options, width: usize) -> Vec<Vec<u8>> {
        let paint = Painter { o, width };
        let mut lines = Vec::new();
        if !o.hide_load {
            let mut line = paint.line(Style::Text);
            let title = self.title.as_str();
            if o.alternate {
                // The name says whether the commands for tasks work.
                let look = if o.off || o.batch {
                    Look::default()
                } else {
                    o.reversed(HEAD)
                };
                line.put(look, o.label()).put(Look::default(), &title[3..]);
            } else {
                line.put(Look::default(), title);
            }
            lines.push(line.done());
        }
        if !o.hide_cpu {
            let mut counts = [0; 4];
            // All of them, whichever users the window shows.
            for row in &self.rows {
                counts[match row.stat.state {
                    b'R' => 0,
                    b'T' | b't' => 2,
                    b'Z' => 3,
                    _ => 1,
                }] += 1;
            }
            let [running, sleeping, stopped, zombie] = counts;
            let items = [
                (counts.iter().sum::<usize>(), "total,"),
                (running, "running,"),
                (sleeping, "sleeping,"),
                (stopped, "stopped,"),
                (zombie, "zombie"),
            ];
            let mut line = paint.line(Style::Text);
            let label = if o.threads { "Threads:" } else { "Tasks:" };
            let items = items.map(|(n, name)| (format!("{n:4} "), name));
            paint.counts(&mut line, label, items);
            lines.push(line.done());
            paint.processors(&self.processors(o), &mut lines);
        }
        if !o.hide_memory {
            paint.memory(self, &mut lines);
        }
        lines
    }
}
