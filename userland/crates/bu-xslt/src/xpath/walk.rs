//! The axes: from a node to others of its tree.
use super::{Axis, Test};
use crate::{names::*, tree::*, Fault, Meter};
use std::{ops::Range, rc::Rc};

/// A node of one of the trees. Those of one tree are in document order: an element, its
/// namespaces, its attributes, and what is in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Node {
    pub tree: u32,
    pub at: u32,
    /// The place of a namespace in the list of its element, from 1, and 0 for any other node.
    pub space: u32,
}
impl Node {
    pub fn new(tree: u32, at: u32) -> Self {
        Self { tree, at, space: 0 }
    }
    pub fn beside(self, at: u32) -> Self {
        Self::new(self.tree, at)
    }
}

impl Test {
    pub fn holds(self, item: &Item, main: Kind, names: &Names) -> bool {
        match self {
            Self::Node => true,
            Self::Name(name) => item.name == name && item.kind == main,
            Self::Any => item.kind == main,
            Self::Space(space) => item.kind == main && names.parts(item.name).0 == space,
            Self::Text => item.kind == Kind::Text,
            Self::Comment => item.kind == Kind::Comment,
            Self::Instruction(name) => {
                item.kind == Kind::Instruction && name.is_none_or(|name| item.name == name)
            }
        }
    }
}

pub fn parent(tree: &Tree, node: Node) -> Option<Node> {
    if node.space > 0 {
        return Some(node.beside(node.at));
    }
    let parent = tree.item(node.at).parent;
    (parent != NONE).then(|| node.beside(parent))
}

/// Hand over the nodes of an axis for which the test holds, the nearest first, until EACH says
/// that it has enough.
pub fn walk(
    tree: &Rc<Tree>,
    (names, meter): (&Names, &Meter),
    node: Node,
    (axis, test): (Axis, Test),
    each: &mut impl FnMut(Node) -> bool,
) -> Result<(), Fault> {
    let main = match axis {
        Axis::Attribute => Kind::Attribute,
        _ => Kind::Element,
    };
    let holds = |at: u32| test.holds(tree.item(at), main, names);
    let all = |range: Range<u32>, each: &mut dyn FnMut(Node) -> bool| {
        meter.work(range.len())?;
        for at in range {
            let item = tree.item(at);
            if item.kind != Kind::Attribute && test.holds(item, main, names) {
                if !each(node.beside(at)) {
                    break;
                }
            }
        }
        Ok(())
    };
    let own = tree.item(node.at);
    let is_plain = node.space == 0 && own.kind != Kind::Attribute;
    match axis {
        Axis::Child if is_plain => {
            // The attributes are in front of the children.
            meter.work((tree.inside(node.at) - node.at) as usize)?;
            for at in tree.children(node.at) {
                meter.step()?;
                if holds(at) && !each(node.beside(at)) {
                    break;
                }
            }
        }
        Axis::Attribute if is_plain && own.kind == Kind::Element => {
            for at in tree.attributes(node.at) {
                meter.step()?;
                if holds(at) && !each(node.beside(at)) {
                    break;
                }
            }
        }
        Axis::Descendant if is_plain => all(node.at + 1..own.end, each)?,
        Axis::DescendantOrSelf | Axis::Itself => {
            let is_right = match node.space {
                0 => holds(node.at),
                _ => test == Test::Node,
            };
            let goes_on = !is_right || each(node);
            if goes_on && is_plain && axis == Axis::DescendantOrSelf {
                all(node.at + 1..own.end, each)?;
            }
        }
        Axis::Parent => {
            if let Some(up) = parent(tree, node).filter(|up| holds(up.at)) {
                each(up);
            }
        }
        Axis::Ancestor | Axis::AncestorOrSelf => {
            if axis == Axis::AncestorOrSelf {
                let is_right = match node.space {
                    0 => holds(node.at),
                    _ => test == Test::Node,
                };
                if is_right && !each(node) {
                    return Ok(());
                }
            }
            let mut next = parent(tree, node);
            while let Some(up) = next {
                meter.step()?;
                if holds(up.at) && !each(up) {
                    break;
                }
                next = parent(tree, up);
            }
        }
        Axis::Following => {
            let element = if node.space > 0 { node.at } else { own.parent };
            let from = match is_plain || element == NONE {
                true => own.end,
                false => tree.inside(element),
            };
            if !is_plain {
                meter.work(from.saturating_sub(element) as usize)?;
            }
            all(from..tree.end(0), each)?;
        }
        Axis::FollowingSibling if is_plain && own.parent != NONE => {
            let end = tree.end(own.parent);
            let mut at = own.end;
            while at < end {
                meter.step()?;
                if holds(at) && !each(node.beside(at)) {
                    break;
                }
                at = tree.end(at);
            }
        }
        Axis::PrecedingSibling if is_plain => {
            let mut at = own.before;
            while at != NONE {
                meter.step()?;
                if holds(at) && !each(node.beside(at)) {
                    break;
                }
                at = tree.item(at).before;
            }
        }
        Axis::Preceding => {
            let from = match own.kind {
                Kind::Attribute => own.parent,
                _ => node.at,
            };
            meter.work(from as usize)?;
            for at in (1..from).rev() {
                let item = tree.item(at);
                // One that ends behind this node has it inside.
                let is_around = item.end > from;
                let is_right = !is_around && item.kind != Kind::Attribute;
                if is_right && holds(at) && !each(node.beside(at)) {
                    break;
                }
            }
        }
        Axis::Namespace if is_plain && own.kind == Kind::Element => {
            let count = tree.count_of_spaces(own.scope);
            meter.work(count * count / 32)?;
            let spaces = tree.spaces(node.at);
            for (at, (prefix, _)) in spaces.iter().enumerate() {
                meter.step()?;
                let is_right = match test {
                    Test::Node | Test::Any => true,
                    Test::Name(name) => names.parts(name) == (EMPTY, *prefix),
                    _ => false,
                };
                let space = Node {
                    space: at as u32 + 1,
                    ..node
                };
                if is_right && !each(space) {
                    break;
                }
            }
        }
        _ => (),
    }
    Ok(())
}
