#![forbid(unsafe_code)]
use bu_demangle::{Options, Style};
use bu_elf::{
    cli::{
        self, bad,
        Arg::{Flag, Optional, Required},
        Args, Spec,
    },
    contents::Debugging,
    functions::Functions,
    load::{load, Parts},
    Elf, Section, Symbol, ABSOLUTE, RESERVED,
};
use std::{
    collections::{HashMap, VecDeque},
    ffi::{OsStr, OsString},
    io::{self, BufRead, Seek, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

const TABLE: &[Spec] = &[
    Spec::new("addresses", Some('a'), Flag),
    Spec::new("target", Some('b'), Required),
    Spec::new("demangle", None, Optional),
    Spec::short_only("demangle", 'C'),
    Spec::new("no-recurse-limit", Some('r'), Flag),
    Spec::new("no-recursion-limit", None, Flag),
    Spec::new("recurse-limit", Some('R'), Flag),
    Spec::new("recursion-limit", None, Flag),
    Spec::new("exe", Some('e'), Required),
    Spec::new("functions", Some('f'), Flag),
    Spec::new("basenames", Some('s'), Flag),
    Spec::new("inlines", Some('i'), Flag),
    Spec::new("pretty-print", Some('p'), Flag),
    Spec::new("section", Some('j'), Required),
    Spec::new("help", Some('H'), Flag),
    Spec::new("version", Some('V'), Flag),
];
const HELP: &str = "Usage: addr2line [-afCsip] [-e FILE] [-j SECTION] [ADDRESS ...]
Read hexadecimal addresses or symbol offsets from arguments or standard input.
  -e FILE     read ELF debug information from FILE (default a.out)
  -j SECTION  interpret addresses as offsets within SECTION
  -a          include the address
  -f          include the function name
  -C          decode C++ names
  -s          omit directories
  -p          put each location on one line
  -i          include inline callers";

fn number(word: &[u8]) -> Option<u64> {
    let digits = word
        .strip_prefix(b"0x")
        .or_else(|| word.strip_prefix(b"0X"))
        .unwrap_or(word);
    u64::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
}
/// The address that a word means. A symbol has a section too.
fn address(
    word: &[u8],
    symbols: &[Symbol<'_>],
    decoder: &Options,
    machine: u16,
) -> Option<(u64, Option<usize>)> {
    let word = word.trim_ascii();
    if let Some(n) = number(word) {
        return Some((n, None));
    }
    let mut parts = word.splitn(2, |&b| b == b'+');
    let name = parts.next()?;
    let offset = number(parts.next().unwrap_or(b"0"))?;
    let symbol = symbols
        .iter()
        .find(|s| s.shndx != 0 && (s.name == name || decoder.decode(s.name) == name))?;
    let (section, start) = symbol.place(machine);
    Some((start.checked_add(offset)?, Some(section)))
}

/// The sections that the source positions come from: those of the file, or of the file
/// that holds its debugging information. In an object that has not been linked, each
/// section starts at zero, and `spread` keeps their addresses apart.
struct Source<'e, 'a> {
    elf: &'e Elf<'a>,
    data: Debugging<'e, 'a>,
}
impl Source<'_, '_> {
    fn debug(&self) -> bu_dwarf::Debug<'_> {
        bu_dwarf::Debug::parse(!self.elf.layout.little, |name| self.data.get(name))
    }
}
/// The places that a number may mean: in the section with a name, or in any.
fn places(elf: &Elf, n: u64, section: Option<usize>) -> Vec<(usize, u64)> {
    let sections = elf.sections.iter().enumerate();
    let inside = |s: &Section| {
        let start = if section.is_some() { 0 } else { s.addr };
        n.checked_sub(start).filter(|n| *n < s.size)
    };
    let base = |i: usize, s: &Section| match elf.kind {
        1 => elf.spread(i),
        _ => s.addr,
    };
    sections
        .filter(|(i, s)| section.map_or(s.flags & 2 != 0, |section| section == *i))
        .filter_map(|(i, s)| Some((i, base(i, s).wrapping_add(inside(s)?))))
        .collect()
}

/// For each section of `from`, the index of the one of the same name in `to`. Of sections with
/// one name, the first is the first there.
fn matches(from: &Elf<'_>, to: &Elf<'_>) -> Vec<Option<usize>> {
    let mut places: HashMap<&[u8], VecDeque<usize>> = HashMap::new();
    for (i, s) in to.sections.iter().enumerate() {
        places.entry(s.name).or_default().push_back(i)
    }
    let place = |s: &Section| places.get_mut(s.name)?.pop_front();
    from.sections.iter().map(place).collect()
}

fn run(a: &Args, out: &mut dyn Write) -> io::Result<()> {
    let path = OsStr::from_bytes(a.get("exe").unwrap_or(b"a.out"));
    let failed = |e| {
        cli::complain("addr2line", path, &e);
        bad("")
    };
    let mut file = cli::open(path).map_err(failed)?;
    let same = file.try_clone().map_err(failed)?;
    let mut bytes = load(same, Parts::Symbols).map_err(failed)?;
    cli::target(a).map_err(failed)?;
    // The debugging information of a large file takes long to read, and a number that no section
    // has needs none of it.
    let nowhere = Elf::object(&bytes).is_ok_and(|elf| {
        let outside = |n| places(&elf, n, None).is_empty();
        let known = |word: &&OsStr| number(word.as_bytes().trim_ascii()).is_some_and(outside);
        let words = &a.0.operands;
        let own = elf.section(b".gnu_debuglink").is_none() && !a.has("section");
        own && !words.is_empty() && words.iter().all(known)
    });
    // A pipe has been read whole.
    if !nowhere && file.rewind().is_ok() {
        bytes = load(file, Parts::All).map_err(failed)?;
    }
    let mut elf = match Elf::object(&bytes) {
        Ok(elf) => elf,
        Err(text) => {
            cli::complain("addr2line", path, &bad(text));
            return Err(bad(""));
        }
    };
    if nowhere {
        // These bytes were not read.
        let contents = elf.sections.iter_mut().filter(|s| s.kind == 1);
        contents.for_each(|s| s.data = &[]);
    }
    let digits = elf.digits();
    let style = if a.has("demangle") {
        bu_elf::names::style(a.get("demangle"))?
    } else {
        Style::Auto
    };
    let section = a
        .get("section")
        .map(|name| {
            let found = elf.sections.iter().position(|s| s.name == name);
            found.ok_or_else(|| bad("section not found"))
        })
        .transpose()?;
    let mut symbols = vec![];
    for s in elf.sections.iter().filter(|s| matches!(s.kind, 2 | 11)) {
        symbols.extend(elf.symbols(s).map_err(bad)?)
    }
    let data = elf.debugging();
    let linked = if data.get(b".debug_line").is_empty() {
        bu_elf::debug::debuglink(&elf, path.as_ref()).0
    } else {
        None
    };
    let other = linked.as_ref().and_then(|l| Elf::parse(&l.bytes).ok());
    if let Some(other) = &other {
        // The numbers of the sections are those of this file, which can have fewer.
        let homes = matches(other, &elf);
        for s in other.sections.iter().filter(|s| s.kind == 2) {
            symbols.extend(other.symbols(s).map_err(bad)?.into_iter().map(|mut s| {
                if (1..RESERVED).contains(&s.shndx) {
                    s.shndx = homes.get(s.shndx).copied().flatten().unwrap_or(ABSOLUTE)
                }
                s
            }))
        }
    }
    let source = Source { elf: &elf, data };
    let other = other.as_ref().map(|elf| Source {
        data: elf.debugging(),
        elf,
    });
    let debug = other.as_ref().unwrap_or(&source).debug();
    let homes = other.as_ref().map(|other| matches(&elf, other.elf));
    // The place of an address in the file that has the debugging information.
    let there = |i: usize, pc: u64| match (&other, &homes) {
        (Some(other), Some(homes)) => {
            let base = other.elf.spread(homes[i]?);
            Some(pc.wrapping_sub(elf.spread(i)).wrapping_add(base))
        }
        _ => Some(pc),
    };
    let pretty = a.has("pretty-print");
    let decoder = Options {
        extended: matches!(
            a.last(&[
                "no-recurse-limit",
                "no-recursion-limit",
                "recurse-limit",
                "recursion-limit"
            ]),
            Some("no-recurse-limit" | "no-recursion-limit")
        ),
        style,
        verbose: false,
        ..Options::default()
    };
    let mut functions = Functions::new(if nowhere { &[] } else { &symbols }, source.elf.machine);
    let mut show = |word: &[u8]| -> io::Result<()> {
        let machine = source.elf.machine;
        let (n, home) = address(word, &symbols, &decoder, machine).unwrap_or_default();
        if a.has("addresses") {
            write!(out, "0x{n:0digits$x}")?;
            out.write_all(if pretty { b": " } else { b"\n" })?
        }
        // The sections of an object that has not been linked all start at zero.
        let section = match home {
            Some(home) if source.elf.kind == 1 => Some(home),
            Some(_) => None,
            None => section,
        };
        let places = places(source.elf, n, section);
        let with = |&(i, pc): &(usize, u64)| Some((i, pc, debug.frames(there(i, pc)?)));
        let found = places.iter().filter_map(with).find(|f| !f.2.is_empty());
        let (index, pc, mut frames) = match (found, places.first()) {
            (Some(found), _) => found,
            (None, Some(&(index, pc))) => (index, pc, vec![]),
            (None, None) => (0, 0, vec![]),
        };
        let inside = !places.is_empty();
        let pc = pc.wrapping_sub(source.elf.spread(index));
        // Without a line, the symbol table still tells the function, and the file of a local one.
        let symbol = functions
            .find(index, pc)
            .filter(|_| inside)
            .map(|i| (i, &symbols[i]));
        let nowhere = frames.is_empty() && symbol.is_none();
        let mut line_known = true;
        if frames.is_empty() {
            line_known = symbol.is_none();
            let file = symbol
                .filter(|(_, s)| s.info >> 4 == 0)
                .and_then(|(at, _)| {
                    let before = symbols[..at].iter().rev();
                    before.into_iter().find(|s| s.info & 15 == 4)
                });
            frames.push(bu_dwarf::Frame {
                file: file.map_or(b"??".to_vec(), |s| s.name.to_vec()),
                line: 0,
                function: b"",
                plain: false,
                discriminator: 0,
            })
        }
        for (depth, frame) in frames.into_iter().enumerate() {
            if depth != 0 {
                if !a.has("inlines") {
                    break;
                }
                if pretty {
                    out.write_all(b" (inlined by) ")?
                }
            }
            if a.has("functions") {
                let mut name = frame.function;
                if name.is_empty() || depth == 0 && frame.plain {
                    name = symbol.map_or(name, |(_, s)| s.name)
                }
                if name.is_empty() {
                    out.write_all(b"??")?
                } else if a.has("demangle") {
                    out.write_all(&decoder.decode(name))?
                } else {
                    out.write_all(name)?
                }
                let nothing = depth == 0 && nowhere;
                out.write_all(match pretty {
                    true if nothing => b" ",
                    true => b" at ",
                    false => b"\n",
                })?;
            }
            let mut file = frame.file.as_slice();
            if a.has("basenames") {
                file = file.rsplit(|&b| b == b'/').next().unwrap_or(file)
            }
            out.write_all(file)?;
            if line_known {
                write!(out, ":{}", frame.line)?
            } else {
                write!(out, ":?")?
            }
            if frame.discriminator != 0 {
                write!(out, " (discriminator {})", frame.discriminator)?
            }
            writeln!(out)?;
        }
        out.flush()
    };
    if a.0.operands.is_empty() {
        let mut line = vec![];
        let mut input = io::stdin().lock();
        while input.read_until(b'\n', &mut line)? != 0 {
            show(&line)?;
            line.clear()
        }
    } else {
        for addr in &a.0.operands {
            show(addr.as_bytes())?
        }
    }
    Ok(())
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    cli::run(
        "addr2line",
        env!("CARGO_PKG_VERSION"),
        argv,
        TABLE,
        HELP,
        run,
    )
}

#[test]
fn a_section_of_another_file_has_the_same_name() {
    let file = |names: &[&'static str]| {
        let mut elf = Elf::raw(&[], true);
        let section = |name: &&'static str| Section {
            name: name.as_bytes(),
            ..Section::default()
        };
        elf.sections = names.iter().map(section).collect();
        elf
    };
    let whole = file(&["", ".note", ".text", ".text", ".data"]);
    let stripped = file(&["", ".text", ".text", ".data", ".gnu_debuglink"]);
    let expected = [Some(0), Some(2), Some(3), Some(4), None];
    assert_eq!(matches(&stripped, &whole), expected);
}
