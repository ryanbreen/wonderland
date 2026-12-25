//! Aho & Corasick (1975), failure and output links. At the root only,
//! use the bad-character shift of Commentz-Walter (1979) on a window
//! as wide as the shortest key. No shift can discard a partial match.
use bu_bytes::Charset;
use std::{collections::VecDeque, ops::Range};

/// A node with more edges than this has a table of them, which takes 2 KiB.
const EDGES: usize = 4;
/// The first nodes that need one get it: 8 MiB in all, whatever the list of words is.
const TABLES: usize = 4096;

#[derive(Default)]
struct Node {
    /// The nodes that follow, in the order of their keys.
    edges: Vec<(u32, usize)>,
    /// The nodes for the keys under 256, or 0, for which no edge leads.
    table: Option<Box<[usize; 256]>>,
    fail: usize,
    output: Option<usize>,
    depth: usize,
    literal: bool,
}

impl Node {
    fn next(&self, key: u32) -> Option<usize> {
        match &self.table {
            Some(table) if key < 256 => Some(table[key as usize]).filter(|&next| next != 0),
            None if self.edges.len() <= EDGES => {
                let edge = self.edges.iter().find(|edge| edge.0 == key);
                edge.map(|edge| edge.1)
            }
            _ => {
                let found = self.edges.binary_search_by_key(&key, |edge| edge.0);
                found.ok().map(|i| self.edges[i].1)
            }
        }
    }
}

pub struct Trie {
    nodes: Vec<Node>,
    fold: bool,
    charset: Charset,
    width: usize,
    longest: usize,
    shift: [usize; 128],
}

fn raw_key(b: u8) -> u32 {
    0x110000 + u32::from(b)
}

fn folded(bytes: &[u8]) -> impl Iterator<Item = (u32, usize)> + '_ {
    bu_locale::units(bytes).map(|(c, raw)| {
        // Disjoint from Unicode scalars, including a real U+FFFD.
        let key = if raw.len() == 1 && !raw[0].is_ascii() {
            raw_key(raw[0])
        } else {
            bu_regex::fold(c) as u32
        };
        (key, raw.len())
    })
}

impl Trie {
    pub fn new(fold: bool, charset: Charset) -> Self {
        Self {
            nodes: vec![Node::default()],
            fold,
            charset,
            width: usize::MAX,
            longest: 0,
            shift: [0; 128],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.width == usize::MAX
    }

    pub fn insert(&mut self, bytes: &[u8]) {
        let mut at = 0;
        // Case-sensitive literals may start or end inside a UTF-8 scalar.
        let bytes = match (self.fold, self.charset) {
            (true, Charset::Bytes) => &*bytes.to_ascii_lowercase(),
            _ => bytes,
        };
        let raw = !self.fold || self.charset == Charset::Bytes;
        let (raw, unicode) = bytes.split_at(if raw { bytes.len() } else { 0 });
        for key in raw
            .iter()
            .copied()
            .map(u32::from)
            .chain(folded(unicode).map(|(k, _)| k))
        {
            let next = self.nodes.len();
            let depth = self.nodes[at].depth + 1;
            let edges = &mut self.nodes[at].edges;
            at = match edges.binary_search_by_key(&key, |edge| edge.0) {
                Ok(i) => edges[i].1,
                Err(i) => {
                    edges.insert(i, (key, next));
                    next
                }
            };
            if at == next {
                self.nodes.push(Node {
                    depth,
                    ..Default::default()
                });
            }
        }
        self.width = self.width.min(self.nodes[at].depth);
        self.longest = self.longest.max(self.nodes[at].depth);
        self.nodes[at].literal = true;
    }

    fn step(&self, mut at: usize, key: u32) -> usize {
        loop {
            if let Some(next) = self.nodes[at].next(key) {
                return next;
            }
            if at == 0 {
                return 0;
            }
            at = self.nodes[at].fail;
        }
    }

    pub fn finish(&mut self) {
        let wide = |node: &&mut Node| node.edges.len() > EDGES;
        for node in self.nodes.iter_mut().filter(wide).take(TABLES) {
            let mut table = Box::new([0; 256]);
            for &(key, next) in node.edges.iter().take_while(|edge| edge.0 < 256) {
                table[key as usize] = next;
            }
            node.table = Some(table);
        }
        self.shift.fill(self.width);
        let mut queue = VecDeque::from([0]);
        while let Some(at) = queue.pop_front() {
            let depth = self.nodes[at].depth + 1;
            let edges = self.nodes[at].edges.clone();
            for (key, child) in edges {
                if depth <= self.width && key < 128 {
                    self.shift[key as usize] = self.width - depth;
                }
                let fail = if at == 0 {
                    0
                } else {
                    self.step(self.nodes[at].fail, key)
                };
                let suffix = &self.nodes[fail];
                let output = if suffix.literal {
                    Some(fail)
                } else {
                    suffix.output
                };
                self.nodes[child].fail = fail;
                self.nodes[child].output = output;
                queue.push_back(child);
            }
        }
    }

    /// Earliest valid literal.
    pub fn find(
        &self,
        bytes: &[u8],
        mut from: usize,
        word: bool,
        exact: bool,
        ascii: bool,
    ) -> Option<Range<usize>> {
        while self.fold && !self.charset.is_boundary(bytes, from) {
            from += 1;
        }
        if self.width > bytes.len() - from {
            return None;
        }
        let variable_width = self.fold && !ascii && self.charset == Charset::Utf8;
        if exact && !variable_width {
            let mut at = 0;
            for b in bytes {
                let key = if self.fold {
                    b.to_ascii_lowercase()
                } else {
                    *b
                };
                at = self.nodes[at].next(key.into())?;
            }
            return (from == 0 && self.nodes[at].literal).then_some(0..bytes.len());
        }
        // A folded scalar may change byte width. Retain only the boundaries
        // that a key ending here can reach.
        let mut offsets = VecDeque::new();
        let mut units = folded(&bytes[from..]);
        if variable_width {
            offsets.push_back(from);
        }
        let mut at = 0;
        let mut i = 0;
        let mut best: Option<Range<usize>> = None;
        let mut stop = usize::MAX;
        loop {
            let end = if !variable_width {
                from + i
            } else {
                offsets[offsets.len() - 1]
            };
            let mut record = |state: usize, end: usize, partial: usize, stop: &mut usize| {
                let mut output = Some(state);
                while let Some(id) = output {
                    let node = &self.nodes[id];
                    if node.depth < partial {
                        // This suffix would begin inside the scalar.
                        break;
                    }
                    output = node.output;
                    if !node.literal {
                        continue;
                    }
                    let depth = node.depth - partial;
                    let start = if !variable_width {
                        end - depth
                    } else {
                        offsets[offsets.len() - 1 - depth]
                    };
                    if exact && start != 0
                        || word && super::search::ends_word(self.charset, &bytes[..start])
                    {
                        continue;
                    }
                    if (!exact || end == bytes.len())
                        && (!word || !super::search::starts_word(self.charset, &bytes[end..]))
                        && best.as_ref().is_none_or(|r| start <= r.start)
                    {
                        best = Some(start..end);
                        *stop = i - depth + self.longest;
                    }
                }
            };
            record(at, end, 0, &mut stop);
            if end == bytes.len() || i >= stop {
                break;
            }
            let key = if !variable_width {
                let key = |j: usize| {
                    if self.fold {
                        bytes[j].to_ascii_lowercase()
                    } else {
                        bytes[j]
                    }
                };
                if ascii && at == 0 && self.width > 1 {
                    if bytes.len() - end < self.width {
                        break;
                    }
                    // Align the window's last byte with its rightmost possible
                    // occurrence in the dictionary's width-symbol prefixes.
                    let skip = self.shift[key(end + self.width - 1) as usize];
                    if skip != 0 {
                        i += skip;
                        continue;
                    }
                }
                u32::from(key(end))
            } else {
                let Some((key, len)) = units.next() else {
                    break;
                };
                // A folded literal can end on a proper byte prefix of this
                // scalar. Follow the same trie for those endings only, then
                // resume from the original state with the folded scalar.
                let mut prefix = at;
                for n in 1..len {
                    prefix = self.step(prefix, raw_key(bytes[end + n - 1]));
                    if self.nodes[prefix].depth < n {
                        break;
                    }
                    record(prefix, end + n, n, &mut stop);
                }
                if offsets.len() > self.longest {
                    offsets.pop_front();
                }
                offsets.push_back(end + len);
                key
            };
            at = self.step(at, key);
            i += 1;
        }
        best
    }
}
