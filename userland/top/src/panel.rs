//! top(1) §4a: the window at the bottom for the first task, or for the messages.
use super::{
    fields::{Row, Source},
    line::{Line, Look},
    window::HEAD,
    Options,
};
use bu_screen::Key;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Panel {
    Groups,
    Command,
    Environment,
    Namespaces,
    Users,
    Messages,
}
impl Panel {
    pub fn of(key: &Key) -> Option<Self> {
        Some(match key {
            Key::Byte(7) => Self::Groups,
            Key::Byte(11) => Self::Command,
            Key::Byte(14) => Self::Environment,
            Key::Byte(16) => Self::Namespaces,
            Key::Byte(21) => Self::Users,
            Key::Byte(12) => Self::Messages,
            _ => return None,
        })
    }
    /// The title, and the elements that Tab goes through.
    fn content(self, s: &Source, row: Option<&Row>, log: &[Vec<u8>]) -> (Vec<u8>, Vec<Vec<u8>>) {
        let title = match self {
            Self::Groups => "control groups",
            Self::Command => "command line",
            Self::Environment => "environment",
            Self::Namespaces => "namespaces",
            Self::Users => "supplementary groups",
            Self::Messages => {
                let title = "message log, last 10 messages:";
                return (title.into(), log.to_vec());
            }
        };
        let Some(row) = row else {
            return (title.into(), Vec::new());
        };
        let (p, process) = (&s.proc, &row.process);
        let pid = process.pid;
        let title = format!("{title} for pid {}, ", row.stat.pid);
        let elements = match self {
            Self::Groups => process.own(p).control_groups(pid).unwrap_or_default(),
            Self::Command => process.args(p).to_vec(),
            Self::Environment => process.environ(p).to_vec(),
            Self::Users => process
                .bytes(s, "SUPGRPS")
                .split(|&b| b == b',')
                .filter(|s| !s.is_empty())
                .map(<[u8]>::to_vec)
                .collect(),
            _ => ["cgroup", "ipc", "mnt", "net", "pid", "time", "user", "uts"]
                .into_iter()
                .filter_map(|name| Some((name, process.own(p).namespace(pid, name)?)))
                .map(|(name, id)| format!("{name}: {id}").into_bytes())
                .collect(),
        };
        ([title.as_bytes(), &row.stat.comm].concat(), elements)
    }
    /// The rows, and the element that is marked, which Tab may have moved past the end.
    pub fn draw(
        self,
        s: &Source,
        row: Option<&Row>,
        o: &Options,
        width: usize,
        height: usize,
    ) -> (Vec<Vec<u8>>, Option<isize>) {
        let (title, mut elements) = self.content(s, row, &o.session.messages);
        if elements.is_empty() {
            elements.push(b"n/a".to_vec());
        }
        let count = elements.len() as isize;
        let marked = o.session.element.map(|n| n.rem_euclid(count));
        let plain = Look::default();
        let mark = Look {
            reverse: true,
            ..plain
        };
        let mut lines = vec![Line::new(width)];
        // Where the marked element starts, to keep it in view.
        let mut start = 0;
        for (i, element) in elements.iter().enumerate() {
            // Between two elements: a new row, a comma, or a space.
            if i > 0 {
                match self {
                    Self::Messages => lines.push(Line::new(width)),
                    Self::Namespaces | Self::Users => write(&mut lines, plain, b", ", width),
                    _ => write(&mut lines, plain, b" ", width),
                }
            }
            if marked == Some(i as isize) {
                start = lines.len() - 1;
                write(&mut lines, mark, element, width);
            } else {
                write(&mut lines, plain, element, width);
            }
        }
        let room = (height / 2).max(2) - 1;
        let last = lines.len().saturating_sub(room);
        let bar = o.reversed(HEAD);
        let mut out = vec![Line::new(width).put(bar, title).fill(bar).done()];
        out.extend(
            lines
                .into_iter()
                .skip(start.min(last))
                .take(room)
                .map(|mut line| line.done()),
        );
        (out, marked)
    }
}

/// Text that goes on in the next row where one is full.
fn write(lines: &mut Vec<Line>, look: Look, raw: &[u8], width: usize) {
    for (c, unit) in bu_locale::units(raw) {
        let cells = if c.is_control() {
            1
        } else {
            bu_locale::wcwidth(c).max(0) as usize
        };
        if lines.last().is_some_and(|l| l.used() + cells > width) {
            lines.push(Line::new(width));
        }
        if let Some(line) = lines.last_mut() {
            line.put(look, unit);
        }
    }
}
