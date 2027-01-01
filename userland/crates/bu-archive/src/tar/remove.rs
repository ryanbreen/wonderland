//! `--remove-files`. What is below an operand is removed by its name in its folder, which has to be
//! the one that it was archived from, and only if it is still the file that was archived.
use super::metadata::State;
use super::*;
use bu_sys::Status;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use way::{Spot, Way};

/// A name in the tree of all paths with something to remove. A path of its own for each file
/// would take memory by the square of the depth.
struct Node {
    parent: Option<usize>,
    leaf: Rc<[u8]>,
    depth: usize,
    /// The folder that the files below were archived from.
    folder: Option<Identity>,
}

struct Source {
    node: usize,
    /// The number of its operand in `tops`.
    top: usize,
    dir: bool,
    id: Identity,
    state: State,
}

/// An operand: its node, its path, and its name as it was given.
struct Top {
    node: usize,
    path: PathBuf,
    name: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct Removal {
    nodes: Vec<Node>,
    known: HashMap<(Option<usize>, Rc<[u8]>), usize>,
    tops: Vec<Top>,
    sources: Vec<Source>,
}

impl Removal {
    fn node(&mut self, parent: Option<usize>, leaf: &[u8]) -> usize {
        let leaf: Rc<[u8]> = leaf.into();
        *self.known.entry((parent, leaf.clone())).or_insert_with(|| {
            let depth = parent.map_or(0, |parent| self.nodes[parent].depth + 1);
            self.nodes.push(Node { parent, leaf, depth, folder: None });
            self.nodes.len() - 1
        })
    }
    /// The number of the operand that the way starts from.
    fn top(&mut self, way: &Way) -> usize {
        if self.tops.last().is_none_or(|top| top.path != way.top || top.name != way.name) {
            let parts = way.top.components().map(|part| part.as_os_str().as_bytes());
            let node = parts.fold(None, |above, part| Some(self.node(above, part)));
            let node = node.unwrap_or_else(|| self.node(None, b""));
            self.tops.push(Top { node, path: way.top.clone(), name: way.name.clone() });
        }
        self.tops.len() - 1
    }

    /// Queue the file at a spot. STATE is that of the file which the archive has for it.
    pub(crate) fn add(&mut self, way: &mut Way, spot: &Spot, m: &Status, state: State) {
        let top = self.top(way);
        let node = match spot {
            Spot::Whole(path) if path.ends_with("..") => return,
            Spot::Whole(_) => self.tops[top].node,
            Spot::Below(leaf) => {
                let first = way.levels.iter().rposition(|level| level.node.is_some());
                let mut above = first.and_then(|i| way.levels[i].node);
                for level in &mut way.levels[first.map_or(0, |i| i + 1)..] {
                    let node = match above {
                        Some(above) => self.node(Some(above), &level.leaf),
                        None => self.tops[top].node,
                    };
                    self.nodes[node].folder = Some(level.id);
                    level.node = Some(node);
                    above = Some(node);
                }
                let parts = leaf.split(|&b| b == b'/').filter(|part| !part.is_empty());
                let node = parts.fold(above, |above, part| Some(self.node(above, part)));
                node.unwrap_or(self.tops[top].node)
            }
        };
        let (dir, id) = (m.is_dir(), (m.st_dev, m.st_ino));
        self.sources.push(Source { node, top, dir, id, state });
    }

    /// The order of the archive, with each name after the last one below it, which can also lead
    /// through a link. Of a name that was given twice, the last member counts, as it does when
    /// they are extracted.
    fn order(&mut self) -> Vec<Source> {
        let mut named = vec![false; self.nodes.len()];
        let mut below = vec![None; self.nodes.len()];
        let mut keys = Vec::new();
        for (at, source) in self.sources.iter().enumerate().rev() {
            let mut above = Some(source.node);
            // What is above a name that is known is known, too.
            while let Some(node) = above.filter(|&node| below[node].is_none()) {
                below[node] = Some(at);
                above = self.nodes[node].parent;
            }
            // Of the names that end at the same one, the lowest goes first.
            if !std::mem::replace(&mut named[source.node], true) {
                keys.push(((below[source.node], Reverse(self.nodes[source.node].depth)), at));
            }
        }
        keys.sort_unstable();
        let mut sources: Vec<_> = self.sources.drain(..).map(Some).collect();
        keys.iter().filter_map(|(_, at)| sources[*at].take()).collect()
    }

    /// The names from the operand down to a source, without the operand.
    fn parts(&self, source: &Source) -> Vec<&[u8]> {
        let top = self.tops[source.top].node;
        let (mut parts, mut node) = (Vec::new(), source.node);
        while node != top {
            parts.push(&*self.nodes[node].leaf);
            node = self.nodes[node].parent.unwrap_or(top);
        }
        parts.reverse();
        parts
    }
    /// The name in messages.
    fn name(&self, source: &Source) -> Vec<u8> {
        let mut name = self.tops[source.top].name.clone();
        for part in self.parts(source) {
            if !name.ends_with(b"/") {
                name.push(b'/');
            }
            name.extend_from_slice(part);
        }
        name
    }

    /// Go to the folder of a source.
    fn reach(&self, way: &mut Way, source: &Source) -> Result<Spot> {
        let top = &self.tops[source.top];
        if way.top != top.path || way.name != top.name {
            way.start(top.path.clone(), &top.name);
        }
        if source.node == top.node {
            // rmdir(2) refuses a path that ends in a dot.
            return Ok(Spot::Whole(top.path.components().collect()));
        }
        let depth = self.nodes[top.node].depth;
        let mut missing = Vec::new();
        let mut node = self.nodes[source.node].parent.unwrap_or(top.node);
        let known = loop {
            let level = self.nodes[node].depth - depth;
            if way.levels.get(level).is_some_and(|level| level.node == Some(node)) {
                break level + 1;
            }
            missing.push(node);
            if node == top.node {
                break 0;
            }
            node = self.nodes[node].parent.unwrap_or(top.node);
        };
        way.up_to(known);
        for node in missing.into_iter().rev() {
            let Node { leaf, folder, .. } = &self.nodes[node];
            let spot = if node == top.node { Spot::Whole(top.path.clone()) } else { Spot::Below(leaf.to_vec()) };
            // A tag in a folder of a folder has no folder of its own here.
            let file = way.pin(&spot, *folder)?;
            let id = folder.map_or_else(|| way::id_of(&file), Ok)?;
            way.push(spot, id, file, Some(node));
        }
        Ok(Spot::Below(self.nodes[source.node].leaf.to_vec()))
    }
}

impl metadata::Settings {
    // Wait for the final flush, compressor exit, and snapshot commit before
    // deleting sources. A member write can succeed before a later failure.
    pub(crate) fn remove_sources(&mut self) -> Result<()> {
        let mut failure = None;
        let mut removal = self.pending.take();
        let sources = removal.order();
        // The next name of each file.
        let mut next = vec![sources.len(); sources.len()];
        let mut names = BTreeMap::new();
        for (at, source) in sources.iter().enumerate().rev().filter(|(_, s)| !s.dir) {
            if let Some(later) = names.insert(source.id, at) {
                next[at] = later;
            }
        }
        let mut way = Way::new(false);
        for (at, source) in sources.iter().enumerate() {
            let mut kept = |reason: String| -> Result<()> {
                failure = Some(edit::operand_error(&removal.name(source), reason)?);
                Ok(())
            };
            const CHANGED: &str = "changed after it was read; not removed";
            let found = removal.reach(&mut way, source);
            let found = found.and_then(|spot| Ok((way.at(&spot, |at| at.status())?, spot)));
            let (m, spot) = match found {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                // A folder on the way is another one now, or something else.
                Err(e) if matches!(e.raw_os_error(), None | Some(bu_sys::errno::ELOOP)) || e.kind() == io::ErrorKind::NotADirectory => {
                    kept(CHANGED.into())?;
                    continue;
                }
                Err(e) => {
                    kept(format!("Cannot stat: {}", bu_diag::file_error(&e)))?;
                    continue;
                }
                Ok(found) => found,
            };
            if (m.st_dev, m.st_ino) != source.id || !m.is_dir() && self.found(&m) != source.state {
                kept(CHANGED.into())?;
                continue;
            }
            let action = if m.is_dir() { "rmdir" } else { "unlink" };
            if let Err(err) = way.at(&spot, |at| at.remove(m.is_dir())) {
                let reason = if err.kind() == io::ErrorKind::DirectoryNotEmpty {
                    "Directory not empty".to_owned()
                } else {
                    bu_diag::file_error(&err)
                };
                kept(format!("Cannot {action}: {reason}"))?;
            } else if m.st_nlink > 1 && !m.is_dir() {
                // The names that are left see that this one is gone. This look decides nothing
                // about them: each is found in its own folder when its turn comes.
                let mut later = next[at];
                while let Some(other) = sources.get(later) {
                    let mut path = removal.tops[other.top].path.clone();
                    path.extend(removal.parts(other).into_iter().map(super::path));
                    if let Ok(now) = far::at(&path, |at| at.status()) {
                        self.touched(&m, &now);
                        break;
                    }
                    later = next[later];
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
}
