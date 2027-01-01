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
                let bytes = jpeg::write(&own, quality, is_interlaced).unwrap();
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
                assert!(own.pixels == back(&png::write(&own, None, is_interlaced).unwrap()).pixels);
            }
            let own = picture(width, height, Colors::Palette);
            let table = palette::Table::of(&own, false);
            assert!(
                own.pixels == back(&png::write(&own, Some(&table), is_interlaced).unwrap()).pixels
            );
            assert!(own.pixels == back(&gif::write(&own, &table).unwrap()).pixels);
        }
    }
}
#[test]
fn webp_comes_back() {
    for (width, height) in SIZES {
        for colors in [Colors::Full, Colors::Alpha] {
            let own = picture(width, height, colors);
            for (quality, least) in [(100, 28.0), (80, 24.0), (1, 9.0)] {
                let new = back(&webp::write(&own, quality).unwrap());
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
    let table = palette::Table::of(&own, false);
    assert_eq!(table.colors.len(), 256);
    assert!(own.pixels == back(&gif::write(&own, &table).unwrap()).pixels);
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
    let bytes = png::write(&picture(160, 120, Colors::Full), None, false).unwrap();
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
    let bytes = png::write(&own, None, false).unwrap();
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
        let bytes = jpeg::write(&own, quality, false).unwrap();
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
        &good.map(|(quality, is_interlaced)| jpeg::write(&own, quality, is_interlaced).unwrap()),
    );
}
#[test]
fn damaged_png() {
    let own = picture(61, 45, Colors::Alpha);
    let few = picture(61, 45, Colors::Palette);
    let table = palette::Table::of(&few, false);
    let good = [
        png::write(&own, None, true).unwrap(),
        png::write(&few, Some(&table), false).unwrap(),
    ];
    damage(Kind::Png, &good);
}
#[test]
fn damaged_gif() {
    let own = picture(61, 45, Colors::Palette);
    damage(
        Kind::Gif,
        &[gif::write(&own, &palette::Table::of(&own, false)).unwrap()],
    );
}
#[test]
fn damaged_webp() {
    let own = picture(61, 45, Colors::Alpha);
    damage(
        Kind::Webp,
        &[
            webp::write(&own, 80).unwrap(),
            webp::write(&picture(61, 45, Colors::Full), 30).unwrap(),
            lossless(61, 45, &greens(&own)),
        ],
    );
}

/// A WebP of these chunks.
fn chunks(all: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    for (name, body) in all {
        out.extend(*name);
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(*body);
        out.resize(out.len().next_multiple_of(2), 0);
    }
    out
}
/// The body of a lossless WebP that has only greens, each as its value is packed.
fn lossless_body(width: usize, height: usize, packed: &[u8]) -> Vec<u8> {
    let size = (width - 1 | (height - 1) << 14) as u32;
    [&[0x2f], &size.to_le_bytes()[..], packed].concat()
}
fn lossless(width: usize, height: usize, greens: &[u8]) -> Vec<u8> {
    let packed = webp::pack::pack(greens, width);
    chunks(&[(b"VP8L", &lossless_body(width, height, &packed))])
}
fn greens(own: &Picture) -> Vec<u8> {
    own.pixels.iter().map(|pixel| pixel[1]).collect()
}
/// What counts is the size that the file says first, and a picture of another one is damaged.
#[test]
fn a_webp_has_the_size_of_its_canvas() {
    let canvas = |width: usize, height: usize| {
        let three = |value: usize| value.to_le_bytes()[..3].to_vec();
        [vec![0x10, 0, 0, 0], three(width - 1), three(height - 1)].concat()
    };
    // One color takes no bits, whatever the size is.
    let large = lossless_body(8191, 8191, &webp::pack::pack(&[0], 1));
    let small = lossless_body(200, 200, &webp::pack::pack(&[0], 1));
    let lossy = webp::write(&picture(64, 64, Colors::Full), 80).unwrap();
    let lossy = &lossy[20..];
    for (name, body, size, is_right) in [
        (b"VP8L", &large[..], 200, false),
        (b"VP8L", &small, 200, true),
        (b"VP8 ", lossy, 32, false),
        (b"VP8 ", lossy, 64, true),
    ] {
        let bytes = chunks(&[(b"VP8X", &canvas(size, size)), (name, body)]);
        let how = Change {
            most: 1 << 26,
            ..how(Fit::Any, 90)
        };
        bu_sys::measure::reset();
        let made = change(&bytes, &how);
        let most = bu_sys::measure::most();
        assert_eq!(made.is_ok(), is_right, "{size}");
        assert!(most < 4 << 20, "{size}: {most}");
    }
    // Without that head there is one picture, whatever comes behind it.
    let frame = [&[0; 16][..], &chunks(&[(b"VP8L", &small)])[12..]].concat();
    let own = picture(200, 200, Colors::Full);
    let first = webp::write(&own, 80).unwrap();
    let both = chunks(&[(b"VP8 ", &first[20..]), (b"ANMF", &frame)]);
    assert!(back(&both).pixels == back(&first).pixels);
}
/// What a file holds beside the picture counts too.
#[test]
fn files_with_much_beside_the_picture() {
    let own = picture(16, 16, Colors::Full);
    // Places to start again, far more of them than there are blocks.
    let mut jpeg = jpeg::write(&own, 80, false).unwrap();
    let end = jpeg.split_off(jpeg.len() - 2);
    jpeg.extend([0xff, 0xd0].repeat(2 << 20));
    jpeg.extend(end);
    // Data behind that of the picture.
    let mut png = png::write(&own, None, false).unwrap();
    let end = png.split_off(png.len() - 12);
    png.extend((8u32 << 20).to_be_bytes());
    png.extend(b"IDAT");
    png.resize(png.len() + (8 << 20) + 4, 0);
    png.extend(end);
    for bytes in [jpeg, sealed(&png)] {
        let how = how(Fit::Any, 90);
        let need = need(&bytes, &how);
        bu_sys::measure::reset();
        assert!(change(&bytes, &how).unwrap().is_some());
        let took = bu_sys::measure::most() as u64;
        assert!(took <= need, "{took} of {need}");
    }
}

/// The same soft edge near the top and near the bottom is further away than a distance can say.
#[test]
fn transparency_that_comes_back_far_away() {
    let mut own = picture(1024, 1100, Colors::Full);
    for y in [20, 1080] {
        for x in 0..40 {
            own.pixels[y * 1024 + 300 + x][3] = (7 * x) as u8;
        }
    }
    let new = back(&webp::write(&own, 1).unwrap());
    let pairs = own.pixels.iter().zip(&new.pixels);
    assert!(pairs.clone().all(|(one, other)| one[3] == other[3]));
}
/// Where the modes of all squares have no room, the picture gets cheaper ones, or is an error.
#[test]
fn modes_have_a_limit() {
    use webp::press;
    // Circles have edges in all directions.
    let mut own = picture(400, 400, Colors::Full);
    for (at, pixel) in own.pixels.iter_mut().enumerate() {
        let (x, y) = (at % 400, at / 400);
        *pixel = match (x * x + y * y).isqrt() / 9 % 2 {
            0 => [30, 30, 30, 255],
            _ => [220, 220, 220, 255],
        };
    }
    let size = |body: &[u8]| {
        let tag = u32::from_le_bytes([body[0], body[1], body[2], 0]);
        tag >> 5
    };
    let whole = press::write(&own, 95, press::ROOM).unwrap();
    let less = press::write(&own, 95, 11).unwrap();
    let sizes = (size(&whole), size(&less));
    assert!(sizes.0 >= 2048 && sizes.1 < 2048, "{sizes:?}");
    assert!(press::write(&own, 95, 4)
        .unwrap_err()
        .0
        .contains("too large"));
    let file = [
        b"RIFF\0\0\0\0WEBPVP8 ",
        &(less.len() as u32).to_le_bytes()[..],
        &less,
    ];
    let is = likeness(&own, &back(&file.concat()));
    assert!(is > 28.0, "{is}");
}
/// A number without room is an error of the picture, in each format.
#[test]
fn sizes_without_room_are_errors() {
    for (width, height) in [(65536, 1), (1, 65536)] {
        let own = picture(width, height, Colors::Palette);
        assert!(jpeg::write(&own, 75, false).is_err());
        assert!(gif::write(&own, &palette::Table::of(&own, true)).is_err());
        assert!(webp::write(&own, 75).is_err());
        assert!(own.pixels == back(&png::write(&own, None, false).unwrap()).pixels);
    }
}

/// A moving WebP with one picture in this place.
fn moving(still: &[u8], (width, height): (usize, usize), (left, top): (usize, usize)) -> Vec<u8> {
    let (_, wide, high) = size(still).unwrap();
    let three = |value: usize| value.to_le_bytes()[..3].to_vec();
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    let mut chunk = |name: &[u8], body: &[u8]| {
        out.extend(name);
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out.resize(out.len().next_multiple_of(2), 0);
    };
    let head = [vec![0x12, 0, 0, 0], three(width - 1), three(height - 1)];
    chunk(b"VP8X", &head.concat());
    chunk(b"ANIM", &[0; 6]);
    // The chunks of the picture without the head that says how large it is.
    let own = match &still[12..16] {
        b"VP8X" => &still[30..],
        _ => &still[12..],
    };
    let place = [left / 2, top / 2, wide - 1, high - 1, 100].map(three);
    let frame = [&place.concat(), &[0][..], own].concat();
    chunk(b"ANMF", &frame);
    chunk(b"ANMF", &frame);
    out
}
#[test]
fn the_first_picture_of_a_moving_webp() {
    for colors in [Colors::Full, Colors::Alpha] {
        let own = webp::write(&picture(40, 30, colors), 90).unwrap();
        let still = back(&own);
        assert!(back(&moving(&own, (40, 30), (0, 0))).pixels == still.pixels);
        let new = back(&moving(&own, (70, 50), (12, 8)));
        assert_eq!((new.width, new.height), (70, 50));
        for (y, row) in new.rows().enumerate() {
            for (x, pixel) in row.iter().enumerate() {
                let is_in = (12..52).contains(&x) && (8..38).contains(&y);
                let want = match is_in {
                    true => still.pixels[(y - 8) * 40 + x - 12],
                    false => [0; 4],
                };
                assert_eq!(*pixel, want, "{x} {y}");
            }
        }
        // One that hangs over the edge is no picture.
        let bad = moving(&own, (50, 50), (12, 8));
        assert!(read(&bad, Kind::Webp, 1 << 20, &mut Picture::empty()).is_err());
        let small = change(
            &moving(&own, (70, 50), (12, 8)),
            &how(Fit::Resize(Some(35), None), 0),
        );
        assert_eq!(size(&small.unwrap().unwrap()), Some((Kind::Webp, 35, 25)));
    }
}

/// A palette can have colors that hide a part of what is behind them.
#[test]
fn soft_colors_of_a_palette_stay() {
    let mut own = picture(64, 48, Colors::Palette);
    for (at, pixel) in own.pixels.iter_mut().enumerate() {
        let hides = (at % 64 * 4) as u8;
        *pixel = if hides == 0 {
            [0; 4]
        } else {
            [40, 80, 200, hides]
        };
        if at >= 64 * 40 {
            *pixel = [255, 0, 0, 255];
        }
    }
    let table = palette::Table::of(&own, false);
    let bytes = png::write(&own, Some(&table), false).unwrap();
    assert_eq!(bytes[25], 3);
    assert!(back(&bytes).pixels == own.pixels);
    // Turned, each pixel is what it was.
    let new = change(&bytes, &how(Fit::Any, 180)).unwrap().unwrap();
    let mut turned = back(&new).pixels;
    turned.reverse();
    assert!(new[25] == 3 && turned == own.pixels);
    // Smaller, with more colors than a palette has, it is as soft as before.
    for pixel in &mut own.pixels[..64 * 20] {
        pixel[0] = pixel[3] / 2;
    }
    let bytes = png::write(&own, None, false).unwrap();
    let mut few = back(&bytes);
    few.colors = Colors::Palette;
    let mut random = bu_damage::Random(9);
    for pixel in &mut few.pixels[..64 * 40] {
        pixel[1] = pixel[1].wrapping_add(random.below(40) as u8);
        if pixel[3] == 0 {
            *pixel = [0; 4];
        }
    }
    let table = palette::Table::of(&few, false);
    assert!(table.colors.len() > 200);
    let new = back(&png::write(&few, Some(&table), false).unwrap());
    for (one, other) in few.pixels.iter().zip(&new.pixels) {
        assert!(one[3].abs_diff(other[3]) <= 24, "{one:?} {other:?}");
        assert_eq!(one[3] == 255, other[3] == 255);
        assert_eq!(one[3] == 0, other[3] == 0);
    }
    // A GIF has none of that.
    let table = palette::Table::of(&few, true);
    assert!(table.colors.iter().all(|color| matches!(color[3], 0 | 255)));
}

/// A JPEG with the mark of a camera that says how it was held.
fn held(bytes: &[u8], way: u8, is_little: bool) -> Vec<u8> {
    let two = |value: u16| match is_little {
        true => value.to_le_bytes(),
        false => value.to_be_bytes(),
    };
    let four = |value: u32| match is_little {
        true => value.to_le_bytes(),
        false => value.to_be_bytes(),
    };
    let mut body = b"Exif\0\0".to_vec();
    body.extend(if is_little { b"II" } else { b"MM" });
    body.extend(two(42));
    body.extend(four(8));
    body.extend(two(2));
    // Another entry comes first.
    for (tag, value) in [(0x100, 7), (0x112, u16::from(way))] {
        body.extend(two(tag));
        body.extend(two(3));
        body.extend(four(1));
        body.extend(two(value));
        body.extend(two(0));
    }
    body.extend(four(0));
    let length = (body.len() as u16 + 2).to_be_bytes();
    [&bytes[..2], &[0xff, 0xe1], &length, &body, &bytes[2..]].concat()
}
/// Each way to hold a camera gives the same picture, which stands upright, without the mark.
#[test]
fn pictures_stand_upright() {
    let own = picture(96, 64, Colors::Full);
    // Where a pixel of the upright picture is in the file: Table 6 of the text.
    type Place = fn(usize, usize, usize, usize) -> (usize, usize);
    let ways: [Place; 8] = [
        |x, y, _, _| (x, y),
        |x, y, w, _| (w - 1 - x, y),
        |x, y, w, h| (w - 1 - x, h - 1 - y),
        |x, y, _, h| (x, h - 1 - y),
        |x, y, _, _| (y, x),
        |x, y, w, _| (y, w - 1 - x),
        |x, y, w, h| (h - 1 - y, w - 1 - x),
        |x, y, _, h| (h - 1 - y, x),
    ];
    for (way, place) in (1u8..).zip(ways) {
        let mut file = own.clone();
        if way > 4 {
            (file.width, file.height) = (64, 96);
        }
        for y in 0..64 {
            for x in 0..96 {
                let (to, row) = place(x, y, 96, 64);
                file.pixels[row * file.width + to] = own.pixels[y * 96 + x];
            }
        }
        for is_little in [true, false] {
            let bytes = held(&jpeg::write(&file, 95, false).unwrap(), way, is_little);
            assert_eq!(jpeg::orientation(&bytes), way);
            let how = how(Fit::Resize(Some(48), Some(60)), 0);
            let new = change(&bytes, &how).unwrap().unwrap();
            assert_eq!(jpeg::orientation(&new), 1);
            let new = back(&new);
            assert_eq!((new.width, new.height), (48, 32), "{way}");
            let mut small = reduce::Reducer::new(|_, _| (48, 32), false);
            let shape = Shape {
                width: 96,
                height: 64,
                colors: Colors::Full,
            };
            small.start(shape, 1).unwrap();
            own.rows().for_each(|row| small.row(row));
            let is = likeness(&small.picture, &new);
            assert!(is > 26.0, "{way}: {is}");
            // One that fits as people see it stays as it is, with its mark.
            let how = Change {
                fit: Fit::Resize(Some(96), Some(64)),
                ..how
            };
            assert_eq!(change(&bytes, &how), Ok(None));
        }
    }
    // A mark that makes no sense says nothing.
    let bytes = jpeg::write(&own, 80, false).unwrap();
    assert_eq!(jpeg::orientation(&held(&bytes, 9, true)), 1);
    // Only the first one counts, and only an entry that is there as a whole.
    let twice = held(&held(&bytes, 6, true), 9, true);
    assert_eq!(jpeg::orientation(&twice), 1);
    let entry =
        b"\xff\xd8\xff\xe1\0\x22Exif\0\0II*\0\x08\0\0\0\xff\xff\x12\x01\x03\0\x01\0\0\0\x06\0\0\0";
    assert_eq!(jpeg::orientation(entry), 6);
    assert_eq!(jpeg::orientation(&entry[..entry.len() - 1]), 1);
}

/// The head of a file alone gets no memory for the pixels that it names.
#[test]
fn a_head_alone_gets_nothing() {
    let mut random = bu_damage::Random(1);
    let small = |colors| picture(8, 8, colors);
    let table = |own: &Picture| palette::Table::of(own, false);
    let (gray, full) = (small(Colors::Palette), small(Colors::Full));
    let [high, low] = 8192u16.to_be_bytes();
    let mut files = Vec::new();
    for is_interlaced in [false, true] {
        for own in [
            png::write(&gray, Some(&table(&gray)), is_interlaced).unwrap(),
            png::write(&full, None, is_interlaced).unwrap(),
        ] {
            let mut own = own;
            own[16..24].copy_from_slice(&[0, 0, high, low, 0, 0, high, low]);
            files.push((Kind::Png, sealed(&own)));
        }
        let mut own = jpeg::write(&full, 75, is_interlaced).unwrap();
        let frame = own
            .windows(2)
            .position(|pair| pair == [0xff, 0xc0 | u8::from(is_interlaced) << 1]);
        let frame = frame.unwrap();
        own[frame + 5..frame + 9].copy_from_slice(&[high, low, high, low]);
        files.push((Kind::Jpeg, own));
    }
    let mut own = gif::write(&gray, &table(&gray)).unwrap();
    own[6..10].copy_from_slice(&[low, high, low, high]);
    let frame = own
        .windows(9)
        .position(|own| own == [0x2c, 0, 0, 0, 0, 8, 0, 8, 0]);
    let frame = frame.unwrap();
    own[frame + 5..frame + 9].copy_from_slice(&[low, high, low, high]);
    files.push((Kind::Gif, own));
    let mut own = webp::write(&full, 80).unwrap();
    own[26..30].copy_from_slice(&[low, high, low, high]);
    files.push((Kind::Webp, own));
    for (kind, bytes) in files {
        assert_eq!(size(&bytes), Some((kind, 8192, 8192)));
        for fit in [Fit::Any, Fit::Resize(Some(20 + random.below(20)), None)] {
            bu_sys::measure::reset();
            let how = Change {
                most: 1 << 26,
                ..how(fit, 180)
            };
            assert!(change(&bytes, &how).is_err(), "{kind:?}");
            let most = bu_sys::measure::most();
            assert!(most < 1 << 20, "{kind:?}: {most}");
            let needs = need(&bytes, &how);
            assert!(fit != Fit::Any || needs > 1 << 27, "{kind:?}: {needs}");
        }
    }
}

/// A picture of any size, with colors and transparency of any kind.
fn any(random: &mut bu_damage::Random, most: usize) -> Picture {
    let side = |random: &mut bu_damage::Random| {
        let most = [9, 70, 300, most][random.below(4)].min(most);
        1 + random.below(most)
    };
    let (width, height) = (side(random), side(random));
    let mut own = picture(width, height, Colors::Alpha);
    let (colors, clear) = (random.below(5), random.below(7));
    let few: Vec<Pixel> = (0..1 + random.below(300))
        .map(|_| (random.next() as u32).to_le_bytes())
        .collect();
    let (step, at) = (1 + random.below(40), random.below(1 << 20));
    for (place, pixel) in own.pixels.iter_mut().enumerate() {
        let (x, y) = (place % width, place / width);
        let hides = pixel[3];
        match colors {
            0 => (),
            1 => *pixel = few[(x / step + y / step) % few.len()],
            2 => *pixel = few[random.below(few.len())],
            3 => *pixel = (random.next() as u32).to_le_bytes(),
            _ => *pixel = few[0],
        }
        pixel[3] = match clear {
            0 | 1 => 255,
            2 => hides,
            3 => random.next() as u8,
            // The same soft edges here and there.
            4 => match (place + at) % (1 << 20 | 77) {
                far @ 0..60 => (4 * far) as u8,
                _ => 255,
            },
            5 => [0, 255][(x / step + y / 7) % 2],
            _ => few[(x / step) % few.len()][3],
        };
    }
    own
}
/// Whatever a writer gets, its file is what went in, and no change of that needs more memory than
/// `need` says. By hand, DAMAGE="SEED SECONDS" goes on for that long, with larger pictures.
#[test]
fn each_reader_knows_what_each_writer_says() {
    let own = std::env::var("DAMAGE").unwrap_or_default();
    let mut own = own.split(' ').filter_map(|word| word.parse::<u64>().ok());
    let (seed, time) = (own.next().unwrap_or(1), own.next());
    let start = std::time::Instant::now();
    let mut number = 0u64;
    while match time {
        Some(time) => start.elapsed().as_secs() < time,
        None => number < 300,
    } {
        let random = &mut bu_damage::Random(seed.rotate_left(40) ^ number);
        let told = format!("picture {number} of seed {seed}");
        number += 1;
        let kind = [Kind::Jpeg, Kind::Png, Kind::Gif, Kind::Webp][random.below(4)];
        let own = any(random, if time.is_some() { 2600 } else { 200 });
        let (quality, is_interlaced) = (1 + random.below(100) as u8, random.below(2) == 1);
        let has_table = kind == Kind::Gif || random.below(2) == 1;
        let table = has_table.then(|| palette::Table::of(&own, kind == Kind::Gif));
        let is_exact = table.as_ref().is_none_or(|table| {
            let pairs = own.pixels.iter().zip(&table.places);
            let mut pairs = pairs.map(|(own, place)| (own, table.colors[usize::from(*place)]));
            pairs.all(|(own, color)| *own == color || own[3] == 0 && color[3] == 0)
        });
        let mut bytes = match (kind, &table) {
            (Kind::Jpeg, _) => jpeg::write(&own, quality, is_interlaced),
            (Kind::Png, table) => png::write(&own, table.as_ref(), is_interlaced),
            (Kind::Gif, Some(table)) => gif::write(&own, table),
            _ => webp::write(&own, quality),
        }
        .unwrap();
        let new = back(&bytes);
        let mut pairs = own.pixels.iter().zip(&new.pixels);
        assert!(
            match (kind, &table) {
                (Kind::Jpeg, _) => new.pixels.iter().all(|pixel| pixel[3] == 255),
                (Kind::Webp, _) => pairs.all(|(one, other)| one[3] == other[3]),
                (_, Some(table)) => {
                    let mut pairs = new.pixels.iter().zip(&table.places);
                    pairs.all(|(own, place)| {
                        let color = table.colors[usize::from(*place)];
                        *own == color || own[3] == 0 && color[3] == 0
                    })
                }
                _ => is_exact && pairs.all(|(one, other)| one == other),
            },
            "{told}: {kind:?} {}x{}",
            own.width,
            own.height
        );
        match kind {
            Kind::Jpeg => bytes = held(&bytes, 1 + random.below(8) as u8, is_interlaced),
            Kind::Webp => {
                if random.below(3) == 0 {
                    bytes = lossless(own.width, own.height, &greens(&own));
                }
                if random.below(2) == 1 {
                    let place = (2 * random.below(40), 2 * random.below(40));
                    let more = (own.width + place.0, own.height + place.1);
                    bytes = moving(&bytes, more, place);
                }
            }
            _ => (),
        }
        let mut limit = |size: usize| match random.below(3) {
            0 => None,
            _ => Some(1 + random.below(size + size / 2)),
        };
        let limits = (limit(own.width), limit(own.height));
        let how = Change {
            fit: match random.below(3) {
                0 => Fit::Any,
                1 => Fit::Resize(limits.0, limits.1),
                _ => Fit::Crop(limits.0, limits.1),
            },
            angle: [0, 90, 180, 270][random.below(4)],
            sharpen: [0, 0, 20, 400][random.below(4)],
            keeps_holes: random.below(4) > 0,
            is_interlaced: random.below(2) == 1,
            quality: 1 + random.below(100) as u8,
            most: 1 << 24,
        };
        let need = need(&bytes, &how);
        bu_sys::measure::reset();
        let made = change(&bytes, &how).unwrap();
        let took = bu_sys::measure::most() as u64;
        assert!(
            took <= need,
            "{told}: {kind:?} {}x{} {how:?}: {took} of {need}",
            own.width,
            own.height
        );
        if let Some(new) = made {
            assert_eq!(
                Kind::of(&[&new[..], &[0; 16]].concat()),
                Some(kind),
                "{told}"
            );
            back(&new);
        }
    }
    bu_sys::println!("{number} pictures of seed {seed}");
}
