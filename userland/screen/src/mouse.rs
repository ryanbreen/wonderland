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

impl Session {
    pub fn mouse(&mut self, id: Id, event: Event) {
        self.pass_message(id);
        let Some(display) = self.displays.get_mut(&id) else { return };
        let clicks = event.button & 0b110_0011 == 0 && !event.released;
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
        let watches = display.mouse;
        let region = display.region_mut();
        let (Some(x), Some(y)) = (event.x.checked_sub(region.x).filter(|x| *x < region.w), event.y.checked_sub(region.y).filter(|y| *y < region.h)) else { return };
        let (left, top) = (region.left, region.top);
        match region.over.last_mut() {
            None => {
                let window = region.window;
                let Some(user) = self.displays.get(&id).map(|display| display.user) else { return };
                if !self.may_type(user, window) { return; }
                let Some(window) = self.window_mut(window) else { return };
                window.vt.mouse(event.button, event.released, x + left, y + top);
                let replies: Vec<u8> = window.vt.replies.drain(..).collect();
                let window = window.id;
                self.write_window(window, &replies);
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
