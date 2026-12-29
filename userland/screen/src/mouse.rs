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

pub enum Taken { Event(Event, usize), Part, Nothing }

/// Read a report of the mouse, in decimal numbers or in bytes, at the start of what a terminal sent.
pub fn take(bytes: &[u8]) -> Taken {
    if b"\x1b[<".starts_with(bytes) || b"\x1b[M".starts_with(bytes) { return Taken::Part; }
    if let Some(rest) = bytes.strip_prefix(b"\x1b[M") {
        let [button, x, y, ..] = *rest else { return Taken::Part };
        let button = button.saturating_sub(32);
        let released = button & 3 == 3 && button & 96 == 0;
        return Taken::Event(Event { button, x: usize::from(x).saturating_sub(33), y: usize::from(y).saturating_sub(33), released }, 6);
    }
    let Some(rest) = bytes.strip_prefix(b"\x1b[<") else { return Taken::Nothing };
    let Some(end) = rest.iter().position(|byte| !matches!(byte, b'0'..=b'9' | b';')) else { return if rest.len() < 24 { Taken::Part } else { Taken::Nothing } };
    let numbers: Vec<usize> = rest[..end].split(|&byte| byte == b';').filter_map(|number| std::str::from_utf8(number).ok()?.parse().ok()).collect();
    match (&numbers[..], rest[end]) {
        (&[button, x, y], last @ (b'M' | b'm')) if button < 256 && x > 0 && y > 0 => Taken::Event(Event { button: button as u8, x: x - 1, y: y - 1, released: last == b'm' }, 4 + end),
        _ => Taken::Nothing,
    }
}

/// Whether a button goes down, and not the wheel or a move.
fn clicks_down(event: &Event) -> bool { event.button & 0b110_0000 == 0 && !event.released }

impl Session {
    pub fn mouse(&mut self, id: Id, event: Event) {
        self.pass_message(id);
        let Some(display) = self.displays.get_mut(&id) else { return };
        let clicks = event.button & 0b110_0011 == 0 && !event.released;
        let was_pressed = event.released && std::mem::take(&mut display.pressed);
        // A program that knows of a button that went down hears that it came up, wherever that is.
        if was_pressed { self.release(id, event); }
        let Some(display) = self.displays.get_mut(&id) else { return };
        // The button that comes up chooses the region.
        if display.mouse && event.released {
            let hit = display.layout.regions.iter().find(|(_, region)| {
                // The caption belongs to its region.
                event.x >= region.x && event.x < region.x + region.w && event.y + 1 >= region.y && event.y <= region.y + region.h
            }).map(|(&id, _)| id);
            if let Some(hit) = hit.filter(|&hit| hit != display.layout.focus) {
                display.layout.focus = hit;
                display.dirty = true;
                return self.focus_changed(id);
            }
        }
        if was_pressed { return; }
        let watches = display.mouse;
        display.pressed = clicks_down(&event) && display.region().over.is_empty();
        let region = display.region_mut();
        let (Some(x), Some(y)) = (event.x.checked_sub(region.x).filter(|x| *x < region.w), event.y.checked_sub(region.y).filter(|y| *y < region.h)) else { display.pressed = false; return };
        match region.over.last_mut() {
            None => self.tell_program(id, event, (x, y)),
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

    /// The end of a click or a drag that began in the region with the focus, at the place in it that is closest.
    fn release(&mut self, id: Id, event: Event) {
        let Some(region) = self.displays.get(&id).map(|display| display.region()).filter(|region| region.has_room() && region.over.is_empty()) else { return };
        let at = (event.x.clamp(region.x, region.x + region.w - 1) - region.x, event.y.clamp(region.y, region.y + region.h - 1) - region.y);
        self.tell_program(id, event, at);
    }

    /// Tell the program in the region with the focus, if it wants to know.
    fn tell_program(&mut self, id: Id, event: Event, (x, y): (usize, usize)) {
        let Some(display) = self.displays.get(&id) else { return };
        let (user, region) = (display.user, display.region());
        let (window, left, top) = (region.window, region.left, region.top);
        if !self.may_type(user, window) { return; }
        let Some(window) = self.window_mut(window) else { return };
        window.vt.mouse(event.button, event.released, x + left, y + top);
        let replies: Vec<u8> = window.vt.replies.drain(..).collect();
        let window = window.id;
        self.write_window(window, &replies);
    }

    pub fn dirty(&mut self, id: Id) { if let Some(display) = self.displays.get_mut(&id) { display.dirty = true; } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports() {
        let event = |bytes: &[u8]| match take(bytes) { Taken::Event(event, length) => Some((event.button, event.x, event.y, event.released, length)), _ => None };
        assert_eq!(event(b"\x1b[<0;12;3Mx"), Some((0, 11, 2, false, 10)));
        assert_eq!(event(b"\x1b[<65;1;1m"), Some((65, 0, 0, true, 10)));
        assert_eq!(event(b"\x1b[M !\"x"), Some((0, 0, 1, false, 6)));
        assert_eq!(event(b"\x1b[M#!!"), Some((3, 0, 0, true, 6)));
        assert!(matches!(take(b"\x1b[<0;1"), Taken::Part));
        assert!(matches!(take(b"\x1b[<0;1A") , Taken::Nothing));
        assert!(matches!(take(b"\x1b[A"), Taken::Nothing));
    }
}
