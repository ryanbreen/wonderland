//! What a pane can show instead of the screen of its program.
use crate::{
    cell::Glyph,
    choose::Choose,
    copy::Copy,
    format::Context,
    keys::Key,
    model::{Pane, Place, Server},
    mouse::Event,
    terminal::Screen,
};

pub enum Mode {
    Copy(Box<Copy>),
    Choose(Box<Choose>),
    Clock,
}

impl Mode {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Copy(copy) => {
                if copy.view {
                    "view-mode"
                } else {
                    "copy-mode"
                }
            }
            Self::Choose(choose) => choose.name(),
            Self::Clock => "clock-mode",
        }
    }

    /// The table that has its keys.
    pub fn table(&self, server: &Server, window: Option<u32>) -> Option<&'static str> {
        let Self::Copy(_) = self else { return None };
        Some(
            if server.text(
                Place {
                    window,
                    ..Place::default()
                },
                "mode-keys",
            ) == "vi"
            {
                "copy-mode-vi"
            } else {
                "copy-mode"
            },
        )
    }

    pub fn variable(&self, server: &Server, pane: &Pane, name: &str) -> Option<String> {
        match self {
            Self::Copy(copy) => {
                copy.variable(name, &server.copy_rules(server.place_of_pane(pane.id)))
            }
            _ => None,
        }
    }

    pub fn cursor(&self, _: &Server, _: &Pane) -> Option<(usize, usize)> {
        match self {
            Self::Copy(copy) => Some(copy.cursor()),
            _ => None,
        }
    }

    pub fn picture(&self, server: &Server, pane: &Pane, context: &Context) -> Screen {
        match self {
            Self::Copy(copy) => copy.picture(
                server,
                context,
                &server.copy_rules(server.place_of_pane(pane.id)),
            ),
            Self::Choose(choose) => choose.picture(server, context, pane.size()),
            Self::Clock => crate::clock::picture(server, context, pane.size()),
        }
    }

    /// The line at a row, for the word under the mouse.
    pub fn line(&self, _: &Pane, y: usize) -> Option<Vec<Glyph>> {
        match self {
            Self::Copy(copy) => Some(copy.shown(y)),
            _ => None,
        }
    }
}

impl Server {
    pub fn mode_changed(&mut self, pane: u32) {
        self.redraw_pane(pane);
        if let Some(target) = self.target_with(pane) {
            self.notify("pane-mode-changed", target);
        }
    }

    /// End the mode that a pane shows.
    pub fn leave_mode(&mut self, id: u32) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let Some(mode) = pane.modes.pop() else { return };
        let window = pane.window;
        if let Mode::Choose(choose) = &mode {
            if choose.zoomed {
                self.unzoom(window);
            }
        }
        self.mode_changed(id);
    }

    pub fn leave_modes(&mut self, id: u32) {
        while self
            .panes
            .get(&id)
            .is_some_and(|pane| !pane.modes.is_empty())
        {
            self.leave_mode(id);
        }
    }

    /// Modes have the size of their pane.
    pub fn fit_modes(&mut self, id: u32) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let (w, h) = pane.size();
        for mode in &mut pane.modes {
            if let Mode::Copy(copy) = mode {
                copy.fit(w, h);
            }
        }
    }

    /// Show the output of a command in a pane, after what is shown already.
    pub fn show_text(&mut self, id: u32, text: &str) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let (w, h) = pane.size();
        let there = matches!(pane.mode(), Some(Mode::Copy(copy)) if copy.view);
        if !there {
            pane.modes
                .push(Mode::Copy(Box::new(Copy::new_view(id, w, h))));
        }
        if let Some(Mode::Copy(copy)) = pane.modes.last_mut() {
            copy.add(text);
        }
        if there {
            self.redraw_pane(id);
        } else {
            self.mode_changed(id);
        }
    }

    /// A key that no table has, in a pane that shows a mode.
    pub fn mode_key(&mut self, client: u32, id: u32, key: Key, mouse: Option<Event>) {
        match self.panes.get(&id).and_then(Pane::mode) {
            Some(Mode::Choose(_)) => self.choose_key(client, id, key, mouse),
            Some(Mode::Clock) if mouse.is_none() => self.leave_mode(id),
            _ => {}
        }
    }
}
