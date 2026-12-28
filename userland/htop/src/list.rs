//! The rows of the list: which processes are in it, in what order, and the tree.
use crate::{
    fields::View,
    process::{Table, Task},
    settings::{Opt, Screen, Settings},
};
use std::collections::{HashMap, HashSet};

pub struct Row {
    pub pid: u32,
    /// The lines of the tree before the command.
    pub guide: String,
}

/// What the user asked to see.
#[derive(Default)]
pub struct Selection {
    pub user: Option<u32>,
    pub pids: Vec<u32>,
    pub filter: String,
    /// Processes whose children are out of view, or in view where the screen hides them all.
    pub turned: HashSet<u32>,
}
/// Whether a text has one of the terms, which `|` divides, in letters of either case.
pub fn matches(text: &str, terms: &str) -> bool {
    let text = text.to_lowercase();
    let mut terms = terms.split('|').filter(|term| !term.is_empty()).peekable();
    terms.peek().is_none() || terms.any(|term| text.contains(&term.to_lowercase()))
}

impl Selection {
    /// Whether it is one of those that were asked for.
    fn has(&self, task: &Task) -> bool {
        self.user.is_none_or(|uid| uid == task.uid)
            && (self.pids.is_empty() || self.pids.contains(&task.tgid))
            && matches(&task.command.text, &self.filter)
    }
    fn hides(task: &Task, settings: &Settings) -> bool {
        task.kernel && settings.on(Opt::HideKernelThreads)
            || task.is_thread() && settings.on(Opt::HideUserThreads)
            || task.extra.in_container == Some(true) && settings.on(Opt::HideInContainer)
    }

    pub fn rows(&self, table: &Table, view: &View, screen: &Screen) -> Vec<Row> {
        let shown = table
            .tasks
            .values()
            .filter(|t| !Self::hides(t, view.settings));
        // The tree is that of all processes, also where only some of them are in view.
        let mut tasks: Vec<&Task> = shown.filter(|t| screen.tree || self.has(t)).collect();
        let (field, largest_first) = screen.order();
        let order = |a: &&Task, b: &&Task| {
            let order = view.compare(field, a, b);
            let order = if largest_first {
                order.reverse()
            } else {
                order
            };
            order.then(a.pid.cmp(&b.pid))
        };
        tasks.sort_unstable_by(order);
        if !screen.tree {
            let row = |task: &&Task| Row {
                pid: task.pid,
                guide: String::new(),
            };
            return tasks.iter().map(row).collect();
        }
        let ids: HashSet<u32> = tasks.iter().map(|t| t.pid).collect();
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut roots = Vec::new();
        for task in &tasks {
            let parent = task.parent();
            if parent != task.pid && ids.contains(&parent) {
                children.entry(parent).or_default().push(task.pid);
            } else {
                roots.push(task.pid);
            }
        }
        let mut tree = Tree {
            children,
            closed: |pid, root: bool| self.turned.contains(&pid) != (screen.collapsed && !root),
            ascii: view.ascii,
            rows: Vec::with_capacity(tasks.len()),
        };
        for root in roots {
            tree.add(root);
        }
        tree.rows
            .retain(|row| table.tasks.get(&row.pid).is_some_and(|t| self.has(t)));
        tree.rows
    }
}

/// The bytes of a guide after which those further down stay at the same depth.
const DEEPEST: usize = 600;

struct Tree<F> {
    children: HashMap<u32, Vec<u32>>,
    closed: F,
    ascii: bool,
    rows: Vec<Row>,
}
impl<F: Fn(u32, bool) -> bool> Tree<F> {
    /// A process and all below it. A list in place of the call stack: a chain of parents can
    /// be as long as there are processes.
    fn add(&mut self, root: u32) {
        let [through, side, last] = if self.ascii {
            ["|", "`", "`"]
        } else {
            ["\u{2502}", "\u{251c}", "\u{2514}"]
        };
        let line = if self.ascii { "-" } else { "\u{2500}" };
        // A process, the guide of what is beside it, and whether it is the last child.
        let mut open = vec![(root, String::new(), None)];
        while let Some((pid, before, place)) = open.pop() {
            let below = self.children.remove(&pid).unwrap_or_default();
            let closed = (self.closed)(pid, place.is_none());
            // A chain of thousands of children would make a guide of that length for each.
            let deep = before.len() >= DEEPEST;
            let mark = if closed { "+" } else { line };
            let (guide, next) = match place {
                None => (String::new(), String::new()),
                Some(true) => (format!("{before}{last}{mark} "), format!("{before}   ")),
                Some(false) => (
                    format!("{before}{side}{mark} "),
                    format!("{before}{through}  "),
                ),
            };
            let next = if deep { before } else { next };
            self.rows.push(Row { pid, guide });
            if !closed {
                let count = below.len();
                for (n, child) in below.into_iter().enumerate().rev() {
                    open.push((child, next.clone(), Some(n + 1 == count)));
                }
            }
        }
    }
}
