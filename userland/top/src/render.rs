//! top(1) §2: the rows of the screen, from the summary to the last window.
use super::{
    fields::Row,
    keys::Place,
    line::{Line, Look},
    sample::Frame,
    table::Tasks,
    Options,
};

/// The rows, and the one for a question or a message.
pub(super) struct View {
    pub lines: Vec<Vec<u8>>,
    pub message: usize,
}

impl Frame {
    /// What names a task to the system. The threads of macOS and FreeBSD have numbers
    /// that are no PIDs.
    pub(super) fn pid(&self, row: &Row) -> u32 {
        if self.source.proc.native() {
            row.process.pid
        } else {
            row.stat.pid
        }
    }
    pub(super) fn row(&self, pid: u32) -> Option<&Row> {
        self.rows.iter().find(|row| self.pid(row) == pid)
    }
    pub(super) fn view(&self, o: &mut Options, height: usize, width: usize) -> View {
        let lines = match &o.session.place {
            Place::Tasks => return self.tasks(o, height, width),
            Place::Help(second) => o.help(*second, width, height),
            Place::Fields(fields) => fields.draw(o, width, height),
            Place::Palette(palette) => palette.draw(o, width, height),
            Place::Inspect(inspect) => {
                let name = self
                    .row(inspect.pid)
                    .map_or(&b"?"[..], |r| r.stat.comm.as_slice());
                let (lines, message) = inspect.screen(o, name, height, width);
                return View { lines, message };
            }
        };
        View { lines, message: 0 }
    }

    fn tasks(&self, o: &mut Options, height: usize, width: usize) -> View {
        let mut lines = self.summary(o, width);
        // The message line and the heading of the tasks stay in view, whatever the summary takes.
        lines.truncate(height.saturating_sub(2));
        let message = lines.len();
        lines.push(Vec::new());
        let current = Tasks::new(self, o, o, width);
        let count = current.len();
        let offset = o.offset.min(count.saturating_sub(1));
        let first: Option<&Row> = current.at(offset);
        if o.coordinates {
            let mut text = format!(
                "  scroll coordinates: y = {}/{count} (tasks), x = {}/{} (fields)",
                offset + 1,
                o.column + 1,
                o.visible().count()
            );
            if o.shift > 0 {
                text.push_str(&format!(" + {}", o.shift));
            }
            lines[message] = Line::new(width).put(Look::default(), text).done();
        }
        let (panel, element) = match o.session.panel {
            Some(panel) => panel.draw(&self.source, first, o, width, height),
            None => (Vec::new(), None),
        };
        let height = height.saturating_sub(panel.len());
        let mut page = 0;
        let mut top = None;
        let mut remaining = if o.alternate {
            o.windows.iter().filter(|w| !w.off).count()
        } else {
            1
        };
        for (i, w) in o.windows.iter().enumerate() {
            let now = i == o.current;
            if if o.alternate { w.off } else { !now } {
                continue;
            }
            let room = height.saturating_sub(lines.len()) / remaining;
            remaining -= 1;
            if room == 0 {
                continue;
            }
            let other;
            let tasks = if now {
                &current
            } else {
                other = Tasks::new(self, o, w, width);
                &other
            };
            lines.push(tasks.heading(i + 1));
            let limit = match w.limit {
                0 => room - 1,
                n => n.min(room - 1),
            };
            let start = w.offset.min(tasks.len().saturating_sub(1));
            // A process can end between the sample and its first line.
            let shown = (start..tasks.len())
                .filter(|&at| {
                    tasks
                        .at(at)
                        .is_some_and(|r| !r.process.gone(&self.source.proc))
                })
                .take(limit)
                .collect::<Vec<_>>();
            lines.extend(shown.iter().map(|&at| tasks.line(at)));
            if now {
                page = limit;
                top = shown.first().and_then(|&at| tasks.at(at));
            }
        }
        if !panel.is_empty() {
            lines.resize(height.max(lines.len()), Vec::new());
            lines.extend(panel);
        }
        // A signal for 0 or for a negative number goes to a group of processes.
        let pid = top
            .map(|r| self.pid(r))
            .filter(|&pid| pid > 0 && i32::try_from(pid).is_ok());
        let first = top.map(|r| r.stat.pid);
        drop(current);
        o.offset = offset;
        o.session.first = first;
        o.session.pid = pid;
        o.session.element = element;
        o.session.page = page;
        o.session.count = count;
        View { lines, message }
    }

    /// What a pipe or a file gets.
    pub(super) fn lines(&self, o: &mut Options, width: usize) -> Vec<Vec<u8>> {
        self.view(o, usize::MAX, width).lines
    }
}
