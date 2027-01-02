//! The mouse: a click gives a region the focus with `mousetrack`, and all goes on to the program that asked for it.
use crate::model::{Id, Over, Session};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// The number of xterm for the button, with those for a move, for the wheel, and for keys that are held.
    pub button: u8,
    pub x: usize,
    pub y: usize,
    pub released: bool,
}

pub enum Taken {
    Event(Event, usize),
    Part,
    Nothing,
}

/// Read a report of the mouse, in decimal numbers or in bytes, at the start of what a terminal sent.
pub fn take(bytes: &[u8]) -> Taken {
    if b"\x1b[<".starts_with(bytes) || b"\x1b[M".starts_with(bytes) {
        return Taken::Part;
    }
    if let Some(rest) = bytes.strip_prefix(b"\x1b[M") {
        let [button, x, y, ..] = *rest else {
            return Taken::Part;
        };
        let button = button.saturating_sub(32);
        let released = button & 3 == 3 && button & 96 == 0;
        return Taken::Event(
            Event {
                button,
                x: usize::from(x).saturating_sub(33),
                y: usize::from(y).saturating_sub(33),
                released,
            },
            6,
        );
    }
    let Some(rest) = bytes.strip_prefix(b"\x1b[<") else {
        return Taken::Nothing;
    };
    let Some(end) = rest
        .iter()
        .position(|byte| !matches!(byte, b'0'..=b'9' | b';'))
    else {
        return if rest.len() < 24 {
            Taken::Part
        } else {
            Taken::Nothing
        };
    };
    let numbers: Vec<usize> = rest[..end]
        .split(|&byte| byte == b';')
        .filter_map(|number| std::str::from_utf8(number).ok()?.parse().ok())
        .collect();
    match (&numbers[..], rest[end]) {
        (&[button, x, y], last @ (b'M' | b'm')) if button < 256 && x > 0 && y > 0 => Taken::Event(
            Event {
                button: button as u8,
                x: x - 1,
                y: y - 1,
                released: last == b'm',
            },
            4 + end,
        ),
        _ => Taken::Nothing,
    }
}

/// Buttons that are down. What they do belongs to the window in which the first of them went down, until the last one is up,
/// wherever the mouse is by then.
pub struct Press {
    /// None is for one that no program hears of.
    pub window: Option<Id>,
    region: u32,
    /// A bit for each button.
    buttons: u8,
    /// The last place in the window.
    at: (usize, usize),
}

/// The bit of a button. Some terminals do not say which one comes up, and a move can be without any.
fn bit(button: u8) -> u8 {
    if button & 0b1000_0011 == 3 {
        0
    } else {
        1 << (button & 3 | button >> 5 & 4)
    }
}

impl Session {
    pub fn mouse(&mut self, id: Id, event: Event) {
        self.pass_message(id);
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let (turns, moves, one) = (
            event.button & 64 != 0,
            event.button & 32 != 0,
            bit(event.button),
        );
        let is_down = !turns && !moves && !event.released;
        // The end of a press can get lost: the same button goes down again, or none is down any more.
        let is_over =
            |press: &mut Press| is_down && press.buttons & one != 0 || !turns && moves && one == 0;
        if display.pressed.take_if(is_over).is_some() {
            display.dirty = true;
        }
        if !turns {
            if let Some(press) = &mut display.pressed {
                if is_down {
                    press.buttons |= one;
                } else if !moves {
                    press.buttons &= if one == 0 { 0 } else { !one };
                }
                let is_held = press.buttons != 0;
                self.tell_owner(id, event);
                if is_held {
                    return;
                }
                if let Some(display) = self.displays.get_mut(&id) {
                    (display.pressed, display.dirty) = (None, true);
                }
                return self.choose_region(id, event);
            }
            if event.released {
                return self.choose_region(id, event);
            }
        }
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let (watches, clicks) = (display.mouse, is_down && event.button & 3 == 0);
        let focus = display.layout.focus;
        let region = display.region_mut();
        let place = event
            .x
            .checked_sub(region.x)
            .filter(|x| *x < region.w)
            .zip(event.y.checked_sub(region.y).filter(|y| *y < region.h));
        let window = region
            .window
            .filter(|_| place.is_some() && region.over.is_empty());
        let at = place.map_or((0, 0), |(x, y)| (x + region.left, y + region.top));
        if is_down {
            display.pressed = Some(Press {
                window,
                region: focus,
                buttons: one,
                at,
            });
        }
        let Some((x, y)) = place else { return };
        match display.region_mut().over.last_mut() {
            None => {
                if let Some(window) = window {
                    self.tell_program(id, window, event, at);
                }
            }
            Some(Over::Copy(copy)) if watches && clicks => {
                copy.point(x, y);
                self.copy_key(id, b' ');
            }
            Some(Over::Windows(list)) if clicks => {
                list.point(y);
                self.windows_key(id, b"\0");
            }
            Some(Over::Displays(list)) if clicks => {
                list.point(y);
                self.dirty(id);
            }
            Some(_) => {}
        }
    }

    /// The button that comes up chooses the region with `mousetrack`.
    fn choose_region(&mut self, id: Id, event: Event) {
        let Some(display) = self.displays.get_mut(&id).filter(|display| display.mouse) else {
            return;
        };
        let hit = display
            .layout
            .regions
            .iter()
            .find(|(_, region)| {
                // The caption belongs to its region.
                event.x >= region.x
                    && event.x < region.x + region.w
                    && event.y + 1 >= region.y
                    && event.y <= region.y + region.h
            })
            .map(|(&id, _)| id);
        if let Some(hit) = hit.filter(|&hit| hit != display.layout.focus) {
            display.layout.focus = hit;
            display.dirty = true;
            self.focus_changed(id);
        }
    }

    /// Tell the window of a press what follows, at the closest place in its region. One that is not shown any more hears of
    /// the last place.
    fn tell_owner(&mut self, id: Id, event: Event) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let Some((press, window)) = display
            .pressed
            .as_mut()
            .and_then(|press| press.window.map(|window| (press, window)))
        else {
            return;
        };
        if let Some(region) = display
            .layout
            .regions
            .get(&press.region)
            .filter(|region| region.window == Some(window) && region.has_room())
        {
            press.at = (
                event.x.clamp(region.x, region.x + region.w - 1) - region.x + region.left,
                event.y.clamp(region.y, region.y + region.h - 1) - region.y + region.top,
            );
        }
        let at = press.at;
        self.tell_program(id, window, event, at);
    }

    /// Tell the program in a window, if it wants to know.
    fn tell_program(&mut self, id: Id, window: Id, event: Event, (x, y): (usize, usize)) {
        let Some(user) = self.displays.get(&id).map(|display| display.user) else {
            return;
        };
        if !self.may_type(user, Some(window)) {
            return;
        }
        let Some(own) = self.windows.get_mut(&window) else {
            return;
        };
        own.vt.mouse(event.button, event.released, x, y);
        let replies: Vec<u8> = own.vt.replies.drain(..).collect();
        self.write_window(window, &replies);
    }

    pub fn dirty(&mut self, id: Id) {
        if let Some(display) = self.displays.get_mut(&id) {
            display.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports() {
        let event = |bytes: &[u8]| match take(bytes) {
            Taken::Event(event, length) => {
                Some((event.button, event.x, event.y, event.released, length))
            }
            _ => None,
        };
        assert_eq!(event(b"\x1b[<0;12;3Mx"), Some((0, 11, 2, false, 10)));
        assert_eq!(event(b"\x1b[<65;1;1m"), Some((65, 0, 0, true, 10)));
        assert_eq!(event(b"\x1b[M !\"x"), Some((0, 0, 1, false, 6)));
        assert_eq!(event(b"\x1b[M#!!"), Some((3, 0, 0, true, 6)));
        assert!(matches!(take(b"\x1b[<0;1"), Taken::Part));
        assert!(matches!(take(b"\x1b[<0;1A"), Taken::Nothing));
        assert!(matches!(take(b"\x1b[A"), Taken::Nothing));
    }
}
