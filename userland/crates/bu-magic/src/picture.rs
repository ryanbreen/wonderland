//! Pictures other than PNG, JPEG, and GIF.
use crate::{be16, be32, hex, image, le16, le32, say, string, Match};

/// Runs the tests that need a signature.
pub fn identify(head: &[u8]) -> Option<Match> {
    tiff_match(head)
        .or_else(|| raw(head))
        .or_else(|| bmp(head))
        .or_else(|| os2(head))
        .or_else(|| photoshop(head))
        .or_else(|| gimp(head))
        .or_else(|| jpeg2000(head))
        .or_else(|| jpeg_xl(head))
        .or_else(|| djvu(head))
        .or_else(|| exr(head))
        .or_else(|| mac_icon(head))
        .or_else(|| dds(head))
        .or_else(|| ktx(head))
        .or_else(|| qoi(head))
        .or_else(|| farbfeld(head))
        .or_else(|| sun(head))
        .or_else(|| fits(head))
        .or_else(|| dicom(head))
        .or_else(|| dpx(head))
        .or_else(|| metafile(head))
        .or_else(|| small(head))
        .or_else(|| portable(head))
        .or_else(|| xwd(head))
        .or_else(|| sgi(head))
        .or_else(|| pict(head))
}

/// The tests without a real signature, which come after all the others.
pub fn guess(head: &[u8]) -> Option<Match> {
    icon(head).or_else(|| pcx(head)).or_else(|| targa(head))
}

/// Adobe, TIFF 6.0, section 2: the header, and an image file directory of
/// 12-byte entries. Each one has a tag, a type, a count, and a value or offset.
pub fn tiff(head: &[u8]) -> Option<Vec<u8>> {
    let little = match head.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let word = |at| {
        if little {
            le16(head, at)
        } else {
            be16(head, at)
        }
    };
    let long = |at| {
        if little {
            le32(head, at)
        } else {
            be32(head, at)
        }
    };
    let mut text = b"TIFF image data, ".to_vec();
    text.extend(if little {
        &b"little-endian"[..]
    } else {
        b"big-endian"
    });
    let Some((start, entries)) = long(4).and_then(|at| Some((at as usize, word(at as usize)?)))
    else {
        return Some(text);
    };
    say!(text, ", direntries={entries}");
    for entry in 0..usize::from(entries) {
        let at = start + 2 + 12 * entry;
        let Some(tag) = word(at) else { break };
        // Values of more than four bytes in all are at an offset, and others in the
        // entry itself, from its first byte on. Without the bytes, nothing is said.
        let size = match word(at + 2) {
            Some(1 | 2 | 6 | 7) => 1,
            Some(3 | 8) => 2,
            Some(4 | 9 | 11) => 4,
            _ => 8,
        };
        let inside = long(at + 4).is_some_and(|count| u64::from(count) * size <= 4);
        let place = if inside {
            at + 8
        } else {
            long(at + 8).map_or(head.len(), |at| at as usize)
        };
        let value = match size {
            1 => head.get(place).map(|&n| n.into()),
            2 => word(place).map(u32::from),
            4 => long(place),
            _ => None,
        };
        // Two numbers of four bytes, with at most two digits of the quotient.
        let ratio = || {
            let (over, under) = (long(place)?, long(place + 4)?);
            let ratio = f64::from(over) / f64::from(under);
            (size == 8 && under != 0).then(|| (ratio * 100.0).round() / 100.0)
        };
        let number = |text: &mut Vec<u8>, name: &str| {
            if let Some(value) = value {
                say!(text, ", {name}={value}");
            }
        };
        // Appendix A lists the tags. The reference stops at one that it does not
        // describe, unless it is among the last in this list.
        match tag {
            256 => number(&mut text, "width"),
            257 => number(&mut text, "height"),
            258 => number(&mut text, "bps"),
            259 | 262 | 274 if value.is_none() => {}
            259 => {
                text.extend(b", compression=");
                // Section 8, "Compression", TIFF Technical Note 2, and the
                // registry of the TIFF tag reference.
                let name: &[u8] = match value.unwrap_or(0) {
                    1 => b"none",
                    2 => b"huffman",
                    3 => b"bi-level group 3",
                    4 => b"bi-level group 4",
                    5 => b"LZW",
                    6 => b"JPEG (old)",
                    7 => b"JPEG",
                    8 => b"deflate",
                    9 => b"JBIG, ITU-T T.85",
                    10 => b"JBIG, ITU-T T.43",
                    32766 => b"NeXT RLE 2-bit",
                    32773 => b"PackBits (Macintosh RLE)",
                    32809 => b"Thunderscan RLE",
                    32895 => b"RasterPadding (CT or MP)",
                    32946 => b"Deflate (PKZIP)",
                    34661 => b"JBIG",
                    34712 => b"JPEG2000",
                    0 => b"(unknown 0)",
                    value => {
                        say!(text, "(unknown {value:#x})");
                        b""
                    }
                };
                text.extend(name);
            }
            262 => {
                text.extend(b", PhotometricInterpretation=");
                match value.unwrap_or(0) {
                    0 => text.extend(b"WhiteIsZero"),
                    1 => text.extend(b"BlackIsZero"),
                    2 => text.extend(b"RGB"),
                    3 => text.extend(b"RGB Palette"),
                    4 => text.extend(b"Transparency Mask"),
                    5 => text.extend(b"CMYK"),
                    6 => text.extend(b"YCbCr"),
                    8 => text.extend(b"CIELab"),
                    value => say!(text, "(unknown={value:#x})"),
                }
            }
            274 => {
                text.extend(b", orientation=");
                match value.unwrap_or(0) {
                    1 => text.extend(b"upper-left"),
                    3 => text.extend(b"lower-right"),
                    6 => text.extend(b"upper-right"),
                    8 => text.extend(b"lower-left"),
                    9 => text.extend(b"undefined"),
                    value => say!(text, "[*{value}*]"),
                }
            }
            282 | 283 => {
                let name = if tag == 282 { 'x' } else { 'y' };
                if let Some(ratio) = ratio() {
                    say!(text, ", {name}resolution={ratio}");
                }
            }
            296 => number(&mut text, "resolutionunit"),
            34853 => text.extend(b", GPS-Data"),
            269 | 270 | 271 | 272 | 305 | 306 | 316 | 33432 => {
                let name = match tag {
                    269 => "name",
                    270 => "description",
                    271 => "manufacturer",
                    272 => "model",
                    305 => "software",
                    306 => "datetime",
                    316 => "hostcomputer",
                    _ => "copyright",
                };
                if let Some(value) = head.get(place..).filter(|rest| !rest.is_empty()) {
                    say!(text, ", {name}=");
                    text.extend(string(value, 127));
                }
            }
            254 | 266 | 273 | 318 | 319 | 529 | 531 | 532 | 34665 => {}
            _ => break,
        }
    }
    Some(text)
}

fn tiff_match(head: &[u8]) -> Option<Match> {
    // Canon's CR2 puts its own mark after the header.
    if head.starts_with(b"II*\0") && head.get(8..10) == Some(b"CR") {
        let text = format!(
            "Canon CR2 raw image data, version {}.{}",
            head.get(10)?,
            head.get(11)?
        );
        return Some(Match::new(text, "image/x-canon-cr2"));
    }
    if let Some(text) = tiff(head) {
        return Some(Match::new(text, "image/tiff").extensions("tif/tiff"));
    }
    // BigTIFF is TIFF with 8-byte offsets, and the number 43 in place of 42.
    let order = match head.get(..4)? {
        b"II+\0" => "little",
        b"MM\0+" => "big",
        _ => return None,
    };
    let text = format!("Big TIFF image data, {order}-endian");
    Some(Match::new(text, "image/tiff"))
}

/// The raw files of cameras. Each has a mark of its maker in the first bytes.
fn raw(head: &[u8]) -> Option<Match> {
    if head.starts_with(b"IIRO") {
        let text = "Olympus ORF raw image data, little-endian";
        return Some(Match::new(text, "image/x-olympus-orf"));
    }
    if head.starts_with(b"II\x1a\0\0\0HEAPCCDR") {
        let text = format!(
            "Canon CIFF raw image data, version {}.{}",
            le16(head, 16)?,
            le16(head, 14)?
        );
        return Some(Match::new(text, "image/x-canon-crw"));
    }
    let raf = head.strip_prefix(b"FUJIFILMCCD-RAW ")?;
    let mut text = b"Fujifilm RAF raw image data, format version ".to_vec();
    text.extend(string(raf.get(..4)?, 4));
    text.extend(b", camera ");
    text.extend(string(raf.get(12..)?, 32));
    Some(Match::new(text, "image/x-fuji-raf").extensions("raf"))
}

/// Microsoft, "Bitmap Storage": a file header of 14 bytes, and one of several
/// information headers, which begins with its own size.
fn bmp(head: &[u8]) -> Option<Match> {
    if !head.starts_with(b"BM") {
        return None;
    }
    let size = le32(head, 14)?;
    let mut text = b"PC bitmap, ".to_vec();
    let mut unknown = false;
    let name: &[u8] = match size {
        12 => b"OS/2 1.x format",
        64 => b"OS/2 2.x format",
        40 => b"Windows 3.x format",
        52 => b"Adobe Photoshop",
        56 => b"Adobe Photoshop with alpha channel mask",
        108 => b"Windows 95/NT4 and newer format",
        124 => b"Windows 98/2000 and newer format",
        // OS/2 2.x allows any part of its header of 64 bytes.
        16 | 24 | 48 => {
            say!(text, "OS/2 2.x format (DIB header size={size})");
            unknown = size != 16;
            b""
        }
        _ => return None,
    };
    text.extend(name);
    if unknown {
        return Some(Match::new(text, "application/octet-stream"));
    }
    let mut names = "bmp";
    if size == 12 {
        if let (Some(w), Some(h), Some(depth)) = (le16(head, 18), le16(head, 20), le16(head, 24)) {
            say!(text, ", {w} x {h} x {depth}");
        }
    } else if let (Some(w), Some(h), Some(depth)) = (le32(head, 18), le32(head, 22), le16(head, 28))
    {
        say!(text, ", {} x {} x {depth}", w as i32, h as i32);
        let long = |at| le32(head, at).filter(|&n| n != 0);
        if size == 40 {
            if let Some(kind) = long(30) {
                say!(text, ", {kind} compression");
            }
            if let Some(bytes) = long(34) {
                say!(text, ", image size {bytes}");
            }
            if let Some(x) = long(38) {
                let y = le32(head, 42).unwrap_or(0);
                say!(text, ", resolution {} x {} px/m", x as i32, y as i32);
            }
            if let Some(colors) = long(50) {
                say!(text, ", {colors} important colors");
            }
            // The bitmaps of icons are small.
            if w <= 48 && h <= 48 {
                names = if long(30) == Some(2) {
                    "bmp/rle"
                } else {
                    "bmp/ico"
                };
            }
        }
    } else {
        names = "";
    }
    let (bytes, offset) = (le32(head, 2)?, le32(head, 10)?);
    say!(text, ", cbSize {bytes}, bits offset {offset}");
    Some(Match::new(text, "image/bmp").extensions(names))
}

/// IBM, "OS/2 Bitmap File Format": icons and arrays share the bitmap's header.
fn os2(head: &[u8]) -> Option<Match> {
    let (size, offset) = (le32(head, 2)?, le32(head, 10)?);
    let (x, y) = (le16(head, 6)?, le16(head, 8)?);
    if offset > 1 << 16 || !matches!(le32(head, 14)?, 12 | 16 | 24 | 40 | 48 | 64) {
        return None;
    }
    let text = match &head[..2] {
        b"IC" => format!("OS/2 icon, cbSize {size}, hotspot {x}x{y}, bits offset {offset}"),
        b"CI" => format!("OS/2, hotspot {x}x{y}, cbSize {size}, bits offset {offset}"),
        _ => return None,
    };
    Some(Match::new(text, "image/x-os2-ico").extensions("ico"))
}

/// Adobe Photoshop File Formats Specification, "File Header Section".
fn photoshop(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"8BPS")?;
    let (name, extension) = match be16(header, 0)? {
        1 => ("Adobe Photoshop Image", "psd"),
        2 => ("Adobe Photoshop Image (PSB)", "psb"),
        _ => return None,
    };
    let (channels, height, width) = (be16(header, 8)?, be32(header, 10)?, be32(header, 14)?);
    let (depth, mode) = (be16(header, 18)?, be16(header, 20)?);
    let mode = match mode {
        0 => " bitmap",
        1 => " grayscale",
        2 => " indexed",
        3 if channels == 4 => " RGBA",
        3 => " RGB",
        4 => " CMYK",
        7 => " multichannel",
        8 => " duotone",
        9 => " lab",
        _ => "",
    };
    let mut text = format!("{name}, {width} x {height},{mode},");
    match channels {
        1 => text += &format!(" {depth}-bit channel"),
        _ => text += &format!(" {channels}x {depth}-bit channels"),
    }
    Some(Match::new(text, "image/vnd.adobe.photoshop").extensions(extension))
}

/// GIMP, "Specification of the XCF file format", "Header".
fn gimp(head: &[u8]) -> Option<Match> {
    let version = head.strip_prefix(b"gimp xcf ")?;
    let mut text = b"GIMP XCF image data, version ".to_vec();
    match version.get(..5)? {
        b"file\0" => text.push(b'0'),
        [b'v', number @ .., 0] => text.extend(number),
        _ => return None,
    }
    if let (Some(w), Some(h), Some(kind)) = (be32(head, 14), be32(head, 18), be32(head, 22)) {
        say!(text, ", {w} x {h},");
        text.extend_from_slice(match kind {
            0 => b" RGB Color",
            1 => b" Greyscale",
            2 => b" Indexed Color",
            _ => b" Unknown Image Type.",
        });
    }
    Some(Match::new(text, "image/x-xcf").extensions("xcf"))
}

/// ITU-T T.800 Annex I.5.1 and I.5.2 (JP2), and Annex A.4 and A.5 (codestream).
fn jpeg2000(head: &[u8]) -> Option<Match> {
    if head.starts_with(b"\xff\x4f\xff\x51\0") {
        let answer = Match::new("JPEG 2000 codestream", "image/x-jp2-codestream");
        return Some(answer.extensions("jpc/j2c/j2k"));
    }
    let kind = head.strip_prefix(b"\0\0\0\x0cjP  \r\n\x87\n")?;
    let (text, mime, extensions) = match kind.get(8..12)? {
        b"jp2 " => ("JPEG 2000 Part 1 (JP2)", "image/jp2", "jp2"),
        b"jpx " => ("JPEG 2000 Part 2 (JPX)", "image/jpx", "jpf/jpx"),
        b"mjp2" => ("JPEG 2000 Part 3 (MJ2)", "video/mj2", "mj2/mjp2"),
        b"jpm " => ("JPEG 2000 Part 6 (JPM)", "image/jpm", "jpm"),
        _ => return Some(Match::new("JPEG 2000 image", "application/octet-stream")),
    };
    Some(Match::new(text, mime).extensions(extensions))
}

/// ISO/IEC 18181-2: the codestream alone, or in a box structure.
fn jpeg_xl(head: &[u8]) -> Option<Match> {
    let text = if head.starts_with(b"\xff\x0a") {
        "JPEG XL codestream"
    } else if head.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
        "JPEG XL container"
    } else {
        return None;
    };
    Some(Match::new(text, "image/jxl").extensions("jxl"))
}

/// LizardTech, "DjVu3 File Format", section 8: an IFF form after four bytes.
fn djvu(head: &[u8]) -> Option<Match> {
    let form = head.strip_prefix(b"AT&TFORM")?;
    let text = match form.get(4..8)? {
        b"DJVM" => "DjVu multiple page document",
        b"DJVU" => "DjVu image or single page document",
        b"DJVI" => "DjVu shared document",
        b"THUM" => "DjVu page thumbnails",
        _ => return None,
    };
    Some(Match::new(text, "image/vnd.djvu"))
}

/// "OpenEXR File Layout": a magic number, a version, flags, and attributes. Each
/// attribute has a name, the name of a type, a size, and a value.
fn exr(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"\x76\x2f\x31\x01")?;
    let (version, flags) = (header.first()?, header.get(1)?);
    let storage = if flags & 2 != 0 { "tiled" } else { "scanline" };
    let mut text = format!("OpenEXR image data, version {version}, storage: {storage}");
    let mut rest = header.get(4..)?;
    let mut found = [None; 4];
    while let Some((name, after)) = cstring(rest).filter(|(name, _)| !name.is_empty()) {
        let Some((_, after)) = cstring(after) else {
            break;
        };
        let value = le32(after, 0).and_then(|size| after.get(4..4 + size as usize));
        let Some(value) = value else { break };
        let slot = match name {
            b"compression" => 0,
            b"dataWindow" => 1,
            b"displayWindow" => 2,
            b"lineOrder" => 3,
            _ => 4,
        };
        if let Some(slot) = found.get_mut(slot) {
            *slot = Some(value);
        }
        rest = &after[4 + value.len()..];
    }
    const METHODS: [&str; 10] = [
        "none", "rle", "zips", "zip", "piz", "pxr24", "b44", "b44a", "dwaa", "dwab",
    ];
    let method = found[0].and_then(|value| METHODS.get(usize::from(*value.first()?)));
    if let Some(method) = method {
        text += &format!(", compression: {method}");
    }
    for (value, name) in [(found[1], "dataWindow"), (found[2], "displayWindow")] {
        let corner = |i: usize| Some(le32(value?, 4 * i)? as i32);
        if let (Some(a), Some(b), Some(c), Some(d)) = (corner(0), corner(1), corner(2), corner(3)) {
            text += &format!(", {name}: ({a} {b})-({c} {d})");
        }
    }
    const ORDERS: [&str; 3] = ["increasing y", "decreasing y", "random y"];
    let order = found[3].and_then(|value| ORDERS.get(usize::from(*value.first()?)));
    if let Some(order) = order {
        text += &format!(", lineOrder: {order}");
    }
    Some(Match::new(text, "image/x-exr"))
}

fn cstring(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = bytes.iter().position(|&b| b == 0)?;
    Some((&bytes[..end], &bytes[end + 1..]))
}

/// Apple, "Icon Services Reference", IconFamilyResource: a type and a size, and
/// then elements that have both, too.
fn mac_icon(head: &[u8]) -> Option<Match> {
    let family = head.strip_prefix(b"icns")?;
    let mut text = format!("Mac OS X icon, {} bytes", be32(family, 0)?).into_bytes();
    if let Some(kind) = family.get(4..8) {
        text.extend(b", \"");
        text.extend(kind);
        text.extend(b"\" type");
    }
    Some(Match::new(text, "image/x-icns").extensions("icns"))
}

/// Microsoft, "DDS_HEADER structure" and "DDS_PIXELFORMAT structure".
fn dds(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"DDS ")?;
    if le32(header, 0)? != 124 {
        return None;
    }
    let (height, width) = (le32(header, 8)?, le32(header, 12)?);
    let mut text = format!("Microsoft DirectDraw Surface (DDS): {width} x {height}").into_bytes();
    let (flags, code) = (le32(header, 76)?, header.get(80..84)?);
    if code == b"DX10" {
        text.extend(b", DXGI format:");
        if let Some(name) = dxgi(le32(header, 124)?) {
            say!(text, " {name}");
        }
    } else if flags & 4 != 0 {
        text.extend(b", compressed using ");
        text.extend(string(code, 4));
    } else if let Some(depth) = le32(header, 84).filter(|&n| n != 0) {
        say!(text, ", {depth}-bit color");
        let masks = [88, 92, 96, 100].map(|at| le32(header, at).unwrap_or(0));
        let named = COLORS
            .iter()
            .find(|color| (color.0, color.1) == (depth, masks));
        let words = match flags {
            _ if flags & 0x40 != 0 => named.map_or("", |color| color.2),
            _ if flags & 0x20000 != 0 => ", luminance",
            _ if flags & 2 != 0 => ", alpha only",
            _ if flags & 0x200 != 0 => ", YUV",
            _ => "",
        };
        text.extend(words.bytes());
    }
    Some(Match::new(text, "application/octet-stream"))
}

/// The bits of a pixel, the masks of red, green, blue, and alpha, and what the format is
/// called: the table of common formats in the same guide.
const COLORS: [(u32, [u32; 4], &str); 13] = [
    (32, [0xff_0000, 0xff00, 0xff, 0xff00_0000], ", ARGB8888"),
    (32, [0xff_0000, 0xff00, 0xff, 0], ", xRGB8888"),
    (32, [0xff, 0xff00, 0xff_0000, 0xff00_0000], ", ABGR8888"),
    (32, [0xff, 0xff00, 0xff_0000, 0], ", xBGR8888"),
    (
        32,
        [0x3ff, 0xf_fc00, 0x3ff0_0000, 0xc000_0000],
        ", A2B10G10R10",
    ),
    (
        32,
        [0x3ff0_0000, 0xf_fc00, 0x3ff, 0xc000_0000],
        ", A2R10G10B10",
    ),
    (32, [0xffff, 0xffff_0000, 0, 0], ", G16R16"),
    (24, [0xff_0000, 0xff00, 0xff, 0], ", RGB888"),
    (24, [0xff, 0xff00, 0xff_0000, 0], ", BGR888"),
    (16, [0xf800, 0x7e0, 0x1f, 0], ", RGB565"),
    (16, [0x7c00, 0x3e0, 0x1f, 0x8000], ", ARGB1555"),
    (16, [0x7c00, 0x3e0, 0x1f, 0], ", RGB555"),
    (16, [0xf00, 0xf0, 0xf, 0xf000], ", ARGB4444"),
];

/// Microsoft, "DXGI_FORMAT enumeration": the formats that textures are kept in.
fn dxgi(format: u32) -> Option<&'static str> {
    Some(match format {
        1 => "R32G32B32A32_TYPELESS",
        2 => "R32G32B32A32_FLOAT",
        10 => "R16G16B16A16_FLOAT",
        24 => "R10G10B10A2_UNORM",
        28 => "R8G8B8A8_UNORM",
        29 => "R8G8B8A8_UNORM_SRGB",
        34 => "R16G16_FLOAT",
        56 => "R16_UNORM",
        61 => "R8_UNORM",
        70 => "BC1_TYPELESS",
        71 => "BC1_UNORM",
        72 => "BC1_UNORM_SRGB",
        73 => "BC2_TYPELESS",
        74 => "BC2_UNORM",
        75 => "BC2_UNORM_SRGB",
        77 => "BC3_UNORM",
        78 => "BC3_UNORM_SRGB",
        80 => "BC4_UNORM",
        81 => "BC4_SNORM",
        83 => "BC5_UNORM",
        84 => "BC5_SNORM",
        87 => "B8G8R8A8_UNORM",
        88 => "B8G8R8X8_UNORM",
        91 => "B8G8R8A8_UNORM_SRGB",
        95 => "BC6H_UF16",
        96 => "BC6H_SF16",
        98 => "BC7_UNORM",
        99 => "BC7_UNORM_SRGB",
        _ => return None,
    })
}

/// Khronos, "KTX File Format Specification", version 2, section 3.
fn ktx(head: &[u8]) -> Option<Match> {
    // Version 1, section 2: the word 04030201 tells the byte order.
    if let Some(header) = head.strip_prefix(b"\xabKTX 11\xbb\r\n\x1a\n") {
        let little = le32(header, 0)? == 0x0403_0201;
        let word = |i: usize| match little {
            true => le32(header, 4 * i),
            false => be32(header, 4 * i),
        };
        let order = if little { "little" } else { "big" };
        let mut text = format!("Khronos KTX texture ({order}-endian), {}", word(6)?);
        for side in [word(7)?, word(8)?] {
            if side != 0 {
                text += &format!(" x {side}");
            }
        }
        // Compressed pictures have no format of their own, but one for the inside.
        let format = Some(word(3)?).filter(|&format| format != 0);
        if let Some(name) = texture(format.or(word(4))?) {
            text += &format!(", {name}");
        }
        return Some(Match::new(text, "image/ktx").extensions("ktx"));
    }
    let header = head.strip_prefix(b"\xabKTX 20\xbb\r\n\x1a\n")?;
    let (format, width, height) = (le32(header, 0)?, le32(header, 8)?, le32(header, 12)?);
    let mut text = format!("Khronos KTX2 texture, {width} x {height}");
    // The numbers are those of VkFormat in the Vulkan specification.
    let name = match format {
        9 => "R8_UNORM",
        16 => "R8G8_UNORM",
        23 => "R8G8B8_UNORM",
        29 => "R8G8B8_SRGB",
        37 => "R8G8B8A8_UNORM",
        43 => "R8G8B8A8_SRGB",
        _ => "",
    };
    if !name.is_empty() {
        text += &format!(", {name}");
    }
    Some(Match::new(text, "image/ktx2").extensions("ktx2"))
}

/// glTexImage2D(3G), and the names that OpenGL ES 3.2 and the extensions for textures of
/// S3TC and ASTC give to the numbers.
fn texture(format: u32) -> Option<String> {
    const BLOCKS: [&str; 14] = [
        "4x4", "5x4", "5x5", "6x5", "6x6", "8x5", "8x6", "8x8", "10x5", "10x6", "10x8", "10x10",
        "12x10", "12x12",
    ];
    let blocks = |first: u32| BLOCKS[(format - first) as usize];
    let name = match format {
        0x1907 => "RGB",
        0x1908 => "RGBA",
        0x80e1 => "BGRA",
        0x1909 => "LUMINANCE",
        0x190a => "LUMINANCE_ALPHA",
        0x83f0 => "COMPRESSED_RGB_S3TC_DXT1_EXT",
        0x83f1 => "COMPRESSED_RGBA_S3TC_DXT1_EXT",
        0x83f2 => "COMPRESSED_RGBA_S3TC_DXT3_EXT",
        0x83f3 => "COMPRESSED_RGBA_S3TC_DXT5_EXT",
        0x8d64 => "ETC1_RGB8_OES",
        0x9270 => "COMPRESSED_R11_EAC",
        0x9271 => "COMPRESSED_SIGNED_R11_EAC",
        0x9272 => "COMPRESSED_RG11_EAC",
        0x9273 => "COMPRESSED_SIGNED_RG11_EAC",
        0x9274 => "COMPRESSED_RGB8_ETC2",
        0x9275 => "COMPRESSED_SRGB8_ETC2",
        0x9276 => "COMPRESSED_RGB8_PUNCHTHROUGH_ALPHA1_ETC2",
        0x9277 => "COMPRESSED_SRGB8_PUNCHTHROUGH_ALPHA1_ETC2",
        0x9278 => "COMPRESSED_RGBA2_ETC2_EAC",
        0x9279 => "COMPRESSED_SRGB8_ALPHA8_ETC2_EAC",
        0x93b0..=0x93bd => return Some(format!("COMPRESSED_RGBA_ASTC_{}_KHR", blocks(0x93b0))),
        0x93d0..=0x93dd => {
            return Some(format!(
                "COMPRESSED_SRGB8_ALPHA8_ASTC_{}_KHR",
                blocks(0x93d0)
            ))
        }
        _ => return None,
    };
    Some(name.into())
}

/// "The Quite OK Image Format", version 1.0.
fn qoi(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"qoif")?;
    let (width, height) = (be32(header, 0)?, be32(header, 4)?);
    let alpha = match header.get(8)? {
        3 => "",
        4 => "A",
        _ => return None,
    };
    let (kind, space) = match header.get(9)? {
        0 => ("sRGB", "linear alpha"),
        1 => ("RGB", "all channels linear"),
        _ => return None,
    };
    let text = format!("QOI image data {width}x{height}, {kind}{alpha} ({space})");
    Some(Match::new(text, "image/x-qoi").extensions("qoi"))
}

/// farbfeld(5).
fn farbfeld(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"farbfeld")?;
    let (width, height) = (be32(header, 0)?, be32(header, 4)?);
    let text = format!("farbfeld image data, {width}x{height}");
    Some(Match::new(text, "application/octet-stream"))
}

/// [MS-WMF], sections 2.3.2.2 and 2.3.2.3: the header, and the one before it that places
/// the picture on a page.
fn metafile(head: &[u8]) -> Option<Match> {
    let mut out = b"Windows metafile".to_vec();
    let mut header = head;
    if let Some(place) = head.strip_prefix(b"\xd7\xcd\xc6\x9a") {
        let side = |i: usize| le16(place, 2 + 2 * i).map(u16::cast_signed);
        let (left, top, right, bottom) = (side(0)?, side(1)?, side(2)?, side(3)?);
        say!(out, ", bounding box ({left},{top} / {right},{bottom})");
        let (inch, sum) = (le16(place, 10)?, le16(place, 16)?);
        say!(out, ", dpi {inch}, checksum {sum:#x}");
        header = place.get(18..)?;
    } else if le32(head, 18)? == 0 {
        // The size of the first record, which the records after a mark need no proof by.
        return None;
    }
    let word = |at| le16(header, at);
    let (kind, version) = (word(0)?, word(4)?);
    if !matches!(kind, 1 | 2) || word(2)? != 9 || word(16)? != 0 {
        return None;
    }
    if kind != 1 {
        say!(out, ", type {kind:#x}");
    }
    match version {
        0x300 => {}
        0x100 => out.extend(b", DIBs not supported "),
        _ => say!(out, ", version {version:#x}"),
    }
    let (size, objects, largest) = (le32(header, 6)?, word(10)?, le32(header, 12)?);
    say!(out, ", size {size} words, {objects} objects");
    say!(out, ", largest record size {}", hex(largest));
    Some(Match::new(out, "image/wmf").extensions("wmf"))
}

/// rasterfile(5) of SunOS.
fn sun(head: &[u8]) -> Option<Match> {
    if be32(head, 0)? != 0x59a6_6a95 {
        return None;
    }
    let long = |i: usize| be32(head, 4 * i);
    let (width, height, depth) = (long(1)?, long(2)?, long(3)?);
    let kind = match long(5)? {
        0 => " old format,",
        2 => " compressed,",
        3 => " RGB,",
        4 => " TIFF,",
        5 => " IFF,",
        0xffff => " reserved for testing,",
        _ => "",
    };
    let map = match long(6)? {
        0 => " no colormap",
        1 => " RGB colormap",
        2 => " raw colormap",
        _ => "",
    };
    let text = format!("Sun raster image data, {width} x {height}, {depth}-bit,{kind}{map}");
    Some(Match::new(text, "application/octet-stream"))
}

/// "Definition of the Flexible Image Transport System", version 4.0, section
/// 4.4.1.1: 80-byte cards, SIMPLE first, then BITPIX, NAXIS, and NAXISn.
fn fits(head: &[u8]) -> Option<Match> {
    if !head.starts_with(b"SIMPLE  =") {
        return None;
    }
    let card = |i: usize, name: &[u8]| -> Option<i64> {
        let card = head.get(80 * i..80 * i + 80)?;
        let value = card.strip_prefix(name)?.trim_ascii_start();
        let value = value.strip_prefix(b"=")?;
        let value = value.split(|&b| b == b'/').next()?;
        std::str::from_utf8(value).ok()?.trim().parse().ok()
    };
    let mut text = String::from("FITS image data");
    if let Some(bits) = card(1, b"BITPIX") {
        text += match bits {
            8 => ", 8-bit, character or unsigned binary integer",
            16 => ", 16-bit, two's complement binary integer",
            32 => ", 32-bit, two's complement binary integer",
            64 => ", 64-bit, two's complement binary integer",
            -32 => ", 32-bit, floating point, single precision",
            -64 => ", 64-bit, floating point, double precision",
            _ => "",
        };
    }
    let axes = card(2, b"NAXIS");
    if let Some(axes) = axes {
        text += &format!(", {axes} axes");
        // Without a picture of its own, the first extension has the sizes.
        let size = |name| (3..head.len().min(8640) / 80).find_map(|i| card(i, name));
        if let (Some(width), Some(height)) = (size(b"NAXIS1"), size(b"NAXIS2")) {
            text += &format!(", {width} x {height}");
        }
    }
    let mime = match axes {
        Some(0) => "application/fits",
        _ => "image/fits",
    };
    Some(Match::new(text, mime).extensions("fits/fit/fts"))
}

/// DICOM PS3.10, section 7.1: a preamble of 128 bytes, and the prefix.
fn dicom(head: &[u8]) -> Option<Match> {
    (head.get(128..132)? == b"DICM").then(|| {
        let answer = Match::new("DICOM medical imaging data", "application/dicom");
        answer.extensions("dcm/dicom/dic")
    })
}

/// SMPTE 268M (DPX), and Kodak's Cineon 4.5, which came before it.
fn dpx(head: &[u8]) -> Option<Match> {
    if head.starts_with(b"\x80\x2a\x5f\xd7") {
        let mut text = String::from("Cineon image data");
        if let (Some(w), Some(h)) = (be32(head, 200), be32(head, 204)) {
            text += &format!(", {w} x {h}");
        }
        return Some(Match::new(text, "application/octet-stream"));
    }
    type Order = (
        fn(&[u8], usize) -> Option<u16>,
        fn(&[u8], usize) -> Option<u32>,
    );
    let (order, (word, long)): (_, Order) = match head.get(..4)? {
        b"SDPX" => ("big", (be16, be32)),
        b"XPDS" => ("little", (le16, le32)),
        _ => return None,
    };
    let (turn, width, height) = (word(head, 768)?, long(head, 772)?, long(head, 776)?);
    const TURNS: [&str; 8] = [
        "left to right/top to bottom",
        "right to left/top to bottom",
        "left to right/bottom to top",
        "right to left/bottom to top",
        "top to bottom/left to right",
        "top to bottom/right to left",
        "bottom to top/left to right",
        "bottom to top/right to left",
    ];
    let turn = TURNS.get(usize::from(turn)).copied().unwrap_or("undefined");
    let text = format!("DPX image data, {order}-endian, {width}x{height}, {turn}");
    Some(Match::new(text, "image/x-dpx"))
}

/// Formats that are told by their first bytes alone, or almost.
fn small(head: &[u8]) -> Option<Match> {
    // Fabrice Bellard, "BPG Specification version 0.9.5", heic_file.
    if head.starts_with(b"BPG\xfb") {
        let text = "BPG (Better Portable Graphics)";
        return Some(Match::new(text, "image/bpg"));
    }
    // Greg Ward, "Real Pixels", and the Radiance manual, "Picture File Format".
    if head.starts_with(b"#?RADIANCE\n") {
        return Some(Match::new("Radiance HDR image data", "image/vnd.radiance"));
    }
    // Microsoft, [MS-EMF] section 2.3.4.2: the record EMR_HEADER.
    if le32(head, 0)? == 1 && head.get(40..44) == Some(b" EMF") {
        let text = format!(
            "Windows Enhanced Metafile (EMF) image data version {:#x}",
            le32(head, 44)?
        );
        return Some(Match::new(text, "application/octet-stream"));
    }
    // ImageMagick, "MIFF: Magick Image File Format".
    if head.starts_with(b"id=ImageMagick") {
        return Some(Match::new("MIFF image data", "image/x-miff").extensions("miff/mif"));
    }
    // JPL, "The VICAR File Format": the size of the label comes first.
    if head.starts_with(b"LBLSIZE=") || head.starts_with(b"NJPL1I") {
        return Some(Match::new("VICAR image data", "application/octet-stream"));
    }
    // "MNG (Multiple-image Network Graphics) Format Version 1.0", section 4.1,
    // and "JPEG Network Graphics Format", in its section 5. Both are like PNG.
    let (name, chunks) = match head.get(..8)? {
        b"\x8aMNG\r\n\x1a\n" => ("MNG", &head[8..]),
        b"\x8bJNG\r\n\x1a\n" => ("JNG", &head[8..]),
        _ => return None,
    };
    let (width, height) = (be32(chunks, 8)?, be32(chunks, 12)?);
    let text = format!("{name} video data, {width} x {height}");
    let mime = if name == "MNG" {
        "video/x-mng"
    } else {
        "video/x-jng"
    };
    Some(Match::new(text, mime))
}

/// Netpbm's pbm(5), pgm(5), ppm(5), and pam(5).
fn portable(head: &[u8]) -> Option<Match> {
    if head.starts_with(b"P7\n") {
        let field = |name: &[u8]| {
            let mut lines = head.split(|&b| b == b'\n').take(32);
            let line = lines.find_map(|line| line.strip_prefix(name))?;
            std::str::from_utf8(line).ok()?.trim().parse::<u32>().ok()
        };
        let (width, height) = (field(b"WIDTH ")?, field(b"HEIGHT ")?);
        let text = format!("Netpbm PAM image file, size = {width} x {height}");
        return Some(Match::new(text, "image/x-portable-arbitrarymap").extensions("pam"));
    }
    let (kind, mime, extensions) = match head.get(..2)? {
        b"P4" => ("bitmap", "image/x-portable-bitmap", "pbm"),
        b"P5" => ("greymap", "image/x-portable-greymap", "pgm"),
        b"P6" => ("pixmap", "image/x-portable-pixmap", "ppm/pnm"),
        _ => return None,
    };
    let (width, height) = netpbm_size(head)?;
    let text = format!("Netpbm image data, size = {width} x {height}, rawbits, {kind}");
    Some(Match::new(text, mime).extensions(extensions))
}

/// The width and height behind the first two bytes. Comments go from a # to the
/// end of the line.
pub fn netpbm_size(head: &[u8]) -> Option<(u32, u32)> {
    let mut rest = head.get(2..1024.min(head.len()))?;
    let mut number = || {
        if !rest.first()?.is_ascii_whitespace() {
            return None;
        }
        loop {
            rest = rest.trim_ascii_start();
            match rest.strip_prefix(b"#") {
                Some(comment) => rest = &comment[comment.iter().position(|&b| b == b'\n')?..],
                None => break,
            }
        }
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let (number, after) = rest.split_at(digits);
        rest = after;
        std::str::from_utf8(number).ok()?.parse::<u32>().ok()
    };
    Some((number()?, number()?))
}

/// X Consortium, XWDFile.h as the X11 protocol documents describe it: 25 words,
/// big-endian, and then the name of the window.
fn xwd(head: &[u8]) -> Option<Match> {
    let long = |i: usize| be32(head, 4 * i);
    if long(1)? != 7 || !(100..10000).contains(&long(0)?) || long(2)? > 2 {
        return None;
    }
    let (depth, width, height) = (long(3)?, long(4)?, long(5)?);
    let (order, colors, entries) = (long(7)?, long(18)?, long(19)?);
    let mut text = b"X-Window screen dump image data, version X11".to_vec();
    let name = string(head.get(100..long(0)? as usize)?, 128);
    if !name.is_empty() {
        text.extend(b", \"");
        text.extend(name);
        text.push(b'"');
    }
    say!(
        text,
        ", {width}x{height}x{depth}, order {order}, {colors} colors {entries} entries"
    );
    Some(Match::new(text, "image/x-xwindowdump").extensions("xwd/dmp"))
}

/// Paul Haeberli, "The SGI Image File Format", version 1.0.
fn sgi(head: &[u8]) -> Option<Match> {
    if be16(head, 0)? != 474 {
        return None;
    }
    let (storage, depth) = (*head.get(2)?, *head.get(3)?);
    let word = |i| be16(head, i);
    let (dimension, width, height, channels) = (word(4)?, word(6)?, word(8)?, word(10)?);
    if storage > 1 || !(1..=2).contains(&depth) || !(1..=3).contains(&dimension) {
        return None;
    }
    let mut text = b"SGI image data".to_vec();
    if storage == 1 {
        text.extend(b", RLE");
    }
    if depth == 2 {
        text.extend(b", high precision");
    }
    say!(
        text,
        ", {dimension}-D, {width} x {height}, {channels} channel"
    );
    if channels != 1 {
        text.push(b's');
    }
    let name = string(head.get(24..104)?, 80);
    if !name.is_empty() {
        text.extend(b", \"");
        text.extend(name);
        text.push(b'"');
    }
    let (least, most) = (be32(head, 12)?, be32(head, 16)?);
    if least != 0 {
        say!(text, ", {least} PINMIN");
    }
    if most != 255 {
        say!(text, ", {most} PINMAX");
    }
    let extensions = match channels {
        1 => "bw",
        3 => "rgb/sgi",
        4 => "rgba/sgi",
        _ => "sgi",
    };
    Some(Match::new(text, "image/x-sgi").extensions(extensions))
}

/// Apple, "Inside Macintosh: Imaging With QuickDraw", appendix A. A file has 512
/// bytes of its application, the size, a frame, and the version opcode.
fn pict(head: &[u8]) -> Option<Match> {
    let picture = head.get(512..)?;
    if picture.get(10..16)? != b"\0\x11\x02\xff\x0c\0" {
        return None;
    }
    let side = |at| be16(picture, at).map(|n| i32::from(n as i16));
    let (width, height) = (side(8)? - side(4)?, side(6)? - side(2)?);
    let text = format!("Macintosh QuickDraw PICT, version 2, {width} x {height}");
    Some(Match::new(text, "image/x-pict").extensions("pict/pic/pct"))
}

/// Microsoft, "Icons" and its ICONDIR structure: a count, and entries of 16
/// bytes. Each picture is a bitmap without its file header, or a PNG file.
fn icon(head: &[u8]) -> Option<Match> {
    let kind = le16(head, 2)?;
    let count = le16(head, 4)?;
    if le16(head, 0)? != 0 || !(1..=2).contains(&kind) || count == 0 {
        return None;
    }
    // The first picture has to be there, and one of its two kinds.
    let entry = head.get(6..22)?;
    let picture = head.get(le32(entry, 12)? as usize..)?;
    if entry[3] != 0 || le32(entry, 12)? < 22 || picture.len() < 4 {
        return None;
    }
    let plural = if count == 1 { "" } else { "s" };
    let (name, mime, extension) = if kind == 1 {
        ("icon", "image/vnd.microsoft.icon", "ico")
    } else {
        ("cursor", "image/x-win-bitmap", "cur")
    };
    let mut text = format!("MS Windows {name} resource - {count} icon{plural}").into_bytes();
    let shown = if kind == 1 { 2 } else { 1 };
    for i in 0..usize::from(count).min(shown) {
        let Some(entry) = head.get(6 + 16 * i..22 + 16 * i) else {
            break;
        };
        let side = |n: u8| if n == 0 { 256 } else { u32::from(n) };
        say!(text, ", {}x{}", side(entry[0]), side(entry[1]));
        let picture = head.get(le32(entry, 12)? as usize..).unwrap_or_default();
        if let Some(png) = image::png(picture) {
            text.extend(b" with ");
            text.extend(png.description);
        }
        if entry[2] != 0 {
            say!(text, ", {} colors", entry[2]);
        }
        let (a, b) = (le16(entry, 4)?, le16(entry, 6)?);
        if kind == 2 {
            say!(text, ", hotspot @{a}x{b}");
            continue;
        }
        if a > 1 {
            say!(text, ", {a} planes");
        }
        if b != 0 {
            say!(text, ", {b} bits/pixel");
        }
    }
    Some(Match::new(text, mime).extensions(extension))
}

/// ZSoft, "PCX Technical Reference Manual", "ZSoft .PCX File Header Format".
fn pcx(head: &[u8]) -> Option<Match> {
    let header = head.get(..128)?;
    if header[0] != 10 || header[2] > 1 || header[64] != 0 {
        return None;
    }
    let version = match header[1] {
        0 => "PCX ver. 2.5 image data",
        2 => "PCX ver. 2.8 image data, with palette",
        3 => "PCX ver. 2.8 image data, without palette",
        4 => "PCX for Windows image data",
        5 => "PCX ver. 3.0 image data",
        _ => return None,
    };
    let depth = header[3];
    if !matches!(depth, 1 | 2 | 4 | 8) {
        return None;
    }
    let word = |i| le16(header, i);
    let (left, top, right, bottom) = (word(4)?, word(6)?, word(8)?, word(10)?);
    let mut text = format!("{version} bounding box [{left}, {top}] - [{right}, {bottom}],");
    if header[65] > 1 {
        text += &format!(" {} planes each of", header[65]);
    }
    text += &format!(" {depth}-bit colour,");
    let (x, y) = (word(12)?, word(14)?);
    if x != 0 {
        text += &format!(" {x} x {y} dpi,");
    }
    text += if header[2] == 1 {
        " RLE compressed"
    } else {
        " uncompressed"
    };
    Some(Match::new(text, "image/vnd.zbrush.pcx").extensions("pcx/pcc"))
}

/// Truevision, "TGA File Format Specification", version 2.0, "TGA File Header".
fn targa(head: &[u8]) -> Option<Match> {
    let header = head.get(..18)?;
    let (map, kind, depth, layout) = (header[1], header[2], header[16], header[17]);
    let word = |i| le16(header, i);
    let (entries, x, y) = (word(5)?, word(8)?, word(10)?);
    let (width, height) = (word(12)?, word(14)?);
    // There is no signature, so each field has to have a value that it can have.
    let mapped = matches!(kind, 1 | 9 | 32 | 33);
    let sound = match (map, mapped) {
        (1, true) => entries > 0 && matches!(header[7], 15 | 16 | 24 | 32) && depth == 8,
        (0, false) => word(3)? == 0 && entries == 0 && header[7] == 0,
        _ => false,
    };
    let depths: &[u8] = if mapped || matches!(kind, 3 | 11) {
        &[8, 16]
    } else {
        &[15, 16, 24, 32]
    };
    if !sound || !depths.contains(&depth) || width == 0 || height == 0 || layout & 0x80 != 0 {
        return None;
    }
    let alpha = layout & 15;
    let mut text = b"Targa image data - ".to_vec();
    match kind {
        1 | 9 => say!(text, "Map ({entries})"),
        2 | 10 if alpha != 0 => text.extend(b"RGBA"),
        2 | 10 => text.extend(b"RGB"),
        3 | 11 => text.extend(b"Mono"),
        32 | 33 => say!(text, "Color ({entries})"),
        _ => return None,
    }
    if matches!(kind, 9..=11) {
        text.extend(b" - RLE");
    }
    say!(text, " {width} x {height} x {depth}");
    if x != 0 {
        say!(text, " +{x}");
    }
    if y != 0 {
        say!(text, " +{y}");
    }
    if alpha != 0 {
        say!(text, " - {alpha}-bit alpha");
    }
    for (bit, words) in [
        (0x20, " - top"),
        (0x10, " - right"),
        (0x40, " - interleave"),
    ] {
        if layout & bit != 0 {
            text.extend(words.bytes());
        }
    }
    if header[0] != 0 {
        let name = head.get(18..18 + usize::from(header[0]))?;
        text.extend(b" \"");
        text.extend(string(name, 255));
        text.push(b'"');
    }
    Some(Match::new(text, "image/x-tga").extensions("tga/tpic/icb/vda/vst"))
}

/// Google, "WebP Container Specification", and RFC 6386 section 9.1 for the size
/// in a VP8 frame. `chunks` is what follows the form type of the RIFF file.
pub fn webp(chunks: &[u8]) -> Vec<u8> {
    let mut text = b", Web/P image".to_vec();
    let Some(body) = chunks.get(8..) else {
        return text;
    };
    match &chunks[..4] {
        b"VP8 " => {
            text.extend(b", VP8 encoding");
            if body.get(3..6) != Some(b"\x9d\x01\x2a") {
                return text;
            }
            let (Some(width), Some(height)) = (le16(body, 6), le16(body, 8)) else {
                return text;
            };
            const SCALES: [&str; 4] = ["none", "5/4", "5/3", "2"];
            say!(
                text,
                ", {}x{}, Scaling: [{}]x[{}]",
                width & 0x3fff,
                height & 0x3fff,
                SCALES[usize::from(width >> 14)],
                SCALES[usize::from(height >> 14)]
            );
            // The reference reads both flags of section 9.2 from the byte
            // that has the top of the width.
            let flags = body[7];
            text.extend(if flags & 0x80 == 0 {
                &b", YUV color"[..]
            } else {
                b", bad color specification"
            });
            text.extend(if flags & 0x40 == 0 {
                &b", decoders should clamp"[..]
            } else {
                b", no clamping required"
            });
        }
        b"VP8L" => text.extend(b", lossless, with alpha"),
        b"VP8X" => {
            let Some(&flags) = body.first() else {
                return text;
            };
            for (bit, words) in [
                (2, ", animated"),
                (4, ", XMP metadata"),
                (8, ", EXIF metadata"),
                (16, ", with alpha"),
                (32, ", ICC profile"),
            ] {
                if flags & bit != 0 {
                    text.extend(words.bytes());
                }
            }
            if let Some(size) = body.get(4..10) {
                let side = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], 0]);
                say!(text, ", {}+1x{}+1", side(size), side(&size[3..]));
            }
        }
        _ => {}
    }
    text
}

/// PNG's animation chunk acTL, from the third edition of the PNG specification,
/// section 11.3.6.1. It follows the header chunk.
pub fn animation(after: &[u8]) -> String {
    if after.get(4..8) != Some(b"acTL") {
        return String::new();
    }
    let (Some(frames), Some(plays)) = (be32(after, 8), be32(after, 12)) else {
        return String::new();
    };
    let s = if frames == 1 { "" } else { "s" };
    match plays {
        0 => format!(", animated ({frames} frame{s}, infinite repetitions)"),
        1 => format!(", animated ({frames} frame{s}, 1 repetition)"),
        _ => format!(", animated ({frames} frame{s}, {plays} repetitions)"),
    }
}
