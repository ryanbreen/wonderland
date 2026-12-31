//! Which symbol names an address.
use crate::View;
use bu_elf::{cli::*, contents::compression_header, versions::Versions, Elf, Relocation, Section};
use std::{cmp::Reverse, collections::HashMap};

/// The kinds of a symbol, the one that names an address first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    Function,
    Object,
    Other,
}
pub struct Label {
    pub name: Vec<u8>,
    pub value: u64,
    pub size: u64,
    pub section: usize,
    pub class: Class,
    /// The name ends in the version of the symbol.
    pub versioned: bool,
    /// Global symbols come before weak ones, and those before local ones.
    rank: u8,
    /// An entry of the procedure linkage table, which the symbol table does not hold.
    synthetic: bool,
}
pub struct Labels {
    /// Every label, by address, and where the lists below find them.
    all: Vec<Label>,
    every: Vec<u32>,
    placed: Vec<u32>,
    homes: HashMap<usize, Vec<u32>>,
    /// They come from the dynamic table: the file is stripped.
    pub dynamic: bool,
    /// There are mapping symbols, which name nothing.
    mapped: bool,
}

/// A name and the distance from it.
pub struct Place<'a> {
    pub name: &'a [u8],
    pub offset: u64,
    /// The address comes before the symbol.
    pub before: bool,
    pub label: Option<&'a Label>,
}

impl Labels {
    pub fn new(v: &View) -> Result<Self> {
        let e = v.e;
        let mut labels = Vec::new();
        let table = |kind| e.sections.iter().find(|s| s.kind == kind);
        let versions = e.versions().map_err(bad)?;
        let table = table(2).or_else(|| table(11));
        let symbols = match table {
            Some(table) => e.symbols(table).map_err(bad)?,
            None => Vec::new(),
        };
        let mapped = symbols.iter().any(|s| s.mapping());
        for (i, s) in symbols.iter().enumerate().skip(1) {
            if s.name.is_empty()
                || matches!(s.shndx, 0 | 0xfff2)
                || matches!(s.kind(), 3 | 4)
                || s.mapping()
            {
                continue;
            }
            let placed = usize::from(s.shndx) < e.sections.len();
            let mut name = s.name.to_vec();
            let bare = name.len();
            if let Some(version) = table.and_then(|t| versions.symbol(t, i)) {
                version.suffix(&mut name, true);
            } else if table.and_then(|t| versions.symbol_index(t, i)).is_some() {
                name.extend(b"@@Base")
            }
            labels.push(Label {
                versioned: name.len() > bare,
                name,
                value: s
                    .start(e.machine)
                    .wrapping_add(match placed && e.kind == 1 {
                        // --adjust-vma moves the sections of a linked file, not its symbols.
                        true => v.adjust,
                        false => 0,
                    }),
                size: s.size,
                section: s.shndx.into(),
                class: match s.kind() {
                    2 => Class::Function,
                    1 => Class::Object,
                    _ => Class::Other,
                },
                rank: match s.bind() {
                    0 => 2,
                    2 => 1,
                    _ => 0,
                },
                synthetic: false,
            });
        }
        for s in e.synthetic().map_err(bad)? {
            labels.push(Label {
                versioned: false,
                name: s.name,
                value: s.value.wrapping_add(v.adjust),
                size: 0,
                section: s.shndx.into(),
                class: Class::Function,
                rank: 0,
                synthetic: true,
            });
        }
        labels.sort_by(|a, b| {
            let key = |l: &Label| (l.value, l.class, l.rank, Reverse(l.size));
            let bare = |l: &Label| {
                l.name
                    .iter()
                    .position(|b| *b == b'@')
                    .unwrap_or(l.name.len())
            };
            key(a)
                .cmp(&key(b))
                .then_with(|| a.name[..bare(a)].cmp(&b.name[..bare(b)]))
                .then_with(|| a.name.cmp(&b.name))
        });
        let every: Vec<u32> = (0..labels.len() as u32).collect();
        let section = |i: &u32| labels[*i as usize].section;
        let mut homes: HashMap<usize, Vec<u32>> = HashMap::new();
        for i in &every {
            homes.entry(section(i)).or_default().push(*i)
        }
        Ok(Self {
            placed: every
                .iter()
                .copied()
                .filter(|i| section(i) != 0xfff1)
                .collect(),
            every,
            homes,
            all: labels,
            dynamic: table.is_some_and(|t| t.kind == 11),
            mapped,
        })
    }

    /// Without any symbol, an address stands for itself.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty() && !self.mapped
    }

    /// The labels of a section, by address.
    pub fn of(&self, section: usize) -> impl Iterator<Item = &Label> {
        self.home(section).iter().map(|i| &self.all[*i as usize])
    }
    fn home(&self, section: usize) -> &[u32] {
        self.homes.get(&section).map_or(&[], |list| list)
    }
    /// The first address after another that a label of the section names.
    pub fn next(&self, section: usize, address: u64) -> Option<u64> {
        let list = self.home(section);
        let i = list.partition_point(|i| self.all[*i as usize].value <= address);
        Some(self.all[*list.get(i)? as usize].value)
    }

    /// The first label of the last address that is not after this one, or else the
    /// first label of all.
    fn nearest(&self, list: &[u32], address: u64) -> Option<Place<'_>> {
        let value = |i: &u32| self.all[*i as usize].value;
        let end = list.partition_point(|i| value(i) <= address);
        let at = match end.checked_sub(1) {
            Some(last) => {
                let last = value(&list[last]);
                list.partition_point(|i| value(i) < last)
            }
            None => 0,
        };
        let l = &self.all[*list.get(at)? as usize];
        Some(Place {
            name: &l.name,
            offset: l.value.abs_diff(address),
            before: l.value > address,
            label: Some(l),
        })
    }

    /// The symbol that names an address, as seen from a section. An unlinked object's
    /// sections all start at zero, so an address within the section goes by its symbols.
    /// A heading names a place in the section itself, whatever comes before it.
    pub fn find<'a>(
        &'a self,
        v: &View<'a, '_>,
        address: u64,
        section: usize,
        heading: bool,
    ) -> Option<Place<'a>> {
        let base = |s: &Section| if v.e.kind == 1 { v.base(s) } else { s.addr };
        let inside = |s: &Section| address.wrapping_sub(base(s)) < whole(v.e, s);
        // The reference passes over the sections for a place that an x86 instruction names.
        let any = v.e.kind != 1 && !matches!(v.e.machine, 40 | 183) && !heading;
        if any && !self.all.is_empty() {
            return self.nearest(&self.every, address);
        }
        let home = if heading || inside(&v.e.sections[section]) {
            Some(section)
        } else if v.e.kind == 1 {
            None
        } else {
            v.e.sections
                .iter()
                .position(|s| s.flags & 2 != 0 && inside(s))
        };
        // A stripped file's few symbols name the addresses of any section.
        if self.dynamic {
            let own = self.nearest(self.home(section), address);
            let place = match own.filter(|p| home == Some(section) && (heading || !p.before)) {
                Some(place) => Some(place),
                None if heading => None,
                None => self.nearest(&self.placed, address).filter(|p| !p.before),
            };
            if place.is_some() {
                return place;
            }
        }
        // With mapping symbols alone, the section itself names any address.
        if let Some(home) = home.or(self.all.is_empty().then_some(section)) {
            let s = &v.e.sections[home];
            let place = self.nearest(self.home(home), address);
            // The start of the procedure linkage table has no entry to go by.
            let arm = matches!(v.e.machine, 40 | 183);
            let entry = |p: &Place| arm && p.label.is_some_and(|l| l.synthetic);
            if let Some(place) = place.filter(|p| !(p.before && entry(p))) {
                return Some(place);
            }
            if inside(s) || heading || self.all.is_empty() {
                return Some(Place {
                    name: s.name,
                    offset: address.wrapping_sub(base(s)),
                    before: false,
                    label: None,
                });
            }
        }
        self.nearest(&self.every, address)
    }

    /// The function around an address, without the help of debugging data.
    pub fn function(&self, address: u64, section: usize) -> Option<&Label> {
        let list = self.home(section);
        let end = list.partition_point(|i| self.all[*i as usize].value <= address);
        let mut best: Option<&Label> = None;
        for i in list[..end].iter().rev() {
            let l = &self.all[*i as usize];
            if best.is_some_and(|b| b.value != l.value) {
                break;
            }
            if l.class != Class::Object && !l.synthetic {
                best = Some(l)
            }
        }
        best
    }
}

/// The size of a section, before its compression if it has any.
fn whole(e: &Elf, s: &Section) -> u64 {
    if !s.compressed() {
        return s.size;
    }
    compression_header(e.layout, s.data).map_or(s.size, |(_, size, _, _)| size)
}

/// The name of a relocation's symbol, with its version if the file has versions.
pub fn relocated(e: &Elf, versions: &Versions, r: &Relocation) -> Vec<u8> {
    let Some(symbol) = &r.symbol else {
        return b"*ABS*".to_vec();
    };
    if symbol.kind() == 3 {
        return e.section_name(symbol.shndx).to_vec();
    }
    let mut name = symbol.name.to_vec();
    if e.kind != 1 {
        let index = r.index as usize;
        let raw = e
            .sections
            .iter()
            .find(|s| s.kind == 11)
            .and_then(|table| versions.symbol_index(table, index));
        if let Some(raw) = raw {
            match versions.lookup(raw) {
                Some(version) => version.suffix(&mut name, false),
                None => name.extend(b"@Base"),
            }
        }
    }
    name
}
