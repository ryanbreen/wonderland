//! One row of the screen: cells with a look, up to the width of the window.
use bu_bytes::Charset;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct Look {
    pub bold: bool,
    pub reverse: bool,
    pub color: Option<u8>,
}

pub(super) struct Line {
    out: Vec<u8>,
    used: usize,
    limit: usize,
    now: Look,
}
impl Line {
    pub fn new(limit: usize) -> Self {
        Self {
            out: Vec::new(),
            used: 0,
            limit,
            now: Look::default(),
        }
    }
    pub fn used(&self) -> usize {
        self.used
    }
    /// SGR of console_codes(4), whose colors after the first 8 are those of xterm.
    fn turn(&mut self, look: Look) {
        if look == self.now {
            return;
        }
        self.now = look;
        if look == Look::default() {
            self.out.extend(b"\x1b[m");
            return;
        }
        self.out.extend(b"\x1b[0");
        if look.bold {
            self.out.extend(b";1");
        }
        if look.reverse {
            self.out.extend(b";7");
        }
        match look.color {
            Some(n @ 0..=7) => self.out.extend(format!(";3{n}").bytes()),
            Some(n @ 8..=15) => self.out.extend(format!(";9{}", n - 8).bytes()),
            Some(n) => self.out.extend(format!(";38;5;{n}").bytes()),
            None => (),
        }
        self.out.push(b'm');
    }
    pub fn put(&mut self, look: Look, raw: impl AsRef<[u8]>) -> &mut Self {
        let (bytes, n) = cells(raw.as_ref(), self.limit - self.used);
        if n > 0 {
            self.turn(look);
            self.out.extend(bytes);
            self.used += n;
        }
        self
    }
    pub fn space(&mut self, look: Look, n: usize) -> &mut Self {
        self.put(look, " ".repeat(n))
    }
    /// The look to the end of the row.
    pub fn fill(&mut self, look: Look) -> &mut Self {
        self.space(look, self.limit - self.used)
    }
    pub fn done(&mut self) -> Vec<u8> {
        self.turn(Look::default());
        std::mem::take(&mut self.out)
    }
}

/// `row` with another look wherever it has the text.
pub(super) fn mark(row: &[u8], text: &[u8], look: Look) -> Vec<u8> {
    // The characters, and the SGR before each.
    let mut plain = Vec::new();
    let mut turns = vec![Vec::new()];
    let mut parts = row.split(|&b| b == 27);
    for &b in parts.next().unwrap_or_default() {
        plain.push(b);
        turns.push(Vec::new());
    }
    for part in parts {
        let end = part.iter().position(|&b| b == b'm').map_or(0, |i| i + 1);
        let last = turns.len() - 1;
        turns[last] = [b"\x1b", &part[..end]].concat();
        for &b in &part[end..] {
            plain.push(b);
            turns.push(Vec::new());
        }
    }
    let mut out = Vec::new();
    let mut now = b"\x1b[m".to_vec();
    let mut end = None;
    for (i, turn) in turns.into_iter().enumerate() {
        let turned = !turn.is_empty();
        if turned {
            now = turn;
        }
        let ended = end == Some(i);
        if ended {
            end = None;
        }
        if end.is_none() {
            if !text.is_empty() && plain[i..].starts_with(text) {
                end = Some(i + text.len());
                let bold = look.bold || now.windows(2).any(|s| s == b";1");
                let mut line = Line::new(0);
                line.turn(Look { bold, ..look });
                out.append(&mut line.out);
            } else if turned || ended {
                out.extend(&now);
            }
        }
        out.extend(plain.get(i));
    }
    out
}

/// The part of `raw` that fits, with marks for what the terminal cannot show, and its width.
pub(super) fn cells(raw: &[u8], limit: usize) -> (Vec<u8>, usize) {
    cells_in(raw, limit, Charset::of_locale())
}
pub(super) fn cells_in(raw: &[u8], limit: usize, charset: Charset) -> (Vec<u8>, usize) {
    // Most text is plain, and its width is its length.
    if raw.iter().all(|b| (32..127).contains(b)) {
        let n = raw.len().min(limit);
        return (raw[..n].to_vec(), n);
    }
    let mut out = Vec::new();
    let mut width = 0;
    for (at, unit) in charset.unit_indices(raw) {
        let own = &raw[at..at + unit.width()];
        let wide = |c| usize::try_from(bu_locale::wcwidth(c)).ok();
        let shown = unit.scalar().filter(|&c| c != '\0').and_then(wide);
        // A character that is not shown has a mark for each of its bytes.
        let n = shown.unwrap_or(own.len());
        if width + n > limit {
            break;
        }
        match shown {
            Some(_) => out.extend_from_slice(own),
            None if charset == Charset::Bytes && own[0].is_ascii_control() => out.push(b'.'),
            None => out.resize(out.len() + n, b'?'),
        }
        width += n;
    }
    (out, width)
}
/// As much as fits, ending in `+` if that is not all.
pub(super) fn truncated(raw: &[u8], limit: usize) -> (Vec<u8>, usize) {
    let (bytes, n) = cells(raw, limit);
    if bytes.len() >= raw.len() || limit == 0 {
        return (bytes, n);
    }
    let (mut bytes, n) = cells(raw, limit - 1);
    bytes.push(b'+');
    (bytes, n + 1)
}
