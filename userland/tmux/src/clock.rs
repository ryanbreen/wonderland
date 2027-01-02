//! A large clock, and the numbers that `display-panes` shows.
use crate::{
    cell::{Colour, Glyph, Look},
    format::Context,
    mode::Mode,
    model::{now, Server},
    queue::Timer,
    terminal::Screen,
};
use std::time::Duration;

/// Large signs of five rows with five columns each, a bit for each column.
fn sign(c: char) -> [u8; 5] {
    match c {
        '0' => [31, 17, 17, 17, 31],
        '1' => [1, 1, 1, 1, 1],
        '2' => [31, 1, 31, 16, 31],
        '3' => [31, 1, 31, 1, 31],
        '4' => [17, 17, 31, 1, 1],
        '5' => [31, 16, 31, 1, 31],
        '6' => [31, 16, 31, 17, 31],
        '7' => [31, 1, 1, 1, 1],
        '8' => [31, 17, 31, 17, 31],
        '9' => [31, 17, 31, 1, 31],
        ':' => [0, 4, 0, 4, 0],
        'A' => [31, 17, 31, 17, 17],
        'P' => [31, 17, 31, 16, 16],
        'M' => [17, 27, 21, 17, 17],
        _ => [0; 5],
    }
}

/// Draw a text with large signs. Each column and row of a sign is given to `put`.
pub fn large(text: &str, mut put: impl FnMut(usize, usize)) {
    for (number, c) in text.chars().enumerate() {
        for (y, row) in sign(c).into_iter().enumerate() {
            for x in 0..5 {
                if row & 16 >> x != 0 {
                    put(number * 6 + x, y);
                }
            }
        }
    }
}

pub fn picture(server: &Server, context: &Context, (w, h): (usize, usize)) -> Screen {
    let mut screen = Screen::new(w, h);
    let place = context.target.into();
    let half = server.text(place, "clock-mode-style") == "12";
    let time = server.time(now(), if half { "%l:%M " } else { "%H:%M" });
    let time = if half {
        time.trim_start().to_owned() + &server.time(now(), "%p")
    } else {
        time
    };
    let colour = Colour::parse(server.text(place, "clock-mode-colour")).unwrap_or_default();
    let count = time.chars().count();
    if w < 6 * count || h < 6 {
        // There is only room for small signs.
        if w >= count && h > 0 {
            let look = Look {
                fg: colour,
                ..Look::default()
            };
            let glyphs: Vec<Glyph> = time.chars().map(|c| Glyph::new(c, look)).collect();
            screen.put(w / 2 - count / 2, h / 2, w, &glyphs);
        }
        return screen;
    }
    let (left, top) = (w / 2 - 3 * count, h / 2 - 3);
    let glyph = Glyph::space(Look {
        bg: colour,
        ..Look::default()
    });
    large(&time, |x, y| screen.put(left + x, top + y, w, &[glyph]));
    screen
}

impl Server {
    pub fn clock_mode(&mut self, id: u32) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        if matches!(pane.mode(), Some(Mode::Clock)) {
            return;
        }
        pane.modes.push(Mode::Clock);
        self.mode_changed(id);
        self.next_minute(id);
    }

    fn next_minute(&mut self, id: u32) {
        self.after(
            Duration::from_secs((60 - now().rem_euclid(60)) as u64),
            Timer::Clock(id),
        );
    }

    pub fn clock_tick(&mut self, id: u32) {
        if !self
            .panes
            .get(&id)
            .is_some_and(|pane| pane.modes.iter().any(|mode| matches!(mode, Mode::Clock)))
        {
            return;
        }
        self.redraw_pane(id);
        self.next_minute(id);
    }
}
