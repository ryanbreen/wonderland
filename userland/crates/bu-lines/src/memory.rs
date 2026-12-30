//! The memory of scripts. One that keeps more and more would end the editor with the text that
//! a person writes, and take the memory of all other programs before that.
use std::{
    cell::Cell,
    sync::OnceLock,
    time::{Duration, Instant},
};

/// What a script says that has no more memory. Nothing in the script can catch it.
pub(crate) const FULL: &str = "E342: Out of memory!";
/// The most that the commands of one line add to what the editor had.
const MOST: u64 = 4 << 30;
/// The memory is asked for this often. What fills much of it takes longer.
const PERIOD: Duration = Duration::from_millis(5);

#[derive(Clone, Copy)]
enum Room {
    /// Nothing looked since the last command line.
    Unknown,
    /// How much the editor can have at its highest, and when to look again.
    Until(u64, Instant),
    Full,
}
thread_local! {
    static ROOM: Cell<Room> = const { Cell::new(Room::Unknown) };
    /// How many more questions get the last answer. The clock takes longer than a short command.
    static REST: Cell<u8> = const { Cell::new(0) };
    /// The last large size that a script made.
    static SIZE: Cell<usize> = const { Cell::new(0) };
}
const REST_OF: u8 = 31;
/// From this many bytes or items on, the next question looks at the clock.
const LARGE: usize = 1 << 16;

/// Begin a command line. What the ones before left counts as the editor's own.
pub(crate) fn begin() {
    ROOM.set(Room::Unknown);
    REST.set(0);
}

/// A script makes something of this size. One that grows in small steps comes here for each.
pub(crate) fn takes(size: usize) {
    let last = SIZE.get();
    if size >= LARGE && (size <= last || size / 2 >= last) {
        SIZE.set(size);
        REST.set(0);
    }
}

/// Whether the commands that run now have taken all the memory that they can have.
pub(crate) fn is_full() -> bool {
    if let left @ 1.. = REST.get() {
        REST.set(left - 1);
        return false;
    }
    let next = match ROOM.get() {
        Room::Full => return true,
        Room::Unknown => Room::Until(read().saturating_add(most()), Instant::now() + PERIOD),
        Room::Until(most, again) => {
            let now = Instant::now();
            if now < again {
                REST.set(REST_OF);
                return false;
            }
            match read() > most {
                true => Room::Full,
                false => Room::Until(most, now + PERIOD),
            }
        }
    };
    ROOM.set(next);
    matches!(next, Room::Full)
}

/// Half of the machine's memory, or of what a limit of the shell gives the editor.
fn most() -> u64 {
    static OWN: OnceLock<u64> = OnceLock::new();
    *OWN.get_or_init(|| {
        let machine = physical().unwrap_or(MOST);
        let limit = bu_sys::shell::limit(bu_sys::shell::Limit::AddressSpace);
        let limit = limit.ok().and_then(|[soft, _]| soft).unwrap_or(MOST * 2);
        MOST.min(machine / 2).min(limit / 2)
    })
}

#[cfg(not(target_os = "breenix"))]
fn physical() -> Option<u64> {
    bu_sys::configuration::physical_memory()
        .ok()
        .map(|bytes| bytes as u64)
}
#[cfg(target_os = "breenix")]
fn physical() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut lines = text.lines();
    let total = lines.find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kib: u64 = total.split_whitespace().next()?.parse().ok()?;
    kib.checked_mul(1024)
}

/// The most memory that the editor had so far.
fn read() -> u64 {
    let highest = bu_sys::shell::peak_memory().unwrap_or(0);
    crate::cycles::grew(highest);
    highest
}
