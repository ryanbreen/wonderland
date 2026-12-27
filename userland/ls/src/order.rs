//! The order of a listing. What decides it is worked out once for each name,
//! so that few of the comparisons read a name again.
use crate::options::{Options, Order};
use crate::{render, Entry};
use bu_collate::Collation;
use bu_time::Timestamp;
use std::cmp::Ordering;
use std::ffi::OsStr;

/// The place of an entry, as numbers. Entries whose numbers differ are in the
/// order of those, and others need another look.
pub struct Rank {
    last: bool,
    main: u128,
    name: u128,
    entry: usize,
}

/// The end of a name from its last period, or nothing.
fn extension(name: &OsStr) -> &[u8] {
    let name = name.as_encoded_bytes();
    let at = name.iter().rposition(|&b| b == b'.').unwrap_or(name.len());
    &name[at..]
}

/// The bytes at the front, as a number that sorts the same way.
fn front(key: &[u8]) -> u128 {
    let mut bytes = [0; 16];
    let len = key.len().min(16);
    bytes[..len].copy_from_slice(&key[..len]);
    u128::from_be_bytes(bytes)
}

/// The same for a text in the order of a language.
fn front_in(collation: &Collation, text: &[u8], room: &mut Vec<u8>) -> u128 {
    let Some(weights) = collation.weights() else {
        return front(text);
    };
    room.clear();
    weights.primary(text.iter().copied(), room);
    front(room)
}

fn version(a: &OsStr, b: &OsStr) -> Ordering {
    let (a, b) = (a.as_encoded_bytes(), b.as_encoded_bytes());
    bu_collate::version(a.iter().copied(), b.iter().copied())
}

impl Options {
    /// `ranks` is for the next listing to use again.
    pub fn sort_entries(
        &self,
        collation: &Collation,
        entries: &mut [Entry<'_>],
        ranks: &mut Vec<Rank>,
    ) {
        if self.sort == Order::None || entries.len() < 2 {
            return;
        }
        let mut room = Vec::with_capacity(64);
        let rank = |(entry, e): (usize, &Entry<'_>)| Rank {
            last: !e.grouped_dir,
            main: match self.sort {
                Order::Time => {
                    // An unknown time is the epoch, and an unknown size is 0.
                    let time = e.look.as_ref().and_then(|look| look.time);
                    let time = time.or(Timestamp::new(0, 0).ok());
                    let time = time.map_or(0, |t| {
                        i128::from(t.seconds()) << 32 | i128::from(t.nanoseconds())
                    });
                    // The newest is first.
                    !(time as u128 ^ 1 << 127)
                }
                Order::Size => !u128::from(e.look.as_ref().map_or(0, |look| look.size)),
                Order::Width => {
                    let name = render::marked_name(self, e.name);
                    let has_space = self.aligns() && *name == *e.name.as_encoded_bytes();
                    render::width(&render::masked(self, name)) as u128 + u128::from(has_space)
                }
                Order::Extension => front_in(collation, extension(e.name), &mut room),
                Order::Version => {
                    room.clear();
                    bu_collate::version_key(e.name.as_encoded_bytes().iter().copied(), &mut room);
                    front(&room)
                }
                Order::Name | Order::None => 0,
            },
            name: front_in(collation, e.name.as_encoded_bytes(), &mut room),
            entry,
        };
        ranks.clear();
        ranks.extend(entries.iter().enumerate().map(rank));
        ranks.sort_unstable_by(|a, b| {
            let names = || (entries[a.entry].name, entries[b.entry].name);
            let key = a.main.cmp(&b.main).then_with(|| match self.sort {
                Order::Version => version(names().0, names().1),
                Order::Extension => {
                    let (x, y) = names();
                    collation.compare(extension(x), extension(y))
                }
                _ => Ordering::Equal,
            });
            let key = key.then_with(|| a.name.cmp(&b.name)).then_with(|| {
                let (x, y) = names();
                collation.compare(x.as_encoded_bytes(), y.as_encoded_bytes())
            });
            let key = if self.reverse { key.reverse() } else { key };
            // Names that a locale has as equal stay as they came.
            let place = || a.entry.cmp(&b.entry);
            a.last.cmp(&b.last).then(key).then_with(place)
        });
        // Each place gets its entry, and what was there goes where that one was. A place that
        // has its own is marked with its number.
        for first in 0..ranks.len() {
            let mut place = first;
            loop {
                let from = std::mem::replace(&mut ranks[place].entry, place);
                if from == first || from == place {
                    break;
                }
                entries.swap(place, from);
                place = from;
            }
        }
    }
}

#[test]
fn ranks_order_as_whole_names_do() {
    use bu_opt::OptionValue;
    use std::ffi::OsString;
    let words = [
        "",
        "a",
        "b",
        ".",
        "10",
        "9",
        "~",
        "é",
        "aaaaaaaaaaaaaaaaaa",
        "-",
    ];
    let mut state = 7_u64;
    let mut next = |below: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as usize % below
    };
    let names: Vec<OsString> = (0..500)
        .map(|_| {
            (0..5)
                .map(|_| words[next(words.len())])
                .collect::<String>()
                .into()
        })
        .collect();
    let collation = Collation::default();
    for (option, reverse) in [("-U", false), ("-X", false), ("-v", false), ("-v", true)] {
        let mut options = Options::parse(
            "ls",
            &[OptionValue {
                name: option,
                value: None,
            }],
        )
        .unwrap_or_else(|_| panic!("{option}"));
        options.reverse = reverse;
        if option == "-U" {
            options.sort = Order::Name;
        }
        let mut sorted: Vec<_> = names.iter().map(|name| Entry::named(name)).collect();
        options.sort_entries(&collation, &mut sorted, &mut Vec::new());
        let mut kept: Vec<_> = sorted.iter().map(|entry| entry.name).collect();
        let mut all: Vec<_> = names.iter().map(|name| name.as_os_str()).collect();
        kept.sort_unstable();
        all.sort_unstable();
        assert_eq!(kept, all);
        for pair in sorted.windows(2) {
            let (a, b) = (pair[0].name, pair[1].name);
            let order = match options.sort {
                Order::Extension => extension(a).cmp(extension(b)),
                Order::Version => version(a, b),
                _ => Ordering::Equal,
            };
            let order = order.then_with(|| a.cmp(b));
            let order = if reverse { order.reverse() } else { order };
            assert!(order.is_le(), "{option} {a:?} {b:?}");
        }
    }
}
