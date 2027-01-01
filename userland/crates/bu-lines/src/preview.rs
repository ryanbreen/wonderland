//! The preview window, which shows a file or a definition beside the window with the cursor:
//! Vim's reference manual, preview-window. Where that says nothing, this is measured.
use super::{
    buffers::ELSEWHERE,
    maps::{Side, WindowCommand},
    more::More,
    picks::Shows,
    popups::Role,
    tags::{Definition, Tags},
    Editor, Input, Result, Shape,
};
use std::{ffi::OsStr, io::Write, os::unix::ffi::OsStrExt, path::Path, rc::Rc};

/// The commands of the preview window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Preview {
    Edit,
    Buffer,
    Tag(Tags),
    Close,
}

/// The definitions of the last name that was shown there, and which of them.
pub(crate) type Previewed = (Vec<u8>, Rc<[Definition]>, usize);

const NO_TAG: &str = "Tag stack empty";
pub(crate) const NO_WINDOW: &str = "E441: There is no preview window";
pub(crate) const TWICE: &str = "E590: A preview window already exists";

impl Editor {
    pub(crate) fn preview(
        &mut self,
        what: Preview,
        bang: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        match what {
            Preview::Close => self.close_preview(bang, out),
            Preview::Buffer => self.in_preview(out, |editor, out| {
                editor.more(More::Buffer, bang, range, args, input, out)
            }),
            Preview::Edit => {
                let mut args = args;
                let first = super::commands::first_command(&mut args)?;
                // The name of a file is about the window that the command is given in.
                let args = match args {
                    b"" => Vec::new(),
                    _ => Self::escaped(&self.filename(args)?),
                };
                self.in_preview(out, |editor, out| {
                    editor.file_command(b'e', None, &args, bang, out)?;
                    editor.run_first(first, input, out)
                })
            }
            Preview::Tag(what @ (Tags::Select | Tags::Jump)) => {
                self.choose_tag(what, Shows::Preview, args, bang, input, out)
            }
            Preview::Tag(what) => {
                let count = range.map(|range| range.1);
                self.preview_tag(what, args, count, bang, out)
            }
        }
    }

    /// The preview window of this tab page.
    pub(crate) fn preview_window(&mut self, out: &mut dyn Write) -> Result<Option<Shape>> {
        let shapes = self.windows_now(out)?;
        let page = shapes.iter().find(|shape| shape.current).map(|s| s.page);
        for shape in shapes {
            if Some(shape.page) != page && page.is_some() {
                continue;
            }
            if self.is_preview(&shape, out)? {
                return Ok(Some(shape));
            }
        }
        Ok(None)
    }
    pub(crate) fn is_preview(&mut self, shape: &Shape, out: &mut dyn Write) -> Result<bool> {
        let on = self.option_there(shape, b"previewwindow", out)?;
        Ok(on.is_some_and(|on| on.is_true() == Ok(true)))
    }
    /// Go to the preview window.
    pub fn go_to_preview(&mut self, out: &mut dyn Write) -> Result<()> {
        let shape = self.preview_window(out)?.ok_or(NO_WINDOW)?;
        self.go_to_window(&shape, out)
    }
    fn close_preview(&mut self, force: bool, out: &mut dyn Write) -> Result<()> {
        let Some(shape) = self.preview_window(out)? else {
            if let Some(id) = self.popup_for(Role::Preview) {
                self.close_popup(id, -1, out)?;
            }
            return Ok(());
        };
        match shape.id == self.window_id {
            true => self.close_window(force, false, out),
            false => self.shut_window(shape.id, force, out),
        }
    }
    /// Do something in the preview window, or in the pop-up window that takes its place.
    pub(crate) fn in_preview(
        &mut self,
        out: &mut dyn Write,
        run: impl FnOnce(&mut Self, &mut dyn Write) -> Result<()>,
    ) -> Result<()> {
        self.can_leave()?;
        match self.previews_above() {
            true => {
                self.preview_height = None;
                self.in_preview_popup(out, run)
            }
            false => self.in_preview_window(out, run),
        }
    }
    /// Do something in the preview window, which is made if there is none, and come back.
    /// Measured: after an error the cursor stays there, and also in a tab page made for it.
    pub(crate) fn in_preview_window(
        &mut self,
        out: &mut dyn Write,
        run: impl FnOnce(&mut Self, &mut dyn Write) -> Result<()>,
    ) -> Result<()> {
        let from = self.window_id;
        let height = self.preview_height.take();
        let mut stays = false;
        match self.preview_window(out)? {
            Some(shape) if shape.id == from => return run(self, out),
            Some(shape) => {
                self.window_command(WindowCommand::Enter(shape.id), out)?;
                if self.window_id != shape.id {
                    return Err(ELSEWHERE);
                }
            }
            None => {
                let (side, across) = self.shape;
                stays = matches!(side, Side::Page(_));
                let size = Some(height.unwrap_or(self.num("previewheight")).max(1));
                self.window_command(WindowCommand::Split { across, side, size }, out)?;
                if self.window_id != self.split {
                    return Err(ELSEWHERE);
                }
                for flag in ["scrollbind", "cursorbind", "diff"] {
                    self.set_flag(flag, false);
                }
                self.store_number("foldcolumn", 0);
                self.set_flag("previewwindow", true);
                self.set_flag("winfixheight", true);
            }
        }
        run(self, out)?;
        if !stays {
            // What the commands of events say does not take the place of what this said.
            let note = self.take_note();
            self.window_command(WindowCommand::Enter(from), out)?;
            if self.note.is_empty() {
                self.note = note;
            }
        }
        Ok(())
    }

    /// The last name that was shown.
    pub(crate) fn previewed(&self) -> Result<Previewed> {
        self.previewed.clone().ok_or(NO_TAG)
    }
    fn preview_tag(
        &mut self,
        what: Tags,
        name: &[u8],
        count: Option<usize>,
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let n = count.unwrap_or(1).max(1);
        if what == Tags::Go && !name.is_empty() {
            let (name, all, ..) = self.definitions_of(name)?;
            let which = n.min(all.len());
            return self.preview_definition(name, all, which, force, out);
        }
        let (name, all, which) = self.previewed()?;
        let which = match what {
            Tags::Go => which,
            Tags::Back => return Err("At bottom of tag stack"),
            what => what.step(which, n, all.len())?,
        };
        self.preview_definition(name, all, which, force, out)
    }
    /// Show one of the definitions of a name.
    pub(crate) fn preview_definition(
        &mut self,
        name: Vec<u8>,
        all: Rc<[Definition]>,
        which: usize,
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let one = all[which - 1].clone();
        let path = Path::new(OsStr::from_bytes(&one.path));
        if self.number_of(&one.path).is_none() && !path.exists() {
            return Err(self.blame(&one.path, "No such file for a tag"));
        }
        self.previewed = Some((name, all.clone(), which));
        self.in_preview(out, |editor, out| editor.open_tag(&one, force, out))
    }
}
