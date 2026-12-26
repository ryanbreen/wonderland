//! Frame buffer devices: the settings and the fixed facts of the two records in
//! "The Frame Buffer Device API", which is Documentation/fb/api.rst of the
//! kernel and comes with Debian's fbset package. The numbers of the requests,
//! and the values that fbset sends in `activate` and `vmode`, come from tracing
//! the original fbset against a device of our own.
use super::{request, Arg};
use std::{fs::File, io::Result};

const FBIOGET_VSCREENINFO: u64 = 0x4600;
const FBIOPUT_VSCREENINFO: u64 = 0x4601;
const FBIOGET_FSCREENINFO: u64 = 0x4602;

/// struct fb_var_screeninfo is 40 numbers of 4 bytes, and these are the places
/// of its members.
const NUMBERS: usize = 40;
const DEPTH: usize = 6;
const GRAYSCALE: usize = 7;
const COLORS: usize = 8;
const NONSTD: usize = 20;
const ACTIVATE: usize = 21;
const ACCEL: usize = 24;
const TIMINGS: usize = 25;
const SYNC: usize = 32;
const VMODE: usize = 33;

/// Changes nothing, and says whether the settings would do.
const ACTIVATE_TEST: u32 = 2;
/// Changes each console on the device, not only the one that is shown.
const ACTIVATE_ALL: u32 = 0x40;
/// fbset sends this with each change, so that the text console follows it.
const VMODE_UPDATE: u32 = 0x200;

/// `vmode`: every other line in turn, or each line twice.
pub const INTERLACED: u32 = 1;
pub const DOUBLE: u32 = 2;
/// The part of `vmode` that is one of those. More bits there mean neither.
const SCAN: u32 = 0xff;

/// struct fb_bitfield: where a color is in a pixel.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Color {
    pub length: u32,
    pub offset: u32,
}

/// What can be changed about a frame buffer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Settings {
    /// The size that is shown, the virtual size, and the bits of a pixel.
    pub geometry: [u32; 5],
    /// The length of a pixel in picoseconds, the left, right, upper, and lower
    /// margins, and the lengths of the horizontal and the vertical sync.
    pub timings: [u32; 7],
    pub sync: u32,
    /// [`INTERLACED`], [`DOUBLE`], or neither.
    pub scan: u32,
    pub grayscale: u32,
    pub nonstd: u32,
    pub accel: u32,
    /// Red, green, blue, and alpha.
    pub colors: [Color; 4],
}

/// How far a change goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reach {
    Test,
    Shown,
    All,
}

type Numbers = [u32; NUMBERS];

fn decode(n: &Numbers) -> Settings {
    let mut colors = [Color::default(); 4];
    for (color, field) in colors.iter_mut().zip(n[COLORS..].chunks_exact(3)) {
        (color.offset, color.length) = (field[0], field[1]);
    }
    Settings {
        geometry: [n[0], n[1], n[2], n[3], n[DEPTH]],
        timings: std::array::from_fn(|i| n[TIMINGS + i]),
        sync: n[SYNC],
        scan: match n[VMODE] & SCAN {
            scan @ (INTERLACED | DOUBLE) => scan,
            _ => 0,
        },
        grayscale: n[GRAYSCALE],
        nonstd: n[NONSTD],
        accel: n[ACCEL],
        colors,
    }
}

fn encode(settings: &Settings, reach: Reach) -> Numbers {
    let mut n = [0; NUMBERS];
    let [x, y, vx, vy, depth] = settings.geometry;
    n[..4].copy_from_slice(&[x, y, vx, vy]);
    n[DEPTH] = depth;
    n[TIMINGS..TIMINGS + 7].copy_from_slice(&settings.timings);
    n[SYNC] = settings.sync;
    n[VMODE] = settings.scan | VMODE_UPDATE;
    n[GRAYSCALE] = settings.grayscale;
    n[NONSTD] = settings.nonstd;
    n[ACCEL] = settings.accel;
    for (field, color) in n[COLORS..].chunks_exact_mut(3).zip(settings.colors) {
        (field[0], field[1]) = (color.offset, color.length);
    }
    n[ACTIVATE] = match reach {
        Reach::Test => ACTIVATE_TEST,
        Reach::Shown => 0,
        Reach::All => ACTIVATE_ALL,
    };
    n
}

/// Send a request with the record `n`, and give the one that comes back.
fn send(fd: &File, op: u64, n: &Numbers) -> Result<Settings> {
    let mut record = [0u8; 4 * NUMBERS];
    for (bytes, number) in record.chunks_exact_mut(4).zip(n) {
        bytes.copy_from_slice(&number.to_ne_bytes());
    }
    request(fd, op, Arg::Record(&mut record))?;
    let number = |i: usize| u32::from_ne_bytes(record[4 * i..4 * i + 4].try_into().unwrap());
    Ok(decode(&std::array::from_fn(number)))
}

/// FBIOGET_VSCREENINFO: the settings in use.
pub fn settings(fd: &File) -> Result<Settings> {
    send(fd, FBIOGET_VSCREENINFO, &[0; NUMBERS])
}

/// FBIOPUT_VSCREENINFO: change the settings. A driver may round them, and the
/// ones that it took come back.
pub fn change(fd: &File, settings: &Settings, reach: Reach) -> Result<Settings> {
    send(fd, FBIOPUT_VSCREENINFO, &encode(settings, reach))
}

/// What a frame buffer is.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Facts {
    pub name: Vec<u8>,
    /// Where its memory starts, and how much there is.
    pub memory: (u64, u32),
    pub kind: u32,
    pub kind_detail: u32,
    pub visual: u32,
    /// The steps in which it can pan in x and in y, and wrap in y.
    pub steps: [u16; 3],
    pub line: u32,
    /// Where its registers are, and how many bytes they take.
    pub registers: (u64, u32),
    pub accelerator: u32,
}

/// FBIOGET_FSCREENINFO: what the device is.
pub fn facts(fd: &File) -> Result<Facts> {
    // struct fb_fix_screeninfo on LP64.
    let mut record = [0u8; 80];
    request(fd, FBIOGET_FSCREENINFO, Arg::Record(&mut record))?;
    let half = |i: usize| u16::from_ne_bytes(record[i..i + 2].try_into().unwrap());
    let word = |i: usize| u32::from_ne_bytes(record[i..i + 4].try_into().unwrap());
    let long = |i: usize| u64::from_ne_bytes(record[i..i + 8].try_into().unwrap());
    let name = record[..16].iter().copied();
    Ok(Facts {
        name: name.take_while(|b| *b != 0).collect(),
        memory: (long(16), word(24)),
        kind: word(28),
        kind_detail: word(32),
        visual: word(36),
        steps: [half(40), half(42), half(44)],
        line: word(48),
        registers: (long(56), word(64)),
        accelerator: word(68),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_go_where_the_record_has_them() {
        let settings = Settings {
            geometry: [1, 2, 3, 4, 5],
            timings: [11, 12, 13, 14, 15, 16, 17],
            sync: 21,
            scan: DOUBLE,
            grayscale: 22,
            nonstd: 23,
            accel: 24,
            colors: [31, 32, 33, 34].map(|n| Color {
                length: n,
                offset: 10 * n,
            }),
        };
        let n = encode(&settings, Reach::All);
        let expected = [
            1, 2, 3, 4, 0, 0, 5, 22, 310, 31, 0, 320, 32, 0, 330, 33, 0, 340, 34, 0, 23, 0x40, 0,
            0, 24, 11, 12, 13, 14, 15, 16, 17, 21, 0x202, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(n, expected);
        assert_eq!(decode(&n), settings);
        assert_eq!(encode(&settings, Reach::Test)[ACTIVATE], 2);
        let mut both = n;
        both[VMODE] = 3;
        assert_eq!(decode(&both).scan, 0);
    }

    #[test]
    fn a_device_that_is_no_frame_buffer_refuses() {
        let null = File::open("/dev/null").unwrap();
        let enotty = Some(crate::errno::ENOTTY);
        assert_eq!(settings(&null).unwrap_err().raw_os_error(), enotty);
        assert_eq!(facts(&null).unwrap_err().raw_os_error(), enotty);
        let e = change(&null, &Settings::default(), Reach::Test).unwrap_err();
        assert_eq!(e.raw_os_error(), enotty);
    }
}
