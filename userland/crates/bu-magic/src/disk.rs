//! Disk images, partition tables, and file systems.
use crate::{be16, be32, date, field, hex, le16, le32, le64, say, signed, string, Match, Sign};

const SIGNS: &[Sign] = &[
    // QEMU, "QED Image File Format", "Header".
    (0, b"QED\0", "QEMU QED Image", "", ""),
    // VMware, "Virtual Disk Format 5.0", "Hosted Sparse Extents" and "ESX
    // Server Sparse Extents".
    (0, b"KDMV", "VMware4 disk image", "", ""),
    (0, b"COWD", "VMWare3", "", ""),
    // Sectors of CD-ROM mode 1 have 16 bytes before their data (ECMA-130).
    (
        37633,
        b"CD001\x01",
        "ISO 9660 CD-ROM filesystem data (raw 2352 byte sectors)",
        "application/x-iso9660-image",
        "",
    ),
    // "Working Paper for Information Processing: Volume and File Structure of
    // CD-ROM" (1986), the draft that became ISO 9660.
    (
        32777,
        b"CDROM\x01",
        "High Sierra CD-ROM filesystem data",
        "",
        "iso",
    ),
];

pub fn identify(head: &[u8]) -> Option<Match> {
    signed(head, SIGNS)
        .or_else(|| luks(head))
        .or_else(|| qcow(head))
        .or_else(|| virtualbox(head))
        .or_else(|| hyper_v(head))
        .or_else(|| iso(head))
        .or_else(|| linux(head).map(|text| Match::new(text, "")))
        .or_else(|| apple(head))
        .or_else(|| boot_sector(head))
}

/// The 36 characters of a UUID in bytes, as RFC 9562 section 4 writes it.
fn uuid(bytes: &[u8]) -> Option<String> {
    let id = u128::from_be_bytes(field(bytes, 0)?);
    let digits = format!("{id:032x}");
    Some(
        [0..8, 8..12, 12..16, 16..20, 20..32]
            .map(|part| &digits[part])
            .join("-"),
    )
}

/// The same with the first three parts in little-endian order.
fn swapped(bytes: &[u8]) -> Option<[u8; 16]> {
    let mut id: [u8; 16] = field(bytes, 0)?;
    id[..4].reverse();
    id[4..6].reverse();
    id[6..8].reverse();
    Some(id)
}

/// "LUKS1 On-Disk Format Specification" 1.2.3, section 2.1, and "LUKS2 On-Disk
/// Format Specification" 1.1.3, section 2.1.
fn luks(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"LUKS\xba\xbe")?;
    let version = be16(header, 0)?;
    let text = |offset, most| Some(string(header.get(offset..)?, most));
    let mut out = format!("LUKS encrypted file, ver {version}").into_bytes();
    if version == 1 {
        out.extend(b" [");
        out.extend([text(2, 32)?, text(34, 32)?, text(66, 32)?].join(&b", "[..]));
        out.extend(b"] UUID: ");
        out.extend(text(162, 40)?);
        say!(out, ", at {} data, ", hex(be32(header, 98)?));
        say!(out, "{} key bytes, MK digest 0x", be32(header, 102)?);
        for byte in header.get(106..126)? {
            say!(out, "{byte:02x}");
        }
        out.extend(b", MK salt 0x");
        for byte in header.get(126..158)? {
            say!(out, "{byte:02x}");
        }
        say!(out, ", {} MK iterations", be32(header, 158)?);
        for slot in 0..8 {
            let at = 202 + 48 * slot;
            if be32(header, at)? == 0x00ac_71f3 {
                let offset = hex(be32(header, at + 40)?);
                say!(out, "; slot #{slot} active, {offset} material offset");
            }
        }
    } else {
        let long = |offset| field(header, offset).map(u64::from_be_bytes);
        say!(out, ", header size {}, ID {}", long(2)?, long(10)?);
        for (words, offset, most) in [(", label ", 18, 48), (", algo ", 66, 32)] {
            let value = text(offset, most)?;
            if !value.is_empty() {
                out.extend(words.bytes());
                out.extend(value);
            }
        }
        say!(out, ", salt {}..., UUID: ", hex(long(98)?));
        out.extend(text(162, 40)?);
        let part = text(202, 48)?;
        if !part.is_empty() {
            out.extend(b", sub label ");
            out.extend(part);
        }
        if long(250)? != 0 {
            say!(out, ", offset {:x}", long(250)?);
        }
        say!(out, ", crc {}...", hex(long(442)?));
        if version == 2 {
            if let Some(area) = head.get(0x1000..) {
                out.extend(b", at 0x1000 ");
                out.extend(string(area, 127));
            }
        }
    }
    Some(
        Match::new(out, "application/x-raw-disk-image")
            .extensions("/luks/img/luksVolumeHeaderBackUp"),
    )
}

/// QEMU, "The QCOW2 file format" ("Header") and "The QCOW Image Format" of 2006
/// for version 1. The name of a base image is at an offset with a length.
fn qcow(head: &[u8]) -> Option<Match> {
    let version = be32(head.strip_prefix(b"QFI\xfb")?, 0)?;
    let long = |offset| field(head, offset).map(u64::from_be_bytes);
    let mut out = format!("QEMU QCOW Image (v{version})").into_bytes();
    let (base, length) = (usize::try_from(long(8)?).ok()?, be32(head, 16)? as usize);
    let (size, encryption) = match version {
        1 => (long(24)?, be32(head, 36)?),
        _ => (long(24)?, be32(head, 32)?),
    };
    if base != 0 {
        out.extend(b", has backing file (path ");
        out.extend(string(head.get(base..)?, length.min(1023)));
        if version == 1 {
            say!(out, ", mtime {}", date(be32(head, 20)?));
        }
        out.push(b')');
    }
    say!(out, ", {size} bytes");
    if encryption == 1 {
        out.extend(b", AES-encrypted");
    }
    Some(Match::new(out, "application/x-qemu-disk"))
}

/// The format of VirtualBox's "Virtual Disk Images", as its manual names them:
/// a text, a signature, the version, and the size after the geometry.
fn virtualbox(head: &[u8]) -> Option<Match> {
    if le32(head, 64)? != 0xbeda_107f {
        return None;
    }
    let mut out = b"VirtualBox Disk Image".to_vec();
    say!(out, ", major {}", le16(head, 70)?);
    say!(out, ", minor {}", le16(head, 68)?);
    let words = string(head, 64);
    if !words.is_empty() {
        out.extend(b" (");
        out.extend(words);
        out.push(b')');
    }
    say!(out, ", {} bytes", le64(head, 368)?);
    Some(Match::new(out, ""))
}

/// Microsoft, "Virtual Hard Disk Image Format Specification" 1.0, "Hard Disk
/// Footer Format", whose copy starts a dynamic disk, and [MS-VHDX] section 2.2.
fn hyper_v(head: &[u8]) -> Option<Match> {
    if let Some(footer) = head.strip_prefix(b"conectix") {
        let mut out = b"Microsoft Disk Image, Virtual Server or Virtual PC, Creator ".to_vec();
        out.extend(string(footer.get(20..)?, 4));
        say!(out, " {}.{} (", be16(footer, 24)?, be16(footer, 26)?);
        match footer.get(28..32)? {
            b"Wi2k" => out.extend(b"W2k"),
            b"Mac " => out.extend(b"Mac"),
            _ => say!(out, "0x{:08x}", be32(footer, 28)?),
        }
        // Seconds since the start of the year 2000.
        let time = be32(footer, 16)?.checked_add(946_684_800);
        say!(out, ") {}", time.map(date).unwrap_or_default());
        let size = u64::from_be_bytes(field(footer, 40)?);
        let cylinders = be16(footer, 48)?;
        let [heads, sectors] = field(footer, 50)?;
        say!(out, ", {size} bytes, CHS {cylinders}/{heads}/{sectors}");
        match be32(footer, 52)? {
            3 => {}
            kind => say!(out, ", type {}", hex(kind)),
        }
        if *footer.get(76)? != 0 {
            say!(out, ", State {}", hex(footer[76]));
        }
        return Some(Match::new(out, "application/x-virtualbox-vhd").extensions("vhd"));
    }
    let creator = head.strip_prefix(b"vhdxfile")?.get(..512)?;
    let units = creator
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .take_while(|&unit| unit != 0);
    let mut out = b"Microsoft Disk Image eXtended, by ".to_vec();
    out.extend(String::from_utf16_lossy(&units.collect::<Vec<_>>()).bytes());
    // Two copies of the header and of the region table, 64 KiB apart.
    if let Some(first) = head
        .get(0x10000..)
        .and_then(|rest| rest.strip_prefix(b"head"))
    {
        say!(out, ", sequence {}", hex(le64(first, 4)?));
        let log = first.get(44..60)?;
        if log.iter().any(|&b| b != 0) {
            let half = |at| field(log, at).map(u64::from_be_bytes);
            say!(out, ", log id 0x{:x}-{:x}", half(0)?, half(8)?);
        }
    }
    if let Some(table) = head
        .get(0x30000..)
        .and_then(|rest| rest.strip_prefix(b"regi"))
    {
        let count = le32(table, 4)?;
        say!(out, "; region, {count} entries");
        for i in 0..count.min(2) as usize {
            let entry = table.get(12 + 32 * i..)?;
            // [MS-VHDX] section 2.2.3.2, "Region Table Entry".
            let name = match u128::from_be_bytes(field(entry, 0)?) {
                0x6677c22d_23f60042_9d64115e_9bfd4a08 => "BAT",
                0x06a27c8b_90479a4b_b8fe575f_050f886e => "Metadata",
                _ => "unknown",
            };
            let (offset, required) = (hex(le64(entry, 16)?), le32(entry, 28)?);
            say!(out, ", id {name}, at {offset}, Required {required}");
        }
    }
    Some(Match::new(out, "").extensions("vhdx"))
}

/// ECMA-119 section 8, "Volume Descriptors", from sector 16, and ECMA-167 part
/// 2 section 9, "Volume recognition sequence", which can follow them. "El
/// Torito" Bootable CD-ROM Format Specification 1.0 has the boot record.
fn iso(head: &[u8]) -> Option<Match> {
    let sectors = || head.get(32768..).unwrap_or_default().chunks(2048).take(32);
    let has = |kind: u8, name: &[u8]| {
        sectors().any(|sector| sector[0] == kind && sector[1..].starts_with(name))
    };
    let udf = match () {
        () if has(0, b"NSR02") => Some("UDF filesystem data (version 1.x)"),
        () if has(0, b"NSR03") => Some("UDF filesystem data (version 2.x)"),
        () => None,
    };
    let Some(volume) = head
        .get(32769..)
        .and_then(|rest| rest.strip_prefix(b"CD001"))
    else {
        let udf = Match::new(udf?, "application/x-udf-image");
        return Some(udf.extensions("iso/udf"));
    };
    let mut out = b"ISO 9660 CD-ROM filesystem data".to_vec();
    if head[510..512] == [0x55, 0xaa] {
        out.extend(b" (DOS/MBR boot sector)");
    }
    out.extend(b" '");
    out.extend(string(volume.get(34..)?, 32).trim_ascii_end());
    out.push(b'\'');
    if let Some(udf) = udf {
        say!(out, " + {udf}");
    }
    if has(0, b"CD001\x01EL TORITO SPECIFICATION") {
        out.extend(b" (bootable)");
    }
    Some(Match::new(out, "application/x-iso9660-image").extensions("iso/iso9660"))
}

/// The file systems of Linux.
fn linux(head: &[u8]) -> Option<Vec<u8>> {
    ext(head)
        .or_else(|| swap(head))
        .or_else(|| xfs(head))
        .or_else(|| btrfs(head))
        .or_else(|| squashfs(head))
        .or_else(|| small(head))
        .or_else(|| minix(head))
        .or_else(|| f2fs(head))
        .or_else(|| erofs(head))
        .or_else(|| volumes(head))
        .or_else(|| jfs(head))
        .or_else(|| reiser(head))
        .or_else(|| ufs(head))
}

/// Images that mkfs.jfs wrote, with and without a label.
fn jfs(head: &[u8]) -> Option<Vec<u8>> {
    let block = head.get(0x8000..)?.strip_prefix(b"JFS1")?;
    let mut out = b"JFS2 filesystem image".to_vec();
    let label = string(block.get(148..)?, 16);
    if !label.is_empty() {
        out.extend(b" (label \"");
        out.extend(label);
        out.extend(b"\")");
    }
    say!(
        out,
        ", {} blocks, blocksize {}",
        le64(block, 4)?,
        le32(block, 12)?
    );
    Some(out)
}

/// Images that mkreiserfs wrote, in both formats, with journals of two sizes and
/// with each hash.
fn reiser(head: &[u8]) -> Option<Vec<u8>> {
    let block = head.get(65536..)?;
    let magic = block.get(52..)?;
    if magic.starts_with(b"ReIsErFs") {
        return Some(b"ReiserFS V3.5".to_vec());
    }
    if magic.starts_with(b"ReIsEr2Fs") {
        return Some(b"ReiserFS V3.6".to_vec());
    }
    let mut out = b"ReiserFS V3.6.19".to_vec();
    if !magic.starts_with(b"ReIsEr3Fs") {
        return None;
    }
    say!(
        out,
        " block size {} num blocks {}",
        le16(block, 44)?,
        le32(block, 0)?
    );
    out.extend(match le32(block, 64)? {
        1 => &b" tea hash"[..],
        2 => b" yura hash",
        3 => b" r5 hash",
        _ => b"",
    });
    Some(out)
}

/// FreeBSD's manual page fs(5), and images that makefs wrote. The first version is
/// 8 KiB from the start, and the second one 64.
fn ufs(head: &[u8]) -> Option<Vec<u8>> {
    let magic = |at, number: u32| {
        let bytes: [u8; 4] = field(head, at + 1372)?;
        let little = u32::from_le_bytes(bytes) == number;
        let found = little || u32::from_be_bytes(bytes) == number;
        found.then(|| (&head[at..], little))
    };
    let new = magic(65536, 0x1954_0119);
    let ((block, little), new) = match new {
        Some(found) => (found, true),
        None => (magic(8192, 0x0001_1954)?, false),
    };
    let word = |at| match little {
        true => le32(block, at),
        false => be32(block, at),
    };
    let wide = |at| {
        let bytes = field(block, at)?;
        Some(match little {
            true => u64::from_le_bytes(bytes),
            false => u64::from_be_bytes(bytes),
        })
    };
    let order = if little { "little" } else { "big" };
    let mut out = b"Unix Fast File system ".to_vec();
    let words = if new { "[v2]" } else { "[v1]" };
    let comma = if new { "" } else { "," };
    say!(out, "{words} ({order}-endian){comma} last mounted on ");
    out.extend(string(block.get(212..)?, 468));
    let volume = string(block.get(680..)?, 32);
    if new && !volume.is_empty() {
        out.extend(b", volume name ");
        out.extend(volume);
    }
    let time = if new { wide(1072)? as u32 } else { word(32)? };
    say!(
        out,
        ", last written at {}, clean flag {}",
        date(time),
        *block.get(209)?
    );
    let blocks = if new {
        say!(out, ", readonly flag {}", *block.get(210)?);
        [wide(1080)?, wide(1088)?]
    } else {
        [word(36)?.into(), word(40)?.into()]
    };
    say!(
        out,
        ", number of blocks {}, number of data blocks {}",
        blocks[0],
        blocks[1]
    );
    say!(out, ", number of cylinder groups {}", word(44)?);
    say!(
        out,
        ", block size {}, fragment size {}",
        word(48)?,
        word(52)?
    );
    if new {
        say!(out, ", average file size {}", word(1196)?);
        say!(out, ", average number of files in dir {}", word(1200)?);
        say!(out, ", pending blocks to free {}", wide(1104)?);
        say!(out, ", pending inodes to free {}", word(1112)?);
        say!(out, ", system-wide uuid {:x}", wide(712)?);
    }
    say!(out, ", minimum percentage of free blocks {}", word(60)?);
    if !new {
        say!(out, ", rotational delay {}ms", word(64)?);
        say!(out, ", disk rotational speed {}rps", word(68)?);
    }
    match word(128)? {
        0 => out.extend(b", TIME optimization"),
        1 => out.extend(b", SPACE optimization"),
        _ => {}
    }
    Some(out)
}

/// The Linux kernel's "ext4 Data Structures and Algorithms", "Super Block".
fn ext(head: &[u8]) -> Option<Vec<u8>> {
    let block = head.get(1024..2048)?;
    if le16(block, 0x38)? != 0xef53 {
        return None;
    }
    let state = le16(block, 0x3a)?;
    let [compatible, incompatible, read_only] =
        [0x5c, 0x60, 0x64].map(|at| le32(block, at).unwrap_or(0));
    // The features that only ext4 has: extents, 64-bit numbers, flexible
    // groups, huge files, and the ones after them. It can do without a journal.
    let journal = compatible & 4 != 0;
    let kind = match journal {
        _ if incompatible & !0x3f != 0 || read_only & !7 != 0 => 4,
        true => 3,
        false => 2,
    };
    let mut out = b"Linux rev ".to_vec();
    say!(out, "{}.{}", le32(block, 0x4c)?, le16(block, 0x3e)?);
    say!(out, " ext{kind} filesystem data");
    // A journal keeps a file system whole, so only one without can be unclean.
    if state & 1 == 0 && !journal {
        out.extend(b" (mounted or unclean)");
    }
    say!(out, ", UUID={}", uuid(&block[0x68..])?);
    let label = string(&block[0x78..], 16);
    if !label.is_empty() {
        out.extend(b", volume name \"");
        out.extend(label);
        out.push(b'"');
    }
    for (is_so, words) in [
        (state & 2 != 0, " (errors)"),
        (incompatible & 1 != 0, " (compressed)"),
        (incompatible & 4 != 0, " (needs journal recovery)"),
        (incompatible & 0x40 != 0, " (extents)"),
        (incompatible & 0x80 != 0, " (64bit)"),
        (read_only & 2 != 0, " (large files)"),
        (read_only & 8 != 0, " (huge files)"),
    ] {
        if is_so {
            out.extend(words.bytes());
        }
    }
    Some(out)
}

/// mkswap(8) and swapon(8): a signature at the end of the first page, whose
/// size is that of the machine, and the header after the first 1024 bytes.
fn swap(head: &[u8]) -> Option<Vec<u8>> {
    let mark = |page: &usize| head.get(page - 10..*page);
    let pages = || [4096, 8192, 16384, 32768, 65536].into_iter();
    if let Some(page) = pages().find(|page| mark(page) == Some(b"SWAP-SPACE")) {
        return Some(format!("Linux old swap file, {}k page size", page / 1024).into_bytes());
    }
    let page = pages().find(|page| mark(page) == Some(b"SWAPSPACE2"))?;
    let little = le32(head, 1024)? < 0x1_0000;
    let number = |at| {
        if little {
            le32(head, at)
        } else {
            be32(head, at)
        }
    };
    let mut out = b"Linux swap file".to_vec();
    say!(
        out,
        ", {}k page size, {} endian, version {}, size {} pages, {} bad pages, ",
        page / 1024,
        if little { "little" } else { "big" },
        number(1024)?,
        number(1028)?,
        number(1032)?,
    );
    let label = string(&head[1052..], 16);
    if label.is_empty() {
        out.extend(b"no label");
    } else {
        out.extend(b"LABEL=");
        out.extend(label);
    }
    say!(out, ", UUID={}", uuid(&head[1036..])?);
    Some(out)
}

/// "XFS Algorithms & Data Structures", 3rd edition, section 13.1,
/// "Superblocks".
fn xfs(head: &[u8]) -> Option<Vec<u8>> {
    let size = be32(head.strip_prefix(b"XFSB")?, 0)?;
    let (version, inode) = (be16(head, 100)?, be16(head, 104)?);
    // Version 5 has no flag for the directories, which are always the second.
    let directories = if version & 0x2000 != 0 { 2 } else { 1 };
    Some(
        format!("SGI XFS filesystem data (blksz {size}, inosz {inode}, v{directories} dirs)")
            .into_bytes(),
    )
}

/// The btrfs documentation, "On-disk Format", "Superblock".
fn btrfs(head: &[u8]) -> Option<Vec<u8>> {
    let block = head.get(0x10000..0x11000)?;
    if &block[0x40..0x48] != b"_BHRfS_M" {
        return None;
    }
    let mut out = b"BTRFS Filesystem".to_vec();
    let label = string(&block[0x12b..], 256);
    if !label.is_empty() {
        out.extend(b" label \"");
        out.extend(label);
        out.extend(b"\",");
    }
    say!(
        out,
        " sectorsize {}, nodesize {}, leafsize {}, UUID={}, {}/{} bytes used, {} devices",
        le32(block, 0x90)?,
        le32(block, 0x94)?,
        le32(block, 0x98)?,
        uuid(&block[0x20..])?,
        le64(block, 0x78)?,
        le64(block, 0x70)?,
        le64(block, 0x88)?,
    );
    Some(out)
}

/// The Linux kernel's "Squashfs 4.0 Filesystem", and "Squashfs Binary Format",
/// "The Superblock", for the numbers of version 4.
fn squashfs(head: &[u8]) -> Option<Vec<u8>> {
    let little = match head.first_chunk()? {
        b"hsqs" => true,
        b"sqsh" => false,
        _ => return None,
    };
    let short = |at| {
        if little {
            le16(head, at)
        } else {
            be16(head, at)
        }
    };
    let word = |at| {
        if little {
            le32(head, at)
        } else {
            be32(head, at)
        }
    };
    let mut out = b"Squashfs filesystem".to_vec();
    say!(out, ", {} endian", if little { "little" } else { "big" });
    let major = short(28)?;
    say!(out, ", version {major}.{}", short(30)?);
    if major == 4 {
        let compression = match short(20)? {
            0 => "uncompressed",
            1 => "zlib compressed",
            2 => "lzma compressed",
            3 => "lzo compressed",
            4 => "xz compressed",
            5 => "lz4 compressed",
            6 => "zstd compressed",
            _ => "compressed",
        };
        let size = match little {
            true => le64(head, 40)?,
            false => u64::from_be_bytes(field(head, 40)?),
        };
        say!(
            out,
            ", {compression}, {size} bytes, {} inodes, blocksize: {} bytes, created: {}",
            word(4)?,
            word(12)?,
            date(word(8)?),
        );
    }
    Some(out)
}

/// The Linux kernel's documentation of cramfs and "ROMFS - ROM File System",
/// and the MTD project's of JFFS2, UBI ("UBI headers"), and UBIFS.
fn small(head: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if head.get(16..32) == Some(b"Compressed ROMFS") {
        let little = head[..4] == [0x45, 0x3d, 0xcd, 0x28];
        let word = |at| {
            if little {
                le32(head, at)
            } else {
                be32(head, at)
            }
        };
        if word(0)? != 0x28cd_3d45 {
            return None;
        }
        let order = if little { "little" } else { "big" };
        say!(out, "Linux Compressed ROM File System data, {order} endian");
        say!(out, " size {}", word(4)?);
        let flags = word(8)?;
        for (bit, words) in [
            (1, " version #2"),
            (2, " sorted_dirs"),
            (0x100, " hole_support"),
        ] {
            if flags & bit != 0 {
                out.extend(words.bytes());
            }
        }
        if flags & 1 != 0 {
            let [crc, edition] = [hex(word(32)?), word(36)?.to_string()];
            let (blocks, files) = (word(40)?, word(44)?);
            say!(
                out,
                " CRC {crc}, edition {edition}, {blocks} blocks, {files} files"
            );
        }
    } else if let Some(rest) = head.strip_prefix(b"-rom1fs-") {
        say!(out, "romfs filesystem, version 1 {} bytes", be32(rest, 0)?);
        out.extend(b", named ");
        out.extend(string(rest.get(8..)?, 32));
        out.push(b'.');
    } else if head.starts_with(b"\x85\x19") && matches!(head.get(3), Some(0x20 | 0xe0)) {
        out.extend(b"Linux jffs2 filesystem data little endian");
    } else if head.starts_with(b"\x19\x85") && matches!(head.get(2), Some(0x20 | 0xe0)) {
        out.extend(b"Linux jffs2 filesystem data big endian");
    } else if let Some([version, ..]) = head.strip_prefix(b"UBI#") {
        say!(out, "UBI image, version {version}");
    } else if let Some(node) = head.strip_prefix(b"\x31\x18\x10\x06") {
        let (crc, sequence) = (le32(node, 0)?, le64(node, 4)?);
        let length = le32(node, 12)?;
        say!(
            out,
            "UBIfs image, sequence number {sequence}, length {length}, CRC 0x{crc:06x}"
        );
    } else {
        return None;
    }
    Some(out)
}

/// Andrew S. Tanenbaum, "Operating Systems: Design and Implementation", "The
/// super-block": the number tells the version and the length of the names.
fn minix(head: &[u8]) -> Option<Vec<u8>> {
    let block = head.get(1024..1056)?;
    let zones = le16(block, 2)?;
    // The block size of 1 KiB, and maps of at least one block each.
    if le16(block, 4)? == 0 || le16(block, 6)? == 0 {
        return None;
    }
    let (names, count) = match (le16(block, 16)?, be16(block, 16)?) {
        (0x137f, _) => ("V1, 14 char names", zones.into()),
        (0x138f, _) => ("V1, 30 char names", zones.into()),
        (0x2468, _) => ("V2, 14 char names", le32(block, 20)?),
        (0x2478, _) => ("V2, 30 char names", le32(block, 20)?),
        (_, 0x137f) => ("V1 (big endian)", be16(block, 2)?.into()),
        (_, 0x138f) => ("V1, 30 char names (big endian)", be16(block, 2)?.into()),
        _ => return None,
    };
    Some(format!("Minix filesystem, {names}, {count} zones").into_bytes())
}

/// The Linux kernel's "WHAT IS Flash-Friendly File System (F2FS)?".
fn f2fs(head: &[u8]) -> Option<Vec<u8>> {
    let block = head.get(1024..2048)?;
    if le32(block, 0)? != 0xf2f5_2010 {
        return None;
    }
    let units = block[124..]
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .take_while(|&unit| unit != 0);
    let name = String::from_utf16_lossy(&units.collect::<Vec<_>>());
    let id = uuid(&block[108..])?;
    Some(format!("F2FS filesystem, UUID={id}, volume name \"{name}\"").into_bytes())
}

/// The EROFS documentation, "EROFS On-disk Format", "Superblock".
fn erofs(head: &[u8]) -> Option<Vec<u8>> {
    let block = head.get(1024..1152)?;
    if le32(block, 0)? != 0xe0f5_e1e2 {
        return None;
    }
    let mut out = b"EROFS filesystem".to_vec();
    if le32(block, 8)? & 1 != 0 {
        out.extend(b", compat: SB_CHKSUM");
    }
    say!(out, ", blocksize={}, exslots={}", block[12], block[13]);
    say!(out, ", uuid={}", uuid(&swapped(&block[48..])?)?);
    let name = string(&block[64..], 16);
    if !name.is_empty() {
        out.extend(b", name=");
        out.extend(name);
    }
    Some(out)
}

/// pvcreate(8) of LVM2, and the "RAID superblock formats" page of the Linux
/// RAID wiki for version 1.
fn volumes(head: &[u8]) -> Option<Vec<u8>> {
    let label = head
        .chunks_exact(512)
        .take(4)
        .find(|sector| sector.starts_with(b"LABELONE"));
    if let Some(label) = label.filter(|label| &label[24..32] == b"LVM2 001") {
        let id = &label[32..64];
        let parts = [0..6, 6..10, 10..14, 14..18, 18..22, 22..26, 26..32];
        let id = parts.map(|part| &id[part]).join(&b'-');
        let mut out = b"LVM2 PV (Linux Logical Volume Manager), UUID: ".to_vec();
        out.extend(id);
        say!(out, ", size: {}", le64(label, 64)?);
        return Some(out);
    }
    let (minor, block) = [(1, 0), (2, 4096)].into_iter().find_map(|(minor, at)| {
        let block = head.get(at..at + 256)?;
        (le32(block, 0)? == 0xa92b_4efc && le32(block, 4)? == 1).then_some((minor, block))
    })?;
    let id = [16, 20, 24, 28].map(|at| format!("{:08x}", be32(block, at).unwrap_or(0)));
    let mut out = b"Linux Software RAID version 1.".to_vec();
    say!(out, "{minor} (1) UUID={} name=", id.join(":"));
    out.extend(string(&block[32..], 32));
    say!(
        out,
        " level={} disks={}",
        le32(block, 72)? as i32,
        le32(block, 92)?
    );
    Some(out)
}

/// Apple Technical Note TN1150, "HFS Plus Volume Format", "Volume Header",
/// "Inside Macintosh: Files", "Master Directory Blocks", and "Apple File System
/// Reference", "nx_superblock_t".
fn apple(head: &[u8]) -> Option<Match> {
    if head.get(32..36) == Some(b"NXSB") {
        let size = le32(head, 36)?;
        let text = format!("Apple File System (APFS), blocksize {size}");
        return Some(Match::new(text, ""));
    }
    let header = head.get(1024..1536)?;
    let state = |attributes: u32| {
        let mounted = attributes & 0x100 == 0;
        [
            if mounted { " (mounted)" } else { "" },
            if attributes & 0x200 == 0 {
                ""
            } else {
                " (spared blocks)"
            },
        ]
        .concat()
    };
    // Times count from the start of 1904.
    let time = |at| be32(header, at)?.checked_sub(2_082_844_800).map(date);
    let mut out = Vec::new();
    match &header[..2] {
        kind @ (b"H+" | b"HX") => {
            let extended = if kind == b"HX" { " Extended" } else { "" };
            say!(out, "Apple HFS Plus{extended}");
            say!(out, " version {} data", be16(header, 2)?);
            out.extend(state(be32(header, 4)?).bytes());
            out.extend(b" last mounted by: '");
            out.extend(string(&header[8..], 4));
            say!(out, "', created: {}", time(16)?);
            say!(out, ", last modified: {}", time(20)?);
            if let Some(checked) = time(28) {
                say!(out, ", last checked: {checked}");
            }
            let [size, count, free] = [40, 44, 48].map(|at| be32(header, at).unwrap_or(0));
            say!(
                out,
                ", block size: {size}, number of blocks: {count}, free blocks: {free}"
            );
            Some(Match::new(out, ""))
        }
        // The attributes say that a volume was unmounted, and its blocks are
        // a multiple of 512 bytes.
        b"BD" if be32(header, 20)? % 512 == 0 && be32(header, 20)? != 0 => {
            out.extend(b"Macintosh HFS data");
            out.extend(state(be16(header, 10)?.into()).bytes());
            let (size, count) = (be32(header, 20)?, be16(header, 18)?);
            say!(out, " block size: {size}, number of blocks: {count}");
            let length = usize::from(header[36]).min(27);
            out.extend(b", volume name: ");
            out.extend(&header[37..37 + length]);
            Some(Match::new(out, "application/x-apple-diskimage").extensions("hfs/dmg"))
        }
        _ => None,
    }
}

/// "Microsoft Extensible Firmware Initiative FAT32 File System Specification"
/// 1.03, "Boot Sector and BPB", and the UEFI Specification 2.10, section
/// 5.2.1, for the partitions of a master boot record.
fn boot_sector(head: &[u8]) -> Option<Match> {
    let sector = head.get(..512)?;
    let signed = sector[510..] == [0x55, 0xaa];
    let mut out = b"DOS/MBR boot sector".to_vec();
    let mut mime = "";
    let short = |at| le16(sector, at).unwrap_or(0);
    let jump = match sector[..3] {
        [0xeb, offset, _] if offset >= 0x22 => Some((u16::from(offset), 2)),
        [0xe9, low, high] => Some((u16::from_le_bytes([low, high]), 3)),
        _ => None,
    };
    let size = short(11);
    let ntfs = sector[3..].starts_with(b"NTFS    ");
    let parameters = size.is_power_of_two()
        && (128..=4096).contains(&size)
        && (short(14) != 0 || ntfs)
        && sector[21] >= 0xf0;
    match jump.filter(|_| parameters) {
        Some((offset, length)) => {
            say!(out, ", code offset {}+{length}", hex(offset));
            let maker = string(&sector[3..], 8);
            if !maker.is_empty() {
                out.extend(b", OEM-ID \"");
                out.extend(maker);
                out.push(b'"');
            }
            let wide = sector[82..].starts_with(b"FAT32");
            parameter_block(&mut out, sector, wide)?;
            let first = head.get(512 * usize::from(short(14))..);
            if sector[54..].starts_with(b"FAT12")
                && sector[21] != 0xf8
                && first.is_some_and(|fat| fat.starts_with(&[sector[21], 0xff, 0xff]))
            {
                out.extend(b", followed by FAT");
                mime = "application/x-ima";
            }
            // "NTFS.com", "NTFS Partition Boot Sector", has the same fields.
            if ntfs {
                say!(out, "; NTFS, sectors/track {}", short(24));
                if sector[36] != 0x80 {
                    say!(out, ", physical drive {}", hex(sector[36]));
                }
                say!(
                    out,
                    ", sectors {}, $MFT start cluster {}, $MFTMirror start cluster {}",
                    le64(sector, 40)?,
                    le64(sector, 48)?,
                    le64(sector, 56)?,
                );
                // A size below one cluster is a power of 2, as a negative number.
                for (at, words) in [(64, "RecordSegment"), (68, "index block")] {
                    match sector[at] as i8 {
                        n @ ..0 => say!(out, ", bytes/{words} 2^(-1*{n})"),
                        n => say!(out, ", clusters/{words} {n}"),
                    }
                }
                say!(out, ", serial number 0{:x}", le64(sector, 72)?);
            }
        }
        None if signed => partitions(&mut out, sector),
        None => return None,
    }
    // Without the signature, the parameters have to hold what they should.
    let known = signed || matches!(&sector[54..59], b"FAT12" | b"FAT16");
    known.then(|| Match::new(out, mime))
}

/// The BIOS parameter block, without the values that every disk has.
fn parameter_block(out: &mut Vec<u8>, sector: &[u8], wide: bool) -> Option<()> {
    let short = |at| le16(sector, at);
    let word = |at| le32(sector, at);
    if short(11)? != 512 {
        say!(out, ", Bytes/sector {}", short(11)?);
    }
    if sector[13] > 1 {
        say!(out, ", sectors/cluster {}", sector[13]);
    }
    if !matches!((short(14)?, wide), (32, true) | (0 | 1, false)) {
        say!(out, ", reserved sectors {}", short(14)?);
    }
    match sector[16] {
        0 | 2 => {}
        1 => say!(out, ", FAT  1"),
        n => say!(out, ", FATs {n}"),
    }
    if short(17)? != 0 {
        say!(out, ", root entries {}", short(17)?);
    }
    if short(19)? != 0 {
        say!(out, ", sectors {} (volumes <=32 MB)", short(19)?);
    }
    if sector[21] != 0xf0 {
        say!(out, ", Media descriptor {}", hex(sector[21]));
    }
    if short(22)? != 0 {
        say!(out, ", sectors/FAT {}", short(22)?);
    }
    say!(out, ", sectors/track {}", short(24)?);
    if !matches!(short(26)?, 0 | 2) {
        say!(out, ", heads {}", short(26)?);
    }
    if word(28)? != 0 {
        say!(out, ", hidden sectors {}", word(28)?);
    }
    if word(32)? != 0 {
        say!(out, ", sectors {} (volumes > 32 MB)", word(32)?);
    }
    if wide {
        say!(out, ", FAT (32 bit), sectors/FAT {}", word(36)?);
        for (at, usual, words) in [
            (40, 0, "extension flags"),
            (42, 0, "fsVersion"),
            (44, 2, "rootdir cluster"),
            (48, 1, "infoSector"),
        ] {
            // Only the cluster has 32 bits.
            let value = if at == 44 {
                word(at)?
            } else {
                short(at)?.into()
            };
            match value {
                n if n == usual => {}
                n if at == 40 => say!(out, ", {words} {}", hex(n)),
                n => say!(out, ", {words} {n}"),
            }
        }
        if short(50)? == 0 {
            out.extend(b", no Backup boot sector");
        }
    }
    let end = if wide { 64 } else { 36 };
    if !matches!(sector[end], 0 | 0x80) {
        say!(out, ", physical drive {}", hex(sector[end]));
    }
    if sector[end + 1] != 0 {
        say!(out, ", reserved {}", hex(sector[end + 1]));
    }
    let mark = sector[end + 2];
    if mark != 0x29 {
        say!(out, ", dos < 4.0 BootSector ({})", hex(mark));
    }
    if mark == 0x29 || mark == 0x28 && !wide {
        say!(out, ", serial number {}", hex(word(end + 3)?));
    }
    if mark == 0x29 {
        let label = &sector[end + 7..end + 18];
        if label == b"NO NAME    " {
            out.extend(b", unlabeled");
        } else {
            out.extend(b", label: \"");
            out.extend(string(label, 11));
            out.push(b'"');
        }
    }
    if !wide {
        out.extend(match &sector[54..59] {
            b"FAT12" => &b", FAT (12 bit)"[..],
            b"FAT16" => b", FAT (16 bit)",
            _ => b", FAT (1Y bit by descriptor)",
        });
    }
    Some(())
}

/// The four entries at byte 446: a state, the first and last places as a
/// cylinder, a head, and a sector, the type, and the place and size in sectors.
fn partitions(out: &mut Vec<u8>, sector: &[u8]) {
    let entries = [0, 1, 2, 3].map(|i| &sector[446 + 16 * i..462 + 16 * i]);
    let states = entries.map(|entry| entry[0]);
    if states.iter().any(|state| !matches!(state, 0 | 0x80..=0x8f)) {
        return;
    }
    for (i, entry) in entries.iter().enumerate().filter(|(_, e)| e[4] != 0) {
        say!(out, "; partition {} : ID={}", i + 1, hex(entry[4]));
        match entry[0] {
            0 => {}
            0x80 => out.extend(b", active"),
            state => say!(out, ", active {}", hex(state)),
        }
        for (words, at) in [("start", 1), ("end", 5)] {
            let cylinder = u16::from(entry[at + 1] >> 6) << 8 | u16::from(entry[at + 2]);
            let (head, number) = (entry[at], entry[at + 1] & 63);
            say!(out, ", {words}-CHS (0x{cylinder:x},{head},{number})");
        }
        let [start, size] = [8, 12].map(|at| le32(entry, at).unwrap_or(0));
        say!(out, ", startsector {start}, {size} sectors");
    }
    // An extended partition starts with such a table of at most two entries:
    // the partition, and the link to the next table.
    let empty = |i: usize| entries[i].iter().all(|&b| b == 0);
    if sector[0] == 0 && states[0] == 0 && entries[0][4] != 0 && empty(2) && empty(3) {
        if empty(1) {
            out.extend(b", extended partition table (last)");
        } else if matches!(entries[1][4], 5 | 15) {
            out.extend(b", extended partition table");
        }
    }
}
