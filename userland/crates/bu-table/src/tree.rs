//! The order of a tree's rows, and the lines drawn before each of them.

/// Rows that share what hangs below them: a mirror's disks and the mirror.
/// Its children are drawn once, below the last member, with lines from each.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Group {
    pub members: Vec<usize>,
    pub children: Vec<usize>,
}

/// Which row each row hangs from, and the column that shows it.
#[derive(Clone, Default)]
pub struct Tree {
    /// A column that is not there only gives the rows their order.
    pub column: usize,
    /// A child of a group has no parent of its own.
    pub parents: Vec<Option<usize>>,
    pub groups: Vec<Group>,
    pub ascii: bool,
}

/// A row, and what is drawn before its first line and before the others.
pub(crate) struct Place {
    pub row: usize,
    pub first: String,
    pub below: String,
}

/// The deepest tree that is drawn.
const DEPTH: usize = 192;

impl Tree {
    /// The rows in the order to print, and the width of the groups' lines. A
    /// tree too deep to draw, or one with a cycle, has none.
    pub(crate) fn places(&self) -> Option<(Vec<Place>, usize)> {
        let count = self.parents.len();
        let mut children = vec![Vec::new(); count];
        let mut roots = Vec::new();
        let grouped: Vec<usize> = self.groups.iter().flat_map(|g| g.children.clone()).collect();
        for (i, parent) in self.parents.iter().enumerate() {
            match parent {
                Some(p) if *p != i => children[*p].push(i),
                _ if grouped.contains(&i) => {}
                _ => roots.push(i),
            }
        }
        let mut places: Vec<Place> = Vec::with_capacity(count);
        let mut placed = vec![false; count];
        let mut waiting: Vec<&Group> = self.groups.iter().collect();
        roots.reverse();
        while let Some(root) = roots.pop() {
            self.branch(root, &children, &mut places, &mut placed)?;
            // The groups that this row's tree has completed.
            let mut next = Vec::new();
            waiting.retain(|group| {
                let whole = group.members.iter().all(|&m| placed[m]);
                if whole {
                    next.extend(group.children.iter().copied());
                }
                !whole
            });
            roots.extend(next.into_iter().rev());
        }
        if places.len() != count {
            return None;
        }
        let indent = self.join(&mut places);
        Some((places, indent))
    }

    /// Place a row and all that hangs from it.
    fn branch(&self, root: usize, children: &[Vec<usize>], places: &mut Vec<Place>, placed: &mut [bool]) -> Option<()> {
        let (end, branch, bar) = if self.ascii { ("`-", "|-", "| ") } else { ("└─", "├─", "│ ") };
        // What is drawn before the row, and before what hangs from it.
        let mut stack = vec![(root, String::new(), String::new())];
        while let Some((row, first, rest)) = stack.pop() {
            if std::mem::replace(&mut placed[row], true) || rest.chars().count() > 2 * DEPTH {
                return None;
            }
            for (n, &child) in children[row].iter().enumerate().rev() {
                let last = n + 1 == children[row].len();
                let first = rest.clone() + if last { end } else { branch };
                stack.push((child, first, rest.clone() + if last { "  " } else { bar }));
            }
            let below = if children[row].is_empty() { rest } else { rest + bar.trim_end() };
            places.push(Place { row, first, below });
        }
        Some(())
    }

    /// Draw the lines from the members of each group to its children, and give
    /// their width. Each group has three characters from its first member to
    /// its last child, as far to the right as there is room.
    fn join(&self, places: &mut [Place]) -> usize {
        if self.groups.is_empty() {
            return 0;
        }
        let signs = if self.ascii {
            [",->", "|->", "'->", "|", " |-", " `-", "-"]
        } else {
            ["┌┈▶", "├┈▶", "└┬▶", "┆", " ├┈", " └┈", "┈"]
        };
        let [start, member, end, bar, child, last, fill] = signs;
        // The groups that are being drawn: each has its number, and how many
        // of its members and children are placed.
        let mut slots: Vec<Option<(usize, usize, usize)>> = Vec::new();
        let mut drawn = Vec::with_capacity(places.len());
        for place in places.iter() {
            let is_in = |rows: &[usize]| rows.contains(&place.row);
            for (g, _) in self.groups.iter().enumerate().filter(|(_, g)| is_in(&g.members)) {
                if !slots.iter().flatten().any(|slot| slot.0 == g) {
                    let free = slots.iter().position(Option::is_none).unwrap_or(slots.len());
                    slots.resize(slots.len().max(free + 1), None);
                    slots[free] = Some((g, 0, 0));
                }
            }
            let (mut art, mut after) = (Vec::new(), Vec::new());
            let mut filled = false;
            for slot in slots.iter_mut().rev() {
                let space = if filled { fill } else { " " };
                let Some((g, members, children)) = slot else {
                    art.push(space.repeat(3));
                    after.push("   ".to_owned());
                    continue;
                };
                let group = &self.groups[*g];
                if is_in(&group.members) {
                    *members += 1;
                    let whole = *members == group.members.len();
                    art.push(
                        if whole {
                            end
                        } else if *members == 1 {
                            start
                        } else {
                            member
                        }
                        .to_owned(),
                    );
                } else if is_in(&group.children) {
                    *children += 1;
                    let sign = if *children == group.children.len() { last } else { child };
                    art.push(if filled { sign.replace(' ', fill) } else { sign.to_owned() });
                    filled = true;
                } else if *members < group.members.len() {
                    art.push(format!("{bar}{space}{space}"));
                } else {
                    art.push(format!("{space}{bar}{space}"));
                }
                after.push(if *members < group.members.len() {
                    format!("{bar}  ")
                } else if *children < group.children.len() {
                    format!(" {bar} ")
                } else {
                    *slot = None;
                    "   ".into()
                });
            }
            art.push(if filled { fill } else { " " }.into());
            after.push(" ".into());
            drawn.push((art, after));
        }
        for (place, (art, after)) in places.iter_mut().zip(drawn) {
            let margin = "   ".repeat(slots.len() + 1 - art.len());
            place.first = margin.clone() + &art.concat() + &place.first;
            place.below = margin + &after.concat() + &place.below;
        }
        3 * slots.len() + 1
    }
}
