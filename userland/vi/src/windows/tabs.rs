//! Tab pages: Vim's reference manual, tabpage.txt. The current page is in the windows
//! themselves, and what the others have waits here.
use super::{Leave, Visual, Window, Windows, ALONE, NONE, NO_ROOM};
use crate::{
    display::{one_row, PLAIN},
    edit::Result,
    layout::Layout,
    paint::dressed,
};
use bu_bytes::ByteSlice;
use bu_lines::colors::Part;
use bu_lines::status::Mark;
use bu_lines::{Folder, Side, TabCommand};
use std::{collections::BTreeMap, io, os::fd::AsFd};

/// gt and its relatives only ring for this.
pub(crate) const NO_PAGE: &str = "There is no such tab page";
const LAST_PAGE: &str = "The last tab page stays";
const ONE_PAGE: &str = "Already only one tab page";
/// The least columns of a page's name.
const LEAST_NAME: usize = 6;

/// How the windows of the files on the command line come.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Opening {
    Rows,
    Columns,
    Pages,
}

#[derive(Default)]
pub(super) struct Page {
    /// A name that no other page has, also when pages move.
    id: usize,
    layout: Option<Layout>,
    /// Its window that has the cursor when it is entered, and the one before that.
    current: usize,
    before: usize,
    lowered: Option<usize>,
    /// The value of cmdheight.
    below: usize,
    folder: Folder,
    /// All of its windows. The current page has none here.
    windows: BTreeMap<usize, Window>,
}

impl Page {
    pub(super) fn has(&self, id: usize) -> bool {
        self.windows.contains_key(&id)
    }
    pub(super) fn window(&self, id: usize) -> Option<&Window> {
        self.windows.get(&id)
    }
    pub fn files(&self) -> impl Iterator<Item = usize> + '_ {
        self.windows.values().map(|window| window.file)
    }
}

/// The pages by their numbers, which stay when others come and go.
impl Windows {
    /// The number of the current page.
    pub(crate) fn page_id(&self) -> usize {
        self.pages.get(self.page).map_or(self.alone, |page| page.id)
    }
    pub(crate) fn has_page(&self, id: usize) -> bool {
        self.page_id() == id || self.page_at(id).is_some()
    }
    /// The number of a page in the list, from 1.
    pub(crate) fn page_number(&self, id: usize) -> usize {
        self.page_at(id).unwrap_or(0) + 1
    }
    /// Where a page is in the list now, if it is still there.
    fn page_at(&self, id: usize) -> Option<usize> {
        self.pages.iter().position(|page| page.id == id)
    }
    /// The page that has a window.
    pub(crate) fn page_of(&self, window: usize) -> Option<usize> {
        if self.current == window || self.window(window).is_some() {
            return Some(self.page_id());
        }
        let page = self.pages.iter().find(|page| page.has(window))?;
        Some(page.id)
    }
    /// A page that waits, with its current window and the one before that.
    pub(crate) fn waiting_on(&self, id: usize) -> Option<[usize; 3]> {
        let page = &self.pages[self.page_at(id).filter(|at| *at != self.page)?];
        Some([id, page.current, page.before])
    }
    /// Give a page its current window and the one before that again, as far as they are there.
    pub(crate) fn restore(&mut self, id: usize, current: Option<usize>, before: usize) {
        if id == self.page_id() {
            if [self.current, NONE].contains(&before) || self.others.contains_key(&before) {
                self.before = before;
            }
            return;
        }
        let at = self.page_at(id);
        let Some(page) = at.map(|at| &mut self.pages[at]) else {
            return;
        };
        if let Some(current) = current.filter(|id| page.has(*id)) {
            page.current = current;
        }
        if before == NONE || page.has(before) {
            page.before = before;
        }
    }
    pub(crate) fn last_page(&self) -> usize {
        self.last_page
    }
    pub(crate) fn set_last_page(&mut self, id: usize) {
        self.last_page = id;
    }
    /// A page that is alone is not in the list, and keeps its number.
    fn settle_pages(&mut self) {
        if let [page] = &self.pages[..] {
            self.alone = page.id;
            (self.pages, self.page) = (Vec::new(), 0);
        }
    }
}

impl Visual {
    pub(crate) fn page_count(&self) -> usize {
        self.windows.pages.len().max(1)
    }

    /// The rows above the windows that name the pages: Vim's option showtabline.
    pub(crate) fn tab_rows(&self) -> usize {
        match self.editor.num("showtabline") {
            0 => 0,
            1 => usize::from(self.page_count() > 1),
            _ => 1,
        }
    }

    /// Tell the editor where it is among the pages.
    pub(super) fn number_page(&mut self) {
        let last = self.windows.last_page;
        let last = self.windows.pages.iter().position(|page| page.id == last);
        self.editor.windows = self.windows.count();
        self.editor.tab = self.windows.page + 1;
        self.editor.page_id = self.windows.page_id();
        self.editor.page_ids = match self.windows.pages.is_empty() {
            true => vec![self.windows.page_id()],
            false => self.windows.pages.iter().map(|page| page.id).collect(),
        };
        self.editor.tabs = self.page_count();
        self.editor.last_tab = last.map_or(0, |at| at + 1);
    }

    /// How the windows share the other pages.
    pub(crate) fn page_nests(&self) -> Vec<bu_lines::Nest> {
        let first = crate::scripted::FIRST_WINDOW;
        let one = |page: &Page| match &page.layout {
            Some(layout) => layout.nest(first),
            None => bu_lines::Nest::Window(first + page.current),
        };
        self.windows.pages.iter().map(one).collect()
    }

    /// The windows of the other pages, for functions.
    pub(crate) fn page_windows(&self) -> Vec<bu_lines::Shape> {
        let mut all = Vec::new();
        for (n, page) in self.windows.pages.iter().enumerate() {
            let ids = page.layout.as_ref().map_or(Vec::new(), Layout::ids);
            let ids = if ids.is_empty() {
                vec![page.current]
            } else {
                ids
            };
            for (at, id) in ids.into_iter().enumerate() {
                if let Some(window) = page.windows.get(&id) {
                    all.push(bu_lines::Shape {
                        waits: id == page.current,
                        last: id == page.before,
                        page_folder: page.folder.clone(),
                        ..Self::far_shape(id, n + 1, at + 1, window)
                    });
                }
            }
        }
        all
    }

    /// Leave the current page as it is, with the window that was current, if that stays.
    fn park_page(&mut self, own: Option<(usize, Window)>) {
        let lowered = self.lowered.take();
        let windows = &mut self.windows;
        let mut all = std::mem::take(&mut windows.others);
        all.extend(own);
        let page = &mut windows.pages[windows.page];
        *page = Page {
            id: page.id,
            layout: windows.layout.take(),
            current: windows.current,
            before: windows.before,
            lowered,
            below: self.editor.num("cmdheight"),
            folder: self.editor.page_folder.clone(),
            windows: all,
        };
    }

    /// Go to a page by its number.
    pub(super) fn go_to_page(
        &mut self,
        id: usize,
        leave: Leave,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        let other_page = |vi: &Self| vi.windows.page_at(id).filter(|at| *at != vi.windows.page);
        let Some(mut to) = other_page(self) else {
            return Ok(());
        };
        // A page that is closed says so itself.
        let stays = matches!(leave, Leave::Open) && !self.editor.first;
        let mut other = self.is_other_page(to);
        if stays {
            self.leave_window(other, true, false, out);
            // Those commands can have closed it, or moved it, or gone there.
            let Some(now) = other_page(self) else {
                return Ok(());
            };
            to = now;
            other = self.is_other_page(to);
        }
        let old = self.windows.current;
        let (own, trail) = self.leave_for(self.windows.pages[to].current);
        let (own, force, hide) = match leave {
            Leave::Open => {
                self.editor.trails.insert(old, trail);
                (Some((old, own)), false, false)
            }
            Leave::Closed { force, hide } => (None, force, hide),
        };
        self.park_page(own);
        let windows = &mut self.windows;
        windows.last_page = windows.pages[windows.page].id;
        windows.page = to;
        let page = &mut windows.pages[to];
        windows.layout = page.layout.take();
        windows.current = page.current;
        windows.before = page.before;
        windows.others = std::mem::take(&mut page.windows);
        self.lowered = page.lowered.take();
        self.editor.set_message_rows(page.below.max(1));
        self.editor.page_folder = std::mem::take(&mut page.folder);
        let Some(next) = windows.others.remove(&windows.current) else {
            return Ok(());
        };
        self.arrive_in(&next, force, hide, out)?;
        if stays {
            self.enter_window(other, true, out);
        }
        Ok(())
    }
    /// Whether the window that a page has the cursor in shows another file than this one.
    fn is_other_page(&self, to: usize) -> bool {
        let page = &self.windows.pages[to];
        let window = page.windows.get(&page.current);
        window.is_some_and(|window| window.file != self.editor.number())
    }

    /// Make the current window the only one of a new page, which comes after some others.
    /// The page that it was on is parked already.
    fn add_page(&mut self, after: usize, id: usize) {
        self.windows.pages_made += 1;
        let windows = &mut self.windows;
        windows.last_page = windows.pages[windows.page].id;
        let page = Page {
            id: windows.pages_made,
            ..Page::default()
        };
        let at = after.min(windows.pages.len());
        windows.pages.insert(at, page);
        windows.page = at;
        (windows.current, windows.before) = (id, NONE);
        windows.entered = self.top;
        self.tell_files();
    }

    /// Give the only page a place in the list, for others to come beside it.
    fn list_page(&mut self) {
        if self.windows.pages.is_empty() {
            let id = self.windows.alone;
            self.windows.pages.push(Page {
                id,
                ..Page::default()
            });
            self.windows.page = 0;
        }
    }

    /// Make a page that shows the current text, after another one.
    pub(super) fn new_page(&mut self, after: usize) {
        self.list_page();
        self.unselect();
        self.locate();
        let old = self.windows.current;
        let own = self.parked();
        self.copy_trail(old);
        self.park_page(Some((old, own)));
        self.windows.made += 1;
        let new = self.windows.made;
        self.editor.loosen_window();
        self.add_page(after, new);
    }

    /// Ctrl-W T: put the window on a page of its own.
    pub(super) fn window_to_page(
        &mut self,
        after: Option<usize>,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        if self.windows.are_many() {
            self.leave_window(false, true, false, out);
        }
        if !self.windows.are_many() {
            self.say(ALONE);
            return Ok(());
        }
        let current = self.windows.current;
        let usual = self.after();
        let equal = self.editor.flag("equalalways");
        let least = self.least();
        let next = self.layout().close(current, usual, equal, least);
        let next = next.ok_or(NO_ROOM)?;
        self.list_page();
        (self.windows.current, self.windows.before) = (next, NONE);
        self.park_page(None);
        self.add_page(after.unwrap_or(self.windows.page + 1), current);
        // Measured: the cursor stays in its row, and not as far down as it was.
        self.aim.part = (0, 0);
        for event in ["WinNew", "WinEnter", "TabNew", "TabEnter"] {
            self.fire(event, out);
        }
        Ok(())
    }

    /// Whether a page can be closed without a loss.
    fn check_page(&self, id: usize) -> Result<()> {
        let Some(at) = self.windows.page_at(id) else {
            return Ok(());
        };
        let page = &self.windows.pages[at];
        let here = at == self.windows.page;
        let own = here.then(|| self.editor.number());
        let others = self.windows.others.values().filter(|_| here);
        let files: Vec<_> = page
            .files()
            .chain(others.map(|window| window.file))
            .chain(own)
            .collect();
        let mut all = self.editor.elsewhere.clone();
        all.push(self.editor.number());
        let count = |files: &[usize], file| files.iter().filter(|&&n| n == file).count();
        let lost = |&&file: &&usize| {
            let last = count(&all, file) <= count(&files, file);
            last && self.editor.is_unsaved(file) && !self.editor.hides(file)
        };
        match files.iter().find(lost) {
            Some(_) => Err(bu_lines::MODIFIED),
            None => Ok(()),
        }
    }

    /// Close a page by its number, with its windows. What is not saved stays without a window.
    pub(super) fn close_page(
        &mut self,
        id: usize,
        force: bool,
        hide: bool,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        // Where the page is after the commands of an event, if others are left then too.
        let find = |vi: &Self| vi.windows.page_at(id);
        self.tell_blank("TabClosedPre", out);
        let Some(mut at) = find(self) else {
            return Ok(());
        };
        let row = |window: &Window| (window.file, window.line.row);
        let mut files: Vec<_>;
        let mut entered = None;
        if at == self.windows.page {
            let beside = |vi: &Self, at: usize| match at + 1 < vi.windows.pages.len() {
                true => at + 1,
                false => at - 1,
            };
            let other = self.is_other_page(beside(self, at));
            let hide = self.leave_window(other, true, true, out) || hide;
            at = match find(self) {
                Some(at) if at == self.windows.page => at,
                _ => return Ok(()),
            };
            let to = beside(self, at);
            entered = Some(self.is_other_page(to));
            let to = self.windows.pages[to].id;
            let own = (self.editor.number(), self.pos.row);
            let others = std::mem::take(&mut self.windows.others);
            self.windows.layout = None;
            files = others.values().map(row).collect();
            files.push(own);
            others.keys().for_each(|id| {
                self.editor.trails.remove(id);
            });
            self.go_to_page(to, Leave::Closed { force, hide }, out)?;
        } else {
            self.tell_closed(at, out);
            at = match find(self) {
                Some(at) if at != self.windows.page => at,
                _ => return Ok(()),
            };
            files = self.windows.pages[at].windows.values().map(row).collect();
            for id in self.windows.pages[at].windows.keys() {
                self.editor.trails.remove(id);
            }
        }
        self.windows.pages.remove(at);
        if self.windows.page > at {
            self.windows.page -= 1;
        }
        self.windows.settle_pages();
        self.tell_files();
        for (file, row) in files {
            self.editor.release(file, false);
            // Measured: :ls knows the line where a closed page had a file.
            self.editor.left_at.entry(file).or_insert(row);
        }
        self.fire("TabClosed", out);
        if let Some(other) = entered {
            self.enter_window(other, true, out);
        }
        Ok(())
    }
    /// Tell that the windows of another page close.
    fn tell_closed(&mut self, at: usize, out: &mut dyn io::Write) {
        if !self.editor.awaits("WinClosed") && !self.editor.awaits("BufWinLeave") {
            return;
        }
        let windows = self.windows.pages[at].windows.iter();
        let windows: Vec<_> = windows.map(|(id, window)| (*id, window.file)).collect();
        for (id, file) in windows {
            if self.windows.page_of(id).is_none() {
                continue;
            }
            self.tell_window("WinClosed", id, file, out);
            let shown = self.editor.elsewhere.iter().filter(|&&n| n == file).count() > 1;
            if !shown && file != self.editor.number() {
                let name = self.editor.name_of(file).unwrap_or_default().to_vec();
                let result =
                    self.run_unseen(|editor| editor.fire_of("BufWinLeave", &name, file, out));
                if let Err(error) = result {
                    self.fail(error);
                }
            }
        }
    }

    /// Close the windows of other pages that show a file.
    pub(super) fn forget_on_pages(&mut self, file: usize) {
        let after = self.after();
        for at in (0..self.windows.pages.len()).rev() {
            if at == self.windows.page {
                continue;
            }
            let least = self.least();
            let page = &mut self.windows.pages[at];
            let shows = |(id, window): (&usize, &Window)| (window.file == file).then_some(*id);
            let ids: Vec<_> = page.windows.iter().filter_map(shows).collect();
            for id in ids {
                page.windows.remove(&id);
                self.editor.trails.remove(&id);
                let next = page.layout.as_mut();
                let next = next.and_then(|layout| layout.close(id, after, true, least));
                let next = next.or_else(|| page.windows.keys().next().copied());
                if page.current == id {
                    page.current = next.unwrap_or(0);
                }
                if page.before == id {
                    page.before = page.current;
                }
            }
            if page.windows.is_empty() {
                self.windows.pages.remove(at);
                if self.windows.page > at {
                    self.windows.page -= 1;
                }
            }
        }
        self.windows.settle_pages();
        self.tell_files();
    }

    /// The first window of another page that shows a file.
    pub(super) fn find_on_pages(&self, file: usize) -> Option<usize> {
        let mut windows = self.windows.pages.iter().flat_map(|page| &page.windows);
        let (id, _) = windows.find(|(_, window)| window.file == file)?;
        Some(*id)
    }

    pub(crate) fn tab_command(
        &mut self,
        command: TabCommand,
        out: &mut dyn io::Write,
    ) -> Result<bool> {
        let (here, count) = (self.windows.page, self.page_count());
        let ids: Vec<_> = self.windows.pages.iter().map(|page| page.id).collect();
        let named = |page: usize| page.checked_sub(1).and_then(|at| ids.get(at).copied());
        match command {
            TabCommand::Go(page) => {
                if page == 0 || page > count {
                    return Ok(false);
                }
                if let Some(id) = named(page) {
                    self.go_to_page(id, Leave::Open, out)?;
                }
            }
            TabCommand::Close { page, force } => {
                if count == 1 {
                    return Err(LAST_PAGE);
                }
                let id = named(page).ok_or(NO_PAGE)?;
                if !force {
                    self.check_page(id)?;
                }
                let hide = force && self.editor.buffer.modified();
                self.close_page(id, force, hide, out)?;
            }
            TabCommand::Only { page, force } => {
                if count == 1 {
                    self.say(ONE_PAGE);
                    return Ok(true);
                }
                let stays = named(page).ok_or(NO_PAGE)?;
                self.go_to_page(stays, Leave::Open, out)?;
                let mut result = Ok(true);
                // The commands of the events can close some of them, and make others, which stay.
                // Measured: if the page itself is closed, the one that is current then stays.
                for id in ids {
                    let gone = self.windows.page_at(stays).is_none();
                    if id == if gone { self.windows.page_id() } else { stays } {
                        continue;
                    }
                    let check = if force { Ok(()) } else { self.check_page(id) };
                    match check {
                        Ok(()) => self.close_page(id, force, false, out)?,
                        Err(error) => result = Err(error),
                    }
                }
                return result;
            }
            TabCommand::Move(after) if count > 1 => {
                let page = self.windows.pages.remove(here);
                let to = after - usize::from(after > here);
                let to = to.min(self.windows.pages.len());
                self.windows.pages.insert(to, page);
                self.windows.page = to;
            }
            TabCommand::Move(_) => {}
            TabCommand::List => self.list_pages(out)?,
        }
        Ok(true)
    }

    /// gt, gT, and g<Tab>.
    pub(crate) fn page_key(
        &mut self,
        key: u8,
        count: Option<usize>,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        let (here, pages) = (self.windows.page, self.page_count());
        let to = match (key, count) {
            (b't', None) => (here + 1) % pages,
            (b't', Some(page)) => page - 1,
            (b'T', _) => (here + pages - count.unwrap_or(1) % pages) % pages,
            _ => {
                let id = self.windows.last_page;
                let mut all = self.windows.pages.iter();
                all.position(|page| page.id == id).ok_or(NO_PAGE)?
            }
        };
        if to >= pages {
            return Err(NO_PAGE);
        }
        self.follow(self.pos);
        self.take_aim();
        let result = self.tab_command(TabCommand::Go(to + 1), out);
        self.fit();
        result.map(drop)
    }

    /// Open a window for each file of the argument list, or as many windows as `most` says,
    /// for the options -o, -O, and -p. The first one has its file already.
    pub(crate) fn open_windows(
        &mut self,
        how: Opening,
        most: Option<usize>,
        files: &[Vec<u8>],
    ) -> Result<()> {
        if let Ok(size) = bu_sys::terminal::window_size(io::stdout().as_fd()) {
            self.screen = (usize::from(size.ws_row), usize::from(size.ws_col));
        }
        self.fit();
        let count = most.filter(|&most| most > 0).unwrap_or(files.len());
        let count = match how {
            Opening::Pages => count.min(self.editor.num("tabpagemax").max(1)),
            _ => count,
        };
        let ruled = self.editor.flag("ruler") && self.editor.num("laststatus") == 1;
        self.windows.early = ruled && count > 1 && !matches!(how, Opening::Pages);
        let mut result = Ok(());
        for at in 1..count {
            let file = files.get(at);
            let (across, side) = match how {
                Opening::Rows => (false, Side::After),
                Opening::Columns => (true, Side::After),
                Opening::Pages => (false, Side::Page(self.windows.page + 1)),
            };
            // A command could take a part of a name for something else.
            let name = file.map(|name| &name[..]);
            result =
                self.run_unseen(|editor| editor.open_window(across, side, name, &mut io::sink()));
            self.fit();
            if result == Err(NO_ROOM) {
                // Measured: as many as there is room for, and not a word about the others.
                result = Ok(());
                break;
            }
            if result == Err(bu_lines::REFUSED) && !self.editor.aborted {
                // Measured: the other files get their windows all the same.
                result = Ok(());
                continue;
            }
            if result.is_err() {
                break;
            }
            if file.is_some() {
                self.editor.go_on_from(at);
            }
        }
        match how {
            Opening::Pages => {
                self.tab_command(TabCommand::Go(1), &mut io::sink())?;
            }
            _ => {
                let first = self.layout().ids()[0];
                self.enter(first, &mut io::sink())?;
            }
        }
        if self.windows.are_many() && self.editor.flag("equalalways") {
            let current = self.windows.current;
            let least = self.least();
            self.layout().equalize(current, None, least);
        }
        self.fit();
        self.number_window();
        self.middle = false;
        result
    }

    /// The files of a page's windows, in their order, and which of them has its cursor.
    fn page_files(&self, at: usize) -> Vec<(usize, bool)> {
        let here = at == self.windows.page;
        let (layout, current, windows) = match self.windows.pages.get(at) {
            Some(page) if !here => (&page.layout, page.current, &page.windows),
            _ => (
                &self.windows.layout,
                self.windows.current,
                &self.windows.others,
            ),
        };
        let ids = match layout {
            Some(layout) if windows.len() + usize::from(here) > 1 => layout.ids(),
            _ => vec![current],
        };
        let own = self.editor.number();
        ids.into_iter()
            .map(|id| {
                let file = windows.get(&id).map_or(own, |window| window.file);
                (file, id == current)
            })
            .collect()
    }

    fn page_name(&self, file: usize) -> Vec<u8> {
        self.editor.called(file).to_vec()
    }

    fn list_pages(&mut self, out: &mut dyn io::Write) -> Result<()> {
        let mut text = Vec::new();
        for at in 0..self.page_count() {
            text.extend(format!("Tab page {}\n", at + 1).bytes());
            for (file, current) in self.page_files(at) {
                let current = current && at == self.windows.page;
                text.push(if current { b'>' } else { b' ' });
                text.push(b' ');
                text.push(if self.editor.is_unsaved(file) {
                    b'+'
                } else {
                    b' '
                });
                text.push(b' ');
                text.extend(bu_lines::without_controls(&self.page_name(file)));
                text.push(b'\n');
            }
        }
        self.editor.table = true;
        out.write_all(&text).map_err(|_| bu_lines::WRITE)
    }

    /// The line that names the pages. Measured: a name has an equal part of it, and the end
    /// of one that is longer shows. Returns also the column where each name ends.
    pub(super) fn tab_line(&self, cols: usize) -> (Vec<u8>, Vec<usize>) {
        let pages = self.page_count();
        let part = ((cols - 1 + pages / 2) / pages).max(LEAST_NAME);
        let (mut line, mut used) = (Vec::new(), 0);
        let mut ends = Vec::with_capacity(pages);
        for at in 0..pages {
            if used + 4 >= cols {
                break;
            }
            let start = used;
            let files = self.page_files(at);
            let mut text = b" ".to_vec();
            let modified = files.iter().any(|&(file, _)| self.editor.is_unsaved(file));
            if files.len() > 1 {
                text.extend(files.len().to_string().bytes());
            }
            if modified {
                text.push(b'+');
            }
            if files.len() > 1 || modified {
                text.push(b' ');
            }
            used += text.len();
            let file = files.iter().find(|(_, current)| *current);
            let name = shorten(&self.page_name(file.map_or(0, |&(file, _)| file)));
            let room = (start + part)
                .saturating_sub(used + 1)
                .min(cols.saturating_sub(used + 1));
            let cells = PLAIN.width(&name);
            let name = one_row(&name, cells.saturating_sub(room), room);
            used += PLAIN.width(&name) + 1;
            ends.push(used);
            text.extend(name);
            text.push(b' ');
            // The mark that closes a page has the last column.
            let text = one_row(&text, 0, (cols - 1).saturating_sub(start));
            let look = self.look_of(match at == self.windows.page {
                true => Part::TabLineSel,
                false => Part::TabLine,
            });
            // The number of windows looks like a title.
            let digits = text[1..].iter().take_while(|b| b.is_ascii_digit()).count();
            let count = 1..1 + if files.len() > 1 { digits } else { 0 };
            line.extend(dressed(look, &text[..1]));
            let title = look.under(self.look_of(Part::Title));
            line.extend(dressed(title, &text[count.clone()]));
            line.extend(dressed(look, &text[count.end..]));
        }
        let end = cols - usize::from(pages > 1);
        let blanks = vec![b' '; end.saturating_sub(used)];
        line.extend(dressed(self.look_of(Part::TabLineFill), &blanks));
        if pages > 1 {
            line.extend(dressed(self.look_of(Part::TabLine), b"X"));
        }
        (line, ends)
    }

    /// What is at a column of that line: a page by its number, and whether it is what closes
    /// that page, or with none the current one.
    pub(crate) fn label_at(&mut self, col: usize) -> (Option<usize>, bool) {
        let cols = self.screen.1;
        self.work_out(&[2]);
        let own = self.formatted("tabline", cols, self.pos, &self.ruler(self.pos));
        let Some(own) = own else {
            let (closes, ends) = (self.page_count() > 1, self.tab_line(cols).1);
            if closes && col + 1 == cols {
                return (None, true);
            }
            let page = ends.iter().position(|&end| col < end);
            return (page.map(|at| at + 1), false);
        };
        let (mut label, mut used) = ((None, false), 0);
        for (text, mark) in own.parts() {
            if let Mark::Label { page, closes } = mark {
                // Vim's reference manual, setting-tabline: 0 ends a label, and 999 closes the
                // current page. What follows the text belongs to the last label.
                label = match (*page, *closes) {
                    (0, false) => (None, false),
                    (999, true) => (None, true),
                    (page, closes) => (Some(page), closes),
                };
            }
            used += PLAIN.width(text);
            if col < used {
                break;
            }
        }
        label
    }
}

/// A file's name with one character for each of its folders.
fn shorten(name: &[u8]) -> Vec<u8> {
    let at = name.iter().rposition(|&b| b == b'/');
    let at = at.map_or(0, |at| at + 1);
    let (folders, last) = name.split_at(at);
    let mut short = Vec::new();
    for folder in folders.split_inclusive(|&b| b == b'/') {
        let mut units = folder.unit_indices().map(|(at, _)| at).skip(1);
        // A dot in front does not count.
        let mut first = units.next().unwrap_or(folder.len());
        if folder.starts_with(b".") {
            first = units.next().unwrap_or(folder.len());
        }
        short.extend(&folder[..first]);
        if first < folder.len() {
            short.push(b'/');
        }
    }
    short.extend(last);
    short
}
