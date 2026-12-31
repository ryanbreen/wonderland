//! What the commands with names do that have a page, an answer, or a search of their own: the
//! lists, the descriptions, the variables, the printer, and the search through menus.
use super::{first, last, Reader, Search};
use crate::{
    keys::{purpose, spelled, way, Command, Look, KEYS, NAMES, VI_KEYS},
    library::{split, Place, Source},
    manual::{is_menu, Header, Shape},
    settings::VARIABLES,
    view::Subject,
};
use bu_screen::Key;
use std::{
    io::Write,
    ops::Range,
    process::{Command as Process, Stdio},
};

const HELP: &str = "*Info Help*";
const VISITED: &str = "*Node Menu*";
const APROPOS: &str = "*Apropos*";

/// The search through menus: the nodes in the order of the menus, and the last match.
pub(super) struct Tree {
    search: Search,
    nodes: Vec<Source>,
    at: Option<(usize, Range<usize>)>,
}

/// The name of a command.
fn name(command: Command) -> &'static str {
    let command = match command {
        Command::Digit(1..) => Command::Digit(1),
        Command::Leave => Command::Quit,
        command => command,
    };
    let known = NAMES.iter().find(|(_, c, _)| *c == command);
    known.map_or("", |(name, _, _)| name)
}

impl Reader<'_> {
    /// The list of keys, or without it when it is there.
    pub(super) fn help(&mut self) {
        if let Some(n) = self.titled(HELP) {
            if self.windows.is_empty() {
                self.once(Command::History);
            }
            return self.close(n);
        }
        let more = if self.vi { VI_KEYS } else { "" };
        self.aside(HELP, [KEYS, more].concat().into_bytes());
    }

    /// Keep in mind that a node is on view.
    pub(super) fn visit(&mut self) {
        if let Subject::Place(source) = &self.view.subject {
            let place = Place {
                source: source.clone(),
                point: 0,
            };
            if !self.visited.iter().any(|p| p.same_node(&place)) {
                self.visited.push(place);
            }
        }
    }

    pub(super) fn visited_names(&self) -> Vec<String> {
        self.visited.iter().map(Place::name).collect()
    }

    pub(super) fn list_visited(&mut self) {
        let mut lines: Vec<String> = Vec::new();
        for place in &self.visited {
            let (text, path) = match &place.source {
                Source::Directory => (self.library.directory().text, "dir".into()),
                Source::Node(manual, node) => {
                    let path = manual.path.display().to_string();
                    (manual.printed(*node), path)
                }
            };
            let count = text.iter().filter(|&&b| b == b'\n').count();
            let name = format!("* {}::", place.name());
            lines.push(format!("{name:<30}{count:>6}{:>8}  {path}\n", text.len()));
        }
        lines.sort_unstable();
        let head =
            "The nodes that you have seen, with their lines, bytes, and files\n\n* Menu:\n\n";
        self.aside(VISITED, [head, &lines.concat()].concat().into_bytes());
    }

    pub(super) fn index_apropos(&mut self, text: &str) {
        self.apropos = text.into();
        let found = self.library.apropos(text);
        if found.is_empty() {
            return self.fail(format!(
                "No available info files have '{text}' in their indices"
            ));
        }
        let mut page = format!("Index entries with '{text}', from all manuals\n\n* Menu:\n\n");
        for (target, label) in found {
            page += &format!("* {:<38} {target}.\n", format!("{label}:"));
        }
        self.aside(APROPOS, page.into_bytes());
    }

    /// The footnotes of this node: those at its end, or in the node that is only for them.
    fn notes(&self) -> Option<Vec<u8>> {
        let (manual, node) = self.view.node()?;
        let name = &manual.nodes[node].name;
        let head = format!("Footnotes in the node '{name}'\n\n").into_bytes();
        if let Some((node, _)) = manual.locate(&format!("{name}-Footnotes")) {
            let page = manual.page(node);
            return Some([&head, page.text[page.body..].trim_ascii_start()].concat());
        }
        let text = &self.view.page.text;
        let mut at = 0;
        for line in text.split_inclusive(|&b| b == b'\n') {
            at += line.len();
            let words = line.trim_ascii();
            let is_rule = words.starts_with(b"-----") && words.ends_with(b"-----");
            let rest = text[at..].trim_ascii_start();
            if is_rule && rest.starts_with(b"(1)") {
                let start = text.len() - rest.len();
                let indent = text[..start].iter().rev().take_while(|b| **b == b' ');
                return Some([&head, &text[start - indent.count()..]].concat());
            }
        }
        None
    }

    pub(super) fn toggle_footnotes(&mut self) {
        let is_on = (0..self.count()).any(|n| self.window(n).0.title().ends_with("*Footnotes*"));
        if is_on {
            return self.footnotes(None);
        }
        match self.notes() {
            None => self.fail("No footnotes in this node"),
            notes => self.footnotes(notes),
        }
    }

    /// With automatic-footnotes, have the window for this node's.
    pub(super) fn follow_footnotes(&mut self) {
        if !self.settings.on("automatic-footnotes") || self.view.node().is_none() {
            return;
        }
        let title = self.view.title();
        if title != self.noted {
            let notes = self.notes();
            self.footnotes(notes);
            self.noted = title;
        }
    }

    pub(super) fn find_menu(&mut self) {
        let text = &self.view.page.text;
        let mut at = 0;
        for line in text.split_inclusive(|&b| b == b'\n') {
            at += line.len();
            if is_menu(line) {
                self.view.point = at - usize::from(line.ends_with(b"\n"));
                return;
            }
        }
        self.fail("No menu in this node");
    }

    /// A window for each node of the menu, and this one.
    pub(super) fn visit_menu(&mut self) {
        let entries = self.view.page.menu();
        let places = entries.filter_map(|r| self.library.follow(r, self.view.manual()));
        let subjects: Vec<_> = places.map(|p| Subject::Place(p.source)).collect();
        if subjects.is_empty() {
            return self.fail("No menu in this node");
        }
        self.open_all(subjects, true);
    }

    /// The file of a manual as it is.
    pub(super) fn whole(&mut self, name: &str) {
        let manual = match name {
            "" => self.view.manual().cloned(),
            name => self
                .library
                .manual(name, self.view.manual().map(AsRef::as_ref)),
        };
        let Some(manual) = manual else {
            return self.fail(format!("Cannot find '{name}'"));
        };
        let subject = Subject::Made {
            title: format!("({})*", manual.short_name()),
            text: manual.raw().to_vec(),
            manual: Some(manual),
        };
        self.show(subject, 0);
    }

    /// Give this node to the command that prints, or write it to the file after ">".
    pub(super) fn print(&mut self) {
        let text = match self.view.node() {
            Some((manual, node)) => manual.printed(node),
            None => self.view.page.text.clone(),
        };
        let command = std::env::var("INFO_PRINT_COMMAND").unwrap_or_default();
        let command = command.trim();
        let done = if let Some(file) = command.strip_prefix('>') {
            std::fs::write(file.trim(), &text).map_err(|e| bu_diag::file_error(&e))
        } else {
            to_command(if command.is_empty() { "lpr" } else { command }, &text)
        };
        match done {
            Ok(()) => self.message = format!("Printed {}", self.view.title()),
            Err(why) => self.fail(format!("Cannot print: {why}")),
        }
    }

    /// What a key stands for, when all of it is typed.
    pub(super) fn describe_key(&mut self, typed: &[Key]) -> bool {
        match crate::keys::look(&self.keys.window, typed, self.vi) {
            Look::Open => return false,
            Look::None => self.fail(format!("{} is undefined", spelled(typed))),
            Look::Found(command) => {
                let name = name(command);
                let what = purpose(name).unwrap_or("Nothing by that name");
                self.message = format!("{} ({name}): {what}", spelled(typed));
            }
        }
        true
    }

    pub(super) fn where_is(&mut self, wanted: &str) {
        let Some((_, command, _)) = NAMES.iter().find(|(n, _, _)| *n == wanted) else {
            return;
        };
        let keys = way(&self.keys.window, *command, self.vi);
        self.message = match keys.filter(|_| *command != Command::Nothing) {
            Some(keys) => format!("{wanted} can be invoked via {}", spelled(&keys)),
            None => format!("{wanted} can only be invoked via M-x {wanted}"),
        };
    }

    pub(super) fn describe_variable(&mut self, place: usize) {
        let (name, _, what) = &VARIABLES[place];
        self.message = format!("{name} ({}): {what}", self.settings.value(place));
    }

    pub(super) fn set_variable(&mut self, place: usize, value: &str) {
        match self.settings.set(VARIABLES[place].0, value.trim()) {
            Ok(()) => self.apply(),
            Err(why) => self.fail(why),
        }
    }

    /// Have the library and the windows follow the variables.
    pub(super) fn apply(&mut self) {
        let shape = Shape {
            header: match self.settings.number("nodeline") {
                0 => Header::Pointers,
                1 => Header::None,
                _ => Header::All,
            },
            bare: self.settings.on("hide-note-references"),
        };
        self.library
            .by_path
            .set(self.settings.number("follow-strategy") == 1);
        let old = self.library.shape.replace(shape);
        if old != shape {
            self.read_again();
        }
    }

    /// The nodes from a place on through the menus, each once.
    fn below(&self, first: Place) -> Vec<Source> {
        let manual = first.manual().cloned();
        let mut waiting = vec![first];
        let mut nodes: Vec<Source> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while let Some(place) = waiting.pop() {
            let key = match &place.source {
                Source::Directory => None,
                Source::Node(manual, node) => Some((manual.path.clone(), *node)),
            };
            if !seen.insert(key) {
                continue;
            }
            let page = place.page(self.library);
            // From the menu of manuals, the way leads into all of them, and else into none.
            let inside = |target: &str| manual.is_none() || split(target).0.is_none();
            let entries = page.menu().filter(|r| !page.index && inside(&r.target));
            let mut next: Vec<Place> = entries
                .filter_map(|r| self.library.go(&r.target, place.manual()))
                .collect();
            next.reverse();
            waiting.extend(next);
            nodes.push(place.source);
        }
        nodes
    }

    pub(super) fn search_tree(&mut self, text: &str, back: bool) {
        let Subject::Place(source) = self.view.subject.clone() else {
            return self.fail("Search failed");
        };
        let pattern = match self.pattern(text, true) {
            Ok(pattern) => pattern,
            Err(e) => return self.fail(format!("regexp error: {e}")),
        };
        let place = Place { source, point: 0 };
        self.tree = Some(Tree {
            search: Search {
                text: text.into(),
                pattern,
            },
            nodes: self.below(place),
            at: None,
        });
        self.next_in_tree(!back);
    }

    pub(super) fn next_in_tree(&mut self, forward: bool) {
        let Some(tree) = &mut self.tree else {
            return self.fail("No previous search string");
        };
        let pattern = &tree.search.pattern;
        let count = tree.nodes.len();
        let (start, from) = match &tree.at {
            Some((node, at)) => (*node, Some(at)),
            None if forward => (0, None),
            None => (count - 1, None),
        };
        let mut order: Vec<usize> = if forward {
            (start..count).collect()
        } else {
            (0..=start).rev().collect()
        };
        let found = order.drain(..).find_map(|n| {
            let place = Place {
                source: tree.nodes[n].clone(),
                point: 0,
            };
            let page = place.page(self.library);
            let from = from.filter(|_| n == start);
            let at = if forward {
                first(pattern, &page, from.map_or(0, |at| at.end))
            } else {
                last(pattern, &page, from.map_or(page.text.len(), |at| at.start))
            };
            at.map(|at| (n, at, place.source))
        });
        let Some((n, at, source)) = found else {
            let is_first = tree.at.is_none();
            return self.fail(if is_first {
                "Search failed"
            } else {
                "No more matches"
            });
        };
        let search = tree.search.clone();
        tree.at = Some((n, at.clone()));
        let place = Place {
            source,
            point: at.start,
        };
        let here = match &self.view.subject {
            Subject::Place(source) => Some(Place {
                source: source.clone(),
                point: 0,
            }),
            Subject::Made { .. } => None,
        };
        if here.is_some_and(|here| here.same_node(&place)) {
            self.view.point = place.point;
            self.view.center_point(self.height());
        } else {
            self.go(place);
        }
        self.search = Some(search);
        self.marked = true;
    }
}

/// Run a command with a text as its input.
fn to_command(command: &str, text: &[u8]) -> Result<(), String> {
    let child = Process::new("sh")
        .args(["-c", command])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = child.map_err(|e| bu_diag::file_error(&e))?;
    let input = child.stdin.take();
    let output = std::thread::scope(|scope| {
        scope.spawn(move || {
            // One that reads only a part has its reasons.
            let _ = input.map(|mut input| input.write_all(text));
        });
        child.wait_with_output()
    });
    let output = output.map_err(|e| bu_diag::file_error(&e))?;
    if output.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&output.stderr);
    let why = why.lines().next().unwrap_or("the command failed");
    Err(why.into())
}
