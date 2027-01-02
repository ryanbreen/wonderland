//! What a program should not write, and can: bytes of any kind, pictures of any size, and looks without an end.

/// Numbers that are the same for the same seed.
pub struct Random(pub u64);

impl Random {
    pub fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % limit
    }
    pub fn of<'a, T: ?Sized>(&mut self, all: &[&'a T]) -> &'a T {
        all[self.below(all.len())]
    }
    /// Mostly small, and sometimes not.
    fn number(&mut self) -> usize {
        match self.below(12) {
            0 => 0,
            1 => self.below(70_000),
            2 => self.below(300),
            3 => usize::MAX,
            _ => self.below(12),
        }
    }
}

/// A picture, or nearly one.
fn sixels(random: &mut Random) -> String {
    let mut out = format!("\x1bP{}q", random.of(&["", "0;1", "9;1;0", "7"]));
    if random.below(3) == 0 {
        out += &format!("\"1;1;{};{}", random.number(), random.number());
    }
    for _ in 0..random.below(60) {
        out += &match random.below(12) {
            0..3 => format!("#{}", random.number()),
            3 | 4 => format!(
                "#{};{};{};{};{}",
                random.below(400),
                random.below(4),
                random.number(),
                random.below(120),
                random.below(120)
            ),
            5 | 6 => format!(
                "!{}{}",
                random.number(),
                char::from(b'?' + random.below(64) as u8)
            ),
            7 => "$".to_owned(),
            8 => "-".repeat(1 + random.below(4)),
            9 => char::from(1 + random.below(127) as u8)
                .to_string()
                .replace(['\x1b', '\x18', '\x1a'], ""),
            _ => (0..random.below(20))
                .map(|_| char::from(b'?' + random.below(64) as u8))
                .collect(),
        };
    }
    out + random.of(&["\x1b\\", "\x1b\\", "\x1b\\", "\x1b\\", "\x18", ""])
}

/// Bytes for a terminal.
pub fn wild(random: &mut Random) -> Vec<u8> {
    let look = |random: &mut Random| match random.below(5) {
        0 => format!(
            "\x1b[4:{};58;2;{};{};{}m",
            random.below(6),
            random.below(256),
            random.below(256),
            random.below(256)
        ),
        1 => format!(
            "\x1b]8;id={};http://{}\x1b\\",
            random.below(9),
            random.below(99)
        ),
        2 => random
            .of(&[
                "\x1b[53m",
                "\x1b[55m",
                "\x1b[8m",
                "\x1b[0m",
                "\x1b[21m",
                "\x1b]8;;\x1b\\",
            ])
            .to_owned(),
        _ => format!("\x1b[{};{}m", random.below(110), random.below(110)),
    };
    let text = match random.below(30) {
        0 => {
            return (0..random.below(300))
                .map(|_| random.below(256) as u8)
                .collect()
        }
        1..6 => sixels(random),
        // The list of looks is full after enough of these.
        6 => (0..random.below(3000))
            .map(|_| look(random) + random.of(&["x", "e\u{301}", "語", ""]))
            .collect(),
        7 => "\x1bPq@\x1b\\".repeat(random.below(3000)),
        8 => (0..random.below(400)).map(|_| sixels(random)).collect(),
        9..13 => look(random),
        13..16 => random
            .of(&[
                "\x1b7",
                "\x1b8",
                "\x1b[?1049h",
                "\x1b[?1049l",
                "\x1b[?1048h",
                "\x1b[?1048l",
                "\x1bc",
                "\x1b[!p",
                "\x1b[3J",
                "\x1b[2J",
                "\x1b[?6h",
                "\x1b[?6l",
                "\x1b[?7l",
                "\x1b[?7h",
                "\x1b[4h",
                "\x1b[4l",
            ])
            .to_owned(),
        16..20 => format!(
            "\x1b[{}{}{}",
            if random.below(4) == 0 { "?" } else { "" },
            random.number().min(99_999),
            char::from(b'@' + random.below(62) as u8)
        ),
        20..23 => format!(
            "\x1b[{};{}{}",
            random.number().min(99_999),
            random.number().min(99_999),
            random.of(&["H", "r", "s", "f", "h", "t", "S"])
        ),
        23 => random
            .of(&[
                "👩\u{200d}💻",
                "🇦🇧🇨",
                "e\u{301}\u{302}",
                "\u{ad}",
                "\u{fe0f}",
                "漢字",
                "─│",
                "\t\t",
                "\x08\x08",
                "\x1bM\x1bM",
            ])
            .to_owned(),
        24 => "\r\n".repeat(random.below(40)),
        _ => (0..random.below(200))
            .map(|_| random.of(&["a", "bc", " ", "漢", "\n", "\r\n"]))
            .collect(),
    };
    text.into_bytes()
}

/// How long to go on: a few seconds, or as many as `WILD` says.
pub fn time() -> std::time::Duration {
    std::time::Duration::from_secs(
        std::env::var("WILD")
            .ok()
            .and_then(|time| time.parse().ok())
            .unwrap_or(2),
    )
}
/// Where the numbers begin, which `SEED` says too.
pub fn seed() -> u64 {
    std::env::var("SEED")
        .ok()
        .and_then(|seed| seed.parse().ok())
        .unwrap_or(1)
}
