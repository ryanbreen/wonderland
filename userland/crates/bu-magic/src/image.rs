//! PNG, JPEG, and GIF pictures.
use crate::{be16, be32, le16, picture, say, Match};

/// RFC 2083 section 3.1 gives the signature. Sections 3.2 and 4.1.1 put an IHDR
/// chunk of 13 bytes first. Section 2.3 orders its integers high byte first.
pub fn png(head: &[u8]) -> Option<Match> {
    let mut chunk = head.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    // The tools of iOS put a chunk of their own before it.
    let apple = chunk.get(4..8) == Some(b"CgBI");
    if apple {
        chunk = chunk.get(12 + be32(chunk, 0)? as usize..)?;
    }
    if be32(chunk, 0)? != 13 || chunk.get(4..8)? != b"IHDR" {
        return None;
    }
    let ihdr = chunk.get(8..21)?;
    let depth = ihdr[8];
    let color = match ihdr[9] {
        0 => "-bit grayscale,",
        2 => "-bit/color RGB,",
        3 => "-bit colormap,",
        4 => "-bit gray+alpha,",
        6 => "-bit/color RGBA,",
        _ => "-bit",
    };
    let order = match ihdr[12] {
        0 => " non-interlaced",
        1 => " interlaced",
        _ => "",
    };
    let (width, height) = (be32(ihdr, 0)?, be32(ihdr, 4)?);
    let kind = if apple { " (CgBI)" } else { "" };
    let mut text = format!("PNG image data{kind}, {width} x {height}, {depth}{color}{order}");
    text += &picture::animation(&chunk[25.min(chunk.len())..]);
    Some(Match::new(text, "image/png").extensions("png"))
}

/// The logical screen descriptor of GIF89a section 18 follows the header of
/// section 17. GIF87a has the same two blocks.
pub fn gif(head: &[u8]) -> Option<Match> {
    let version = match head.get(..6)? {
        b"GIF87a" => ", version 87a,",
        b"GIF89a" => ", version 89a,",
        [b'G', b'I', b'F', b'8', ..] => "",
        _ => return None,
    };
    let mut text = format!("GIF image data{version}");
    if let (Some(width), Some(height)) = (le16(head, 6), le16(head, 8)) {
        text.push_str(&format!(" {width} x {height}"));
    }
    Some(
        Match::new(text, "image/gif")
            .extensions("gif")
            .apple("8BIMGIFf"),
    )
}

/// ITU-T T.81 Annex B. SOI is the first marker (B.2.1), and another follows it.
pub fn jpeg(head: &[u8]) -> Option<Match> {
    let mut rest = head.strip_prefix(b"\xff\xd8")?;
    let marker = rest.iter().position(|&b| b != 0xff)?;
    if marker == 0 || rest[marker] < 0xc0 {
        return None;
    }
    let mut text = b"JPEG image data".to_vec();
    let mut jfif = false;
    // Each segment is FF, a marker, and a length that counts itself (B.1.1.4).
    // B.1.1.2 allows any number of extra FF bytes before a marker.
    while let [0xff, after @ ..] = rest {
        let fill = after.iter().take_while(|&&b| b == 0xff).count();
        let Some((&marker, body)) = after[fill..].split_first() else {
            break;
        };
        let Some(segment) = be16(body, 0).and_then(|n| body.get(2..usize::from(n))) else {
            break;
        };
        match marker {
            // JFIF 1.02, "JFIF APP0 marker segment".
            0xe0 if segment.starts_with(b"JFIF\0") && segment.len() >= 14 => {
                jfif = true;
                let units = match segment[7] {
                    0 => " aspect ratio,",
                    1 => " resolution (DPI),",
                    2 => " resolution (DPCM),",
                    _ => "",
                };
                let (x, y) = (be16(segment, 8)?, be16(segment, 10)?);
                text.extend(
                    format!(
                        ", JFIF standard {}.{:02},{units} density {x}x{y}, segment length {}",
                        segment[5],
                        segment[6],
                        segment.len() + 2
                    )
                    .into_bytes(),
                );
                let (width, height) = (segment[12], segment[13]);
                if width != 0 && height != 0 {
                    text.extend(format!(", thumbnail {width}x{height}").into_bytes());
                }
            }
            // CIPA DC-008 (Exif) section 4.5.4.
            0xe1 if segment.starts_with(b"Exif\0\0") => {
                // The reference writes the word in two ways.
                let word = if jfif { "Standard" } else { "standard" };
                say!(text, ", Exif {word}: [");
                text.extend(picture::tiff(&segment[6..]).unwrap_or_default());
                text.push(b']');
            }
            // B.2.4.5 leaves the meaning of a comment to the application.
            0xfe if jfif => {
                let end = segment.iter().position(|&b| b == 0);
                text.extend(b", comment: \"");
                text.extend(&segment[..end.unwrap_or(segment.len())]);
                text.push(b'"');
            }
            // Table B.1 names the frame headers, and B.2.2 gives their layout.
            0xc0..=0xc2 if segment.len() >= 6 => {
                let process = ["baseline", "extended sequential", "progressive"];
                text.extend(
                    format!(
                        ", {}, precision {}, {}x{}, components {}",
                        process[usize::from(marker - 0xc0)],
                        segment[0],
                        be16(segment, 3)?,
                        be16(segment, 1)?,
                        segment[5]
                    )
                    .into_bytes(),
                );
                break;
            }
            // Entropy-coded data follows a scan header.
            0xda => break,
            _ => {}
        }
        rest = &body[segment.len() + 2..];
    }
    Some(
        Match::new(text, "image/jpeg")
            .extensions("jpeg/jpg/jpe/jfif")
            .apple("8BIMJPEG"),
    )
}
