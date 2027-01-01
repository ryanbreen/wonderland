//! The pop-up window that takes the place of the preview window, and what a completion says of
//! the match that is selected: Vim's reference manual, preview-popup and complete-popup. Where
//! that says nothing, this is measured.
use super::{
    buffers::TAKEN,
    builtin::{number, one_line},
    editing::{dictionary, item},
    maps::WindowCommand,
    popups::Role,
    value::Value,
    Corner, Editor, Result,
};
use std::io::Write;
use Value::{Number, Text};

/// The rows that a preview window has at least, although its text is shorter.
const LEAST: usize = 3;

/// What previewpopup and completepopup say of their windows.
#[derive(Default)]
pub(crate) struct Frame {
    /// The rows and the columns.
    size: [Option<usize>; 2],
    look: Vec<u8>,
    /// Beside the whole menu, and not beside the match that is selected.
    pub(crate) whole: bool,
    pub(crate) plain: bool,
}
impl Frame {
    /// A comma can be the last sign, but there is no empty part before another one.
    pub(crate) fn parse(value: &[u8]) -> Option<Self> {
        let mut frame = Self::default();
        let mut rest = value;
        while !rest.is_empty() {
            let end = rest.iter().position(|&b| b == b',').unwrap_or(rest.len());
            let part = &rest[..end];
            rest = rest.get(end + 1..).unwrap_or_default();
            let colon = part.iter().position(|&b| b == b':')?;
            let (name, value) = (&part[..colon], &part[colon + 1..]);
            let size = || -> Option<usize> {
                let digits = value.strip_prefix(b"-").unwrap_or(value);
                let number = std::str::from_utf8(digits).ok()?.parse::<u16>().ok()?;
                Some(if digits.len() == value.len() {
                    number.into()
                } else {
                    0
                })
            };
            match name {
                b"height" => frame.size[0] = Some(size()?),
                b"width" => frame.size[1] = Some(size()?),
                b"highlight" if !value.is_empty() => frame.look = value.to_vec(),
                b"align" if value == b"menu" => frame.whole = true,
                b"align" if value == b"item" => frame.whole = false,
                b"border" if value == b"on" => frame.plain = false,
                b"border" if value == b"off" => frame.plain = true,
                _ => return None,
            }
        }
        Some(frame)
    }
    fn options(&self, role: Role) -> Value {
        let list = |all: &[i64]| Value::from(all.iter().map(|n| Number(*n)).collect::<Vec<_>>());
        let text = |text: &str| Text(text.into());
        let mut all = vec![
            ("close", text("button")),
            ("drag", Number(1)),
            ("resize", Number(1)),
        ];
        if !self.plain {
            all.push(("border", list(&[])));
        }
        if role == Role::Info {
            all.push(("padding", list(&[0, 1, 0, 1])));
        }
        let names = [["maxheight", "minheight"], ["maxwidth", "minwidth"]];
        for (names, size) in names.into_iter().zip(self.size) {
            let Some(size) = size else { continue };
            all.push((names[0], number(size)));
            if role == Role::Preview {
                all.push((names[1], number(size)));
            }
        }
        if !self.look.is_empty() {
            all.push(("highlight", Text(self.look.clone())));
        }
        dictionary(all)
    }
}

/// Where the window for what a completion says is, as the menu is on the screen: its corner from
/// 1, and how many columns there are for the text and what is around it.
#[derive(Clone, Copy, Debug)]
pub struct Aside {
    pub line: usize,
    pub col: usize,
    pub corner: Corner,
    pub room: usize,
}

impl Editor {
    /// The pop-up window for a purpose that this tab page shows.
    pub fn popup_for(&self, role: Role) -> Option<usize> {
        let mut all = self.popups().iter();
        let found = all.find(|popup| popup.role == role && popup.is_on(self.page_id));
        found.map(|popup| popup.id)
    }
    /// Whether commands show what they find in a pop-up window. One that is the preview window
    /// itself stays that.
    pub(crate) fn previews_above(&self) -> bool {
        !self.value("previewpopup").is_empty()
            && self.typist.is_some()
            && self.ask
            && !self.flag("previewwindow")
    }
    /// Do something in that pop-up window, which is made if there is none.
    pub(crate) fn in_preview_popup(
        &mut self,
        out: &mut dyn Write,
        run: impl FnOnce(&mut Self, &mut dyn Write) -> Result<()>,
    ) -> Result<()> {
        let place = self.usual_options(b"popup_atcursor", &dictionary([]), out)?;
        let place = ["pos", "line", "col"].map(|name| (name, item(&place, name)));
        let place = place.map(|(name, value)| (name, value.unwrap_or(Number(1))));
        let id = match self.popup_for(Role::Preview) {
            Some(id) => id,
            None => {
                let frame = Frame::parse(self.value("previewpopup")).unwrap_or_default();
                let options = frame.options(Role::Preview);
                let id = self.make_popup(self.number, Role::Preview, out)?;
                self.take_popup_options(id, &options, true, out)?;
                if let Some(shape) = self.popup_shape(id, out)? {
                    let on = Number(1);
                    self.set_option_there(&shape, b"previewwindow", &on, out)?;
                }
                id
            }
        };
        self.take_popup_options(id, &dictionary(place), false, out)?;
        let Some(shape) = self.popup_shape(id, out)? else {
            return Ok(());
        };
        let before = std::mem::replace(&mut self.previews, true);
        let result = self.in_window_do(&shape, out, run);
        self.previews = before;
        let shape = self.popup_shape(id, out)?;
        let name = shape.and_then(|shape| self.name_of(shape.file).map(<[u8]>::to_vec));
        let name = name.unwrap_or_default();
        let last = name.rsplit(|&b| b == b'/').next().unwrap_or_default();
        let title = [b" ", last, b" "].concat();
        if let Some(popup) = self.popup_mut(id) {
            popup.title = title;
        }
        result
    }

    /// Show what a completion says of a match in the preview window.
    pub fn preview_info(&mut self, info: &[u8], out: &mut dyn Write) -> Result<()> {
        if info.is_empty() {
            return Ok(());
        }
        let lines: Vec<_> = info
            .split(|&b| b == b'\n')
            .map(|line| one_line(line.to_vec()))
            .collect();
        let made = self.preview_window(out)?.is_none();
        self.in_preview_window(out, |editor, out| {
            let own = editor.name.is_empty()
                && editor.value("buftype") == b"nofile"
                && editor.value("bufhidden") == b"wipe";
            let file = match own {
                true => editor.number,
                false => editor.scratch(out)?,
            };
            let height = editor.num("previewheight").max(1);
            if made && lines.len() < height {
                let size = super::maps::Size::Exactly(lines.len().max(LEAST.min(height)));
                editor.window_command(
                    WindowCommand::Resize {
                        across: false,
                        size,
                        window: None,
                    },
                    out,
                )?;
            }
            let fill = |editor: &mut Self| {
                let rows = editor.buffer.rows();
                editor.buffer.replace(0, rows, lines);
                editor.buffer.saved();
                editor.set_value(b"l:modifiable", &Number(0))?;
                editor.arrive_at((1, 0));
                Ok(())
            };
            editor.there_do(file, fill).unwrap_or(Err(TAKEN))
        })
    }
    /// A new text that nobody writes, and that goes with its window.
    fn scratch(&mut self, out: &mut dyn Write) -> Result<usize> {
        let how = super::buffers::Leaving {
            write: true,
            ..Default::default()
        };
        let file = self.new_text_here(how, out)?;
        for (name, value) in [
            (&b"l:buftype"[..], Text(b"nofile".to_vec())),
            (b"l:bufhidden", Text(b"wipe".to_vec())),
            (b"l:swapfile", Number(0)),
            (b"l:buflisted", Number(0)),
        ] {
            let set = self.there_do(file, |editor| editor.set_value(name, &value));
            set.unwrap_or(Err(TAKEN))?;
        }
        Ok(file)
    }

    /// Show that in a pop-up window beside the menu. Without anything to say, or with
    /// popuphidden, the window is there and waits.
    pub fn pop_info(
        &mut self,
        info: &[u8],
        aside: Aside,
        hidden: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let frame = Frame::parse(self.value("completepopup")).unwrap_or_default();
        let id = match self.popup_for(Role::Info) {
            Some(id) => id,
            None if info.is_empty() && !hidden => return Ok(()),
            None => {
                let file = self.new_popup_text(b"nofile")?;
                let id = self.make_popup(file, Role::Info, out)?;
                self.take_popup_options(id, &frame.options(Role::Info), true, out)?;
                id
            }
        };
        if !info.is_empty() {
            if let Some(shape) = self.popup_shape(id, out)? {
                let lines = info.split(|&b| b == b'\n').map(|line| Text(line.to_vec()));
                self.popup_text(shape.file, &lines.collect::<Vec<_>>().into())?;
            }
        }
        let bar = self.placed.iter().any(|own| own.id == id && own.bar);
        if let Some(popup) = self.popup_mut(id) {
            popup.hidden = hidden || info.is_empty();
            if !info.is_empty() {
                (popup.line, popup.col) = (aside.line as i64, aside.col as i64);
                popup.corner = aside.corner;
                let border = 2 * usize::from(popup.border[1]);
                // Measured: a bar that was there until now takes its column.
                let room = aside
                    .room
                    .saturating_sub(border + 2 + usize::from(bar))
                    .max(1);
                popup.most[1] = frame.size[1]
                    .filter(|&most| most > 0)
                    .unwrap_or(room)
                    .min(room);
            }
        }
        Ok(())
    }
    /// The menu is gone, and so is what stood beside it.
    pub fn hide_info(&mut self) {
        if let Some(id) = self.popup_for(Role::Info) {
            if let Some(popup) = self.popup_mut(id) {
                popup.hidden = true;
            }
        }
    }
    /// The parts of completepopup that say where that is.
    pub fn info_frame(&self) -> (bool, bool) {
        let frame = Frame::parse(self.value("completepopup")).unwrap_or_default();
        (frame.whole, frame.plain)
    }
    /// Make a pop-up window that shows a file, on this tab page.
    fn make_popup(&mut self, file: usize, role: Role, out: &mut dyn Write) -> Result<usize> {
        self.popped = 0;
        self.window_command(WindowCommand::Pop(file), out)?;
        let id = self.popped;
        self.add_popup(id, role);
        Ok(id)
    }
}
