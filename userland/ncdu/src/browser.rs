//! What the keys do.
use crate::{
    item::DIRECTORY,
    page::{help_end, Page, Window, LINK_ROWS},
    remove::{self, Answer, Keeper},
    scan::{scan, Options, Top},
    tree::{Builder, Column, Id, Tree},
    ui::{Got, Progress, Ui},
    watch::{Pace, Stop},
};
use bu_screen::Key;
use bu_sys::Entry;
use std::{
    ffi::OsStr, fs::File, io, os::unix::ffi::OsStrExt, path::Path, process::Command, time::Duration,
};

pub struct Browser {
    pub ui: Ui,
    pub tree: Tree,
    pub page: Page,
    /// None for an import, which has no folder on this disk.
    pub top: Option<Top>,
    pub options: Options,
    pub slow: bool,
}

/// What a key can be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Press {
    Up,
    Down,
    Into,
    Back,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Letter(u8),
    Other,
}
fn press(key: Key) -> Press {
    match key {
        Key::Up | Key::Byte(b'k') => Press::Up,
        Key::Down | Key::Byte(b'j') => Press::Down,
        Key::Right | Key::Byte(b'l') => Press::Into,
        Key::Left | Key::Byte(b'h' | b'<') => Press::Back,
        Key::PageUp => Press::PageUp,
        Key::PageDown => Press::PageDown,
        Key::Home => Press::Home,
        Key::End => Press::End,
        Key::Enter | Key::Byte(b'\r' | b'\n') => Press::Enter,
        Key::Byte(b) => Press::Letter(b),
        _ => Press::Other,
    }
}

/// Where the choice goes. It stops at both ends.
fn turn(choice: usize, press: Press, last: usize) -> usize {
    match press {
        Press::Back => choice.saturating_sub(1),
        Press::Into => (choice + 1).min(last),
        _ => choice,
    }
}

impl Browser {
    pub fn run(&mut self) -> Result<(), Stop> {
        self.page.load(&self.tree, None);
        loop {
            let grid = self.page.grid(&self.tree, self.ui.rows, self.ui.columns);
            self.ui.draw(&grid)?;
            match self.ui.read(Duration::MAX)? {
                Got::Key(key) => self.press(press(key))?,
                Got::Resize => self.page.resized(self.height()),
                Got::Nothing => (),
            }
        }
    }
    fn height(&self) -> usize {
        self.ui.rows.saturating_sub(3)
    }

    fn press(&mut self, press: Press) -> Result<(), Stop> {
        if self.ui.is_small() {
            match press {
                Press::Letter(b'i') => self.ui.take_any_size(),
                Press::Letter(b'q') => return Err(Stop::Quit),
                _ => (),
            }
            return Ok(());
        }
        let Some(window) = self.page.window.take() else {
            return self.command(press);
        };
        match window {
            Window::Message(_) | Window::Lost { .. } => (),
            Window::Quit => {
                if matches!(press, Press::Letter(b'y' | b'Y')) {
                    return Err(Stop::Quit);
                }
            }
            Window::Help { tab, from } => {
                let end = help_end(tab);
                let (tab, from) = match press {
                    Press::Letter(key @ b'1'..=b'3') => (usize::from(key - b'1'), 0),
                    Press::Into => ((tab + 1).min(2), 0),
                    Press::Back => (tab.saturating_sub(1), 0),
                    Press::Down => (tab, (from + 1).min(end)),
                    Press::Up => (tab, from.saturating_sub(1)),
                    Press::PageDown | Press::End => (tab, end),
                    Press::PageUp | Press::Home => (tab, 0),
                    // Every other key closes it, as in the reference.
                    _ => return Ok(()),
                };
                self.page.window = Some(Window::Help { tab, from });
            }
            Window::Item { links, link } => return self.item(press, links, link),
            Window::Delete { choice } => match (press, choice) {
                (Press::Letter(b'q'), _) | (Press::Enter, 1) => (),
                (Press::Enter, choice) => {
                    self.page.view.ask_delete &= choice != 2;
                    return self.delete();
                }
                _ => {
                    let choice = turn(choice, press, 2);
                    self.page.window = Some(Window::Delete { choice });
                }
            },
            Window::Deleting { .. } | Window::Failed { .. } => (),
        }
        Ok(())
    }

    /// With the window about an item open, most keys do what they do without it. The second tab
    /// has the other names of the item; up and down move it.
    fn item(&mut self, press: Press, links: bool, link: usize) -> Result<(), Stop> {
        let others = self.page.links(&self.tree);
        let links = links && !others.is_empty();
        let last = others.len().saturating_sub(LINK_ROWS);
        let (links, link) = match press {
            Press::Letter(b'i' | b'q') => return Ok(()),
            Press::Letter(b'1') => (false, 0),
            Press::Letter(b'2') if !others.is_empty() => (true, 0),
            Press::Into if !others.is_empty() => (true, link),
            Press::Back if !others.is_empty() => (false, 0),
            Press::Up if links => (true, link.saturating_sub(1)),
            Press::Down if links => (true, (link + 1).min(last)),
            Press::Up
            | Press::Down
            | Press::PageUp
            | Press::PageDown
            | Press::Home
            | Press::End => {
                self.command(press)?;
                (links && !self.page.links(&self.tree).is_empty(), 0)
            }
            Press::Into | Press::Back | Press::Enter => return self.command(press),
            Press::Letter(b'c' | b'm') => {
                self.command(press)?;
                (links, link)
            }
            Press::Letter(letter) if b"?bdrgnsCMtea".contains(&letter) => {
                return self.command(press);
            }
            _ => (links, link),
        };
        if self.page.item().is_some() {
            self.page.window = Some(Window::Item { links, link });
        }
        Ok(())
    }

    fn command(&mut self, press: Press) -> Result<(), Stop> {
        let (page, tree) = (&mut self.page, &self.tree);
        let (at, height) = (page.selected, self.ui.rows.saturating_sub(3));
        let item = page.item();
        match press {
            Press::Up => page.select(at.saturating_sub(1)),
            Press::Down => page.select(at + 1),
            Press::PageUp => page.select(at.saturating_sub(height)),
            Press::PageDown => page.select(at + height),
            Press::Home => page.select(0),
            Press::End => page.select(usize::MAX),
            Press::Into | Press::Enter => match item {
                Some(id) if tree.flags(id) & DIRECTORY != 0 => {
                    page.folder = id;
                    page.load(tree, None);
                }
                Some(_) => (),
                None if page.list.is_empty() => (),
                None => self.back(),
            },
            Press::Back => self.back(),
            Press::Letter(letter) => return self.letter(letter, item),
            Press::Other => (),
        }
        Ok(())
    }

    fn back(&mut self) {
        let left = self.page.folder;
        if let Some(parent) = self.tree.parent(left) {
            self.page.folder = parent;
            self.page.load(&self.tree, Some(left));
        }
    }

    fn letter(&mut self, letter: u8, item: Option<Id>) -> Result<(), Stop> {
        let (page, extended) = (&mut self.page, self.tree.has_extended());
        let view = &mut page.view;
        match letter {
            b'q' if view.ask_quit => page.window = Some(Window::Quit),
            b'q' => return Err(Stop::Quit),
            b'?' => page.window = Some(Window::Help { tab: 0, from: 0 }),
            b'i' if item.is_some() => {
                page.window = Some(Window::Item {
                    links: false,
                    link: 0,
                });
            }
            b'b' => return self.shell(),
            b'd' => return self.ask_delete(),
            b'r' => return self.refresh(),
            b'c' => view.items = !view.items,
            b'm' if extended => view.changed = !view.changed,
            b'g' => {
                (view.graph, view.percent) = match (view.graph, view.percent) {
                    (true, false) => (false, true),
                    (false, true) => (true, true),
                    (true, true) => (false, false),
                    (false, false) => (true, false),
                }
            }
            b'n' => page.sort_by(Column::Name, false),
            b's' if view.apparent => page.sort_by(Column::Size, true),
            b's' => page.sort_by(Column::Disk, true),
            b'C' => page.sort_by(Column::Items, true),
            b'M' if extended => page.sort_by(Column::Changed, true),
            b't' => view.sort.folders_first = !view.sort.folders_first,
            b'e' => view.hidden = !view.hidden,
            b'a' => {
                view.apparent = !view.apparent;
                view.sort.column = match (view.sort.column, view.apparent) {
                    (Column::Disk, true) => Column::Size,
                    (Column::Size, false) => Column::Disk,
                    (column, _) => column,
                };
            }
            _ => (),
        }
        if b"nsCMtea".contains(&letter) {
            self.page.load(&self.tree, item);
        }
        Ok(())
    }

    /// A shell in the folder that is open.
    fn shell(&mut self) -> Result<(), Stop> {
        if !self.page.view.shell.unwrap_or(!self.page.imported) {
            self.page.window = Some(Window::Message("Shell feature disabled."));
            return Ok(());
        }
        let folder = self.tree.path(self.page.folder);
        let named = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        let shell = named("NCDU_SHELL")
            .or_else(|| named("SHELL"))
            .unwrap_or("/bin/sh".into());
        let level = std::env::var("NCDU_LEVEL")
            .ok()
            .and_then(|level| level.parse::<u32>().ok());
        self.ui.lend(|| {
            let folder = Path::new(OsStr::from_bytes(&folder));
            let there = std::fs::metadata(folder);
            if let Some(e) = there
                .map(|there| !there.is_dir())
                .map_or_else(Some, |file| {
                    file.then(|| io::ErrorKind::NotADirectory.into())
                })
            {
                let reason = bu_diag::file_error(&e);
                return Some(format!(
                    "ERROR: Can't change directory: {} ({reason})",
                    folder.display()
                ));
            }
            let status = Command::new("/bin/sh")
                .arg("-c")
                .arg(&shell)
                .current_dir(folder)
                .env(
                    "NCDU_LEVEL",
                    level.unwrap_or(0).saturating_add(1).to_string(),
                )
                .status();
            let shell = shell.display();
            match status {
                // The shell says so of a command that it does not find.
                Ok(status) if status.code() == Some(127) => {
                    Some(format!("ERROR: Can't execute shell interpreter: {shell}"))
                }
                Ok(_) => None,
                Err(e) => Some(format!(
                    "ERROR: Can't execute /bin/sh: {}",
                    bu_diag::file_error(&e)
                )),
            }
        })
    }

    fn ask_delete(&mut self) -> Result<(), Stop> {
        let page = &mut self.page;
        // What an import shows need not be what this disk has, whatever the options say.
        if page.imported || self.top.is_none() || page.view.delete == Some(false) {
            page.window = Some(Window::Message("Deletion feature disabled."));
            return Ok(());
        }
        if page.item().is_none() {
            return Ok(());
        }
        if page.view.ask_delete {
            page.window = Some(Window::Delete { choice: 1 });
            return Ok(());
        }
        self.delete()
    }

    fn delete(&mut self) -> Result<(), Stop> {
        let (Some(id), Some(top)) = (self.page.item(), &self.top) else {
            return Ok(());
        };
        let line = self.page.selected;
        let next = self.page.list.get(line + 1).copied().flatten();
        let mut work = Work {
            ui: &mut self.ui,
            page: &mut self.page,
            pace: Pace::new(false),
        };
        let result = remove::remove(&mut self.tree, &top.folder, id, &mut work);
        self.page.window = None;
        self.tree.count();
        let is_gone = !self
            .tree
            .children(self.page.folder)
            .any(|child| child == id);
        self.page
            .load(&self.tree, if is_gone { next } else { Some(id) });
        if is_gone && next.is_none() {
            self.page.select(line);
        }
        match result {
            Err(Stop::Quit) => Ok(()),
            result => result,
        }
    }

    /// Read the folder that is open again.
    fn refresh(&mut self) -> Result<(), Stop> {
        let Some(top) = self
            .top
            .as_mut()
            .filter(|_| self.page.view.refresh != Some(false))
        else {
            self.page.window = Some(Window::Message("Directory refresh feature disabled."));
            return Ok(());
        };
        let folder = self.page.folder;
        let path = self.tree.path(folder);
        let opened = match self.tree.parent(folder) {
            // The path can stand for another folder now.
            None => Top::open(Path::new(OsStr::from_bytes(&path))).and_then(|new| {
                *top = new;
                top.folder
                    .try_clone()
                    .map_err(|e| bu_diag::file_error(&e).to_string())
            }),
            Some(parent) => match open_again(&self.tree, &top.folder, parent, folder) {
                Err(e) if is_missing(&e) => {
                    self.back();
                    self.tree.remove(folder, self.tree.before(folder));
                    self.tree.count();
                    self.page.load(&self.tree, None);
                    return Ok(());
                }
                opened => opened
                    .map_err(|e| format!("Error changing directory: {}", bu_diag::file_error(&e))),
            },
        };
        let device = self
            .tree
            .root
            .filter(|&root| root != folder)
            .and_then(|root| Some(self.tree.folder(root)?.device));
        let view = self.page.view.clone();
        let opened = match opened {
            Ok(opened) => opened,
            Err(reason) => {
                self.page.window = Some(Window::Lost { path, reason });
                return Ok(());
            }
        };
        let mut progress = Progress::new(&mut self.ui, &view, false, true, self.slow);
        let mut sink = Builder::new(&mut self.tree);
        let result = scan(
            opened,
            &path,
            device,
            &self.options,
            &mut sink,
            &mut progress,
        );
        let new = sink.top;
        match (result, new) {
            (Ok(()), Some(new)) => {
                self.tree.replace(folder, new);
                self.tree.count();
                self.page.folder = self.tree.tidy(folder).map_err(Stop::Output)?;
                self.page.load(&self.tree, None);
                Ok(())
            }
            (result, new) => {
                if let Some(new) = new {
                    self.tree.forget(new);
                }
                match result {
                    Err(Stop::Said(reason)) => {
                        self.page.window = Some(Window::Lost { path, reason });
                        Ok(())
                    }
                    Err(Stop::Quit) => Ok(()),
                    result => result,
                }
            }
        }
    }
}

/// The folder that has the name now, in the very folder that was scanned.
fn open_again(tree: &Tree, top: &File, parent: Id, folder: Id) -> io::Result<File> {
    let above = remove::open_folder(tree, top, parent)?;
    let at = Entry {
        parent: Some(&above),
        name: Path::new(OsStr::from_bytes(tree.name(folder))),
    };
    at.open_directory()
}

fn is_missing(e: &io::Error) -> bool {
    use io::ErrorKind::{NotADirectory, NotFound};
    // Some systems call a link in its place a loop.
    matches!(e.kind(), NotFound | NotADirectory) || e.raw_os_error() == Some(bu_sys::errno::ELOOP)
}

/// The window while something is deleted, with the list behind it.
struct Work<'a> {
    ui: &'a mut Ui,
    page: &'a mut Page,
    pace: Pace,
}
impl Work<'_> {
    fn draw(&mut self, tree: &Tree) -> Result<(), Stop> {
        let grid = self.page.grid(tree, self.ui.rows, self.ui.columns);
        self.ui.draw(&grid)
    }
}
impl Keeper for Work<'_> {
    fn step(&mut self, tree: &mut Tree, id: Id) -> Result<(), Stop> {
        if !self.pace.count(0) {
            return Ok(());
        }
        loop {
            match self.ui.read(Duration::ZERO)? {
                Got::Nothing => break,
                Got::Resize => self.page.resized(self.ui.rows.saturating_sub(3)),
                Got::Key(key) if press(key.clone()) == Press::Letter(b'q') => {
                    return Err(Stop::Quit);
                }
                Got::Key(_) => (),
            }
        }
        tree.count();
        self.page.window = Some(Window::Deleting {
            path: tree.path(id),
        });
        self.draw(tree)
    }

    fn failed(&mut self, tree: &mut Tree, id: Id, error: &io::Error) -> Result<Answer, Stop> {
        let mut choice = 0;
        loop {
            self.page.window = Some(Window::Failed {
                path: tree.path(id),
                reason: bu_diag::file_error(error).to_string(),
                choice,
            });
            self.draw(tree)?;
            match self.ui.read(Duration::MAX)? {
                Got::Key(key) => match press(key) {
                    Press::Letter(b'q') => return Ok(Answer::Abort),
                    Press::Enter => {
                        return Ok([Answer::Abort, Answer::Ignore, Answer::IgnoreAll][choice]);
                    }
                    press => choice = turn(choice, press, 2),
                },
                Got::Resize => self.page.resized(self.ui.rows.saturating_sub(3)),
                Got::Nothing => (),
            }
        }
    }
}
