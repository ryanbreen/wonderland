//! The screen: title bar, text, status line, help lines, and minibar.
//! Where each part goes is from the screens of the pinned nano 8.4.
use super::*;
use editor::Editor;
use options::Part;
use view::{glyph, width, Lay, Row, Style};

/// The rows and columns of the parts of the screen, from 0.
#[derive(Clone, Copy, Debug)]
pub(super) struct Geometry {
    pub title: bool,
    /// The first row of the text, and how many there are.
    pub first: usize,
    pub height: usize,
    /// The status line, which can lie over the last row of the text.
    pub status: usize,
    pub help: bool,
    /// Columns for line numbers, for the text, and for the scroller.
    pub margin: usize,
    pub width: usize,
    pub scroller: bool,
}
pub(super) fn view_geometry(e: &Editor, (rows, cols): (usize, usize)) -> Geometry {
    let o = &e.o;
    let page = e.viewer.is_some() || e.browser.is_some();
    let bars = !o.zero || page;
    let help = rows >= 5 && (!o.hide || e.viewer.is_some() || e.linting());
    let title = rows > 2 && (page || !o.zero && !o.minibar);
    let empty = title && o.empty && rows > 3;
    let below = if help { 2 } else { 0 };
    let status = rows - below - 1;
    let first = usize::from(title) + usize::from(empty);
    let bottom = if bars && rows > 1 { status } else { status + 1 };
    let margin = if o.numbers && !page {
        let lines = e.shown().data.iter().filter(|&&c| c == 10).count() + 1;
        let wide = lines.to_string().len().max(2) + 1;
        // Too narrow a window has no numbers.
        if wide < cols {
            wide
        } else {
            0
        }
    } else {
        0
    };
    let scroller = o.indicator && !page && cols > margin + 1;
    Geometry {
        title,
        first,
        height: bottom.saturating_sub(first).max(1),
        status,
        help,
        margin,
        width: cols - margin - usize::from(scroller),
        scroller,
    }
}
/// The state flags of the title bar and the minibar, each in its own place.
fn flags(e: &Editor) -> String {
    let b = e.shown();
    // The marked text of a replacement, which gets its mark back at the end.
    let replacing = matches!(&e.ask, Some(editor::Ask::Each(_, sweep)) if sweep.mark.is_some());
    [
        (e.o.indent, 'I'),
        (b.mark.is_some() || replacing, 'M'),
        (e.o.hard_wrap, 'L'),
        (e.recording, 'R'),
        (e.o.wrap, 'S'),
    ]
    .map(|(on, c)| if on { c } else { ' ' })
    .iter()
    .collect()
}
fn title(e: &Editor, cols: usize) -> Row {
    let o = &e.o;
    let mut row = Row::default();
    let bar = o.style(Part::Title);
    row.paint(0..cols, bar);
    if let Some(b) = e.browser.as_ref().filter(|_| e.viewer.is_none()) {
        let name = view::tail(b.dir.as_os_str().as_bytes(), cols.saturating_sub(7));
        let end = if name.ends_with(b"/") { &b""[..] } else { b"/" };
        let text = [b"DIR: ", &name[..], end].concat();
        row.put(
            cols.saturating_sub(width(&text)).div_ceil(2),
            &text,
            cols,
            bar,
        );
        return row;
    }
    if e.viewer.is_some() {
        let text = b"Main nano help text";
        row.put(cols.saturating_sub(text.len()).div_ceil(2), text, cols, bar);
        return row;
    }
    if e.linting() {
        let name = e.shown().path.as_os_str().as_bytes();
        let text = [b"Linting -- ", name].concat();
        let at = cols.saturating_sub(width(&text)).div_ceil(2);
        row.put(at, &text, cols, bar);
        return row;
    }
    let b = e.shown();
    // The reference's own name takes 12 columns, whatever ours does.
    let (left, label) = if e.several {
        let left = format!("[{}/{}]", e.at + 1, e.bufs.len());
        (left.len(), left)
    } else {
        (12, format!("nano {}", o.version))
    };
    let mut name = if b.path.as_os_str().is_empty() {
        b"New Buffer".to_vec()
    } else {
        b.path.as_os_str().as_bytes().to_vec()
    };
    let dirty = b.dirty();
    let flags = flags(e);
    let (state, mut wide) = if o.view {
        ("View", 4)
    } else if o.flags {
        if dirty {
            name.extend(b" *")
        }
        (&flags[..], 5)
    } else if dirty {
        ("Modified", 8)
    } else if o.restricted {
        ("Restricted", 10)
    } else {
        ("", 8)
    };
    // A clean file keeps the columns that " *" would take.
    let star = if o.flags && !o.view && !dirty { 2 } else { 0 };
    let need = width(&name) + star + wide + 5;
    let (mut edge, mut at) = (2, 0);
    if need + left < cols {
        row.put(2, label.as_bytes(), cols, bar);
        at = 3 + left + (cols - need - left - 1) / 2
    } else if need <= cols {
        at = 2 + (cols - need) / 2
    } else {
        // Too narrow for the blanks at the ends, and then for the whole name.
        edge = 0;
        if state.is_empty() {
            wide = 0
        }
        let room = cols.saturating_sub(wide + usize::from(wide > 0));
        if width(&name) > room {
            name = if room < 4 {
                vec![]
            } else {
                view::tail(&name, room)
            }
        } else if wide == 0 {
            at = (cols - width(&name)) / 2
        }
    }
    row.put(at, &name, cols, bar);
    row.put(
        cols.saturating_sub(wide + edge),
        state.as_bytes(),
        cols,
        bar,
    );
    row
}
/// The bar at the bottom that stands in for the title bar.
fn minibar(e: &Editor, cols: usize) -> Row {
    let o = &e.o;
    let bar = o.style(Part::Mini);
    let b = e.shown();
    let mut row = Row::default();
    row.paint(0..cols, bar);
    let mut name = if b.path.as_os_str().is_empty() {
        b"(nameless)".to_vec()
    } else {
        b.path.as_os_str().as_bytes().to_vec()
    };
    let edge = if width(&name) + 18 < cols { 2 } else { 0 };
    if width(&name) + 2 > cols {
        name = view::tail(&name, cols - 2)
    }
    let right = cols - edge;
    let mut end = row.put(edge, &name, cols, bar);
    end = row.put(end, if b.dirty() { b" *" } else { b"  " }, cols, bar);
    let lay = Lay::new(&b.data, o, 1);
    let line = lay.line_of(b.pos);
    let extra = if e.fresh {
        let n = buffer::lines(&b.data);
        format!(
            " ({n} line{}{})",
            if n == 1 { "" } else { "s" },
            match b.format {
                buffer::Format::Unix => "",
                buffer::Format::Dos => ", DOS",
                buffer::Format::Mac => ", Mac",
            }
        )
    } else if e.bufs.len() > 1 {
        format!(" [{}/{}]", e.at + 1, e.bufs.len())
    } else {
        String::new()
    };
    if end + extra.len() < cols.saturating_sub(6) {
        end = row.put(end, extra.as_bytes(), cols, bar);
    }
    // Each part goes when it would touch the name.
    let mut put = |at: Option<usize>, text: &str| {
        if let Some(at) = at.filter(|&at| at > end + 1) {
            row.put(at, text.as_bytes(), cols, bar);
        }
    };
    let part = format!("{}%", 100 * (line + 1) / lay.lines());
    put(right.checked_sub(part.len()), &part);
    if o.flags {
        put(right.checked_sub(11), &flags(e))
    }
    if o.constant {
        let code = match b.data[b.pos..].units().next() {
            None => "  ----".into(),
            Some(u) => match u.scalar() {
                Some(c) => format!("U+{:04X}", c as u32),
                None => format!("  0x{:02X}", b.data[b.pos]),
            },
        };
        put(right.checked_sub(21), &code);
        let place = format!("{},{}", line + 1, lay.col(line, b.pos) + 1);
        put(right.checked_sub(25 + place.len()), &place);
    }
    row
}
/// A message in brackets, centered.
fn message(text: &[u8], cols: usize, style: Style) -> Row {
    let mut row = Row::default();
    let mut shown = Row::default();
    let wide = shown.put(0, text, usize::MAX, style);
    if wide + 4 > cols {
        row.put(cols.saturating_sub(wide) / 2, text, cols, style);
    } else {
        let at = (cols - wide - 4) / 2;
        let all = [b"[ ", text, b" ]"].concat();
        row.put(at, &all, cols, style);
    }
    row
}
fn prompt(e: &Editor, cols: usize) -> (Row, usize) {
    let mut row = Row::default();
    let style = e.o.style(Part::Prompt);
    row.paint(0..cols, style);
    let label = e.label();
    let mut start = row.put(0, &label, cols, style);
    let choice = e.ask.as_ref().is_some_and(|a| e.menu_is_choice(a));
    if choice {
        let gap = usize::from(!matches!(
            e.ask,
            Some(
                editor::Ask::Each(..)
                    | editor::Ask::Locked(_)
                    | editor::Ask::SaveToLint
                    | editor::Ask::OpenToLint(_)
            )
        ));
        return (row, (start + gap).min(cols - 1));
    }
    if start + 3 > cols && cols > 5 {
        // A few columns stay for the answer.
        row = Row::default();
        row.paint(0..cols, style);
        let end = row.put(0, &label, cols - 5, style);
        row.glyph(end, b":", 1, style);
        start = cols - 3
    }
    // A long answer shows the part with the cursor, between marks that say that there is more.
    let room = cols.saturating_sub(start + 2).max(1);
    let width = |text: &[u8]| {
        text.unit_indices().fold(0, |x, (i, u)| match text[i] {
            9 => x + e.o.tab - x % e.o.tab,
            _ => x + glyph(&text[i..i + u.width()]).1,
        })
    };
    let x = width(&e.prompt[..e.caret]);
    let skip = x.saturating_sub(1) / room * room;
    let (mut col, mut seen) = (start, 0);
    let more = width(&e.prompt) > skip + cols - start.min(cols);
    for (i, u) in e.prompt.unit_indices() {
        let (mut text, mut w) = glyph(&e.prompt[i..i + u.width()]);
        if e.prompt[i] == 9 {
            // A pasted tab goes to the next column of a tab in the answer.
            w = e.o.tab - seen % e.o.tab;
            text = vec![b' '; w]
        }
        if e.o.show_blanks && matches!(e.prompt[i], 9 | 32) {
            let [tab, space] = blank_marks(&e.o);
            let mark = if e.prompt[i] == 9 { tab } else { space };
            text.splice(..1, mark.into_bytes());
        }
        if seen >= skip {
            if col + w >= cols && more {
                row.glyph(cols - 1, b">", 1, style);
                break;
            }
            row.glyph(col, &text, w, style);
            col += w
        }
        seen += w
    }
    if skip > 0 && start > 0 && start <= cols {
        row.glyph(start - 1, b"<", 1, style)
    }
    (row, (start + x - skip).min(cols - 1))
}
/// What M-P shows in place of a tab and of a space.
fn blank_marks(o: &Config) -> [String; 2] {
    o.whitespace.clone().unwrap_or(["»".into(), "·".into()])
}
/// Scroll the buffer so that the cursor is in the window, as it was asked.
fn place(b: &mut Buffer, o: &Config, geo: &Geometry) {
    let lay = Lay::new(&b.data, o, geo.width);
    let mut top = b.top;
    if top.0 >= lay.lines() {
        top = (lay.lines() - 1, 0)
    }
    top.1 = top.1.min(lay.chunks(top.0).len() - 1);
    let cur = lay.spot(b.pos);
    let h = geo.height;
    let up = |n: usize| lay.step(cur, -(n as isize)).0;
    let below = cur > lay.step(top, h as isize - 1).0;
    let away = cur < top || below;
    b.top = match b.aim {
        Aim::Center => up(h / 2),
        Aim::Start => {
            let end = lay.spot(b.data.len());
            up(h / 2).min(lay.step(end, 1 - h as isize).0)
        }
        Aim::Reveal if away => up(h / 2),
        Aim::Top => cur,
        Aim::Bottom => up(h - 1),
        Aim::Flow if away && o.jumpy => up(h / 2),
        _ if cur < top => cur,
        _ if below => up(h - 1),
        _ => top,
    };
    b.aim = Aim::Flow;
}
/// The first column to show of the line with the cursor.
fn scrolled(x: usize, w: usize) -> usize {
    if x + 2 < w {
        0
    } else if w > 8 {
        x - 6 - (x - 6) % (w - 8)
    } else {
        x.saturating_sub(w / 2)
    }
}
/// The first column to show of a line: only the cursor's line is scrolled.
pub(super) fn first_column(lay: &Lay, o: &Config, width: usize, pos: usize, line: usize) -> usize {
    if o.wrap || lay.line_of(pos) != line {
        0
    } else {
        scrolled(lay.col(line, pos), width)
    }
}
fn text(e: &Editor, geo: &Geometry, rows: &mut [Row], cols: usize) -> (usize, usize) {
    let (o, b) = (&e.o, e.shown());
    let lay = Lay::new(&b.data, o, geo.width);
    let cur = lay.spot(b.pos);
    let x = lay.col(cur.0, b.pos);
    let from = first_column(&lay, o, geo.width, b.pos, cur.0);
    let last = lay.step(b.top, geo.height as isize).0 .0;
    let spans = match b.syntax.filter(|_| !o.plain && e.viewer.is_none()) {
        Some(i) => syntax::paint(&o.syntaxes[i], b.top.0..last + 1, &lay),
        None => vec![],
    };
    let region = b.region();
    let marks = blank_marks(o);
    let mut cursor = (geo.first, geo.margin);
    let mut spot = Some(b.top);
    for (y, row) in rows[geo.first..geo.first + geo.height]
        .iter_mut()
        .enumerate()
    {
        let Some((line, chunk)) = spot else { break };
        let (next, short) = lay.step((line, chunk), 1);
        spot = (short == 0).then_some(next);
        let range = lay.range(line);
        if geo.margin > 0 {
            let digits = geo.margin - 1;
            let text = if chunk == 0 {
                format!("{:>digits$}", line + 1)
            } else {
                " ".repeat(digits)
            };
            row.put(0, text.as_bytes(), digits, o.style(Part::Number));
            if chunk == 0 && b.anchors.binary_search(&range.start).is_ok() {
                row.put(digits, "⬥".as_bytes(), geo.margin, Style::PLAIN);
            }
        }
        let chunks = lay.chunks(line);
        let start = if o.wrap {
            chunks[chunk]
        } else if line == cur.0 {
            from
        } else {
            0
        };
        let stop = chunks.get(chunk + 1).copied().unwrap_or(start + geo.width);
        let mut over = false;
        // A wide character in the first two columns, and one in the last two.
        let mut halves = [None, None];
        let mut marked = 0..0;
        for (bytes, col, w) in lay.pieces(line) {
            if col >= stop {
                over = true;
                break;
            }
            if col + w <= start && (w > 0 || col < start) {
                continue;
            }
            over = col + w > start + geo.width;
            let at = range.start + bytes.start;
            let mut style = Style::PLAIN;
            for (r, s) in &spans {
                if r.contains(&at) {
                    style = *s
                }
            }
            if region.as_ref().is_some_and(|r| r.contains(&at)) {
                style = o.style(Part::Selected);
                if marked.is_empty() {
                    marked = col..col
                }
                marked.end = col + w
            }
            if b.mark.is_none() && e.spot.as_ref().is_some_and(|r| r.contains(&at)) {
                style = match o.color(Part::Spotlight) {
                    Some(style) => style,
                    None if o.bold => Style::BOLD,
                    None => Style::colors(0, spotlight()),
                }
            }
            let unit = &b.data[at..range.start + bytes.end];
            let (from, to) = (col.max(start), (col + w).min(stop));
            let here = geo.margin + from - start;
            if unit == b"\t" || o.show_blanks && unit == b" " {
                for i in 0..to - from {
                    let first = o.show_blanks && from + i == col;
                    let mark = marks[usize::from(unit == b" ")].as_bytes();
                    row.glyph(here + i, if first { mark } else { b" " }, 1, style)
                }
            } else if to - from < w {
                // Half of a wide character shows as a blank.
                row.put(here, &b" ".repeat(to - from), cols, style);
            } else {
                row.glyph(here, &glyph(unit).0, w, style);
                if w == 2 && from == start {
                    halves[0] = Some(style)
                }
                if w == 2 && to == start + geo.width {
                    halves[1] = Some(style)
                }
            }
        }
        if !o.wrap {
            // The mark covers half of it, and a bracket stands for the other half.
            if start > 0 {
                if let Some(style) = halves[0] {
                    row.glyph(geo.margin + 1, b"]", 1, style)
                }
                row.glyph(geo.margin, b"<", 1, o.bar_style())
            }
            if over {
                if let Some(style) = halves[1] {
                    row.glyph(geo.margin + geo.width - 2, b"[", 1, style)
                }
                row.glyph(geo.margin + geo.width - 1, b">", 1, o.bar_style())
            }
        }
        let guide = o.guide.wrapping_sub(1).wrapping_sub(start);
        // The stripe goes behind marked text.
        if o.guide > start && guide < geo.width && !marked.contains(&(start + guide)) {
            let col = geo.margin + guide;
            match o.color(Part::Stripe) {
                Some(style) => row.paint(col..col + 1, style),
                None => row.reverse(col),
            }
        }
        if (line, chunk) == cur {
            cursor = (geo.first + y, geo.margin + x - start)
        }
    }
    if geo.scroller {
        let total = lay.lines();
        let low = b.top.0 * geo.height / total;
        let high = low + geo.height * geo.height / total;
        let own = o.color(Part::Scroller);
        let turned = own.map(|style| Style {
            reverse: true,
            ..style
        });
        for y in 0..geo.height {
            let style = if (low..=high).contains(&y) {
                turned.unwrap_or(o.bar_style())
            } else {
                own.unwrap_or(Style::PLAIN)
            };
            rows[geo.first + y].put(cols - 1, b" ", cols, style);
        }
    }
    (cursor.0, cursor.1.min(cols - 1))
}
/// Light yellow, or yellow on a terminal of eight colors.
fn spotlight() -> u8 {
    syntax::color(b",lightyellow")
        .and_then(|s| s.bg)
        .unwrap_or(3)
}
fn browser(
    b: &editor::Browser,
    geo: &Geometry,
    rows: &mut [Row],
    cols: usize,
    o: &Config,
) -> (usize, usize) {
    let (wide, across) = Editor::browser_columns(b, cols);
    let page = across * geo.height;
    let top = b.at / page * page;
    let mut cursor = (geo.first, 0);
    for (i, entry) in b.entries.iter().enumerate().skip(top).take(page) {
        let (y, x) = ((i - top) / across, (i - top) % across * (wide + 2));
        let style = if i == b.at {
            cursor = (geo.first + y, x);
            o.style(Part::Selected)
        } else {
            Style::PLAIN
        };
        let row = &mut rows[geo.first + y];
        let end = (x + wide).min(cols);
        let note = entry.note.len();
        let name = view::tail(&entry.name, (end - x).saturating_sub(note + 1));
        row.paint(x..end, style);
        row.put(x, &name, end, style);
        row.put(end - note.min(end - x), entry.note.as_bytes(), end, style);
    }
    cursor
}
/// The names that Tab found, in columns above the question.
fn names(names: &[Vec<u8>], geo: &Geometry, rows: &mut [Row], cols: usize) {
    let height = geo.status - geo.first;
    for row in &mut rows[geo.first..geo.first + height] {
        *row = Row::default()
    }
    let widest = names.iter().map(|n| width(n)).max().unwrap_or(0);
    let wide = (widest + 2).min(cols);
    let across = ((cols + 2) / wide).max(1);
    let down = names.len().div_ceil(across);
    let first = geo.first + height.saturating_sub(down + 1);
    for (i, name) in names.iter().take(across * height).enumerate() {
        let start = i % across * wide;
        let more = i + 1 == across * height && names.len() > i + 1;
        let text = if more { b"(more)" } else { &name[..] };
        rows[first + i / across].put(start, text, cols, Style::PLAIN);
    }
}
/// The rows of the screen, and the place of the cursor from 0.
pub(super) fn draw(e: &mut Editor, size: (usize, usize)) -> (Vec<Vec<u8>>, (usize, usize)) {
    e.size = size;
    let (rows, cols) = size;
    let geo = view_geometry(e, size);
    let mut screen: Vec<Row> = (0..rows).map(|_| Row::default()).collect();
    if matches!(e.ask, Some(editor::Ask::Locked(_))) {
        // No text is open yet.
        let (row, col) = prompt(e, cols);
        screen[geo.status] = row;
        if geo.help {
            for (i, row) in menus::help_rows(e.menu(), &e.o, cols)
                .into_iter()
                .enumerate()
            {
                screen[rows - 2 + i] = row
            }
        }
        return (screen.iter().map(Row::render).collect(), (geo.status, col));
    }
    let o = e.o.clone();
    place(e.buf(), &o, &geo);
    if geo.title {
        screen[0] = title(e, cols);
    }
    let mut cursor = match e.browser.as_ref().filter(|_| e.viewer.is_none()) {
        Some(b) => browser(b, &geo, &mut screen, cols, &e.o),
        None => text(e, &geo, &mut screen, cols),
    };
    let bars = !o.zero || e.viewer.is_some() || e.browser.is_some();
    if geo.help {
        for (i, row) in menus::help_rows(e.menu(), &e.o, cols)
            .into_iter()
            .enumerate()
        {
            screen[rows - 2 + i] = row
        }
    }
    if e.ask.is_some() {
        if !e.names.is_empty() {
            names(&e.names, &geo, &mut screen, cols)
        }
        let (row, col) = prompt(e, cols);
        screen[geo.status] = row;
        cursor = (geo.status, col)
    } else if let Some(s) = e
        .status
        .as_ref()
        .filter(|s| s.loud || bars && !e.o.minibar)
        .filter(|_| rows > 1 || !bars)
    {
        let error = Style {
            bold: true,
            ..Style::colors(7, 1)
        };
        let style = if s.alarm {
            o.color(Part::Error).unwrap_or(error)
        } else {
            o.style(Part::Status)
        };
        screen[geo.status] = message(&s.text, cols, style);
        if e.pause.is_some() {
            // Where the message ends.
            let wide = width(&s.text) + 4;
            cursor = (
                geo.status,
                (cols.saturating_sub(wide) / 2 + wide).min(cols - 1),
            )
        }
    } else if bars && o.minibar && e.viewer.is_none() && e.browser.is_none() {
        screen[geo.status] = minibar(e, cols)
    } else if bars && o.constant && rows > 1 {
        screen[geo.status] = message(e.position().as_bytes(), cols, o.style(Part::Status))
    }
    (screen.iter().map(Row::render).collect(), cursor)
}
