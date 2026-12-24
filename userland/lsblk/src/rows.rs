//! The rows to print: which devices are shown, and what each one hangs from.
use crate::values::{Cell, Report};
use bu_table::Group;
use std::{
    collections::{HashMap, HashSet},
    io,
};

/// A device shared by many others is shown below each of them, and so are the
/// devices built on it: their number doubles with each such layer.
const MOST_ROWS: usize = 1 << 16;

pub struct Row {
    pub device: usize,
    /// The device above it in the tree, whether that is shown or not.
    pub above: Option<usize>,
    /// The row it hangs from.
    pub parent: Option<usize>,
    /// What the rows are sorted by.
    pub key: Cell,
}

/// A device, and the one above it there.
pub type Place = (usize, Option<usize>);

impl Row {
    pub fn place(&self) -> Place {
        (self.device, self.above)
    }
}

/// How the devices are walked.
pub struct Walk<'a> {
    pub report: &'a Report<'a>,
    /// Go from a device to what it is built on.
    pub inverse: bool,
    /// Show only the devices named, and with `inverse` a partition's disk.
    pub alone: bool,
    /// The columns to de-duplicate and to sort by.
    pub dedup: Option<&'static str>,
    pub sort: Option<&'static str>,
}

/// What a walk has found.
#[derive(Default)]
pub struct Found {
    pub rows: Vec<Row>,
    /// The devices with several parents, below all of these.
    pub groups: Vec<Group>,
}

/// The devices that a walk reaches, in order, and those above each of them.
struct Reached {
    order: Vec<usize>,
    above: HashMap<usize, Vec<usize>>,
}

impl Walk<'_> {
    fn next(&self, i: usize) -> &[usize] {
        let d = &self.report.system.devices[i];
        match (self.inverse, self.alone) {
            (true, false) => &d.parents,
            (true, true) if d.partition => &d.parents,
            (false, false) => &d.children,
            _ => &[],
        }
    }
    fn key(&self, i: usize, above: Option<usize>) -> Cell {
        let d = &self.report.system.devices[i];
        self.sort
            .map_or_else(Cell::default, |name| self.report.value(d, above, name))
    }

    fn reach(&self, roots: &[usize], hidden: &HashSet<usize>) -> io::Result<Reached> {
        let mut found = Reached {
            order: Vec::new(),
            above: HashMap::new(),
        };
        let mut stack: Vec<_> = roots.iter().rev().map(|&i| (i, None)).collect();
        while let Some((i, from)) = stack.pop() {
            if hidden.contains(&i) {
                continue;
            }
            let new = !found.above.contains_key(&i);
            found.above.entry(i).or_default().extend(from);
            if new {
                found.order.push(i);
                stack.extend(self.next(i).iter().rev().map(|&next| (next, Some(i))));
            }
        }
        if !has_order(&found.order, |i| &found.above[&i][..]) {
            return Err(io::Error::other("cyclic device tree"));
        }
        Ok(found)
    }

    /// The devices whose value another has first. A partition may have the
    /// value of its disk, and a device without one is always shown.
    fn duplicates(&self, reached: &[usize], column: &str) -> HashSet<usize> {
        let mut first = HashMap::new();
        let mut hidden = HashSet::new();
        for &i in reached {
            let devices = &self.report.system.devices;
            let value_of = |i: usize| self.report.value(&devices[i], None, column);
            let value = value_of(i);
            let disk = devices[i].parents.first().filter(|_| devices[i].partition);
            let disk = disk.filter(|&&disk| value_of(disk) == value).unwrap_or(&i);
            if value != Cell::default() && first.entry(value).or_insert(*disk) != disk {
                hidden.insert(i);
            }
        }
        hidden
    }

    /// The rows below these devices, without the hidden ones. With `merge`, a
    /// device that is built on several others is shown once, below all of
    /// them.
    pub fn rows(
        &self,
        roots: &[usize],
        mut hidden: HashSet<usize>,
        merge: bool,
    ) -> io::Result<Found> {
        let mut reached = self.reach(roots, &hidden)?;
        if let Some(column) = self.dedup {
            hidden.extend(self.duplicates(&reached.order, column));
            reached = self.reach(roots, &hidden)?;
        }
        let groups = if merge { shared(&reached) } else { Vec::new() };
        let grouped: Vec<usize> = groups.iter().flat_map(|g| g.children.clone()).collect();
        // A device that is named has a tree of its own, below others or not.
        let mut starts = roots.to_vec();
        starts.retain(|i| !hidden.contains(i) && !grouped.contains(i));
        self.sort_devices(&mut starts, None);
        let mut found = Found::default();
        for &start in starts.iter().chain(&grouped) {
            self.place(start, None, None, &hidden, &grouped, &mut found.rows)?;
        }
        if merge {
            let mut at = HashMap::new();
            for (n, row) in found.rows.iter().enumerate() {
                at.entry(row.device).or_insert(n);
            }
            for mut group in groups {
                group.children.sort_unstable();
                self.sort_devices(&mut group.children, None);
                found.groups.push(Group {
                    members: group.members.iter().map(|i| at[i]).collect(),
                    children: group.children.iter().map(|i| at[i]).collect(),
                });
            }
        }
        Ok(found)
    }
    fn sort_devices(&self, devices: &mut [usize], above: Option<usize>) {
        if self.sort.is_some() {
            devices.sort_by_cached_key(|&i| self.key(i, above))
        }
    }
    fn place(
        &self,
        device: usize,
        above: Option<usize>,
        parent: Option<usize>,
        hidden: &HashSet<usize>,
        grouped: &[usize],
        rows: &mut Vec<Row>,
    ) -> io::Result<()> {
        if rows.len() == MOST_ROWS {
            let what = "the tree has too many rows: --merge shows each device once";
            return Err(io::Error::other(what));
        }
        let at = rows.len();
        rows.push(Row {
            device,
            above,
            parent,
            key: self.key(device, above),
        });
        let mut next = self.next(device).to_vec();
        next.retain(|i| !hidden.contains(i) && !grouped.contains(i));
        self.sort_devices(&mut next, Some(device));
        for i in next {
            self.place(i, Some(device), Some(at), hidden, grouped, rows)?
        }
        Ok(())
    }
}

/// Whether each device can come after all of those that it waits for.
fn has_order<'a>(devices: &[usize], waits: impl Fn(usize) -> &'a [usize]) -> bool {
    let mut left = HashMap::new();
    let mut after: HashMap<usize, Vec<usize>> = HashMap::new();
    for &i in devices {
        left.insert(i, waits(i).len());
        for &other in waits(i) {
            after.entry(other).or_default().push(i)
        }
    }
    let mut ready: Vec<usize> = devices.iter().copied().filter(|i| left[i] == 0).collect();
    let mut placed = 0;
    while let Some(i) = ready.pop() {
        placed += 1;
        for &next in after.get(&i).into_iter().flatten() {
            if let Some(count) = left.get_mut(&next) {
                *count -= 1;
                if *count == 0 {
                    ready.push(next)
                }
            }
        }
    }
    placed == devices.len()
}

/// The devices with several parents, in groups that share these. Groups with a
/// parent in common become one, as in the reference, unless the tree could not
/// be drawn then: a volume on a disk and on a mirror of that disk.
fn shared(reached: &Reached) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for &i in &reached.order {
        let above = &reached.above[&i];
        if above.len() < 2 {
            continue;
        }
        let mut new = Group {
            members: above.clone(),
            children: vec![i],
        };
        let mut n = 0;
        while n < groups.len() {
            if !groups[n].members.iter().any(|m| new.members.contains(m)) {
                n += 1;
                continue;
            }
            let mut both = groups[n].clone();
            for &m in &new.members {
                if !both.members.contains(&m) {
                    both.members.push(m)
                }
            }
            both.children.extend(&new.children);
            let rest = groups.iter().enumerate().filter(|(k, _)| *k != n);
            let all: Vec<&Group> = rest.map(|(_, g)| g).chain([&both]).collect();
            let waits = |d: usize| match all.iter().find(|g| g.children.contains(&d)) {
                Some(group) => &group.members[..],
                None => &reached.above[&d][..],
            };
            if has_order(&reached.order, waits) {
                groups.remove(n);
                new = both;
                // The larger group may touch one that was passed.
                n = 0;
            } else {
                n += 1;
            }
        }
        groups.push(new);
    }
    groups
}
