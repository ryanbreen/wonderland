//! Video, and the containers that hold both video and sound.
use crate::{be16, be32, le16, le32, picture, say, signed, string, Match, Sign};

const SIGNS: &[Sign] = &[
    // Microsoft, "Advanced Systems Format Specification", section 10.1: the GUID
    // of the header object.
    (
        0,
        b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\0\xaa\0\x62\xce\x6c",
        "Microsoft ASF",
        "video/x-ms-asf",
        "",
    ),
    // Adobe, "Video File Format Specification", version 10, annex E.2.
    (0, b"FLV\x01", "Macromedia Flash Video", "video/x-flv", ""),
    // SMPTE 377M, section 6.4: the key of a header partition pack.
    (
        0,
        b"\x06\x0e\x2b\x34\x02\x05\x01\x01\x0d\x01\x02\x01\x01\x02",
        "Material exchange container format",
        "application/mxf",
        "mxf",
    ),
    // "NUT Open Container Format", "file_id_string".
    (
        0,
        b"nut/multimedia container\0",
        "NUT multimedia container",
        "",
        "",
    ),
    // SGI, "Silicon Graphics movie file": its name for the format is MV.
    (
        0,
        b"MOVI",
        "Silicon Graphics movie file",
        "video/x-sgi-movie",
        "",
    ),
];

pub fn identify(head: &[u8]) -> Option<Match> {
    riff(head)
        .or_else(|| matroska(head))
        .or_else(|| media(head))
        .or_else(|| flash(head))
        .or_else(|| signed(head, SIGNS))
        .or_else(|| mpeg(head))
        .or_else(|| transport(head))
        .or_else(|| flic(head))
        .or_else(|| games(head))
        .or_else(|| dif(head))
}

/// Microsoft and IBM, "Multimedia Programming Interface and Data
/// Specifications 1.0", chapter 2: a form, and in it chunks.
fn riff(head: &[u8]) -> Option<Match> {
    if head.starts_with(b"RF64") && head.get(8..12) == Some(b"WAVE") {
        // EBU Tech 3306: a chunk with the real sizes comes first.
        let mut text = b"MBWF/RF64 audio".to_vec();
        if head.get(48..52) == Some(b"fmt ") {
            channels(&mut text, le16(head, 58), le32(head, 60));
        }
        return Some(Match::new(text, "audio/x-wav"));
    }
    if head.starts_with(b"RIFX") {
        let mut text = b"RIFF (big-endian) data".to_vec();
        if head.get(8..16) == Some(b"WAVEfmt ") {
            text.extend(b", WAVE audio");
            channels(&mut text, be16(head, 22), be32(head, 24));
        }
        return Some(Match::new(text, ""));
    }
    let size = le32(head.strip_prefix(b"RIFF")?, 0)?;
    let mut text = b"RIFF (little-endian) data".to_vec();
    let body = head.get(12..).unwrap_or_default();
    let (name, mime, extensions) = match head.get(8..12).unwrap_or_default() {
        b"WAVE" => {
            wave(&mut text, body);
            ("", "audio/x-wav", "wav/wave")
        }
        b"AVI " => {
            avi(&mut text, body);
            ("", "video/x-msvideo", "avi/divx")
        }
        b"WEBP" => {
            text.extend(picture::webp(body));
            ("", "image/webp", "webp")
        }
        b"RMID" => (", MIDI", "audio/mid", "rmi"),
        b"sfbk" => (", SoundFont/Bank", "audio/x-sfbk", "sf2"),
        b"ACON" => (", animated cursor", "application/x-navi-animation", "ani"),
        b"PAL " => {
            say!(text, ", palette, {} bytes", u64::from(size) + 8);
            ("", "application/x-riff", "pal")
        }
        b"CDXA" => (", wrapped MPEG-1 (CDXA)", "video/x-cdxa", "mpg/dat"),
        b"RDIB" => (", device-independent bitmap", "", "rdi/dib"),
        b"MIDS" => (", MIDI Stream", "audio/x-mids", "mds"),
        b"RMMP" => (", multimedia movie", "video/x-mmm", "mmm"),
        b"AMV " => (", AMV", "video/x-amv", "amv"),
        &[b'C', b'D', b'R', version] => {
            say!(
                text,
                ", Corel Draw, version '{}', {} bytes",
                char::from(version),
                u64::from(size) + 8
            );
            ("", "application/vnd.corel-draw", "")
        }
        _ => ("", "", ""),
    };
    text.extend(name.bytes());
    Some(Match::new(text, mime).extensions(extensions))
}

/// ` stereo 44100 Hz`, after a comma.
fn channels(text: &mut Vec<u8>, count: Option<u16>, rate: Option<u32>) {
    let (Some(count), Some(rate)) = (count, rate) else {
        return;
    };
    match count {
        0 => {}
        1 => text.extend(b", mono"),
        2 => text.extend(b", stereo"),
        _ => say!(text, ", {count} channels"),
    }
    if rate != 0 {
        say!(text, " {rate} Hz");
    }
}

/// Chapter 3 of the same document, "Waveform Audio File Format (WAVE)", and
/// RFC 2361 for the numbers of the codecs.
fn wave(text: &mut Vec<u8>, mut chunks: &[u8]) {
    text.extend(b", WAVE audio");
    let format = loop {
        let Some(size) = le32(chunks, 4) else { return };
        let body = &chunks[8..];
        if chunks.starts_with(b"fmt ") {
            break body;
        }
        // Chunks start at even offsets.
        let next = body.get(size as usize + (size & 1) as usize..);
        let Some(next) = next else { return };
        chunks = next;
    };
    let codec = match le16(format, 0) {
        Some(1) => ", Microsoft PCM",
        Some(2) => ", Microsoft ADPCM",
        Some(3) => ", IEEE Float",
        Some(5) => ", IBM CVSD",
        Some(6) => ", ITU G.711 A-law",
        Some(7) => ", ITU G.711 mu-law",
        Some(8) => ", Microsoft DTS",
        Some(0x10) => ", OKI ADPCM",
        Some(0x11) => ", IMA ADPCM",
        Some(0x12) => ", MediaSpace ADPCM",
        Some(0x14) => ", ITU G.723 ADPCM (Yamaha)",
        Some(0x15) => ", DSP Solutions DIGISTD",
        Some(0x16) => ", DSP Solutions DIGIFIX",
        Some(0x20) => ", Yamaha ADPCM",
        Some(0x31) => ", GSM 6.10",
        Some(0x40) => ", ITU G.721 ADPCM",
        Some(0x42) => ", MSG723",
        Some(0x50) => ", MPEG",
        Some(0x55) => ", MPEG Layer 3",
        Some(0x61) => ", ESPCM",
        Some(0x62) => ", Voxware",
        Some(0x64) => ", ITU G.726 ADPCM",
        Some(0x69) => ", Voxware Byte Aligned",
        Some(0x70) => ", Voxware AC8",
        Some(0x75) => ", Voxware MetaSound",
        Some(0x92) => ", Dolby AC3 S/PDIF",
        Some(0x2000) => ", AC3 DVM",
        Some(0x2001) => ", DTS",
        _ => "",
    };
    text.extend(codec.bytes());
    if let (Some(1), Some(bits)) = (le16(format, 0), le16(format, 14)) {
        if bits != 0 {
            say!(text, ", {bits} bit");
        }
    }
    channels(text, le16(format, 2), le32(format, 4));
}

/// Microsoft, "AVI RIFF File Reference": the list hdrl has the main header, and
/// then a list strl for each stream.
fn avi(text: &mut Vec<u8>, body: &[u8]) {
    text.extend(b", AVI");
    let Some(header) = body
        .get(20..)
        .filter(|_| body.get(8..16) == Some(b"hdrlavih"))
    else {
        return;
    };
    let long = |i: usize| le32(header, 4 * i);
    let (Some(width), Some(height)) = (long(8), long(9)) else {
        return;
    };
    say!(text, ", {width} x {height}");
    match long(0).unwrap_or(0) {
        0 => text.extend(b", >30 fps"),
        micros => say!(text, ", {:.2} fps", 1e6 / f64::from(micros)),
    }
    text.push(b',');
    // Each stream has the chunks strh, whose data starts with its kind, and strf.
    let mut lists = header.get(56..).unwrap_or_default();
    let mut first = true;
    while lists.starts_with(b"LIST") && lists.get(8..16) == Some(b"strlstrh") {
        let (Some(size), Some(length)) = (le32(lists, 4), le32(lists, 16)) else {
            return;
        };
        let kind = lists.get(20..24).unwrap_or_default();
        let format = lists.get(20 + length as usize..).unwrap_or_default();
        let format = format.strip_prefix(b"strf").and_then(|f| f.get(4..));
        let Some(format) = format else { return };
        match kind {
            b"vids" if first => {
                text.extend(b" video:");
                let codec = lists.get(24..28).unwrap_or_default();
                text.extend(video_codec(codec).bytes());
            }
            b"auds" if !first => {
                text.extend(b", audio:");
                text.extend(match le16(format, 0) {
                    Some(1) => &b" uncompressed PCM"[..],
                    Some(2) => b" ADPCM",
                    Some(6) => b" aLaw",
                    Some(7) => b" uLaw",
                    Some(0x50) => b" MPEG-1 Layer 1 or 2",
                    Some(0x55) => b" MPEG-1 Layer 3",
                    Some(0x161) => b" DivX",
                    Some(0x2000) => b" Dolby AC3",
                    _ => b"",
                });
                if let (Some(count), Some(rate)) = (le16(format, 2), le32(format, 4)) {
                    match count {
                        1 => text.extend(b" (mono,"),
                        2 => text.extend(b" (stereo,"),
                        _ => say!(text, " ({count} channels,"),
                    }
                    say!(text, " {rate} Hz)");
                }
                return;
            }
            _ => return,
        }
        first = false;
        let Some(next) = lists.get(8 + size as usize..) else {
            return;
        };
        lists = next;
    }
}

/// The four-character codes of Microsoft's registry.
fn video_codec(code: &[u8]) -> &'static str {
    match code.to_ascii_uppercase().as_slice() {
        b"DIVX" => " DivX 4",
        b"DX50" => " DivX 5",
        b"XVID" => " XviD",
        b"H264" => " H.264 H.264 X.264 or H.264",
        b"MJPG" => " Motion JPEG",
        b"FMP4" => " FFMpeg MPEG-4",
        b"CVID" => " Cinepak",
        b"IV50" => " Intel Indeo 5.0",
        b"IV32" => " Intel Indeo 3.2",
        b"IV41" => " Intel Indeo 4.1",
        b"RT21" => " Intel Indeo 2.1",
        b"I420" => " Intel Indeo 4",
        b"MP42" => " Microsoft MPEG-4 v2",
        b"MP43" => " Microsoft MPEG-4 v3",
        b"DIV3" => " DivX 3 Low-Motion",
        b"YUY2" => " YUY2 4:2:2 byte ordering packed",
        b"WMV3" => " Windows Media Video 9",
        b"MSVC" => " Microsoft Video 1",
        b"H263" => " H.263",
        b"MRLE" => " Run Length Encoding",
        b"CDVC" => " Canopus DV",
        b"\0\0\0\0" => " uncompressed",
        _ => "",
    }
}

/// ISO/IEC 14496-12, section 4.3: the box ftyp and its major brand. The brands
/// come from the registry at mp4ra.org. Apple, "QuickTime File Format
/// Specification", describes the older files, which start with any other atom.
fn media(head: &[u8]) -> Option<Match> {
    const MP4: &str = "video/mp4";
    let brand = match head.get(4..8)? {
        b"ftyp" => <[u8; 4]>::try_from(head.get(8..12)?).ok()?,
        kind @ (b"moov" | b"mdat" | b"wide") => {
            let text = match (kind, head.get(12..16)) {
                (b"moov", Some(b"mvhd")) => " (fast start)",
                (b"moov", Some(b"cmov")) => " (fast start, compressed header)",
                (b"moov", _) => "",
                _ => " (unoptimized)",
            };
            let text = format!("Apple QuickTime movie{text}");
            return Some(Match::new(text, "video/quicktime"));
        }
        _ => return None,
    };
    let (name, mime) = match &brand {
        b"isom" => ("MP4 Base Media v1 [ISO 14496-12:2003]", MP4),
        b"iso2" | b"isml" => ("MP4 Base Media v2 [ISO 14496-12:2005]", MP4),
        b"iso4" => ("MP4 Base Media v4", MP4),
        b"iso5" => ("MP4 Base Media v5 ", MP4),
        b"iso6" => ("MP4 Base Media v6 ", MP4),
        [b'i', b's', b'o', b'0'..=b'9'] => ("MP4 Base Media", MP4),
        b"mp41" => ("MP4 v1 [ISO 14496-1:ch13]", MP4),
        b"mp42" => ("MP4 v2 [ISO 14496-14]", MP4),
        b"mp71" => ("MP4 w/ MPEG-7 Metadata [per ISO 14496-12]", ""),
        b"avc1" => ("MPEG v4 system, 3GPP JVT AVC [ISO 14496-12:2005]", MP4),
        b"dash" => ("MPEG v4 system, Dynamic Adaptive Streaming over HTTP", MP4),
        b"qt  " => (
            "Apple QuickTime movie, Apple QuickTime (.MOV/QT)",
            "video/quicktime",
        ),
        b"mqt " => (
            "Sony / Mobile QuickTime (.MQV) US Pat 7,477,830",
            "video/quicktime",
        ),
        b"M4VH" => (
            "Apple iTunes Video (.M4V) Video, Apple TV (.M4V)",
            "video/x-m4v",
        ),
        b"M4VP" => (
            "Apple iTunes Video (.M4V) Video, Apple iPhone (.M4V)",
            "video/x-m4v",
        ),
        [b'M', b'4', b'V', _] => ("Apple iTunes Video (.M4V) Video", "video/x-m4v"),
        [b'M', b'4', b'A', _] => ("Apple iTunes ALAC/AAC-LC (.M4A) Audio", "audio/x-m4a"),
        [b'M', b'4', b'B', _] => ("Apple iTunes ALAC/AAC-LC (.M4B) Audio Book", "audio/mp4"),
        [b'M', b'4', b'P', _] => ("Apple iTunes ALAC/AAC-LC (.M4P) AES Protected Audio", MP4),
        b"3g2a" => ("MPEG v4 system, 3GPP2 C.S0050-0 V1.0", "video/3gpp2"),
        b"3g2b" => ("MPEG v4 system, 3GPP2 C.S0050-0-A V1.0.0", "video/3gpp2"),
        b"3g2c" => ("MPEG v4 system, 3GPP2 C.S0050-0-B V1.0", "video/3gpp2"),
        b"mmp4" => (
            "MPEG-4/3GPP Mobile Profile (.MP4 / .3GP) (for NTT), MPEG v4 system, 3GPP Mobile",
            MP4,
        ),
        b"KDDI" => ("3GPP2 EZmovie for KDDI 3G cellphones", "video/3gpp2"),
        [b'3', b'g', b'e' | b'g' | b'h' | b'p' | b'r' | b's', _] => {
            ("MPEG v4 system, 3GPP", "video/3gpp")
        }
        b"heic" => (
            "HEIF Image HEVC Main or Main Still Picture Profile",
            "image/heic",
        ),
        b"heix" => ("HEIF Image HEVC Main 10 Profile", "image/heic"),
        b"hevc" => (
            "HEIF Image Sequenz HEVC Main or Main Still Picture Profile",
            "image/heic-sequence",
        ),
        b"hevx" => (
            "HEIF Image Sequence HEVC Main 10 Profile",
            "image/heic-sequence",
        ),
        b"heim" | b"heis" => ("HEIF Image L-HEVC", "image/heif"),
        b"mif1" => ("HEIF Image", "image/heif"),
        b"msf1" => ("HEIF Image Sequence", "image/heif-sequence"),
        b"avif" => ("AVIF Image", "image/avif"),
        b"avis" => ("AVIF Image Sequence", "image/avif"),
        b"mj2s" => ("Motion JPEG 2000 [ISO 15444-3] Simple Profile", "video/mj2"),
        b"mjp2" => ("Motion JPEG 2000 [ISO 15444-3] General Profile", ""),
        b"JP2 " => ("JPEG 2000 Image (.JP2) [ISO 15444-1 ?]", "image/jp2"),
        b"F4V " => ("Video for Adobe Flash Player 9+ (.F4V)", MP4),
        b"F4P " => ("Protected Video for Adobe Flash Player 9+ (.F4P)", MP4),
        b"F4A " => ("Audio for Adobe Flash Player 9+ (.F4A)", "audio/mp4"),
        b"F4B " => ("Audio Book for Adobe Flash Player 9+ (.F4B)", "audio/mp4"),
        b"MSNV" => ("MPEG-4 (.MP4) for SonyPSP", "audio/mp4"),
        b"NDAS" => ("MP4 v2 [ISO 14496-14] Nero Digital AAC Audio", "audio/mp4"),
        b"NDSC" => ("MPEG-4 (.MP4) Nero Cinema Profile", MP4),
        b"NDSH" => ("MPEG-4 (.MP4) Nero HDTV Profile", MP4),
        b"NDSM" => ("MPEG-4 (.MP4) Nero Mobile Profile", MP4),
        b"NDSP" => ("MPEG-4 (.MP4) Nero Portable Profile", MP4),
        b"NDSS" => ("MPEG-4 (.MP4) Nero Standard Profile", MP4),
        b"NDXC" => ("H.264/MPEG-4 AVC (.MP4) Nero Cinema Profile", MP4),
        b"NDXH" => ("H.264/MPEG-4 AVC (.MP4) Nero HDTV Profile", MP4),
        b"NDXM" => ("H.264/MPEG-4 AVC (.MP4) Nero Mobile Profile", MP4),
        b"NDXP" => ("H.264/MPEG-4 AVC (.MP4) Nero Portable Profile", MP4),
        b"NDXS" => ("H.264/MPEG-4 AVC (.MP4) Nero Standard Profile", ""),
        b"ARRI" => ("MPEG v4 system, ARRI Digital Camera", MP4),
        b"bbxm" => (
            "Blinkbox Master File: H.264 video/16-bit LE LPCM audio",
            MP4,
        ),
        b"jp2 " => ("JPEG 2000", "image/jp2"),
        b"jpx " => ("JPEG 2000 w/ extensions (.JPX) [ISO 15444-2]", "image/jpx"),
        b"jpm " => ("JPEG 2000 Compound Image (.JPM) [ISO 15444-6]", "image/jpm"),
        b"caqv" => ("Casio Digital Camera", ""),
        b"CAEP" => ("Canon Digital Camera", ""),
        b"CDes" => ("Convergent Design", ""),
        b"pana" => ("Panasonic Digital Camera", ""),
        b"ROSS" => ("Ross Video", ""),
        b"sdv " => ("SD Memory Card Video", ""),
        b"ssc1" => ("Samsung stereo, single stream (patent pending)", ""),
        b"piff" => ("Protected Interoperable File Format", ""),
        b"cmfc" => ("CMAF Track Format", ""),
        b"msdh" | b"msix" => (
            "Media Segment conforming to ISO base media file format.",
            "",
        ),
        b"dsms" => ("Media Segment DASH conformant", ""),
        b"sims" => ("Media Segment for Sub-Indexed Media Segment format", ""),
        b"lmsg" => (
            "Last Media Segment indicator for ISO base media file format.",
            "",
        ),
        b"risx" => ("Representation Index Segment for MPEG-2 TS Segments", ""),
        b"dby1" => ("MP4 files with Dolby content", ""),
        b"isc2" => ("ISMACryp 2.0 Encrypted File", ""),
        b"dmpf" => ("Digital Media Project", ""),
        b"drc1" => (
            "Dirac (wavelet compression), encap in ISO base media (MP4)",
            "",
        ),
        b"dvr1" => ("DVB (.DVB) over RTP", "video/vnd.dvb.file"),
        b"dvt1" => ("DVB (.DVB) over MPEG-2 Transport Stream", ""),
        b"odcf" => (
            "OMA DCF DRM Format 2.0 (OMA-TS-DRM-DCF-V2_0-20060303-A)",
            "",
        ),
        b"opf2" => (
            "OMA PDCF DRM Format 2.1 (OMA-TS-DRM-DCF-V2_1-20070724-C)",
            "",
        ),
        b"opx2" => (
            "OMA PDCF DRM + XBS ext (OMA-TS-DRM_XBS-V1_0-20070529-C)",
            "",
        ),
        b"uvvu" => ("UltraViolet file brand for DECE Common Format", ""),
        b"XAVC" => {
            let mut text = b"ISO Media, MPEG v4 system, Sony XAVC Codec".to_vec();
            if let Some(sound) = head.get(118..).filter(|rest| rest.len() >= 4) {
                text.extend(b", Audio \"");
                text.extend(string(sound, 4));
                text.push(b'"');
            }
            return Some(Match::new(text, MP4));
        }
        _ => return Some(Match::new("ISO Media", "")),
    };
    let answer = Match::new(format!("ISO Media, {name}"), mime);
    // Of all the brands, only these come with a name for the file.
    let plain = name.starts_with("MP4 Base Media");
    Some(answer.extensions(if plain && &brand != b"isml" {
        "mp4"
    } else {
        ""
    }))
}

/// RFC 8794, sections 8.1 and 11.2.6: the element DocType of the EBML header names
/// the format. RFC 9559 is Matroska, and WebM is a subset of it.
fn matroska(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"\x1a\x45\xdf\xa3")?;
    let header = &header[..header.len().min(4096)];
    let at = header.windows(2).position(|id| id == b"\x42\x82");
    let value = at.and_then(|at| {
        // The size is a number of 7 bits, or one of 14 bits in two bytes.
        let (size, start) = match header.get(at + 2)? {
            &b if b & 0x80 != 0 => (usize::from(b & 0x7f), at + 3),
            _ => (usize::from(be16(header, at + 2)? & 0x3fff), at + 4),
        };
        header.get(start..start + size)
    });
    Some(match value.map(|value| string(value, 64)) {
        Some(b"webm") => Match::new("WebM", "video/webm"),
        Some(b"matroska") => Match::new("Matroska data", "video/x-matroska"),
        Some(name) => Match::new([b"EBML file, creator ", name].concat(), ""),
        None => Match::new("EBML file", ""),
    })
}

/// Adobe, "SWF File Format Specification", version 19, "The SWF header".
fn flash(head: &[u8]) -> Option<Match> {
    let compression = match head.get(..3)? {
        b"FWS" => "",
        b"CWS" => " (compressed)",
        b"ZWS" => " (lzma compressed)",
        _ => return None,
    };
    let version = *head.get(3)?;
    if version == 0 || version > 50 || head.len() < 8 {
        return None;
    }
    let text = format!("Macromedia Flash data{compression}, version {version}");
    Some(Match::new(text, "application/x-shockwave-flash"))
}

/// The start codes 00 00 01 of ISO/IEC 11172, 13818, and 14496.
fn mpeg(head: &[u8]) -> Option<Match> {
    let coded = head.strip_prefix(b"\0\0\x01")?;
    let (&code, body) = coded.split_first()?;
    let mut text = b"MPEG sequence".to_vec();
    match code {
        // ISO/IEC 13818-1, section 2.5.3.3: 01 starts a pack header of MPEG-2, and
        // 0010 one of ISO/IEC 11172-1, section 2.4.3.2.
        0xba => {
            text.extend(if body.first()? & 0xc0 == 0x40 {
                &b", v2, program multiplex"[..]
            } else {
                b", v1, system multiplex"
            });
            return Some(Match::new(text, "video/mpeg").extensions("vob/evo/mpg/mpeg"));
        }
        0xbb => {
            text.extend(b", v1/2, multiplex (missing pack header)");
            return Some(Match::new(text, ""));
        }
        0xb3 => sequence(&mut text, body)?,
        // ISO/IEC 14496-2, section 6.2.2, and table G.1 for the profiles.
        0xb0 => {
            text.extend(b", v4");
            text.extend(mpeg4_profile(*body.first()?).bytes());
            return Some(Match::new(text, "video/mpeg4-generic"));
        }
        0xb5 => {
            text.extend(b", v4");
            return Some(Match::new(text, "video/mpeg4-generic"));
        }
        // ITU-T H.264, section 7.3.1: a network abstraction layer unit with a
        // sequence parameter set, which has type 7.
        _ if code & 0x1f == 7 => {
            text.extend(b", H.264 video");
            h264(&mut text, body)?;
            return Some(Match::new(text, ""));
        }
        _ => return None,
    }
    Some(Match::new(text, "video/mpeg"))
}

/// ITU-T H.264, section 7.3.2.1.1: the profile, constraints, and level.
fn h264(text: &mut Vec<u8>, body: &[u8]) -> Option<()> {
    let (profile, level) = (body.first()?, body.get(2)?);
    text.extend(match profile {
        66 => &b", baseline"[..],
        77 => b", main",
        88 => b", extended",
        _ => b"",
    });
    // The names of levels run to 6.2, which is 62.
    if !(9..=62).contains(level) {
        return None;
    }
    say!(text, " @ L {level}");
    Some(())
}

/// ISO/IEC 13818-2, sections 6.2.2.1 (the sequence header) and 6.2.2.3 (its
/// extension, which MPEG-1 video lacks).
fn sequence(text: &mut Vec<u8>, body: &[u8]) -> Option<()> {
    let size = be32(body, 0)?;
    let (width, height) = (size >> 20, size >> 8 & 0xfff);
    let (aspect, rate) = (size >> 4 & 15, size & 15);
    match body.get(8..12) {
        Some(b"\0\0\x01\xb8") => text.extend(b", v1, progressive Y'CbCr 4:2:0 video"),
        Some(b"\0\0\x01\xb5") if body.len() > 13 => {
            text.extend(b", v2,");
            // Tables 8-2 and 8-3.
            let (profile, level) = (body[12] & 7, body[13] >> 4);
            text.extend(match profile {
                1 => &b" HP"[..],
                2 => b" Spt",
                3 => b" SNR",
                4 => b" MP",
                5 => b" SP",
                _ => b"",
            });
            text.extend(match level {
                4 => &b"@HL"[..],
                6 => b"@H-14",
                8 => b"@ML",
                10 => b"@LL",
                _ => b"",
            });
            text.extend(if body[13] & 8 != 0 {
                &b" progressive"[..]
            } else {
                b" interlaced"
            });
            text.extend(match body[13] >> 1 & 3 {
                1 => &b" Y'CbCr 4:2:0 video"[..],
                2 => b" Y'CbCr 4:2:2 video",
                3 => b" Y'CbCr 4:4:4 video",
                _ => b"",
            });
        }
        _ => {}
    }
    text.extend(match (width, height) {
        (160, 120) => &b", 160x120"[..],
        (320, 240) => b", 320x240",
        (640, 480) => b", LD-TV 640P",
        (1920, 1080) => b", HD-TV 1920P",
        (768, 576) => b", PAL Capture",
        (352, 240) => b", CIF NTSC",
        (352, 288) => b", CIF PAL",
        (352, 576) => b", CIF PAL 625",
        (352, _) => b", CIF",
        (480, 480) => b", SVCD NTSC 525",
        (480, 576) => b", SVCD PAL 625",
        (704, 480) => b", 4CIF NTSC",
        (704, 576) => b", 4CIF PAL",
        (720, 480) => b", CCIR/ITU NTSC 525",
        (720, 576) => b", CCIR/ITU PAL 625",
        (720, _) => b", CCIR/ITU",
        _ => b"",
    });
    // Table 6-3. Code 1 means square samples, so the size gives the shape.
    let square = matches!(
        (width, height),
        (160, 120) | (320, 240) | (640, 480) | (768, 576)
    );
    text.extend(match (aspect, width) {
        (1, _) if square => &b", 4:3"[..],
        (1, 1920) => b", 16:9",
        (2, 352 | 480 | 704 | 720) => b", 4:3",
        (3, 352 | 480 | 704 | 720) => b", 16:9",
        (4, 352 | 480 | 704 | 720) => b", 11:5",
        _ => b"",
    });
    // Table 6-4.
    const RATES: [&str; 8] = ["23.976", "24", "25", "29.97", "30", "50", "59.94", "60"];
    if let Some(rate) = rate.checked_sub(1).and_then(|i| RATES.get(i as usize)) {
        say!(text, ", {rate} fps");
    }
    Some(())
}

/// ISO/IEC 14496-2, table G.1: a profile in the high half, and its level.
fn mpeg4_profile(code: u8) -> String {
    let (name, level) = match code {
        0x04 => ("simple", 0),
        0x01..=0x03 => ("simple", code),
        0x11 | 0x12 => ("simple scalable", code & 15),
        0x21 | 0x22 => ("core", code & 15),
        0x32 | 0x33 => ("main", code & 15),
        0x35 => ("main", 4),
        0x42 => ("n-bit", 2),
        0x51 => ("scalable texture", 1),
        0x61 | 0x62 => ("simple face animation", code & 15),
        0x63 | 0x64 => ("simple face basic animation", (code & 15) - 2),
        0x71 | 0x72 => ("basic animation text", code & 15),
        0x81 | 0x82 => ("hybrid", code & 15),
        0x91..=0x94 => ("advanced RT simple", code & 15),
        0xa1..=0xa3 => ("core scalable", code & 15),
        0xb1..=0xb4 => ("advanced coding efficiency", code & 15),
        0xc1 | 0xc2 => ("advanced core", code & 15),
        0xd1..=0xd3 => ("advanced scalable texture", code & 15),
        0xe1..=0xe4 => ("simple studio", code & 15),
        0xe5..=0xe8 => ("core studio", (code & 15) - 4),
        0xf7 => return ", advanced simple @ L3b".into(),
        0xf0..=0xf5 => ("advanced simple", code & 15),
        0xf8..=0xfd => ("FGS", (code & 15) - 8),
        _ => return String::new(),
    };
    format!(", {name} @ L{level}")
}

/// ISO/IEC 13818-1, section 2.4.3.2: packets of 188 bytes that start with 47. A
/// Blu-ray disc puts a time of 4 bytes before each.
fn transport(head: &[u8]) -> Option<Match> {
    // An H.264 stream with a start code of 4 bytes (annex B).
    if let Some((unit, body)) = head
        .strip_prefix(b"\0\0\0\x01")
        .and_then(|rest| rest.split_first())
    {
        if unit & 0x1f != 7 {
            return None;
        }
        let mut text = b"JVT NAL sequence, H.264 video".to_vec();
        h264(&mut text, body)?;
        return Some(Match::new(text, ""));
    }
    let packets = |start: usize, size: usize, count: usize| {
        (0..count).all(|i| head.get(start + size * i) == Some(&0x47))
    };
    if packets(0, 188, 5) {
        let answer = Match::new("MPEG transport stream data", "video/MP2T");
        return Some(answer.extensions("ts"));
    }
    packets(4, 192, 5).then(|| {
        let text = "BDAV MPEG-2 Transport Stream (M2TS)";
        Match::new(text, "video/MP2T").extensions("m2ts/mts")
    })
}

/// Autodesk Animator's FLI and FLC, "The FLIC file format", "The FLIC header".
fn flic(head: &[u8]) -> Option<Match> {
    let (name, mime, unit) = match le16(head, 4)? {
        0xaf11 => ("FLI", "video/x-fli", "/70s"),
        0xaf12 => ("FLC", "video/x-flc", "ms"),
        _ => return None,
    };
    let word = |at| le16(head, at);
    let (frames, width, height, depth) = (word(6)?, word(8)?, word(10)?, word(12)?);
    let speed = le32(head, 16)?;
    if width == 0 || height == 0 || !matches!(depth, 0..=32) || word(14)? > 3 {
        return None;
    }
    let depth = if depth == 0 { 8 } else { depth };
    let text = format!(
        "{name} animation, {width}x{height}x{depth}, {frames} frames, {speed}{unit} per frame"
    );
    Some(Match::new(text, mime))
}

/// The containers of games, and IVF.
fn games(head: &[u8]) -> Option<Match> {
    let long = |at| le32(head, at);
    // The MultimediaWiki's "IVF": 32 bytes, with the codec's code at 8.
    if head.starts_with(b"DKIF") {
        let mut text = b"Duck IVF video file, codec ".to_vec();
        text.extend(string(head.get(8..12)?, 4));
        let (width, height, frames) = (le16(head, 12)?, le16(head, 14)?, long(24)?);
        say!(text, ", {width}x{height}, {frames} frames");
        return Some(Match::new(text, "video/x-ivf"));
    }
    // RAD Game Tools, as "Bink Container" and "Smacker" of the same describe them.
    if let Some(revision) = head
        .strip_prefix(b"BIK")
        .and_then(|rest| rest.first())
        .filter(|b| b.is_ascii_alphanumeric())
    {
        let (frames, width, height) = (long(8)?, long(20)?, long(24)?);
        let (rate, scale, tracks) = (long(28)?, long(32)?, long(40).unwrap_or(0));
        let mut text = format!(
            "Bink Video rev.{}, {width}x{height}, {frames} frames at rate {scale}/{rate}",
            char::from(*revision)
        );
        // For each track come the size of its packets, and then its rate and flags.
        let first = 44 + 4 * tracks as usize;
        match tracks {
            0 => text += ", no audio",
            n => {
                let s = if n == 1 { "" } else { "s" };
                text += &format!(", {n} audio track{s}");
                if let (Some(rate), Some(flags)) = (le16(head, first), le16(head, first + 2)) {
                    let kind = if flags & 0x2000 != 0 {
                        "stereo"
                    } else {
                        "mono"
                    };
                    text += &format!(" {rate}Hz {kind}");
                }
            }
        }
        return Some(Match::new(text, ""));
    }
    if head.starts_with(b"SMK2") || head.starts_with(b"SMK4") {
        let (width, height, frames) = (long(4)?, long(8)?, long(12)?);
        let text = format!(
            "RAD Game Tools Smacker Multimedia version {}, {width} x {height}, {frames} frames",
            char::from(head[3])
        );
        return Some(Match::new(text, ""));
    }
    if head.starts_with(b"Interplay MVE File\x1a\0") {
        return Some(Match::new("Interplay MVE Movie", ""));
    }
    None
}

/// SMPTE 314M, section 4.3.1: a header section, and in it the bit DSF, which
/// tells systems of 50 fields. The number of the track application is APT.
fn dif(head: &[u8]) -> Option<Match> {
    let header = head
        .strip_prefix(b"\x1f\x07\0")
        .filter(|header| header.len() > 1)?;
    let kind = if header[1] & 7 == 1 { "DVCPRO" } else { "DV" };
    let system = if header[0] & 0x80 == 0 { "NTSC" } else { "PAL" };
    let text = format!("DIF ({kind}) movie file ({system})");
    Some(Match::new(text, "video/x-dv"))
}
