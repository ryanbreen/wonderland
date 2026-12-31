//! table.txt, read once.
use std::sync::OnceLock;

/// The kind of an encoding.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Legacy,
    Vex,
    Evex,
    Xop,
}

/// The prefix that a row asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Need {
    Any,
    /// Neither F2 nor F3.
    Plain,
    /// One of these alone: 0 for none, 0x66, 0xf2, or 0xf3.
    Only(u8),
}

#[derive(Clone, Debug)]
pub struct Row {
    pub need: Need,
    pub w: Option<bool>,
    /// A bit for each vector length.
    pub lengths: u8,
    pub reg: Option<u8>,
    pub rm: Option<u8>,
    pub memory: Option<bool>,
    pub long: Option<bool>,
    /// The operand has to be relative to the instruction pointer.
    pub relative: bool,
    /// Both syntaxes, each with one name or one for each size.
    pub names: [&'static str; 2],
    pub operands: Vec<&'static str>,
    pub flags: Vec<&'static str>,
}
impl Row {
    pub fn has(&self, flag: &str) -> bool {
        self.flags.contains(&flag)
    }
}

pub struct Table {
    /// Where the rows of each kind, map, and opcode start.
    starts: Vec<u32>,
    rows: Vec<Row>,
}
fn slot(kind: Kind, map: u8, opcode: u8) -> usize {
    (kind as usize) << 12 | usize::from(map & 15) << 8 | usize::from(opcode)
}
impl Table {
    pub fn rows(&self, kind: Kind, map: u8, opcode: u8) -> &[Row] {
        let at = slot(kind, map, opcode);
        &self.rows[self.starts[at] as usize..self.starts[at + 1] as usize]
    }
}

/// How the names after one another count.
enum Step {
    None,
    Opcode(u8),
    Reg,
    Rm,
}

fn line(text: &'static str, out: &mut Vec<(usize, Row)>) -> Option<()> {
    let mut words = text.split(' ');
    let place = words.next()?;
    let names = words.next()?;
    let operands = match words.next() {
        None | Some("-") => Vec::new(),
        Some(list) => list.split(',').collect(),
    };
    let kind = match place.as_bytes()[0] {
        b'l' => Kind::Legacy,
        b'v' => Kind::Vex,
        b'e' => Kind::Evex,
        _ => Kind::Xop,
    };
    let map = u8::from_str_radix(&place[1..2], 16).ok()?;
    let first = u8::from_str_radix(place.get(3..5)?, 16).ok()?;
    let mut last = first;
    let mut step = Step::None;
    let mut row = Row {
        need: match kind {
            Kind::Legacy => Need::Any,
            _ => Need::Only(0),
        },
        w: None,
        lengths: 0xff,
        reg: None,
        rm: None,
        memory: None,
        long: None,
        relative: false,
        names: [""; 2],
        operands,
        flags: words.collect(),
    };
    let mut rest = &place[5..];
    while !rest.is_empty() {
        let end = rest[1..]
            .find(['.', '/', '%', '+', '-'])
            .map_or(rest.len(), |i| i + 1);
        // "/+" and "%+" have their sign in second place.
        let end = if rest[1..].starts_with('+') { 2 } else { end };
        let (mark, value) = (rest.as_bytes()[0], &rest[1..end]);
        match (mark, value) {
            (b'/', "+") => step = Step::Reg,
            (b'%', "+") => step = Step::Rm,
            (b'/', n) => row.reg = n.parse().ok(),
            (b'%', n) => row.rm = n.parse().ok(),
            (b'+', n) => step = Step::Opcode(n.parse().ok()?),
            (b'-', n) => last = u8::from_str_radix(n, 16).ok()?,
            (_, "p") => row.need = Need::Only(0),
            (_, "v") => row.need = Need::Plain,
            (_, "66") => row.need = Need::Only(0x66),
            (_, "f2") => row.need = Need::Only(0xf2),
            (_, "f3") => row.need = Need::Only(0xf3),
            (_, "w0") => row.w = Some(false),
            (_, "w1") => row.w = Some(true),
            (_, "m") => row.memory = Some(true),
            (_, "r") => row.memory = Some(false),
            (_, "64") => row.long = Some(true),
            (_, "32") => row.long = Some(false),
            (_, "rip") => row.relative = true,
            (_, l) => row.lengths = l[1..].bytes().map(|b| 1 << (b & 7)).sum(),
        }
        rest = &rest[end..];
    }
    let (att, intel) = names.split_once('|').unwrap_or((names, names));
    if matches!(step, Step::None) {
        row.names = [att, intel];
        for opcode in first..=last {
            out.push((slot(kind, map, opcode), row.clone()));
        }
        return Some(());
    }
    for (i, (att, intel)) in att.split(';').zip(intel.split(';')).enumerate() {
        if att == "-" {
            continue;
        }
        let mut row = row.clone();
        row.names = [att, intel];
        let i = i as u8;
        let opcode = match step {
            Step::Opcode(n) => first + n * i,
            _ => first,
        };
        match step {
            Step::Reg => row.reg = Some(i),
            Step::Rm => row.rm = Some(i),
            _ => {}
        }
        out.push((slot(kind, map, opcode), row));
    }
    Some(())
}

pub fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut rows = Vec::new();
        for text in include_str!("table.txt").lines() {
            if !text.starts_with('#') {
                let read = line(text, &mut rows);
                debug_assert!(read.is_some(), "{text}");
            }
        }
        rows.sort_by_key(|(at, _)| *at);
        let mut starts = vec![0; slot(Kind::Xop, 15, 255) + 2];
        for (at, _) in &rows {
            starts[at + 1] += 1
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1]
        }
        Table {
            starts,
            rows: rows.into_iter().map(|(_, row)| row).collect(),
        }
    })
}

#[test]
fn every_line_is_read() {
    let mut rows = Vec::new();
    for text in include_str!("table.txt").lines() {
        assert!(
            text.starts_with('#') || line(text, &mut rows).is_some(),
            "{text}"
        );
    }
    assert!(rows.len() > 1500);
}
