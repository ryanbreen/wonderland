//! What was found, in memory. A million files have to fit, so an item is a record of 40 bytes and
//! its name, and only folders, files with more than one name, and the extended information have
//! more.
use crate::item::{Extended, Item, Sink, DIRECTORY, ERROR, ERROR_BELOW, EXCLUDED, LINKED};
use std::{cmp::Reverse, collections::HashSet, io};

pub type Id = u32;
pub const NONE: Id = Id::MAX;
/// The item is not in the tree any more.
const GONE: u16 = 1 << 15;

pub struct Node {
    parent: Id,
    next: Id,
    /// Where the name is, as its length and its bytes.
    name: u32,
    /// The record of a folder or of a link.
    more: u32,
    pub flags: u16,
    /// The end of the inode's number, in room that the record has anyway. With it, a second name
    /// that a file gets after the scan leads to the first one.
    inode: Short,
    size: u64,
    disk: u64,
}
type Short = [u16; 3];
fn short(inode: u64) -> Short {
    [inode as u16, (inode >> 16) as u16, (inode >> 32) as u16]
}

pub struct Folder {
    first: Id,
    last: Id,
    /// The number of the link that was counted here last.
    counted: u32,
    /// All that is in it at any depth, without itself.
    pub items: u64,
    pub size: u64,
    pub disk: u64,
    /// The last change of anything in it.
    pub newest: Option<i64>,
    /// What stat(2) said, so that no other folder can take its place.
    pub device: u64,
    pub inode: u64,
}

struct Link {
    device: u64,
    inode: u64,
    node: Id,
}

#[derive(Default)]
pub struct Tree {
    nodes: Vec<Node>,
    folders: Vec<Folder>,
    links: Vec<Link>,
    /// The links by device, inode, and the order in which they were found.
    order: Vec<u32>,
    /// As long as `nodes`, or empty.
    extended: Vec<Option<Extended>>,
    with_extended: bool,
    names: Vec<u8>,
    gone: usize,
    pub root: Option<Id>,
}

fn too_many() -> io::Error {
    io::Error::other("too many files")
}

impl Tree {
    pub fn new(with_extended: bool) -> Self {
        Self {
            with_extended,
            ..Self::default()
        }
    }

    pub fn has_extended(&self) -> bool {
        self.with_extended
    }
    fn node(&self, id: Id) -> &Node {
        &self.nodes[id as usize]
    }
    pub fn name(&self, id: Id) -> &[u8] {
        let (mut at, mut len, mut shift) = (self.node(id).name as usize, 0, 0);
        loop {
            let byte = self.names[at];
            at += 1;
            len |= usize::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return &self.names[at..][..len];
            }
            shift += 7;
        }
    }
    pub fn flags(&self, id: Id) -> u16 {
        self.node(id).flags
    }
    pub fn parent(&self, id: Id) -> Option<Id> {
        Some(self.node(id).parent).filter(|&p| p != NONE)
    }
    pub fn folder(&self, id: Id) -> Option<&Folder> {
        let node = self.node(id);
        (node.flags & DIRECTORY != 0).then(|| &self.folders[node.more as usize])
    }
    fn folder_mut(&mut self, id: Id) -> &mut Folder {
        &mut self.folders[self.nodes[id as usize].more as usize]
    }
    pub fn extended(&self, id: Id) -> Option<&Extended> {
        self.extended.get(id as usize)?.as_ref()
    }
    /// The apparent size with all that is in it.
    pub fn size(&self, id: Id) -> u64 {
        self.folder(id).map_or(self.node(id).size, |f| f.size)
    }
    pub fn disk(&self, id: Id) -> u64 {
        self.folder(id).map_or(self.node(id).disk, |f| f.disk)
    }
    pub fn items(&self, id: Id) -> u64 {
        self.folder(id).map_or(0, |f| f.items)
    }
    pub fn newest(&self, id: Id) -> Option<i64> {
        match self.folder(id) {
            Some(folder) => folder.newest,
            None => self.extended(id).map(|e| e.mtime),
        }
    }
    pub fn children(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        let mut at = self.folder(id).map_or(NONE, |f| f.first);
        std::iter::from_fn(move || {
            let child = Some(at).filter(|&c| c != NONE)?;
            at = self.node(child).next;
            Some(child)
        })
    }
    /// The first child of a folder, or the one that follows another child.
    pub fn child_after(&self, folder: Id, before: Option<Id>) -> Option<Id> {
        let next = match before {
            Some(before) => self.node(before).next,
            None => self.folder(folder)?.first,
        };
        Some(next).filter(|&c| c != NONE)
    }
    /// The path of an item. The root has one of its own.
    pub fn path(&self, id: Id) -> Vec<u8> {
        let mut line: Vec<Id> = std::iter::successors(Some(id), |&id| self.parent(id)).collect();
        line.reverse();
        let mut path = Vec::new();
        for id in line {
            if !path.is_empty() && !path.ends_with(b"/") {
                path.push(b'/');
            }
            path.extend_from_slice(self.name(id));
        }
        path
    }
    /// The other names of the same file, back from the item, and then from the last one on.
    pub fn other_links(&self, id: Id) -> Vec<Id> {
        let node = self.node(id);
        if node.flags & (LINKED | DIRECTORY) != LINKED {
            return Vec::new();
        }
        let of = |i: &u32| &self.links[*i as usize];
        let link = &self.links[node.more as usize];
        let key = (link.device, link.inode);
        let start = self
            .order
            .partition_point(|i| (of(i).device, of(i).inode) < key);
        let end = self
            .order
            .partition_point(|i| (of(i).device, of(i).inode) <= key);
        let names: Vec<Id> = self.order[start..end].iter().map(|i| of(i).node).collect();
        let at = names.iter().position(|&n| n == id).unwrap_or(0);
        let (before, after) = names.split_at(at);
        let after = after.get(1..).unwrap_or_default();
        before
            .iter()
            .rev()
            .chain(after.iter().rev())
            .copied()
            .collect()
    }

    /// Add an item that has no parent yet.
    fn add(&mut self, item: &Item) -> io::Result<Id> {
        let id = Id::try_from(self.nodes.len())
            .ok()
            .filter(|&id| id != NONE)
            .ok_or_else(too_many)?;
        let name = u32::try_from(self.names.len()).map_err(|_| too_many())?;
        let mut len = item.name.len();
        while len >= 0x80 {
            self.names.push(len as u8 | 0x80);
            len >>= 7;
        }
        self.names.push(len as u8);
        self.names.extend_from_slice(item.name);
        let mut flags = item.flags;
        let more = if flags & DIRECTORY != 0 {
            self.folders.push(Folder {
                first: NONE,
                last: NONE,
                counted: u32::MAX,
                items: 0,
                size: 0,
                disk: 0,
                newest: None,
                device: item.device,
                inode: item.inode,
            });
            self.folders.len() - 1
        } else if item.is_linked() {
            flags |= LINKED;
            self.links.push(Link {
                device: item.device,
                inode: item.inode,
                node: id,
            });
            self.links.len() - 1
        } else {
            0
        };
        self.nodes.push(Node {
            parent: NONE,
            next: NONE,
            name,
            more: more as u32,
            flags,
            inode: short(item.inode),
            size: item.size,
            disk: item.disk,
        });
        if self.with_extended {
            self.extended.push(item.extended);
        }
        Ok(id)
    }
    fn append(&mut self, parent: Id, child: Id) {
        self.nodes[child as usize].parent = parent;
        let folder = self.folder_mut(parent);
        let last = std::mem::replace(&mut folder.last, child);
        match last {
            NONE => folder.first = child,
            last => self.nodes[last as usize].next = child,
        }
    }

    /// Count everything. An item always comes after its folder, so one way back is enough. A
    /// file with several names counts once in each folder that has at least one of them.
    pub fn count(&mut self) {
        for i in 0..self.nodes.len() {
            let Node {
                flags,
                size,
                disk,
                more,
                ..
            } = self.nodes[i];
            if flags & (DIRECTORY | GONE) == DIRECTORY {
                let newest = self.extended(i as Id).map(|e| e.mtime);
                let folder = &mut self.folders[more as usize];
                (folder.items, folder.counted) = (0, u32::MAX);
                (folder.size, folder.disk, folder.newest) = (size, disk, newest);
                self.nodes[i].flags &= !ERROR_BELOW;
            }
        }
        for i in (0..self.nodes.len()).rev() {
            let id = i as Id;
            let Node { parent, flags, .. } = self.nodes[i];
            if flags & GONE != 0 || parent == NONE {
                continue;
            }
            let (size, disk) = match flags & (LINKED | DIRECTORY) {
                LINKED => (0, 0),
                _ => (self.size(id), self.disk(id)),
            };
            let (items, newest) = (self.items(id) + 1, self.newest(id));
            let folder = self.folder_mut(parent);
            folder.items += items;
            folder.size = folder.size.saturating_add(size);
            folder.disk = folder.disk.saturating_add(disk);
            folder.newest = folder.newest.max(newest);
            if flags & (ERROR | ERROR_BELOW) != 0 {
                self.nodes[parent as usize].flags |= ERROR_BELOW;
            }
        }
        let is_here = |i: &u32| self.node(self.links[*i as usize].node).flags & GONE == 0;
        let mut order: Vec<u32> = (0..self.links.len() as u32).filter(is_here).collect();
        order.sort_by_key(|&i| {
            let link = &self.links[i as usize];
            (link.device, link.inode, link.node)
        });
        let (mut number, mut last) = (0, None);
        for &i in &order {
            let Link {
                device,
                inode,
                node,
            } = self.links[i as usize];
            if last.replace((device, inode)) != Some((device, inode)) {
                number = i;
            }
            let Node {
                mut parent,
                size,
                disk,
                ..
            } = self.nodes[node as usize];
            while parent != NONE {
                let folder = self.folder_mut(parent);
                if folder.counted == number {
                    break;
                }
                folder.counted = number;
                folder.size = folder.size.saturating_add(size);
                folder.disk = folder.disk.saturating_add(disk);
                parent = self.nodes[parent as usize].parent;
            }
        }
        self.order = order;
    }

    /// Take an item with all that is in it out of its folder. `before` is the child that stands
    /// before it there.
    pub fn remove(&mut self, id: Id, before: Option<Id>) {
        let Node { parent, next, .. } = self.nodes[id as usize];
        if parent != NONE {
            if let Some(before) = before {
                self.nodes[before as usize].next = next;
            }
            let folder = self.folder_mut(parent);
            if before.is_none() {
                folder.first = next;
            }
            if folder.last == id {
                folder.last = before.unwrap_or(NONE);
            }
        }
        self.forget(id);
    }
    /// Forget an item that is in no folder.
    pub fn forget(&mut self, id: Id) {
        let mut left = vec![id];
        while let Some(id) = left.pop() {
            left.extend(self.children(id));
            self.nodes[id as usize].flags |= GONE;
            self.gone += 1;
        }
    }
    /// The child before another one, from the front of the folder.
    pub fn before(&self, id: Id) -> Option<Id> {
        let siblings = self.children(self.parent(id)?);
        siblings.take_while(|&c| c != id).last()
    }

    /// Put an item that was read again in the place of what was there.
    pub fn replace(&mut self, old: Id, new: Id) {
        let Node { parent, next, .. } = self.nodes[old as usize];
        let before = self.before(old);
        let node = &mut self.nodes[new as usize];
        (node.parent, node.next) = (parent, next);
        if parent == NONE {
            self.root = Some(new);
        } else {
            if let Some(before) = before {
                self.nodes[before as usize].next = new;
            }
            let folder = self.folder_mut(parent);
            if before.is_none() {
                folder.first = new;
            }
            if folder.last == old {
                folder.last = new;
            }
        }
        self.forget(old);
    }
    /// It could not be read whole.
    pub fn mark(&mut self, id: Id) {
        self.nodes[id as usize].flags |= ERROR;
    }

    /// The number that the next item gets.
    pub fn end(&self) -> Id {
        self.nodes.len() as Id
    }
    /// The files with several names among the items from this number on, by device and inode,
    /// and the older items that can be names of them, although the scan knew them as files with
    /// one name. Whether they are is for the disk to say.
    pub fn new_names(&self, from: Id) -> (HashSet<(u64, u64)>, Vec<Id>) {
        let is_new = |link: &&Link| link.node >= from && self.flags(link.node) & GONE == 0;
        let links = self.links.iter().filter(is_new);
        let files: HashSet<(u64, u64)> = links.map(|link| (link.device, link.inode)).collect();
        if files.is_empty() {
            return (files, Vec::new());
        }
        let ends: HashSet<Short> = files.iter().map(|file| short(file.1)).collect();
        let others = DIRECTORY | LINKED | EXCLUDED | GONE;
        let can_be = |&id: &Id| {
            let node = self.node(id);
            node.flags & others == 0 && ends.contains(&node.inode)
        };
        let old = (0..from).filter(can_be).collect();
        (files, old)
    }
    /// A file that was taken for one with one name has more.
    pub fn link(&mut self, node: Id, (device, inode): (u64, u64)) {
        let more = self.links.len() as u32;
        self.links.push(Link {
            device,
            inode,
            node,
        });
        let node = &mut self.nodes[node as usize];
        (node.more, node.flags) = (more, node.flags | LINKED);
    }
    /// A file that was read again and has one name now, while another folder still shows one that
    /// is gone. They count once, as before.
    pub fn link_to_old_names(&mut self, from: Id) {
        let is_old = |link: &&Link| link.node < from && self.flags(link.node) & GONE == 0;
        let links = self.links.iter().filter(is_old);
        let files: HashSet<(u64, u64)> = links.map(|link| (link.device, link.inode)).collect();
        if files.is_empty() {
            return;
        }
        for id in from..self.end() {
            let node = self.node(id);
            if node.flags & (DIRECTORY | LINKED | EXCLUDED | GONE) != 0 {
                continue;
            }
            let end = node.inode.iter().rev();
            let inode = end.fold(0, |all, &part| all << 16 | u64::from(part));
            let folder = self.parent(id).and_then(|parent| self.folder(parent));
            let file = folder.map(|folder| (folder.device, inode));
            if let Some(file) = file.filter(|file| files.contains(file)) {
                self.link(id, file);
            }
        }
    }

    /// When more is gone than is left, copy what is left. The items of `keep` get new numbers.
    pub fn tidy(&mut self, keep: &mut [Id]) -> io::Result<()> {
        let Some(root) = self.root.filter(|_| self.gone > self.nodes.len() / 2) else {
            return Ok(());
        };
        let mut new = Self::new(self.with_extended);
        let (mut kept, mut left) = (keep.to_vec(), vec![(root, NONE)]);
        while let Some((id, parent)) = left.pop() {
            let node = self.node(id);
            let (device, inode) = match self.folder(id) {
                Some(folder) => (folder.device, folder.inode),
                None if node.flags & LINKED != 0 => {
                    let link = &self.links[node.more as usize];
                    (link.device, link.inode)
                }
                None => (0, 0),
            };
            let end = node.inode;
            let copy = new.add(&Item {
                name: self.name(id),
                size: node.size,
                disk: node.disk,
                device,
                inode,
                flags: node.flags,
                extended: self.extended(id).copied(),
                ..Item::default()
            })?;
            match parent {
                NONE => new.root = Some(copy),
                parent => new.append(parent, copy),
            }
            new.nodes[copy as usize].inode = end;
            for (kept, _) in kept.iter_mut().zip(&*keep).filter(|k| *k.1 == id) {
                *kept = copy;
            }
            let from = left.len();
            left.extend(self.children(id).map(|child| (child, copy)));
            left[from..].reverse();
        }
        new.count();
        *self = new;
        keep.copy_from_slice(&kept);
        Ok(())
    }
}

/// Puts what comes from a scan or a file into the tree.
pub struct Builder<'a> {
    tree: &'a mut Tree,
    line: Vec<Id>,
    pub top: Option<Id>,
}
impl<'a> Builder<'a> {
    pub fn new(tree: &'a mut Tree) -> Self {
        Self {
            tree,
            line: Vec::new(),
            top: None,
        }
    }
}
impl Sink for Builder<'_> {
    fn item(&mut self, item: &Item) -> io::Result<()> {
        let id = self.tree.add(item)?;
        match self.line.last() {
            Some(&parent) => self.tree.append(parent, id),
            None => self.top = Some(id),
        }
        if item.flags & DIRECTORY != 0 {
            self.line.push(id);
        }
        Ok(())
    }
    fn leave(&mut self) -> io::Result<()> {
        self.line.pop();
        Ok(())
    }
}

/// What the list goes by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Column {
    Name,
    Disk,
    Size,
    Items,
    Changed,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sort {
    pub column: Column,
    pub descending: bool,
    pub folders_first: bool,
    /// Whether the numbers in names count as numbers.
    pub natural: bool,
}
impl Tree {
    /// Items of one folder in the order of the list. Where they are alike in the column, the
    /// sizes and then the names decide, in the same direction.
    pub fn sort(&self, items: &mut [Id], sort: Sort) {
        let names = |&a: &Id, &b: &Id| {
            let (a, b) = (self.name(a), self.name(b));
            match sort.natural {
                true => crate::text::natural(a, b),
                false => a.cmp(b),
            }
        };
        let (disk, size) = (|id: &Id| self.disk(*id), |id: &Id| self.size(*id));
        items.sort_by(|a, b| {
            let order = match sort.column {
                Column::Name => names(a, b),
                Column::Disk => disk(a).cmp(&disk(b)).then_with(|| size(a).cmp(&size(b))),
                Column::Size => size(a).cmp(&size(b)).then_with(|| disk(a).cmp(&disk(b))),
                Column::Items => {
                    let items = self.items(*a).cmp(&self.items(*b));
                    items
                        .then_with(|| disk(a).cmp(&disk(b)))
                        .then_with(|| size(a).cmp(&size(b)))
                }
                Column::Changed => self
                    .newest(*a)
                    .cmp(&self.newest(*b))
                    .then_with(|| disk(a).cmp(&disk(b))),
            };
            let order = order.then_with(|| names(a, b));
            let order = if sort.descending {
                order.reverse()
            } else {
                order
            };
            if !sort.folders_first {
                return order;
            }
            let first = |id: &Id| Reverse(self.flags(*id) & DIRECTORY);
            first(a).cmp(&first(b)).then(order)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, size: u64) -> Item<'_> {
        Item {
            name: name.as_bytes(),
            size,
            disk: size * 10,
            ..Item::default()
        }
    }
    fn link(name: &str, inode: u64) -> Item<'_> {
        Item {
            inode,
            links: 3,
            ..item(name, 100)
        }
    }
    fn folder(name: &str) -> Item<'_> {
        Item {
            flags: DIRECTORY,
            ..item(name, 1)
        }
    }
    fn find(tree: &Tree, path: &str) -> Id {
        let mut at = tree.root.unwrap();
        for part in path.split('/') {
            at = tree
                .children(at)
                .find(|&c| tree.name(c) == part.as_bytes())
                .unwrap();
        }
        at
    }
    /// top: one, a (x, y, deep (z)), b (w)
    fn sample() -> Tree {
        let mut tree = Tree::new(false);
        let mut b = Builder::new(&mut tree);
        b.item(&folder("/top")).unwrap();
        b.item(&item("one", 5)).unwrap();
        b.item(&folder("a")).unwrap();
        b.item(&link("x", 7)).unwrap();
        b.item(&link("y", 7)).unwrap();
        b.item(&folder("deep")).unwrap();
        b.item(&link("z", 7)).unwrap();
        b.leave().unwrap();
        b.leave().unwrap();
        b.item(&folder("b")).unwrap();
        b.item(&link("w", 7)).unwrap();
        b.item(&Item {
            flags: ERROR,
            ..item("lost", 0)
        })
        .unwrap();
        tree.root = b.top;
        tree.count();
        tree
    }

    #[test]
    fn a_file_with_many_names_counts_once_in_each_folder() {
        let tree = sample();
        let root = tree.root.unwrap();
        let sizes = |path| (tree.size(find(&tree, path)), tree.items(find(&tree, path)));
        assert_eq!(sizes("a"), (102, 4));
        assert_eq!(sizes("a/deep"), (101, 1));
        assert_eq!(sizes("b"), (101, 2));
        assert_eq!(
            (tree.size(root), tree.disk(root), tree.items(root)),
            (109, 1090, 9)
        );
        assert!(
            tree.flags(root) & ERROR_BELOW != 0 && tree.flags(find(&tree, "a")) & ERROR_BELOW == 0
        );
        let names: Vec<_> = tree
            .other_links(find(&tree, "a/y"))
            .into_iter()
            .map(|n| tree.path(n))
            .collect();
        assert_eq!(names, [&b"/top/a/x"[..], b"/top/b/w", b"/top/a/deep/z"]);
    }

    #[test]
    fn what_is_removed_or_read_again_is_counted_at_once() {
        let mut tree = sample();
        let a = find(&tree, "a");
        tree.remove(a, tree.before(a));
        tree.count();
        let root = tree.root.unwrap();
        assert_eq!((tree.size(root), tree.items(root)), (107, 4));
        // The last one goes, and another one can come behind the one before it.
        let b = find(&tree, "b");
        tree.remove(b, tree.before(b));
        tree.count();
        assert_eq!((tree.size(root), tree.items(root)), (6, 1));

        let mut tree = sample();
        let b = find(&tree, "b");
        let mut again = Builder::new(&mut tree);
        again.item(&folder("b")).unwrap();
        again.item(&item("new", 50)).unwrap();
        let new = again.top.unwrap();
        tree.replace(b, new);
        tree.count();
        assert_eq!(tree.path(find(&tree, "b/new")), b"/top/b/new");
        let root = tree.root.unwrap();
        assert_eq!((tree.size(root), tree.items(root)), (159, 8));
        assert_eq!(find(&tree, "b"), new);
        // What is copied is the same.
        let list = |tree: &Tree| {
            let mut left = vec![tree.root.unwrap()];
            let mut all = Vec::new();
            while let Some(id) = left.pop() {
                all.push((tree.path(id), tree.size(id), tree.items(id), tree.flags(id)));
                left.extend(tree.children(id));
            }
            all
        };
        let was = list(&tree);
        tree.gone = tree.nodes.len();
        let mut kept = [new, root];
        tree.tidy(&mut kept).unwrap();
        assert_eq!(kept.map(|id| tree.path(id)), [&b"/top/b"[..], b"/top"]);
        assert_eq!((list(&tree), tree.gone), (was, 0));
    }
}
