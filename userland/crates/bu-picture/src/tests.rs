use super::*;
use change::{change, Change, Fit};

/// Slopes, an edge, and a round hole, so that each kind has something to do.
fn picture(width: usize, height: usize, colors: Colors) -> Picture {
    let mut own = Picture::empty();
    (own.width, own.height, own.colors) = (width, height, colors);
    for y in 0..height {
        for x in 0..width {
            let far = x.abs_diff(width / 2).pow(2) + y.abs_diff(height / 2).pow(2);
            let hole = far < (width.min(height) / 4).pow(2);
            let mut pixel = [
                (x * 255 / width) as u8,
                (y * 255 / height) as u8,
                if x * 3 > width { 200 } else { 40 },
                255,
            ];
            match colors {
                Colors::Full => (),
                Colors::Alpha => pixel[3] = if hole { (far % 200) as u8 } else { 255 },
                Colors::Palette => {
                    pixel = pixel.map(|value| value & 0xe0);
                    pixel[3] = if hole { 0 } else { 255 };
                    if hole {
                        pixel = [0; 4];
                    }
                }
            }
            own.pixels.push(pixel);
        }
    }
    own
}
fn back(bytes: &[u8]) -> Picture {
    let mut own = Picture::empty();
    let (kind, width, height) = size(bytes).unwrap();
    read(bytes, kind, 1 << 24, &mut own).unwrap();
    assert_eq!((own.width, own.height), (width, height));
    assert_eq!(own.pixels.len(), width * height);
    own
}
/// The mean error of the colors, as a ratio in decibels.
fn likeness(one: &Picture, other: &Picture) -> f64 {
    let pairs = one.pixels.iter().zip(&other.pixels);
    let far = |(one, other): (&Pixel, &Pixel)| {
        let parts = one[..3].iter().zip(&other[..3]);
        parts
            .map(|(one, other)| f64::from(one.abs_diff(*other)).powi(2))
            .sum::<f64>()
    };
    let error = pairs.map(far).sum::<f64>() / (3 * one.pixels.len()) as f64;
    10.0 * (255.0 * 255.0 / error.max(1e-9)).log10()
}
const SIZES: [(usize, usize); 6] = [(1, 1), (7, 5), (16, 16), (17, 33), (100, 3), (131, 97)];

#[test]
fn jpeg_comes_back() {
    for (width, height) in SIZES {
        let own = picture(width, height, Colors::Full);
        for (quality, least) in [(95, 35.0), (75, 27.0), (5, 12.0)] {
            for is_interlaced in [false, true] {
                let bytes = jpeg::write(&own, quality, is_interlaced);
                let is = likeness(&own, &back(&bytes));
                let least = least - if width.min(height) < 16 { 8.0 } else { 0.0 };
                assert!(is > least, "{width}x{height} at {quality}: {is}");
            }
        }
    }
}
#[test]
fn png_and_gif_come_back() {
    for (width, height) in SIZES {
        for is_interlaced in [false, true] {
            for colors in [Colors::Full, Colors::Alpha] {
                let own = picture(width, height, colors);
                assert!(own.pixels == back(&png::write(&own, None, is_interlaced)).pixels);
            }
            let own = picture(width, height, Colors::Palette);
            let table = palette::Table::of(&own);
            assert!(own.pixels == back(&png::write(&own, Some(&table), is_interlaced)).pixels);
            assert!(own.pixels == back(&gif::write(&own, &table)).pixels);
        }
    }
}
#[test]
fn webp_comes_back() {
    for (width, height) in SIZES {
        for colors in [Colors::Full, Colors::Alpha] {
            let own = picture(width, height, colors);
            for (quality, least) in [(100, 28.0), (80, 24.0), (1, 9.0)] {
                let new = back(&webp::write(&own, quality));
                let is = likeness(&own, &new);
                let least = least - if width.min(height) < 16 { 8.0 } else { 0.0 };
                assert!(is > least, "{width}x{height} at {quality}: {is}");
                assert!(own
                    .pixels
                    .iter()
                    .zip(&new.pixels)
                    .all(|(one, other)| one[3] == other[3]));
            }
        }
    }
}
/// A GIF whose codes fill the table several times.
#[test]
fn many_codes_come_back() {
    let mut random = bu_damage::Random(5);
    let mut own = picture(300, 200, Colors::Palette);
    for pixel in &mut own.pixels {
        let value = random.below(256) as u8;
        *pixel = [value, value ^ 0x55, 9, 255];
    }
    let table = palette::Table::of(&own);
    assert_eq!(table.colors.len(), 256);
    assert!(own.pixels == back(&gif::write(&own, &table)).pixels);
}

fn how(fit: Fit, angle: u32) -> Change {
    Change {
        fit,
        angle,
        sharpen: 0,
        keeps_holes: true,
        is_interlaced: false,
        quality: 75,
        most: 1 << 20,
    }
}
/// The sizes are those that the original gives.
#[test]
fn sizes_become_what_was_asked_for() {
    let bytes = png::write(&picture(160, 120, Colors::Full), None, false);
    let resize = |width, height| Fit::Resize(Some(width), Some(height));
    let crop = |width, height| Fit::Crop(Some(width), Some(height));
    for (fit, angle, new) in [
        (resize(100, 100), 0, Some((100, 75))),
        (resize(100, 50), 0, Some((66, 50))),
        (Fit::Resize(Some(159), None), 0, Some((159, 119))),
        (Fit::Resize(None, Some(1)), 0, Some((1, 1))),
        (resize(160, 120), 0, None),
        (resize(100, 50), 90, Some((50, 66))),
        (crop(100, 50), 0, Some((100, 50))),
        (Fit::Crop(None, Some(50)), 0, Some((160, 50))),
        (crop(100, 50), 90, Some((75, 50))),
        (crop(200, 200), 0, None),
        (Fit::Any, 270, Some((120, 160))),
        (Fit::Any, 45, Some((160, 120))),
    ] {
        let own = change(&bytes, &how(fit, angle)).unwrap();
        let own = own.map(|bytes| size(&bytes).unwrap());
        assert_eq!(
            own.map(|(_, width, height)| (width, height)),
            new,
            "{fit:?} {angle}"
        );
    }
    let small = Change {
        most: 160 * 120 - 1,
        ..how(resize(10, 10), 0)
    };
    assert_eq!(change(&bytes, &small).unwrap_err(), TOO_LARGE);
}
/// Counterclockwise, as the original turns.
#[test]
fn turns_go_against_the_clock() {
    let mut own = picture(3, 2, Colors::Full);
    for (at, pixel) in (0u8..).zip(&mut own.pixels) {
        *pixel = [at, at, at, 255];
    }
    let bytes = png::write(&own, None, false);
    for (angle, new) in [
        (90, [2, 5, 1, 4, 0, 3]),
        (180, [5, 4, 3, 2, 1, 0]),
        (270, [3, 0, 4, 1, 5, 2]),
    ] {
        let bytes = change(&bytes, &how(Fit::Any, angle)).unwrap().unwrap();
        let own: Vec<u8> = back(&bytes).pixels.iter().map(|pixel| pixel[0]).collect();
        assert_eq!(own, new);
    }
}
/// A small JPEG comes quickly from fewer coefficients, and that is the mean of the large one.
#[test]
fn a_mean_of_a_jpeg_is_that_of_its_pixels() {
    let own = picture(256, 160, Colors::Full);
    for quality in [75, 95] {
        let bytes = jpeg::write(&own, quality, false);
        let whole = back(&bytes);
        for step in [2, 4, 8] {
            let (width, height) = (256 / step, 160 / step);
            let mut quick = reduce::Reducer::new(|_, _| (width, height), false);
            read(&bytes, Kind::Jpeg, 1 << 20, &mut quick).unwrap();
            let mut slow = reduce::Reducer::new(|_, _| (width, height), false);
            let shape = Shape {
                width: 256,
                height: 160,
                colors: Colors::Full,
            };
            slow.start(shape, 1).unwrap();
            whole.rows().for_each(|row| slow.row(row));
            let is = likeness(&quick.picture, &slow.picture);
            assert!(is > 40.0, "{step}: {is}");
        }
    }
}

/// Whatever a file says, there is an answer soon, and memory goes with the limit for the pixels.
fn damage(kind: Kind, good: &[Vec<u8>]) {
    bu_damage::run(kind.name(), 1500, 24 << 20, good, |bytes| {
        let bytes = &if kind == Kind::Png {
            sealed(bytes)
        } else {
            bytes.to_vec()
        };
        let how = Change {
            sharpen: 10,
            most: 1 << 18,
            ..how(Fit::Resize(Some(20), Some(30)), 90)
        };
        if let Ok(Some(new)) = change(bytes, &how) {
            assert!(size(&new).is_some());
        }
    });
}
/// The checksums of a PNG would hide the damage from all that is behind them.
fn sealed(bytes: &[u8]) -> Vec<u8> {
    let mut own = bytes.to_vec();
    let mut at = 8;
    while let Some(length) = own.get(at..).and_then(|rest| rest.first_chunk::<4>()) {
        let end = at + 8 + u32::from_be_bytes(*length) as usize;
        if end + 4 > own.len() {
            break;
        }
        let sum = bu_crc::crc32(0, &own[at + 4..end]);
        own[end..end + 4].copy_from_slice(&sum.to_be_bytes());
        at = end + 4;
    }
    own
}
#[test]
fn damaged_jpeg() {
    let own = picture(61, 45, Colors::Full);
    let good = [(80, false), (80, true), (95, false)];
    damage(
        Kind::Jpeg,
        &good.map(|(quality, is_interlaced)| jpeg::write(&own, quality, is_interlaced)),
    );
}
#[test]
fn damaged_png() {
    let own = picture(61, 45, Colors::Alpha);
    let few = picture(61, 45, Colors::Palette);
    let table = palette::Table::of(&few);
    let good = [
        png::write(&own, None, true),
        png::write(&few, Some(&table), false),
    ];
    damage(Kind::Png, &good);
}
#[test]
fn damaged_gif() {
    let own = picture(61, 45, Colors::Palette);
    damage(Kind::Gif, &[gif::write(&own, &palette::Table::of(&own))]);
}
#[test]
fn damaged_webp() {
    let own = picture(61, 45, Colors::Alpha);
    damage(
        Kind::Webp,
        &[
            webp::write(&own, 80),
            webp::write(&picture(61, 45, Colors::Full), 30),
        ],
    );
}
