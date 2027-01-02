//! Sound: compressed streams, containers of samples, and music data.
use crate::{be16, be32, le16, le32, say, signed, string, Match, Sign};

/// Formats that need no more than their first bytes.
const SIGNS: &[Sign] = &[
    // RFC 4867, section 5: the file format of AMR and AMR-WB.
    (
        0,
        b"#!AMR-WB",
        "Adaptive Multi-Rate Codec (Wideband)",
        "audio/AMR-WB",
        "awb",
    ),
    (
        0,
        b"#!AMR",
        "Adaptive Multi-Rate Codec (GSM telephony)",
        "audio/AMR",
        "amr",
    ),
    // "WavPack 4 & 5 Binary File / Block Format", section 2.0.
    (0, b"wvpk", "WavPack Lossless Audio", "", ""),
    // "TTA Lossless Audio Codec, Format Description": TTA1 is its only version.
    (0, b"TTA1", "True Audio Lossless Audio", "", ""),
    // Sony, "DSF File Format Specification", and Philips, "DSDIFF".
    (
        0,
        b"DSD \x1c\0\0\0",
        "DSF audio bitstream data",
        "audio/x-dsf",
        "dsf",
    ),
    // RealNetworks, "RealMedia File Format", and the older form of RealAudio.
    (
        0,
        b".ra\xfd",
        "RealAudio sound file",
        "audio/x-pn-realaudio",
        "",
    ),
    (
        0,
        b".RMF\0\0\0",
        "RealMedia file",
        "application/vnd.rn-realmedia",
        "",
    ),
    // ISO/IEC 14496-3, sections 1.A.3.2 (ADIF) and 1.7.2 (LOAS).
    (0, b"ADIF", "MPEG ADIF, AAC, CBR", "audio/x-hx-aac-adif", ""),
];

pub fn identify(head: &[u8]) -> Option<Match> {
    ogg(head)
        .or_else(|| flac(head))
        .or_else(|| id3(head))
        .or_else(|| midi(head))
        .or_else(|| sun(head))
        .or_else(|| form(head))
        .or_else(|| signed(head, SIGNS))
        .or_else(|| blocks(head))
        .or_else(|| tracker(head))
        .or_else(|| chip(head))
        .or_else(|| ac3(head))
        .or_else(|| loas(head))
        .or_else(|| mpeg(head))
}

fn loas(head: &[u8]) -> Option<Match> {
    (be16(head, 0)? & 0xffe0 == 0x56e0).then(|| Match::new("MPEG-4 LOAS", "audio/x-mp4a-latm"))
}

/// ISO/IEC 11172-3, section 2.4.2.3 (the header of a frame), and ISO/IEC
/// 13818-3, section 2.4.2.3, for the lower rates. AAC in ADTS (ISO/IEC 13818-7,
/// section 6.2) has the same start, and layer 0.
fn mpeg(head: &[u8]) -> Option<Match> {
    let start = be16(head, 0)?;
    if start & 0xffe0 != 0xffe0 {
        return None;
    }
    let (version, layer) = (start >> 3 & 3, start >> 1 & 3);
    let third = *head.get(2)?;
    if layer == 0 {
        return (start & 0xfff0 == 0xfff0)
            .then(|| adts(version, head))
            .flatten();
    }
    let (rate, frequency) = (usize::from(third >> 4), usize::from(third >> 2 & 3));
    // The bit rates in kbit/s, for the indexes from 1 to 14.
    const LAYER_1_LOW: [u16; 14] = [
        32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
    ];
    const LAYER_2: [u16; 14] = [
        32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
    ];
    const LAYER_3: [u16; 14] = [
        32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const LOW: [u16; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    // Version 1 is reserved. A layer I stream of MPEG-1, and one of layer III with
    // no usual rate, look too much like other data.
    let (name, rates) = match (version, layer) {
        (0, 1) => ("layer III,  v2.5", LOW),
        (2, 1) => ("layer III, v2", LOW),
        (2, 2) => ("layer II, v2", LOW),
        (2, 3) => ("layer I, v2", LAYER_1_LOW),
        (3, 2) => ("layer II, v1", LAYER_2),
        (3, 1) if (1..15).contains(&rate) => ("layer III, v1", LAYER_3),
        _ => return None,
    };
    let mut text = format!("MPEG ADTS, {name}").into_bytes();
    if let Some(rate) = rate.checked_sub(1).and_then(|i| rates.get(i)) {
        if name == "layer III, v1" {
            say!(text, ", {rate} kbps");
        } else {
            say!(text, ", {rate:3} kbps");
        }
    }
    let frequencies = match version {
        3 => ["44.1", "48", "32"],
        2 => ["22.05", "24", "16"],
        _ => ["11.025", "12", "8"],
    };
    if let Some(frequency) = frequencies.get(frequency) {
        say!(text, ", {frequency} kHz");
    }
    text.extend(match head.get(3)? >> 6 {
        0 => &b", Stereo"[..],
        1 => b", JntStereo",
        2 => b", 2x Monaural",
        _ => b", Monaural",
    });
    Some(Match::new(text, "audio/mpeg"))
}

fn adts(version: u16, head: &[u8]) -> Option<Match> {
    let bits = be16(head, 2)?;
    let mut text = b"MPEG ADTS, AAC".to_vec();
    text.extend(match version & 1 {
        0 => &b", v4"[..],
        _ => b", v2",
    });
    text.extend(match (bits >> 14, version & 1) {
        (0, _) => &b" Main"[..],
        (1, _) => b" LC",
        (2, _) => b" SSR",
        (_, 0) => b" LTP",
        _ => b"",
    });
    const FREQUENCIES: [&str; 12] = [
        "96", "88.2", "64", "48", "44.1", "32", "24", "22.05", "16", "12", "11.025", "8",
    ];
    if let Some(frequency) = FREQUENCIES.get(usize::from(bits >> 10 & 15)) {
        say!(text, ", {frequency} kHz");
    }
    text.extend(match bits >> 6 & 7 {
        0 => &b""[..],
        1 => b", monaural",
        2 => b", stereo",
        3 => b", stereo + center",
        4 => b", stereo+center+LFE",
        5 => b", surround",
        6 => b", surround + LFE",
        _ => b", surround + side",
    });
    Some(Match::new(text, "audio/x-hx-aac-adts"))
}

/// ID3v2.4.0, "Main Structure", section 3.1: the size has 7 bits in each byte.
fn id3(head: &[u8]) -> Option<Match> {
    let tag = head.strip_prefix(b"ID3")?;
    let (major, minor, flags) = (tag.first()?, tag.get(1)?, tag.get(2)?);
    let mut text = format!("Audio file with ID3 version 2.{major}.{minor}").into_bytes();
    for (bit, words) in [
        (0x80, ", unsynchronized frames"),
        (0x40, ", extended header"),
        (0x20, ", experimental"),
        (0x10, ", footer present"),
    ] {
        if flags & bit != 0 {
            text.extend(words.bytes());
        }
    }
    let size = tag
        .get(3..7)?
        .iter()
        .fold(0, |n, &b| n << 7 | usize::from(b & 127));
    let sound = head
        .get(10 + size..)
        .and_then(|rest| mpeg(rest).or_else(|| flac(rest)));
    let Some(sound) = sound else {
        return Some(Match::new(text, ""));
    };
    text.extend(b", contains:");
    // The reference gives the most usual kind on the same line.
    let usual = sound.description.starts_with(b"MPEG ADTS, layer III, v1");
    text.extend(if usual { &b" "[..] } else { b"\n- " });
    text.extend(&sound.description);
    Some(Match {
        description: text,
        ..sound
    })
}

/// ATSC A/52, sections 5.4.1 (syncinfo) and 5.4.2 (bsi).
fn ac3(head: &[u8]) -> Option<Match> {
    const MIME: &str = "audio/vnd.dolby.dd-raw";
    let info = head.strip_prefix(b"\x0b\x77")?;
    let (code, stream, mode) = (info.get(2)?, info.get(3)?, info.get(4)?);
    let mut text = b"ATSC A/52 aka AC-3 aka Dolby Digital stream".to_vec();
    // Annex E gives E-AC-3 a number of its own, and another layout.
    if stream >> 3 > 10 {
        return Some(Match::new(text, MIME));
    }
    text.extend(match code >> 6 {
        0 => &b", 48 kHz,"[..],
        1 => b", 44.1 kHz,",
        2 => b", 32 kHz,",
        _ => b", reserved frequency,",
    });
    let channels = mode >> 5;
    text.extend(match (stream & 7, channels) {
        (0, _) => &b", complete main (CM)"[..],
        (1, _) => b", music and effects (ME)",
        (2, _) => b", visually impaired (VI)",
        (3, _) => b", hearing impaired (HI)",
        (4, _) => b", dialogue (D)",
        (5, _) => b", commentary (C)",
        (6, _) => b", emergency (E)",
        (_, 0) => b"",
        (_, 1) => b", voiceover (VO)",
        _ => b", karaoke",
    });
    const LAYOUTS: [&str; 8] = [
        "1+1 front",
        "1 front/0 rear",
        "2 front/0 rear",
        "3 front/0 rear",
        "2 front/1 rear",
        "3 front/1 rear",
        "2 front/2 rear",
        "3 front/2 rear",
    ];
    say!(text, " {},", LAYOUTS[usize::from(channels)]);
    if channels == 2 {
        text.extend(match mode >> 3 & 3 {
            0 => &b" Dolby Surround not indicated"[..],
            1 => b" not Dolby Surround encoded",
            2 => b" Dolby Surround encoded",
            _ => b" reserved Dolby Surround mode",
        });
    }
    // Two bits for each mix level that the layout has come before lfeon.
    let effects = match channels {
        0 | 1 => 0x10,
        5 | 7 => 1,
        _ => 4,
    };
    if mode & effects != 0 {
        text.extend(b" LFE on,");
    }
    // Table 5.18. Each rate has two codes.
    const RATES: [u16; 19] = [
        32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
    ];
    if let Some(rate) = RATES.get(usize::from(code >> 1 & 31)) {
        say!(text, ", {rate} kbit/s");
    }
    Some(Match::new(text, MIME))
}

/// "Vorbis I specification", section 5.2.1: the second packet, which starts the second page,
/// has the name of the encoder. That of Xiph.Org ends in the date of its release.
fn vorbis_encoder(head: &[u8], text: &mut Vec<u8>) {
    let comments = head.get(58..).and_then(|page| {
        let packet = page.strip_prefix(b"OggS")?;
        packet.get(27 - 4 + usize::from(*packet.get(22)?)..)
    });
    let Some(name) = comments
        .and_then(|packet| packet.strip_prefix(b"\x03vorbis"))
        .and_then(|rest| rest.get(4..))
    else {
        return;
    };
    let makers = [&b"Xiph.Org libVorbis I"[..], b"Xiphophorus libVorbis I"];
    let Some(maker) = makers.into_iter().find(|maker| name.starts_with(maker)) else {
        return;
    };
    text.extend(b", created by: ");
    text.extend(maker);
    let version = match name
        .get(maker.len() + 1..maker.len() + 9)
        .unwrap_or_default()
    {
        [b'2', b'0', b'0', b'0' | b'1', ..] if maker == makers[0] => "pre-1.0 CVS",
        b"20011217" => "1.0 RC3",
        b"20020717" => "1.0",
        b"20030909" => "1.0.1",
        b"20040629" => "1.1.0 RC1",
        b"20050304" => "1.1.2",
        b"20070622" => "1.2.0",
        b"20090624" => "1.2.2",
        b"20090709" => "1.2.3",
        b"20100325" => "1.3.1",
        b"20101101" => "1.3.2",
        b"20120203" => "1.3.3",
        b"20140122" => "1.3.4",
        b"20150105" => "1.3.5",
        _ => return,
    };
    say!(text, " ({version})");
}

/// RFC 3533, section 6: a page, and in it a packet that names its codec.
fn ogg(head: &[u8]) -> Option<Match> {
    let page = head.strip_prefix(b"OggS")?;
    let mut text = b"Ogg data".to_vec();
    let mut mime = "audio/ogg";
    let packet = head
        .get(27 + usize::from(*page.get(22)?)..)
        .unwrap_or_default();
    // "Vorbis I specification", section 4.2.2.
    if packet.starts_with(b"\x01vorbis") {
        text.extend(b", Vorbis audio");
        if let (Some(&channels), Some(rate)) = (packet.get(11), le32(packet, 12)) {
            count(&mut text, channels);
            say!(text, ", {rate} Hz");
        }
        let bits = |at| le32(packet, at).map(|n| n as i32);
        if let (Some(most), Some(usual), Some(least)) = (bits(16), bits(20), bits(24)) {
            text.push(b',');
            if least > 0 {
                say!(text, " <{least}");
            }
            say!(text, " ~{usual}");
            if most > 0 {
                say!(text, " >{most}");
            }
            text.extend(b" bps");
        }
        vorbis_encoder(head, &mut text);
    } else if packet.starts_with(b"OpusHead") {
        // RFC 7845, section 5.1.
        text.extend(b", Opus audio");
        if let (Some(version), Some(&channels)) = (packet.get(8), packet.get(9)) {
            say!(text, ", version {}.{}", version >> 4, version & 15);
            const LAYOUTS: [&str; 6] = [
                ", 3 channels",
                ", quadraphonic",
                ", 5.0 surround",
                ", 5.1 surround",
                ", 6.1 surround",
                ", 7.1 surround",
            ];
            match usize::from(channels).checked_sub(3) {
                None => count(&mut text, channels),
                Some(i) => match LAYOUTS.get(i) {
                    Some(layout) => text.extend(layout.bytes()),
                    None => say!(text, ", {channels} channels"),
                },
            }
        }
        if let Some(rate) = le32(packet, 12).filter(|&n| n != 0) {
            say!(text, ", {rate} Hz (Input Sample Rate)");
        }
    } else if packet.starts_with(b"Speex   ") {
        text.extend(b", Speex audio");
    } else if packet.starts_with(b"\x7fFLAC") {
        // RFC 9639, section 10.1.
        text.extend(b", FLAC audio");
    } else if packet.starts_with(b"\x80theora") {
        text.extend(b", Theora video");
        mime = "video/ogg";
    } else if packet.starts_with(b"fishead\0") {
        text.extend(b", Skeleton");
        if let (Some(major), Some(minor)) = (le16(packet, 8), le16(packet, 10)) {
            say!(text, " v{major}.{minor}");
        }
        mime = "video/ogg";
    } else if packet.starts_with(b"\x80kate\0\0\0") {
        text.extend(b", Kate (Karaoke and Text)");
        if let (Some(major), Some(minor)) = (packet.get(9), packet.get(10)) {
            say!(text, " v{major}.{minor}");
        }
        // "The Kate bitstream format", "BOS packet": one encoding, and two names.
        if packet.get(12) == Some(&0) {
            text.extend(b", utf8 encoding");
        }
        for (at, name) in [(32, "language"), (48, "category")] {
            match packet.get(at..at + 16).map(|name| string(name, 16)) {
                Some([]) | None => say!(text, ", no {name} set"),
                Some(value) => {
                    say!(text, ", {name} ");
                    text.extend(value);
                }
            }
        }
        mime = "application/ogg";
    } else {
        mime = "application/octet-stream";
    }
    Some(Match::new(text, mime))
}

/// `, mono`, `, stereo`, or the number of channels.
fn count(text: &mut Vec<u8>, channels: u8) {
    match channels {
        1 => text.extend(b", mono"),
        2 => text.extend(b", stereo"),
        _ => say!(text, ", {channels} channels"),
    }
}

/// RFC 9639, section 8.2: the block STREAMINFO comes first. Its samples take 36
/// bits, and follow the rate, the channels, and the size of a sample.
fn flac(head: &[u8]) -> Option<Match> {
    let info = head.strip_prefix(b"fLaC")?;
    let mut text = b"FLAC audio bitstream data".to_vec();
    let fields = info
        .get(14..22)
        .and_then(|bytes| Some(u64::from_be_bytes(bytes.try_into().ok()?)));
    if let Some(fields) = fields.filter(|_| info[0] & 127 == 0) {
        let bits = (fields >> 36 & 31) + 1;
        // Section 9.1.4 has codes for these sizes.
        if matches!(bits, 4 | 8 | 12 | 16 | 24) {
            say!(text, ", {bits} bit");
        }
        count(&mut text, (fields >> 41 & 7) as u8 + 1);
        // Section 9.1.2 has codes for these rates. The reference leaves out 8 kHz.
        let name = match fields >> 44 {
            11025 => "11.025",
            16000 => "16",
            22050 => "22.05",
            24000 => "24",
            32000 => "32",
            44100 => "44.1",
            48000 => "48",
            88200 => "88.2",
            96000 => "96",
            176_400 => "176.4",
            192_000 => "192",
            _ => "",
        };
        if !name.is_empty() {
            say!(text, ", {name} kHz");
        }
        match fields & 0xf_ffff_ffff {
            0 => text.extend(b", length unknown"),
            samples if samples >> 32 != 0 => text.extend(b", >4G samples"),
            samples => say!(text, ", {samples} samples"),
        }
    }
    Some(Match::new(text, "audio/flac"))
}

/// "Standard MIDI Files 1.0", "Header Chunks".
fn midi(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"MThd")?;
    let mut text = b"Standard MIDI data".to_vec();
    if let (Some(format), Some(tracks), Some(division)) =
        (be16(header, 4), be16(header, 6), be16(header, 8))
    {
        let s = if tracks == 1 { "" } else { "s" };
        let division = division & 0x7fff;
        say!(
            text,
            " (format {format}) using {tracks} track{s} at 1/{division}"
        );
    }
    Some(Match::new(text, "audio/midi"))
}

/// Sun Microsystems, au(4): the header of an audio file.
fn sun(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b".snd")?;
    const PLAIN: &str = "audio/basic";
    let (name, mime) = match be32(header, 8)? {
        1 => (" 8-bit ISDN mu-law,", PLAIN),
        2 => (" 8-bit linear PCM [REF-PCM],", PLAIN),
        3 => (" 16-bit linear PCM,", PLAIN),
        4 => (" 24-bit linear PCM,", PLAIN),
        5 => (" 32-bit linear PCM,", PLAIN),
        6 => (" 32-bit IEEE floating point,", PLAIN),
        7 => (" 64-bit IEEE floating point,", PLAIN),
        8 => (" Fragmented sample data,", ""),
        10 => (" DSP program,", ""),
        11 => (" 8-bit fixed point,", ""),
        12 => (" 16-bit fixed point,", ""),
        13 => (" 24-bit fixed point,", ""),
        14 => (" 32-bit fixed point,", ""),
        18 => (" 16-bit linear with emphasis,", ""),
        19 => (" 16-bit linear compressed,", ""),
        20 => (" 16-bit linear with emphasis and compression,", ""),
        21 => (" Music kit DSP commands,", ""),
        23 => (
            " 8-bit ISDN mu-law compressed (CCITT G.721 ADPCM voice enc.),",
            "audio/x-adpcm",
        ),
        24 => (" compressed (8-bit CCITT G.722 ADPCM)", ""),
        25 => (" compressed (3-bit CCITT G.723.3 ADPCM),", ""),
        26 => (" compressed (5-bit CCITT G.723.5 ADPCM),", ""),
        27 => (" 8-bit A-law (CCITT G.711),", ""),
        _ => ("", ""),
    };
    let mut text = format!("Sun/NeXT audio data:{name}");
    if let (Some(rate), Some(channels)) = (be32(header, 12), be32(header, 16)) {
        text += match channels {
            1 => " mono,",
            2 => " stereo,",
            4 => " quad,",
            _ => "",
        };
        text += &format!(" {rate} Hz");
    }
    Some(Match::new(text, mime))
}

/// Electronic Arts, "EA IFF 85", section 5, and the registry of its forms.
fn form(head: &[u8]) -> Option<Match> {
    if head.starts_with(b"FRM8") && head.get(12..16) == Some(b"DSD ") {
        let answer = Match::new("DSDIFF audio bitstream data", "audio/x-dff");
        return Some(answer.extensions("dff"));
    }
    let form = head.strip_prefix(b"FORM")?;
    const AIFF: &str = "audio/x-aiff";
    let kind = form.get(4..8)?;
    let (name, mime) = match kind {
        b"AIFF" => (", AIFF audio", AIFF),
        b"AIFC" => (", AIFF-C compressed audio", AIFF),
        b"8SVX" => (", 8SVX 8-bit sampled sound voice", AIFF),
        b"16SV" => (", 16SV 16-bit sampled sound voice", ""),
        b"ILBM" => (", ILBM interleaved image", ""),
        b"ACBM" => (", ACBM continuous image", ""),
        b"FTXT" => (", FTXT formatted text", ""),
        b"ANIM" => (", ANIM animation", ""),
        b"SMUS" => (", SMUS simple music", ""),
        b"RGB8" => (", RGB8 24-bit RGB image", ""),
        b"IFRS" => (", Blorb Interactive Fiction", ""),
        b"FAXX" => (", FAXX fax image", ""),
        b"PREF" => (", PREF preferences", ""),
        b"CTLG" => (", CTLG message catalog", ""),
        b"AMFF" => (", AMFF AmigaMetaFile format", ""),
        b"MAUD" => (", MAUD MacroSystem audio", ""),
        b"LWOB" => (", LWOB 3-D object", ""),
        b"LWO2" => (", LWO2 3-D object, v2", ""),
        b"LWLO" => (", LWLO 3-D layered object", ""),
        b"TDDD" => (", TDDD 3-D rendering", ""),
        b"DTYP" => (", DTYP datatype description", ""),
        b"CMUS" => (", CMUS complex music", ""),
        b"FANT" => (", Fantavision animation", ""),
        b"RGBN" => (", RGBN 12-bit RGB image", ""),
        b"DR2D" => (", DR2D 2-D object", ""),
        b"WORD" => (", ProWrite document", ""),
        b"IFZS" => (
            ", Z-machine or Glulx saved game file (Quetzal)",
            "application/x-blorb",
        ),
        _ => ("", ""),
    };
    let mut text = format!("IFF data{name}");
    // "ILBM IFF Interleaved Bitmap", section 2.2: the size comes first in BMHD.
    if kind == b"ILBM" && form.get(8..12) == Some(b"BMHD") {
        if let (Some(width), Some(height)) = (be16(form, 16), be16(form, 18)) {
            text += &format!(", {width} x {height}");
        }
    }
    let answer = Match::new(text, mime);
    Some(if kind == b"AIFF" {
        answer.extensions("aiff/aif/aff")
    } else {
        answer
    })
}

/// Files of sampled sound with a header of their own.
fn blocks(head: &[u8]) -> Option<Match> {
    // Creative Labs, "Creative Voice File (VOC) Format": the version is a word.
    if let Some(header) = head.strip_prefix(b"Creative Voice File\x1a") {
        let version = le16(header, 2)?;
        let text = format!(
            "Creative Labs voice data - version {}.{}",
            version >> 8,
            version & 255
        );
        return Some(Match::new(text, "audio/x-unknown"));
    }
    // Apple, "Core Audio Format Specification 1.0", "CAF File Header".
    if let Some(header) = head.strip_prefix(b"caff") {
        let text = format!("CoreAudio Format audio file version {}", be16(header, 0)?);
        return Some(Match::new(text, ""));
    }
    // Sonic Foundry, "Sony Pictures Digital Wave 64": a RIFF file whose names are
    // GUIDs, and whose sizes have 64 bits.
    if head.starts_with(b"riff\x2e\x91\xcf\x11\xa5\xd6\x28\xdb\x04\xc1\0\0") {
        let mut text = b"Sony Wave64 RIFF data".to_vec();
        if head.get(24..28) == Some(b"wave") {
            text.extend(b", WAVE 64 audio");
            if head.get(40..44) == Some(b"fmt ") {
                if let (Some(channels), Some(rate)) = (le16(head, 66), le32(head, 68)) {
                    match channels {
                        1 => text.extend(b", mono"),
                        2 => text.extend(b", stereo"),
                        n => say!(text, ", {n} channels"),
                    }
                    say!(text, " {rate} Hz");
                }
            }
        }
        return Some(Match::new(text, "audio/x-w64"));
    }
    // "Monkey's Audio SDK", "APE_COMMON_HEADER". The layout changed at 3.98.
    if let Some(header) = head.strip_prefix(b"MAC ") {
        let version = le16(header, 0)?;
        let mut text = format!("Monkey's Audio compressed format version {version}");
        if version < 3980 {
            if let Some(rate) = le32(header, 8) {
                text += &format!(", sample rate {rate}");
            }
        }
        return Some(Match::new(text, "audio/x-ape"));
    }
    musepack(head)
}

/// The Musepack documents "SV7 Specification" and "SV8 Specification".
fn musepack(head: &[u8]) -> Option<Match> {
    const MIME: &str = "audio/x-musepack";
    if head.starts_with(b"MPCK") {
        return Some(Match::new("Musepack audio (MPCK)", MIME));
    }
    let header = head.strip_prefix(b"MP+")?;
    let mut text = b"Musepack audio (MP+)".to_vec();
    let version = header.first()?;
    if version & 15 == 7 {
        say!(text, ", SV 7.{}", version >> 4);
        const PROFILES: [&str; 16] = [
            "no profile",
            "profile 'Unstable/Experimental'",
            "",
            "",
            "",
            "quality 0",
            "quality 1",
            "quality 2 (Telephone)",
            "quality 3 (Thumb)",
            "quality 4 (Radio)",
            "quality 5 (Standard)",
            "quality 6 (Xtreme)",
            "quality 7 (Insane)",
            "quality 8 (BrainDead)",
            "quality 9",
            "quality 10",
        ];
        let profile = PROFILES[usize::from(header.get(7)? >> 4)];
        if !profile.is_empty() {
            say!(text, ", {profile}");
        }
        // The last digit tells releases, betas, and alphas apart.
        match header.get(24) {
            Some(0) => text.extend(b", Buschmann 1.7.0-9, Klemm 0.90-1.05"),
            Some(n) => say!(
                text,
                ", {} {}.{:02}",
                match (n % 10, n % 2) {
                    (0, _) => "Release",
                    (_, 0) => "Beta",
                    _ => "Alpha",
                },
                n / 100,
                n % 100
            ),
            None => {}
        }
    } else if version & 15 == 8 {
        text.extend(b", SV 8");
    }
    Some(Match::new(text, MIME))
}

/// The modules of music trackers.
fn tracker(head: &[u8]) -> Option<Match> {
    // "The Amiga MOD File Format": 31 samples, 128 positions, and then a tag.
    let (count, maker) = match head.get(1080..1084) {
        Some(b"M.K." | b"M!K!") => (4, "Protracker"),
        Some(b"FLT4") => (4, "Startracker"),
        Some(b"FLT8") => (8, "Startracker"),
        Some(b"6CHN") => (6, "Fasttracker"),
        Some(b"8CHN") => (8, "Fasttracker"),
        _ => (0, ""),
    };
    if count != 0 {
        let mut text = format!("{count}-channel {maker} module sound data Title: \"").into_bytes();
        text.extend(string(head, 20));
        text.push(b'"');
        return Some(Match::new(text, "audio/x-mod"));
    }
    // "Scream Tracker 3.20 File Formats And Mixing Info", "S3M Module header".
    if head.get(44..48) == Some(b"SCRM") {
        let mut text = b"ScreamTracker III Module sound data Title: \"".to_vec();
        text.extend(string(head, 28));
        text.push(b'"');
        return Some(Match::new(text, "audio/x-s3m"));
    }
    // "The XM module format description for XM files version $0104".
    if let Some(rest) = head.strip_prefix(b"Extended Module: ") {
        let mut text = b"Fasttracker II module sound data Title: \"".to_vec();
        text.extend(string(rest, 20));
        text.push(b'"');
        return Some(Match::new(text, "audio/x-mod"));
    }
    // Renaissance, "MTM Module Format".
    if let Some(rest) = head.strip_prefix(b"MTM") {
        let version = rest.first()?;
        let mut text = format!(
            "Multitracker Version {}.{:02} title: \"",
            version >> 4,
            version & 15
        )
        .into_bytes();
        text.extend(string(&rest[1..], 20));
        text.push(b'"');
        return Some(Match::new(text, ""));
    }
    // "Impulse Tracker 2.14p5 technical documentation", "Header Layout".
    if let Some(rest) = head.strip_prefix(b"IMPM") {
        let mut text = b"Impulse Tracker module sound data - \"".to_vec();
        text.extend(string(rest, 26));
        text.push(b'"');
        // The reference takes one number for the other.
        for (at, verb) in [(36, "compatible w/ITv"), (38, "created w/ITv")] {
            if let Some(version) = le16(rest, at).filter(|&n| n != 0) {
                say!(text, " {verb}{version:x}");
            }
        }
        return Some(Match::new(text, "audio/x-mod"));
    }
    None
}

/// Music for the sound chips of old machines.
fn chip(head: &[u8]) -> Option<Match> {
    // "SID file format description", from the High Voltage SID Collection.
    if head.starts_with(b"PSID") || head.starts_with(b"RSID") {
        let version = be16(head, 4)?;
        let name = if head[0] == b'P' {
            "PlaySID v2.2+ (AMIGA) sidtune"
        } else {
            "RSID sidtune PlaySID compatible"
        };
        let mut text = format!("{name} w/ header v{version},").into_bytes();
        for (at, name) in [(22, "name"), (54, "author"), (86, "copyright")] {
            let value = string(head.get(at..)?, 32);
            if !value.is_empty() {
                say!(text, " {name}: \"");
                text.extend(value);
                text.push(b'"');
            }
        }
        return Some(Match::new(text, ""));
    }
    // Kevin Horton, "NSF Specification", version 1.61.
    if let Some(header) = head.strip_prefix(b"NESM\x1a") {
        let mut text = b"NES Sound File (\"".to_vec();
        text.extend(string(header.get(9..)?, 32));
        text.extend(b"\" by ");
        text.extend(string(header.get(41..)?, 32));
        text.extend(b", copyright ");
        text.extend(string(header.get(73..)?, 32));
        say!(
            text,
            "), version {}, {} tracks",
            header.first()?,
            header.get(1)?
        );
        match header.get(117)? & 3 {
            0 => text.extend(b", NTSC"),
            1 => text.extend(b", PAL"),
            _ => text.extend(b", NTSC/PAL dual compatible"),
        }
        return Some(Match::new(text, ""));
    }
    // "SPC File Format", version 0.31: a tag is there if the byte after it is 26.
    if let Some(rest) = head.strip_prefix(b"SNES-SPC700 Sound File Data v") {
        let mut text = b"SNES SPC700 sound file, version ".to_vec();
        text.extend(string(rest, 4));
        if head.get(35) == Some(&26) {
            text.extend(b", with ID666 tag");
            for (at, name) in [(46, "song"), (78, "game")] {
                let value = string(head.get(at..)?, 32);
                if !value.is_empty() {
                    say!(text, ", {name} \"");
                    text.extend(value);
                    text.push(b'"');
                }
            }
        } else {
            text.extend(b", without ID666 tag");
        }
        return Some(Match::new(text, ""));
    }
    None
}
