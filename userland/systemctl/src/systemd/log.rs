//! The last lines of a unit's log, for `status`.
use super::{manager::Properties, Options};
use bu_sdjournal::{unit, user_unit, Ask, Form, Journal, Look, Match, Places, FORMS};
use bu_time::Zone;
use std::fs;

/// How many without -n.
const USUAL: usize = 10;

/// The journal of the system that `status` speaks of.
pub struct Log<'a> {
    o: &'a Options,
    journal: Journal,
    boot: String,
    form: Form,
}

impl<'a> Log<'a> {
    /// None if nobody wants lines, or if they are on another machine.
    pub fn open(o: &'a Options) -> Option<Self> {
        if o.lines == Some(0) || o.host.is_some() {
            return None;
        }
        let places = Places {
            root: o.root.clone().unwrap_or_else(|| "/".into()),
            ..Places::default()
        };
        let journal = places.open().ok()?;
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        let form = FORMS.iter().find(|(name, _)| *name == o.output);
        Some(Self {
            o,
            journal,
            boot: boot.trim().replace('-', ""),
            form: form.map_or(Form::Short, |(_, form)| *form),
        })
    }

    /// The last lines since the unit began to start, with an empty one before them.
    pub fn lines(&mut self, own: &Properties) -> String {
        // Before that, the lines are those of an earlier run.
        let since = own.number("InactiveExitTimestampMonotonic").unwrap_or(0);
        let most = self.o.lines.unwrap_or(USUAL);
        let name = own.text("Id");
        let of = if self.o.user {
            user_unit(name, bu_sys::user_ids().0)
        } else {
            unit(name)
        };
        let boot = Match::is("_BOOT_ID", &self.boot);
        self.journal.ask(&Ask {
            wants: Match::All(vec![of, boot.clone()]),
            back: true,
            ..Ask::default()
        });
        let zone = Zone::load(std::env::var("TZ").ok().as_deref());
        let zone = zone.unwrap_or_else(|_| Zone::utc());
        let mut look = Look::new(self.form, zone);
        look.colors = bu_page::colors();
        look.terminal = crate::list::terminal();
        let cut = look.terminal && !self.o.full;
        look.width = cut.then(|| bu_page::columns().unwrap_or(80));
        look.all = self.o.all;
        let names = look.needs(&[]);
        let mut found = Vec::new();
        while found.len() < most {
            match self.journal.next() {
                Some(one) if one.entry.mono >= since => found.push(one),
                _ => break,
            }
        }
        let few = found.len() < most;
        let mut out = Vec::new();
        for one in found.iter().rev() {
            let fields = self.journal.fields(one, &names);
            // It goes into memory, which takes all.
            let _ = look.show(&mut out, &one.entry, &fields);
        }
        if few && since > 0 && !self.o.quiet {
            self.journal.ask(&Ask {
                wants: boot,
                ..Ask::default()
            });
            if self
                .journal
                .next()
                .is_some_and(|first| first.entry.mono > since)
            {
                out.extend(b"Notice: journal has been rotated since unit was started, output may be incomplete.\n");
            }
        }
        if out.is_empty() {
            return String::new();
        }
        format!("\n{}", String::from_utf8_lossy(&out))
    }
}
