//! Documents of office programs, and the ZIP files that are documents.
use crate::{be16, be32, date, hex, le16, le32, le64, say, signed, string, Match, Sign};

const SIGNS: &[Sign] = &[
    // The start of a database file, whose bytes 4 to 19 name its engine. The
    // Microsoft Support article "Determine the version of an Access database".
    (
        4,
        b"Standard Jet DB",
        "Microsoft Access Database",
        "application/x-msaccess",
        "",
    ),
    (
        4,
        b"Standard ACE DB",
        "Microsoft Access Database",
        "application/x-msaccess",
        "",
    ),
    // [MS-CHM] section 2.2: the ITSF header.
    (
        0,
        b"ITSF",
        "MS Windows HtmlHelp Data",
        "application/vnd.ms-htmlhelp",
        "chm",
    ),
    // [MS-ONESTORE] section 2.3.1: guidFileType of .one and of .onetoc2.
    (
        0,
        b"\xe4\x52\x5c\x7b\x8c\xd8\xa7\x4d\xae\xb1\x53\x78\xd0\x29\x96\xd3",
        "Microsoft OneNote",
        "application/onenote",
        "one",
    ),
    (
        0,
        b"\xa1\x2f\xff\x43\xd9\xef\x76\x4c\x9e\xe2\x10\xea\x57\x22\x76\x5f",
        "Microsoft OneNote Revision Store File",
        "",
        "",
    ),
];

pub fn identify(head: &[u8]) -> Option<Match> {
    rtf(head)
        .or_else(|| shortcut(head))
        .or_else(|| outlook(head))
        .or_else(|| wordperfect(head))
        .or_else(|| drawing(head))
        .or_else(|| book(head))
        .or_else(|| signed(head, SIGNS))
}

/// "Rich Text Format (RTF) Specification", version 1.9.1, "Header": the version,
/// a character set, and then control words in any order.
fn rtf(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"{\\rtf")?;
    let mut text = b"Rich Text Format data, version ".to_vec();
    text.extend(header.first());
    let header = &header[..header.len().min(1024)];
    // The header ends where the first group, such as the font table, starts.
    let words = header.split(|&b| b == b'{').next()?.split(|&b| b == b'\\');
    let words: Vec<_> = words
        .skip(1)
        .map(|word| {
            let end = word.iter().position(|b| !b.is_ascii_alphanumeric());
            &word[..end.unwrap_or(word.len())]
        })
        .collect();
    let has = |name: &[u8]| words.contains(&name);
    let number = |name: &[u8]| {
        let digits = words.iter().find_map(|word| {
            word.strip_prefix(name)
                .filter(|rest| rest.first().is_some_and(u8::is_ascii_digit))
        });
        std::str::from_utf8(digits?).ok()
    };
    if has(b"ansi") {
        text.extend(b", ANSI");
    } else if has(b"mac") {
        text.extend(b", Apple Macintosh");
    } else if has(b"pca") {
        text.extend(b", IBM PS/2, code page 850");
    } else if has(b"pc") {
        text.extend(b", IBM PC, code page 437");
    }
    for (name, label) in [
        ("ansicpg", "code page"),
        ("adeflang", "default middle east language ID"),
        ("deflang", "default language ID"),
    ] {
        if let Some(value) = number(name.as_bytes()) {
            say!(text, ", {label} {value}");
        }
    }
    Some(Match::new(text, "text/rtf").extensions("rtf"))
}

/// [MS-SHLLINK] section 2.1: a header of 76 bytes, then a list of item IDs
/// (section 2.2), and the place of the target (section 2.3).
fn shortcut(head: &[u8]) -> Option<Match> {
    const START: &[u8] = b"\x4c\0\0\0\x01\x14\x02\0\0\0\0\0\xc0\0\0\0\0\0\0\x46";
    if !head.starts_with(START) {
        return None;
    }
    let mut text = b"MS Windows shortcut".to_vec();
    let (flags, attributes) = (le32(head, 20)?, le32(head, 24)?);
    // Section 2.1.1. The number of the icon goes in place of an empty name.
    const FLAGS: [&str; 27] = [
        "Item id list present",
        "Points to a file or directory",
        "Has Description string",
        "Has Relative path",
        "Has Working directory",
        "Has command line arguments",
        "",
        "Unicoded",
        "NoLinkInfo",
        "HasEnvironment",
        "RunInSeparateProcess",
        "",
        "HasDarwinID",
        "RunAsUser",
        "HasExpIcon",
        "NoPidlAlias",
        "",
        "RunWithShimLayer",
        "ForceNoLinkTrack",
        "EnableTargetMetadata",
        "DisableLinkPathTracking",
        "DisableKnownFolderTracking",
        "DisableKnownFolderAlias",
        "AllowLinkToLink",
        "UnaliasOnSave",
        "PreferEnvironmentPath",
        "KeepLocalIDListForUNCTarget",
    ];
    for (i, name) in FLAGS.iter().enumerate() {
        if flags >> i & 1 != 0 && !name.is_empty() {
            say!(text, ", {name}");
        } else if flags >> i & 1 != 0 && i == 6 {
            say!(text, ", Icon number={}", le32(head, 56)? as i32);
        }
    }
    // Section 2.1.2.
    const ATTRIBUTES: [&str; 15] = [
        "Read-Only",
        "Hidden",
        "System",
        "Reserved1",
        "Directory",
        "Archive",
        "Reserved2",
        "Normal",
        "Temporary",
        "Sparse",
        "Reparse point",
        "Compressed",
        "Offline",
        "NeedIndexed",
        "Encrypted",
    ];
    for (i, name) in ATTRIBUTES.iter().enumerate() {
        if attributes >> i & 1 != 0 {
            say!(text, ", {name}");
        }
    }
    for (at, name) in [(28, "ctime"), (36, "atime"), (44, "mtime")] {
        // A FILETIME counts tenths of microseconds from 1601.
        let seconds = (le64(head, at)? / 10_000_000).checked_sub(11_644_473_600);
        if let Some(time) = seconds.and_then(|n| u32::try_from(n).ok()) {
            say!(text, ", {name}={}", date(time));
        }
    }
    say!(text, ", length={}", le32(head, 52)?);
    text.extend(match le32(head, 60)? {
        3 => &b", window=showmaximized"[..],
        7 => b", window=showminnoactive",
        _ => b", window=normal",
    });
    // Section 2.1.3: a virtual key, and then the keys that go with it.
    let (key, others) = (*head.get(64)?, *head.get(65)?);
    if key != 0 {
        text.extend(b", hot key ");
        text.push(key);
        for (bit, name) in [(1, "+SHIFT"), (2, "+CONTROL"), (4, "+ALT")] {
            if others & bit != 0 {
                text.extend(name.bytes());
            }
        }
    }
    target(&mut text, head.get(76..)?, flags);
    let answer = Match::new(text, "application/x-ms-shortcut");
    Some(answer.extensions("lnk"))
}

fn target(text: &mut Vec<u8>, mut rest: &[u8], flags: u32) -> Option<()> {
    if flags & 1 != 0 {
        let size = usize::from(le16(rest, 0)?);
        say!(text, ", IDListSize {size:#06x}");
        // The first item is a folder of the desktop, which has a class.
        if let Some(b"\x14\0\x1f") = rest.get(2..5) {
            let id = rest.get(6..22)?;
            say!(
                text,
                ", Root folder \"{:08X}-{:04X}-{:04X}-{:02X}{:02X}-",
                le32(id, 0)?,
                le16(id, 4)?,
                le16(id, 6)?,
                id[8],
                id[9]
            );
            for byte in &id[10..] {
                say!(text, "{byte:02X}");
            }
            text.push(b'"');
        }
        rest = rest.get(2 + size..)?;
    }
    if flags & 2 != 0 && le32(rest, 8)? & 1 != 0 {
        let path = string(rest.get(le32(rest, 16)? as usize..)?, 260);
        text.extend(b", LocalBasePath \"");
        text.extend(path);
        text.push(b'"');
    }
    Some(())
}

/// [MS-PST] section 2.2.2.6: the header, which has two layouts.
fn outlook(head: &[u8]) -> Option<Match> {
    let mut text = b"Microsoft Outlook Personal Storage (".to_vec();
    if !head.starts_with(b"!BDN") || head.get(8..10) != Some(b"SM") {
        return None;
    }
    let version = le16(head, 10)?;
    let unicode = version >= 23;
    let name = if unicode {
        ">=2003, Unicode"
    } else {
        "<=2002, ANSI"
    };
    say!(text, "{name}, version {version})");
    for (at, name) in [(14, "bPlatformCreate"), (15, "bPlatformAccess")] {
        // Both have the value 1 in a sound file.
        let value = head.get(at)?;
        if !matches!(value, 0 | 1) {
            say!(text, ", {name}={value}");
        }
    }
    // Where the fields are that follow the layouts apart.
    let (unique, size, sentinel) = if unicode {
        (40, le64(head, 184)?, 512)
    } else {
        (32, le32(head, 168)?.into(), 460)
    };
    let nonzero = |text: &mut Vec<u8>, name: &str, value: u32| {
        if value != 0 {
            say!(text, ", {name}={value:#x}");
        }
    };
    nonzero(&mut text, "dwReserved1", le32(head, 16)?);
    nonzero(&mut text, "dwReserved2", le32(head, 20)?);
    if unicode {
        let unused = le64(head, 24)?;
        if unused != 0 {
            say!(text, ", bidUnused={unused:#018x}");
        }
    }
    nonzero(&mut text, "dwUnique", le32(head, unique)?);
    if !unicode {
        nonzero(&mut text, "dwReserved", le32(head, 164)?);
    }
    say!(text, ", {size} bytes");
    // Both are 80 and more in a sound file: 80 itself, and the way of encoding.
    let (mark, method) = (head.get(sentinel)?, *head.get(sentinel + 1)?);
    if *mark != 0x80 {
        say!(text, ", bSentinel={}", hex(*mark));
    }
    if method != 0 {
        say!(text, ", bCryptMethod={method}");
    }
    if unicode {
        if let Some(sum) = le32(head, 524).filter(|&n| n != 0) {
            say!(text, ", CRC32 {sum:#010x}");
        }
    }
    Some(Match::new(text, "application/vnd.ms-outlook").extensions("pst"))
}

/// Corel, "WordPerfect File Format": the prefix of 16 bytes, "File Header".
fn wordperfect(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"\xffWPC")?;
    let (&product, &kind) = (header.get(4)?, header.get(5)?);
    let (&major, &minor) = (header.get(6)?, header.get(7)?);
    if product != 1 {
        return None;
    }
    const PRINTER: &str = "WordPerfect printer data";
    let (name, mime, extensions) = match kind {
        1 => ("WordPerfect macro", "application/x-wordperfect-wpm", "wpm"),
        2 => (
            "WordPerfect help file",
            "application/x-wordperfect-help",
            "fil",
        ),
        4 => (
            "WordPerfect VAX keyboard definition",
            "application/x-wordperfect-keyboard",
            "",
        ),
        10 => (
            "WordPerfect document",
            "application/vnd.wordperfect",
            "wpd/wpt/wkb/icr/tut/sty/tst/crs",
        ),
        11 => ("WordPerfect dictionary", "", ""),
        12 => ("WordPerfect thesaurus", "", ""),
        13 => ("WordPerfect block", "", ""),
        14 => ("WordPerfect rectangular block", "", ""),
        15 => ("WordPerfect column block", "", ""),
        16 => (PRINTER, "application/x-wordperfect-prs", "prs"),
        19 => (PRINTER, "application/x-wordperfect-all", "all"),
        21 => (
            "WordPerfect Overlay file",
            "application/x-wordperfect-fil",
            "fil",
        ),
        22 => (
            "WordPerfect graphic image",
            "image/x-wordperfect-graphics",
            "wpg",
        ),
        23 => ("WordPerfect hyphenation code", "", ""),
        _ => ("", "", ""),
    };
    let name = match name {
        "" => format!("Corel WordPerfect: Unknown filetype {kind}"),
        _ => name.to_owned(),
    };
    // Version 5.1 wrote 0.1.
    let major = if major == 0 { 5 } else { major };
    let text = format!("{name}, v{major}.{minor}");
    Some(Match::new(text, mime).extensions(extensions))
}

/// Open Design Alliance, "Open Design Specification for .dwg files", version 5.4.1,
/// section 3.2.1: the version of the program that a drawing is for.
fn drawing(head: &[u8]) -> Option<Match> {
    let release = match head.strip_prefix(b"AC10")?.first_chunk()? {
        b"06" => "Release 10",
        b"09" => "Release 11/12",
        b"12" => "Release 13",
        b"14" => "Release 14",
        b"15" => "2000",
        b"18" => "2004/2005/2006",
        b"21" => "2007/2008/2009",
        b"24" => "2010/2011/2012",
        b"27" => "2013-2017",
        b"32" => "2018/2019/2020",
        _ => return None,
    };
    let text = format!("DWG AutoDesk AutoCAD {release}");
    Some(Match::new(text, "image/vnd.dwg"))
}

/// Palm, "Palm File Format Specification", "Palm Database Files": the type, the
/// creator, and the places of the records. The first record of a book is the
/// PalmDOC header and the MOBI header of the MobileRead wiki's page "MOBI".
fn book(head: &[u8]) -> Option<Match> {
    const MOBI: (&str, &str) = ("Mobipocket", "application/x-mobipocket-ebook");
    let (name, mime) = match head.get(60..68)? {
        b"BOOKMOBI" => MOBI,
        b"TEXtREAd" => ("AportisDoc/PalmDOC", ""),
        _ => return None,
    };
    let start = be32(head, 78)? as usize;
    let record = head.get(start..)?;
    let title = |out: &mut Vec<u8>, title: &[u8]| {
        if !title.is_empty() {
            out.extend(b" \"");
            out.extend(title);
            out.push(b'"');
        }
    };
    let mut out = format!("{name} E-book").into_bytes();
    let header = record.get(16..20) == Some(b"MOBI");
    if name != MOBI.0 {
        title(&mut out, string(head, 32));
    } else if header {
        let (at, size) = (be32(record, 84)? as usize, be32(record, 88)? as usize);
        let rest = record.get(at..).unwrap_or_default();
        title(&mut out, string(rest, size.min(1024)));
    }
    match be16(record, 0)? {
        1 => out.extend(b", uncompressed"),
        _ => say!(out, ", {} bytes uncompressed", be32(record, 4)?),
    }
    if header {
        say!(out, ", codepage {}", be32(record, 28)?);
    }
    if let kind @ 1.. = be16(record, 12)? {
        say!(out, ", encrypted (type {kind})");
    }
    Some(Match::new(out, mime))
}

/// The names and starts of the members of a ZIP file, as far as they are here.
/// The size in a local header (APPNOTE section 4.3.7) can be missing, and then the
/// next header is searched for.
struct Members<'a>(&'a [u8]);
impl<'a> Iterator for Members<'a> {
    type Item = (&'a [u8], u16, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        const HEADER: &[u8] = b"PK\x03\x04";
        let bytes = self.0;
        let at = if bytes.starts_with(HEADER) {
            0
        } else {
            bytes.windows(4).position(|start| start == HEADER)?
        };
        let header = &bytes[at..];
        let (flags, size) = (le16(header, 6)?, le32(header, 18)?);
        let (name, extra) = (le16(header, 26)?, le16(header, 28)?);
        let name = header.get(30..30 + usize::from(name))?;
        let data = header.get(30 + name.len() + usize::from(extra)..)?;
        let size = match size {
            u32::MAX => wide_size(&header[30 + name.len()..][..usize::from(extra)]),
            _ => Some(size.into()),
        };
        self.0 = match size.and_then(|size| usize::try_from(size).ok()) {
            Some(size) if flags & 8 == 0 => data.get(size..).unwrap_or_default(),
            _ => data,
        };
        Some((name, extra, data))
    }
}

/// APPNOTE section 4.5.3: a local header has both sizes in the extra field with
/// the number 1, and the compressed one is the second.
fn wide_size(mut extra: &[u8]) -> Option<u64> {
    loop {
        let (kind, size) = (le16(extra, 0)?, le16(extra, 2)?);
        if kind == 1 {
            return le64(extra, 12).filter(|_| size >= 16);
        }
        extra = extra.get(4 + usize::from(size)..)?;
    }
}

/// What a ZIP file is, if it is more than an archive. The first member tells.
pub fn zipped(head: &[u8]) -> Option<Match> {
    const JAR: &str = "Java archive data (JAR)";
    const APK: &str = "application/vnd.android.package-archive";
    if !head.starts_with(b"PK\x03\x04") {
        return None;
    }
    let mut members = Members(head);
    let (name, extra, data) = members.next()?;
    // OpenDocument 1.3 part 2, section 3.3, and EPUB OCF 3.3, section 4.3: the
    // type is stored at a fixed place, so its member has no extra field.
    if name == b"mimetype" && extra == 0 && le16(head, 8)? == 0 {
        let size = le32(head, 18)? as usize;
        return Some(declared(data.get(..size.min(data.len()))?));
    }
    // The JAR File Specification leaves the mark of the tool jar to it: an extra
    // field with the ID CAFE.
    if extra >= 4 && le16(head, 30 + name.len()) == Some(0xcafe) {
        return Some(Match::new(JAR, "application/java-archive").extensions("jar"));
    }
    // The same: the manifest is the first file of what that tool makes. An Android
    // package that is signed in this way also has code or a table of resources.
    if name == b"META-INF/MANIFEST.MF" {
        let mut signs = [("classes.dex", false), ("resources.arsc", false)];
        for (name, ..) in members {
            for (sign, there) in &mut signs {
                *there |= name == sign.as_bytes();
            }
        }
        return Some(match signs.iter().find(|(_, there)| *there) {
            Some((sign, _)) => {
                let text = format!("Android package (APK), with MANIFEST.MF and {sign}");
                Match::new(text, APK).extensions("apk")
            }
            None => Match::new(JAR, "application/java-archive").extensions("jar"),
        });
    }
    // The Android guide "Application fundamentals" names the manifest and the
    // code. The build tools of Android put their notes first.
    let sign = match name {
        b"AndroidManifest.xml" | b"classes.dex" => name,
        b"META-INF/com/android/build/gradle/app-metadata.properties" => {
            b"gradle app-metadata.properties"
        }
        _ => b"",
    };
    if !sign.is_empty() {
        let text = [b"Android package (APK), with ", sign].concat();
        return Some(Match::new(text, APK).extensions("apk"));
    }
    if let Some(rest) = name.strip_prefix(b"Payload/") {
        // Apple, "Bundle Programming Guide": the program is one folder in Payload.
        // Other files, such as the Finder's .DS_Store, can come before it.
        let app = |name: &[u8]| {
            name.starts_with(b"Payload/") && name.windows(5).any(|part| part == b".app/")
        };
        let there = app(name) || members.any(|(name, ..)| app(name));
        let answer = Match::new("IOS/iPadOS IPA file iOS App", "application/x-ios-app");
        // The reference has the extension only for a folder without data.
        let folder = rest.is_empty() && le32(head, 18)? == 0;
        let extensions = if folder { "ipa" } else { "" };
        return there.then(|| answer.extensions(extensions));
    }
    // ECMA-376 part 2, sections 6.5.3 and 7.2.3: the names that a package has,
    // whatever is in it. Every package has the first two, in any place.
    const TYPES: &[u8] = b"[Content_Types].xml";
    const RELATIONS: &[u8] = b"_rels/.rels";
    let starts = [TYPES, b"_rels/", b"docProps", b"customXml", b"[trash]"];
    let mut found = part(name);
    if found.is_none() && !starts.iter().any(|start| name.starts_with(start)) {
        return None;
    }
    let marked = |name: &[u8]| name == TYPES || name == RELATIONS;
    let mut package = marked(name);
    let mut count = 1;
    for (name, ..) in members.by_ref() {
        count += 1;
        package |= marked(name);
        found = found.or_else(|| part(name));
        if package && found.is_some() {
            return found;
        }
    }
    // Any ZIP file can have folders with these names. They decide alone only if the
    // list goes on past these bytes, so that the central directory is not here.
    if members.0.windows(4).any(|start| start == b"PK\x01\x02") {
        found = None;
    }
    let other = || (name == TYPES && count > 3).then(|| Match::new("Microsoft OOXML", ""));
    found.or_else(other)
}

/// The folder for the parts of each program, as Office names them.
fn part(name: &[u8]) -> Option<Match> {
    const TYPE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    const SHEET: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
    const SLIDES: &str =
        "application/vnd.openxmlformats-officedocument.presentationml.presentation";
    let folder = name.iter().position(|&b| b == b'/')?;
    let (text, mime, extensions) = match &name[..folder] {
        b"word" => ("Microsoft Word 2007+", TYPE, "docx"),
        b"xl" => ("Microsoft Excel 2007+", SHEET, "xlsx"),
        b"ppt" => ("Microsoft PowerPoint 2007+", SLIDES, "pptx"),
        b"visio" => (
            "Microsoft Visio 2013+",
            "application/vnd.ms-visio.drawing.main+xml",
            "",
        ),
        _ => return None,
    };
    Some(Match::new(text, mime).extensions(extensions))
}

/// A document that gives its own MIME type. The types are those of appendix C of
/// OpenDocument 1.3 part 3, and of the older OpenOffice.org XML File Format 1.0.
fn declared(mime: &[u8]) -> Match {
    let mime = mime.trim_ascii_end();
    let named = |text: &'static str, mime: &[u8], extension: &'static str| Match {
        mime: mime.to_vec().into(),
        ..Match::new(text, "").extensions(extension)
    };
    if mime == b"application/epub+zip" {
        return named("EPUB document", mime, "");
    }
    if let Some(kind) = mime.strip_prefix(b"application/vnd.oasis.opendocument.") {
        let (text, extension) = match kind {
            b"text" => ("OpenDocument Text", "odt"),
            b"text-template" => ("OpenDocument Text Template", "ott"),
            b"text-web" => ("OpenDocument HTML Document Template", "oth"),
            b"text-master" => ("OpenDocument Master Document", "odm"),
            b"text-master-template" => ("OpenDocument Master Template", "otm"),
            b"graphics" => ("OpenDocument Drawing", "odg"),
            b"graphics-template" => ("OpenDocument Drawing Template", "otg"),
            b"presentation" => ("OpenDocument Presentation", "odp"),
            b"presentation-template" => ("OpenDocument Presentation Template", "otp"),
            b"spreadsheet" => ("OpenDocument Spreadsheet", "ods"),
            b"spreadsheet-template" => ("OpenDocument Spreadsheet Template", "ots"),
            b"chart" => ("OpenDocument Chart", "odc"),
            b"chart-template" => ("OpenDocument Chart Template", "otc"),
            b"formula" => ("OpenDocument Formula", "odf"),
            b"formula-template" => ("OpenDocument Formula Template", "otf"),
            b"base" | b"database" => ("OpenDocument Database", "odb"),
            b"image" => ("OpenDocument Image", "odi"),
            b"image-template" => ("OpenDocument Image Template", "oti"),
            _ => return Match::new("OpenDocument", ""),
        };
        return named(text, mime, extension);
    }
    if let Some(kind) = mime.strip_prefix(b"application/vnd.sun.xml.") {
        let (text, extension) = match kind {
            b"writer" => ("OpenOffice.org 1.x Writer document", "sxw"),
            b"writer.template" => ("OpenOffice.org 1.x Writer template", "stw"),
            b"writer.global" => ("OpenOffice.org 1.x Writer global document", "sxg"),
            b"calc" => ("OpenOffice.org 1.x Calc spreadsheet", "sxc"),
            b"calc.template" => ("OpenOffice.org 1.x Calc template", "stc"),
            b"draw" => ("OpenOffice.org 1.x Draw document", "sxd"),
            b"draw.template" => ("OpenOffice.org 1.x Draw template", "std"),
            b"impress" => ("OpenOffice.org 1.x Impress presentation", "sxi"),
            b"impress.template" => ("OpenOffice.org 1.x Impress template", "sti"),
            b"math" => ("OpenOffice.org 1.x Math document", "sxm"),
            b"base" => ("OpenOffice.org 1.x Database file", "sdb"),
            _ => ("", ""),
        };
        if !text.is_empty() {
            return named(text, mime, extension);
        }
    }
    let mut text = b"Zip data (MIME type \"".to_vec();
    text.extend(string(mime, 64));
    text.extend(b"\"?)");
    Match::new(text, "application/zip")
}
