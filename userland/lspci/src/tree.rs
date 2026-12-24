//! Which bridge leads to which bus (PCI-to-PCI Bridge Architecture 1.2
//! section 3.2.5), for the paths of -P and the tree of -t.
use crate::read::Function;
use std::{
    collections::BTreeSet,
    io::{self, Write},
};

/// The first and last bus behind a bridge.
fn behind(f: &Function) -> Option<(u8, u8)> {
    (matches!(f.header(), 1 | 2)).then(|| (f.raw[25], f.raw[26]))
}

/// The nearest bridge to a bus. A bridge leads only to buses numbered above
/// its own, so following bridges upward always ends.
fn parent(all: &[Function], domain: u32, bus: u8) -> Option<usize> {
    all.iter()
        .enumerate()
        .filter(|(_, f)| f.domain == domain)
        .filter_map(|(i, f)| {
            let (first, last) = behind(f)?;
            (f.bus < first && first <= bus && bus <= last).then_some((first, i))
        })
        .max_by_key(|&(first, i)| (first, std::cmp::Reverse(i)))
        .map(|(_, i)| i)
}

/// The bridges on the way to a bus, the outermost first.
pub fn path(all: &[Function], domain: u32, bus: u8) -> Vec<usize> {
    let mut found = Vec::new();
    let mut bus = bus;
    while let Some(bridge) = parent(all, domain, bus) {
        found.push(bridge);
        bus = all[bridge].bus;
    }
    found.reverse();
    found
}

struct Node {
    label: String,
    /// Whether this is a bus drawn by its number, and not a function.
    bus: bool,
    below: Vec<Node>,
}

impl Node {
    fn draw(&self, out: &mut dyn Write, lead: &str) -> io::Result<()> {
        write!(out, "{}", self.label)?;
        let lead = lead.to_owned() + &" ".repeat(self.label.len());
        match &self.below[..] {
            [] => writeln!(out),
            [only] if only.bus => only.draw(out, &lead),
            [only] => {
                write!(out, "--")?;
                only.draw(out, &(lead + "  "))
            }
            many => {
                for (i, node) in many.iter().enumerate() {
                    let last = i + 1 == many.len();
                    if i > 0 {
                        write!(out, "{lead}")?;
                    }
                    write!(out, "{}-", if last { '\\' } else { '+' })?;
                    node.draw(out, &format!("{lead}{} ", if last { ' ' } else { '|' }))?;
                }
                Ok(())
            }
        }
    }
}

struct Tree<'a> {
    all: &'a [Function],
    /// What the options chose.
    chosen: &'a [bool],
    /// Each function's nearest bridge.
    parents: Vec<Option<usize>>,
    /// What leads to a chosen function, itself included.
    leading: Vec<bool>,
    name: &'a dyn Fn(&Function) -> String,
}

impl Tree<'_> {
    /// The functions on a bus. Everything below a chosen bridge is shown.
    fn functions(&self, domain: u32, bus: u8, whole: bool) -> Vec<Node> {
        let mut nodes = Vec::new();
        for (i, f) in self.all.iter().enumerate() {
            if (f.domain, f.bus) != (domain, bus) || !(whole || self.leading[i]) {
                continue;
            }
            let mut label = format!("{:02x}.{}", f.slot, f.function);
            let mut below = Vec::new();
            match behind(f) {
                Some((first, last)) => {
                    label += &format!("-[{first:02x}");
                    if first != last {
                        label += &format!("-{last:02x}");
                    }
                    label += "]--";
                    if f.bus < first {
                        below = self.buses(i, first, whole || self.chosen[i]);
                    }
                }
                None => label += &(self.name)(f),
            }
            nodes.push(Node {
                label,
                bus: false,
                below,
            });
        }
        nodes
    }

    /// What is behind a bridge: the functions of its own bus, or every bus by
    /// its number when there are others that no other bridge leads to.
    fn buses(&self, bridge: usize, first: u8, whole: bool) -> Vec<Node> {
        let domain = self.all[bridge].domain;
        let mut buses: BTreeSet<u8> = (0..self.all.len())
            .filter(|&i| self.parents[i] == Some(bridge) && (whole || self.leading[i]))
            .map(|i| self.all[i].bus)
            .collect();
        if whole || buses.is_empty() {
            buses.insert(first);
        }
        if buses.len() == 1 && buses.contains(&first) {
            return self.functions(domain, first, whole);
        }
        buses
            .into_iter()
            .map(|bus| self.bus(domain, bus, whole))
            .collect()
    }

    fn bus(&self, domain: u32, bus: u8, whole: bool) -> Node {
        Node {
            label: format!("[{domain:04x}:{bus:02x}]-"),
            bus: true,
            below: self.functions(domain, bus, whole),
        }
    }
}

pub fn show(
    out: &mut dyn Write,
    all: &[Function],
    chosen: &[bool],
    name: &dyn Fn(&Function) -> String,
) -> io::Result<()> {
    let parents: Vec<_> = all.iter().map(|f| parent(all, f.domain, f.bus)).collect();
    let mut leading = vec![false; all.len()];
    for i in (0..all.len()).filter(|&i| chosen[i]) {
        let mut at = Some(i);
        while let Some(i) = at.filter(|&i| !leading[i]) {
            leading[i] = true;
            at = parents[i];
        }
    }
    let tree = Tree {
        all,
        chosen,
        parents,
        leading,
        name,
    };
    let domains: BTreeSet<u32> = all.iter().map(|f| f.domain).collect();
    for domain in domains {
        let roots: BTreeSet<u8> = (0..all.len())
            .filter(|&i| all[i].domain == domain && tree.parents[i].is_none() && tree.leading[i])
            .map(|i| all[i].bus)
            .collect();
        let whole = Node {
            label: "-".into(),
            bus: true,
            below: roots
                .into_iter()
                .map(|bus| tree.bus(domain, bus, false))
                .collect(),
        };
        whole.draw(out, "")?;
    }
    Ok(())
}
