//! The built-in command `ulimit`, which shows and sets the limits of what a process can use.
use bu_diag::file_error;
use bu_sys::shell::Limit;
use std::io;

/// Where the limits are.
pub trait Limits {
    /// The soft one and the hard one. None is no limit.
    fn get(&self, which: Limit) -> io::Result<[Option<u64>; 2]>;
    fn set(&self, which: Limit, next: [Option<u64>; 2]) -> io::Result<()>;
}

/// Why nothing, or not all, happened.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// There is no option with this letter.
    Option(u8),
    /// What was wrong, and why.
    About(Vec<u8>, String),
}

struct Resource {
    letter: u8,
    /// None for the size of a pipe, which is what a write to one cannot be split in.
    limit: Option<Limit>,
    name: &'static str,
    unit: &'static str,
    size: u64,
}

const fn resource(
    letter: u8,
    limit: Option<Limit>,
    name: &'static str,
    unit: &'static str,
    size: u64,
) -> Resource {
    Resource {
        letter,
        limit,
        name,
        unit,
        size,
    }
}

const PIPE_BUF: u64 = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
    512
} else {
    4096
};

const RESOURCES: &[Resource] = &[
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(
        b'R',
        Some(Limit::RealtimeTime),
        "real-time non-blocking time",
        "microseconds, ",
        1,
    ),
    resource(b'c', Some(Limit::Core), "core file size", "blocks, ", 512),
    resource(b'd', Some(Limit::Data), "data seg size", "kbytes, ", 1024),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(b'e', Some(Limit::Nice), "scheduling priority", "", 1),
    resource(b'f', Some(Limit::FileSize), "file size", "blocks, ", 512),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(b'i', Some(Limit::Signals), "pending signals", "", 1),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(
        b'l',
        Some(Limit::LockedMemory),
        "max locked memory",
        "kbytes, ",
        1024,
    ),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(
        b'm',
        Some(Limit::Resident),
        "max memory size",
        "kbytes, ",
        1024,
    ),
    resource(b'n', Some(Limit::Files), "open files", "", 1),
    resource(b'p', None, "pipe size", "512 bytes, ", 512),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(
        b'q',
        Some(Limit::Queues),
        "POSIX message queues",
        "bytes, ",
        1,
    ),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(b'r', Some(Limit::Realtime), "real-time priority", "", 1),
    resource(b's', Some(Limit::Stack), "stack size", "kbytes, ", 1024),
    resource(b't', Some(Limit::Cpu), "cpu time", "seconds, ", 1),
    resource(b'u', Some(Limit::Processes), "max user processes", "", 1),
    resource(
        b'v',
        Some(Limit::AddressSpace),
        "virtual memory",
        "kbytes, ",
        1024,
    ),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(b'x', Some(Limit::Locks), "file locks", "", 1),
];

/// What the arguments ask for.
struct Asked<'a> {
    hard: bool,
    soft: bool,
    all: bool,
    /// Each resource with its new limit, which can be in the same word or the next one.
    chosen: Vec<(&'static Resource, Option<&'a [u8]>)>,
}
fn read(args: &[Vec<u8>]) -> Result<Asked<'_>, Refused> {
    let (mut hard, mut soft, mut all) = (false, false, false);
    let mut chosen: Vec<(&Resource, Option<&[u8]>)> = Vec::new();
    let mut words = args.iter().map(|word| &word[..]).peekable();
    while let Some(word) = words.next_if(|word| word.len() > 1 && word[0] == b'-') {
        if word == b"--" {
            break;
        }
        let mut letters = &word[1..];
        while let Some((&letter, rest)) = letters.split_first() {
            letters = rest;
            match letter {
                b'H' => hard = true,
                b'S' => soft = true,
                b'a' => all = true,
                _ => {
                    let Some(resource) = RESOURCES.iter().find(|r| r.letter == letter) else {
                        return Err(Refused::Option(letter));
                    };
                    let value = if letters.is_empty() {
                        words.next_if(|word| !word.starts_with(b"-"))
                    } else {
                        Some(std::mem::take(&mut letters))
                    };
                    chosen.push((resource, value));
                }
            }
        }
    }
    if all {
        chosen = RESOURCES.iter().map(|resource| (resource, None)).collect();
    } else {
        if chosen.is_empty() {
            chosen.extend(
                RESOURCES
                    .iter()
                    .filter(|r| r.letter == b'f')
                    .map(|r| (r, None)),
            );
        }
        if let Some((_, value @ None)) = chosen.last_mut() {
            *value = words.next();
        }
    }
    Ok(Asked {
        hard,
        soft,
        all,
        chosen,
    })
}
/// Whether the arguments change no limit. Wrong ones change nothing.
pub fn only_shows(args: &[Vec<u8>]) -> bool {
    read(args).map_or(true, |asked| asked.chosen.iter().all(|own| own.1.is_none()))
}

/// Do what the arguments say, and give the text to print. A block of `-c` and `-f` has so many
/// bytes.
pub fn ulimit(args: &[Vec<u8>], block: u64, limits: &impl Limits) -> Result<String, Refused> {
    let Asked {
        hard,
        soft,
        all,
        chosen,
    } = read(args)?;
    let fail =
        |subject: &[u8], reason: &str| Err(Refused::About(subject.to_vec(), reason.to_owned()));
    let unit = |resource: &Resource| match resource.unit {
        "blocks, " => block,
        _ => resource.size,
    };
    let mut text = String::new();
    let labelled = chosen.len() > 1;
    for (resource, setting) in chosen {
        let own = |limit| limits.get(limit);
        let current = match resource.limit.map_or(Ok([Some(PIPE_BUF); 2]), own) {
            Ok(current) => current,
            // A kernel can lack one of them.
            Err(_) if all => continue,
            Err(error) => return fail(resource.name.as_bytes(), &file_error(&error)),
        };
        let Some(setting) = setting else {
            let value = current[usize::from(hard && !soft)];
            if labelled {
                let unit = format!("({}-{})", resource.unit, char::from(resource.letter));
                text.push_str(&format!("{:20}{unit:>20} ", resource.name));
            }
            match value {
                Some(value) => text.push_str(&(value / unit(resource)).to_string()),
                None => text.push_str("unlimited"),
            }
            text.push('\n');
            continue;
        };
        let refused = |error: &io::Error| {
            let reason = format!("cannot modify limit: {}", file_error(error));
            fail(resource.name.as_bytes(), &reason)
        };
        let Some(limit) = resource.limit else {
            return refused(&io::ErrorKind::InvalidInput.into());
        };
        let value = match setting {
            b"unlimited" => None,
            b"hard" => current[1],
            b"soft" => current[0],
            digits if digits.iter().all(u8::is_ascii_digit) => {
                // A number that is too large is the largest one.
                let count = digits.iter().fold(0u64, |count, digit| {
                    let count = count.saturating_mul(10);
                    count.saturating_add(u64::from(digit - b'0'))
                });
                let Some(bytes) = count.checked_mul(unit(resource)) else {
                    return fail(digits, "limit out of range");
                };
                Some(bytes)
            }
            other => return fail(other, "invalid number"),
        };
        // Without -H or -S both limits change.
        let next = [
            if hard && !soft { current[0] } else { value },
            if soft && !hard { current[1] } else { value },
        ];
        if let Err(error) = limits.set(limit, next) {
            return refused(&error);
        }
    }
    Ok(text)
}
