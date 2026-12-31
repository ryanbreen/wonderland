//! The bus mapping of -M: which bridges lead to which buses, by what the
//! bridges say of themselves (PCI-to-PCI Bridge Architecture 1.2 section 3.2).
use crate::{read::Function, select::Select};
use std::{
    collections::HashMap,
    io::{self, Write},
};

struct Bridge {
    slot: u8,
    function: u8,
    /// The buses on its near side and right behind it, and the last behind it.
    near: u8,
    first: u8,
    last: u8,
}

/// The functions that a scan of the buses comes across. A device answers for
/// more than its first function only where that one says that there are more.
fn scan<'a>(all: &'a [Function], select: &Select) -> Vec<&'a Function> {
    let domain = select.domain();
    let first = |f: &Function| {
        all.iter().find(|other| {
            (other.domain, other.bus, other.slot, other.function) == (f.domain, f.bus, f.slot, 0)
        })
    };
    let answers = |f: &Function| match f.function {
        0 => true,
        _ => first(f).is_some_and(|f| f.raw[14] & 0x80 != 0),
    };
    all.iter()
        .filter(|f| f.domain == domain && select.reaches(f) && answers(f))
        .collect()
}

/// `each` prints a function as it would be without -M.
pub fn show(
    out: &mut dyn Write,
    all: &[Function],
    select: &Select,
    each: &dyn Fn(&mut dyn Write, &Function) -> io::Result<()>,
) -> io::Result<()> {
    writeln!(
        out,
        "WARNING: Bus mapping can be reliable only with direct hardware access enabled.\n"
    )?;
    // The buses in their order, each with its bridges.
    let mut buses: Vec<(u8, Vec<Bridge>)> = Vec::new();
    for f in scan(all, select) {
        if buses.last().is_none_or(|(bus, _)| *bus != f.bus) {
            buses.push((f.bus, Vec::new()));
        }
        if !select.takes(f) {
            continue;
        }
        each(out, f)?;
        if !matches!(f.header(), 1 | 2) {
            continue;
        }
        let (near, first, mut last) = (f.raw[24], f.raw[25], f.raw[26]);
        writeln!(
            out,
            "## {:02x}:{:02x}.{} is a bridge from {near:02x} to {first:02x}-{last:02x}",
            f.bus, f.slot, f.function
        )?;
        if near != f.bus {
            writeln!(out, "!!! Bridge points to invalid primary bus.")?;
        }
        if first > last {
            writeln!(out, "!!! Bridge points to invalid bus range.")?;
            last = first;
        }
        if let Some((_, bridges)) = buses.last_mut() {
            bridges.push(Bridge {
                slot: f.slot,
                function: f.function,
                near,
                first,
                last,
            });
        }
    }
    writeln!(out, "\nSummary of buses:\n")?;
    let mut ways = Ways::default();
    for (bus, _) in &buses {
        if !ways.seen[usize::from(*bus)] {
            ways.follow(&buses, *bus, (0, 255));
        }
    }
    for (bus, bridges) in &buses {
        match ways.over[usize::from(*bus)] {
            Some((near, slot, function)) => {
                writeln!(out, "{bus:02x}: Entered via {near:02x}:{slot:02x}.{function}")?;
            }
            None if *bus == 0 => writeln!(out, "{bus:02x}: Primary host bus")?,
            None => writeln!(out, "{bus:02x}: Secondary host bus (?)")?,
        }
        for bridge in bridges.iter().rev() {
            let Bridge { slot, function, first, last, .. } = bridge;
            let bug = ways.bugs.get(&(*bus, *slot, *function)).unwrap_or(&"");
            writeln!(out, "\t{slot:02x}.{function} Bridge to {first:02x}-{last:02x}{bug}")?;
        }
    }
    Ok(())
}

/// How the buses hang together.
struct Ways {
    seen: [bool; 256],
    /// The bridge that leads to each bus: the bus that it names as its own, its slot, and its
    /// function.
    over: [Option<(u8, u8, u8)>; 256],
    /// What is wrong with a bridge, by its bus, slot, and function.
    bugs: HashMap<(u8, u8, u8), &'static str>,
}
impl Default for Ways {
    fn default() -> Self {
        Self {
            seen: [false; 256],
            over: [None; 256],
            bugs: HashMap::new(),
        }
    }
}
impl Ways {
    /// Go behind each bridge of a bus, the last one first, which must stay in the range that
    /// leads here. Each bus is followed once, so this ends.
    fn follow(&mut self, buses: &[(u8, Vec<Bridge>)], bus: u8, range: (u8, u8)) {
        self.seen[usize::from(bus)] = true;
        let Some((_, bridges)) = buses.iter().find(|(own, _)| *own == bus) else {
            return;
        };
        for bridge in bridges.iter().rev() {
            let Bridge { near, slot, function, first, last } = *bridge;
            let bug = if self.seen[usize::from(first)] {
                " <overlap bug>"
            } else if first < range.0 || last > range.1 {
                " <crossing bug>"
            } else {
                self.over[usize::from(first)] = Some((near, slot, function));
                self.follow(buses, first, (first, last));
                continue;
            };
            self.bugs.insert((bus, slot, function), bug);
        }
    }
}
