//! Where the text of a lookbehind without a limit can start. A look from its end back to its start
//! ends where nothing of the pattern fits any longer, and so it costs no more than the text that
//! does fit.
use super::*;

/// A branch, read from its end. The numbers of nodes are bits of a set. The first one is the start
/// of the text of the branch.
pub struct Way {
    nodes: Vec<Node>,
    last: usize,
    /// Whether all that comes to the start is a match, and there is nothing in it to remember.
    pub(super) exact: bool,
}
enum Node {
    Start,
    /// A character, and the node before it.
    One(class::Set, usize),
    Any(usize),
    Either(usize, usize),
    /// What holds at a place.
    Holds(Atom, usize),
}
/// A place and nodes from which a way did not come to a start.
pub struct Lost {
    way: *const Way,
    place: usize,
    nodes: u64,
}
const START: usize = 0;
const MOST: usize = 64;
/// So many repeats have nodes of their own. Beyond that, a way does not count them.
const COPIES: usize = 8;

impl Way {
    pub fn new(seq: &[Piece]) -> Self {
        let mut left_out = 0;
        loop {
            let mut way = Self {
                nodes: vec![Node::Start],
                last: START,
                exact: true,
            };
            if left_out > 0 {
                way.last = way.anything(START);
            }
            way.last = way.sequence(&seq[left_out..], way.last);
            if way.nodes.len() <= MOST {
                return way;
            }
            // The end of the pattern says the most.
            left_out = (left_out * 2).max(1).min(seq.len());
        }
    }
    fn add(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }
    /// Any text, where it takes more than the characters before a place to say what fits.
    fn anything(&mut self, before: usize) -> usize {
        self.exact = false;
        let either = self.add(Node::Start);
        let any = self.add(Node::Any(either));
        self.nodes[either] = Node::Either(any, before);
        either
    }
    fn sequence(&mut self, seq: &[Piece], before: usize) -> usize {
        seq.iter()
            .fold(before, |before, piece| self.piece(piece, before))
    }
    fn either(&mut self, branches: &Branches, before: usize) -> usize {
        let mut all = None;
        for seq in branches {
            let one = self.sequence(seq, before);
            all = Some(all.map_or(one, |all| self.add(Node::Either(all, one))));
        }
        all.unwrap_or(before)
    }
    fn piece(&mut self, piece: &Piece, mut before: usize) -> usize {
        // It is too long already.
        if self.nodes.len() > MOST {
            return before;
        }
        for _ in 0..piece.min.min(COPIES) {
            before = self.atom(&piece.atom, before);
        }
        let more = piece.max.saturating_sub(piece.min);
        if piece.min > COPIES || more > COPIES {
            self.exact &= piece.min <= COPIES && piece.max == usize::MAX;
            let either = self.add(Node::Start);
            let one = self.atom(&piece.atom, either);
            self.nodes[either] = Node::Either(one, before);
            return either;
        }
        let none = before;
        for _ in 0..more {
            let one = self.atom(&piece.atom, before);
            before = self.add(Node::Either(one, none));
        }
        before
    }
    fn atom(&mut self, atom: &Atom, before: usize) -> usize {
        match atom {
            Atom::Char(set) => self.add(Node::One(set.clone(), before)),
            Atom::Anchor(kind, lines) => self.add(Node::Holds(Atom::Anchor(*kind, *lines), before)),
            Atom::Edge(edge, word) => {
                self.add(Node::Holds(Atom::Edge(*edge, word.clone()), before))
            }
            Atom::Group(branches, None) => self.either(branches, before),
            atom => {
                self.exact = false;
                match atom {
                    Atom::Group(branches, _) | Atom::Atomic(branches) => {
                        self.either(branches, before)
                    }
                    Atom::Invalid(_) | Atom::Byte => self.add(Node::Any(before)),
                    Atom::Reset | Atom::Look(_) | Atom::Cond(Condition::Define, _) => before,
                    _ => self.anything(before),
                }
            }
        }
    }
}

impl State<'_> {
    /// The nearest place at FROM or before it where the text of a branch can start, and the nodes
    /// from which the way goes on there, if it has to.
    pub(super) fn nearest(
        &mut self,
        way: &Way,
        from: usize,
        nodes: Option<u64>,
    ) -> Result<Option<(usize, u64)>> {
        if self.verbs {
            // One of them can end the text anywhere.
            let before = self.before(from).map(|unit| from - unit.width());
            let place = if nodes.is_none() { Some(from) } else { before };
            return Ok(place.map(|place| (place, u64::MAX)));
        }
        let mut now = match nodes {
            Some(nodes) => nodes,
            None => self.reached(way, 1 << way.last, from)?,
        };
        let first = now;
        let mut place = from;
        let found = loop {
            if now & 1 << START != 0 {
                break Some((place, now & !(1 << START)));
            }
            let is_lost = |lost: &Lost| {
                std::ptr::eq(lost.way, way) && lost.place == place && now & !lost.nodes == 0
            };
            if now == 0 || self.lost.iter().any(is_lost) {
                break None;
            }
            let Some(unit) = self.before(place) else {
                break None;
            };
            place -= unit.width();
            let mut next = 0;
            while now != 0 {
                next |= match &way.nodes[now.trailing_zeros() as usize] {
                    Node::One(set, before) if self.fits(set, unit) => 1 << before,
                    Node::Any(before) => 1 << before,
                    _ => 0,
                };
                now &= now - 1;
            }
            now = self.reached(way, next, place)?;
        };
        self.spend((from - place) / 16 + 1)?;
        if found.is_none() && nodes.is_none() {
            self.lost.retain(|lost| !std::ptr::eq(lost.way, way));
            self.lost.push(Lost {
                way,
                place: from,
                nodes: first,
            });
        }
        Ok(found)
    }
    fn fits(&self, set: &class::Set, unit: Unit) -> bool {
        match unit {
            Unit::Scalar(c) if c.is_ascii() => set.has_ascii(c as u8),
            unit => crate::character(unit, self.charset).is_some_and(|c| set.matches(c)),
        }
    }
    /// The start and the characters that come next from these nodes at a place.
    fn reached(&mut self, way: &Way, mut nodes: u64, place: usize) -> Result<u64> {
        let (mut seen, mut all) = (0, 0);
        while nodes != 0 {
            let node = nodes.trailing_zeros() as usize;
            seen |= 1 << node;
            nodes |= match &way.nodes[node] {
                Node::Either(one, other) => 1 << one | 1 << other,
                Node::Holds(atom, before) if self.consume(atom, place)?.is_some() => 1 << before,
                Node::Holds(..) => 0,
                Node::Start | Node::One(..) | Node::Any(_) => {
                    all |= 1 << node;
                    0
                }
            };
            nodes &= !seen;
        }
        Ok(all)
    }
}
