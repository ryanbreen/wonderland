//! The terminal that screen gives its programs: the control sequences of screen(1), "VIRTUAL TERMINAL", and the
//! answers that programs get there. What is the same as in other terminals is in `lib.rs`.
use super::*;

/// Who is asked by secondary DA, and which version.
const SECONDARY: &str = "\x1b[>83;40901;0c";

impl TermEmu {
    /// The terminal of a window of screen. Its owner keeps the history, as with `new_pane`.
    pub fn new_screen_pane(cols: usize, rows: usize) -> Self {
        let mut own = Self::new_pane(cols, rows);
        if let Some(pane) = &mut own.pane { (pane.is_screen, pane.erases_plain, pane.alternate_allowed) = (true, true, false); }
        own
    }

    pub(super) fn is_screen(&self) -> bool { self.pane.as_ref().is_some_and(|pane| pane.is_screen) }

    /// Whether erased places get the background of the pen.
    pub fn erase_with_color(&mut self, with: bool) { if let Some(pane) = &mut self.pane { pane.erases_plain = !with; } }

    pub fn set_autowrap(&mut self, on: bool) { self.autowrap = on; }

    /// Text that the program wrote in no character set but Latin 1, or in UTF-8.
    pub fn set_title(&mut self, title: &str) { self.title = String::from(title); }

    pub(super) fn escape_screen(&mut self, byte: u8) -> bool {
        match byte {
            b'!' => {
                self.string.clear();
                self.string_too_long = false;
                self.parser = Parser::String(byte);
            }
            b'g' => self.notify(Notice::Flash),
            b'n' | b'o' => self.charsets.shifted = byte - b'n' + 2,
            // Memory Lock is not there, nor the single shifts.
            b'l' | b'm' | b'N' | b'O' => {}
            _ => return false,
        }
        true
    }

    /// Whether this sequence is not to be carried out as elsewhere, because it is done, or not known here.
    pub(super) fn control_screen(&mut self, last: u8, sequence: &ControlSequence) -> bool {
        let first = sequence.parameters[0];
        match (sequence.private, sequence.intermediate, last) {
            (0, 0, b'm') => self.select_screen_rendition(sequence.parameters()),
            (b'>', 0, b'c') if first == 0 => self.reply(SECONDARY),
            (b'?', 0, b'h' | b'l') => {
                let on = last == b'h';
                for &mode in sequence.parameters() {
                    match mode {
                        1 | 5 | 6 | 7 | 25 | 47 | 1000..=1003 | 1006 | 1047 | 1049 | 2004 => self.private_mode(mode, on),
                        3 => self.notify(Notice::Resize(if on { 132 } else { 80 }, self.rows)),
                        9 => self.mouse = if on { mode } else { 0 },
                        _ => {}
                    }
                }
            }
            (0, b' ', b'q') => return false,
            (0, 0, b'x') => self.reply("\x1b[2;1;1;112;112;1;0x"),
            (0, 0, b'n') => return !matches!(first, 5 | 6),
            (0, 0, b'p') if matches!(first, 6 | 7) => self.cursor_visible = first == 7,
            (0, 0, b'^') => self.scroll_region(self.scroll_top, self.scroll_bottom, sequence.count(0), true),
            (0, 0, b'J') if first > 2 => {}
            (0, 0, b't') => match sequence.parameters() {
                [8, rows, cols] => self.notify(Notice::Resize(usize::from(*cols), usize::from(*rows))),
                [11] => self.reply("\x1b[1t"),
                [21] => {
                    let title = self.title.clone();
                    self.reply(&format!("\x1b]l{title}\x1b\\"));
                }
                _ => {}
            },
            // REP is not there.
            (0, 0, b'b') => {}
            (0, 0, _) => return false,
            _ => {}
        }
        true
    }

    /// SGR. Italics are the standout mode here, and only the 256 colors are known: a color of three parts is no
    /// color, and each of its numbers is taken for itself.
    fn select_screen_rendition(&mut self, parameters: &[u16]) {
        let mut at = 0;
        while at < parameters.len() {
            let code = parameters[at];
            at += 1;
            match code {
                0 => self.pen = Pen::PLAIN,
                1 => self.pen.bold = true,
                2 => self.pen.faint = true,
                3 => self.pen.flags |= ITALIC,
                23 => self.pen.flags &= !ITALIC,
                4 | 24 => (self.pen.underline, self.pen.line) = (code == 4, u8::from(code == 4)),
                5 | 6 => self.pen.flags |= BLINK,
                25 => self.pen.flags &= !BLINK,
                7 | 27 => self.pen.inverse = code == 7,
                22 => (self.pen.bold, self.pen.faint) = (false, false),
                38 | 48 => if let [5, index, ..] = parameters[at..] {
                    at += 2;
                    let Ok(index) = u8::try_from(index) else { continue };
                    // The first sixteen are the ones that have codes of their own.
                    let ink = if index < 16 { Ink::Basic(index) } else { Ink::Indexed(index) };
                    if code == 38 { self.pen.fg = ink; } else { self.pen.bg = ink; }
                },
                39 => self.pen.fg = Ink::Default,
                49 => self.pen.bg = Ink::Default,
                30..=37 => self.pen.fg = Ink::Basic((code - 30) as u8),
                40..=47 => self.pen.bg = Ink::Basic((code - 40) as u8),
                90..=97 => self.pen.fg = Ink::Basic((code - 90 + 8) as u8),
                100..=107 => self.pen.bg = Ink::Basic((code - 100 + 8) as u8),
                _ => {}
            }
        }
    }

    pub(super) fn end_screen_string(&mut self, first: u8, string: &[u8], end: &str) {
        match (first, string) {
            (b'k', name) => self.notify(Notice::Name(name.to_vec())),
            (b'_', title) | (b']', [b'0'..=b'2', b';', title @ ..]) => self.notify(Notice::Title(title.to_vec())),
            (b'^', text) => self.notify(Notice::Message(text.to_vec())),
            (b'!', text) => self.notify(Notice::Global(text.to_vec())),
            (b'P', outside) => self.notify(Notice::Outside(outside.to_vec())),
            (b']', [b'8', b'3', b';', command @ ..]) => self.notify(Notice::Command(command.to_vec())),
            // The background outside, which programs ask for.
            (b']', [b'1', b'1', b';', ..]) => self.notify(Notice::Outside([b"\x1b]", string, end.as_bytes()].concat())),
            _ => {}
        }
    }
}
