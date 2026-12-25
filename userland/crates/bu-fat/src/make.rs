//! Lay out and write an empty FAT volume. The fields of the boot sector and
//! the file system information sector, the limits of each width, and the
//! default cluster sizes of FAT32 follow Microsoft's FAT specification 1.03,
//! sections 3 through 6. The defaults that it leaves open are those of the
//! reference, as volumes that it made show them.
use super::{names, put, put32, stamp::Stamp};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Seek, SeekFrom, Write},
};

/// What the user chose. What is `None` has a default that depends on the size.
#[derive(Clone, Debug)]
pub struct Settings {
    pub atari: bool,
    pub align: bool,
    pub width: Option<usize>,
    pub sectors_per_cluster: Option<usize>,
    pub sector: Option<usize>,
    pub fats: usize,
    pub root_entries: Option<usize>,
    pub reserved: Option<usize>,
    pub backup: Option<usize>,
    pub media: Option<u8>,
    pub drive: Option<u8>,
    /// Heads, and sectors in a track.
    pub geometry: Option<(u16, u16)>,
    /// The bytes of the whole disk, for a volume in one of its partitions.
    pub around: Option<u64>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            atari: false,
            align: true,
            width: None,
            sectors_per_cluster: None,
            sector: None,
            fats: 2,
            root_entries: None,
            reserved: None,
            backup: None,
            media: None,
            drive: None,
            geometry: None,
            around: None,
        }
    }
}

impl Settings {
    /// Whether a volume on a disk of this size gets FAT32.
    pub fn is_wide(&self, disk: u64) -> bool {
        self.width.map_or(disk / 1024 >= LARGE, |width| width == 32)
    }
}

/// Where everything is, in logical sectors.
#[derive(Clone, Debug)]
pub struct Layout {
    pub atari: bool,
    pub heads: u16,
    pub track: u16,
    pub sector: usize,
    pub total: u64,
    pub media: u8,
    pub drive: u8,
    pub width: usize,
    pub sectors_per_cluster: usize,
    pub reserved: usize,
    pub fats: usize,
    pub fat_length: u64,
    pub root_entries: usize,
    pub clusters: u64,
    pub backup: usize,
    failure: Option<Refusal>,
}

/// Why there is no layout, in the words of the reference.
pub type Refusal = &'static str;

/// The kibibytes from which a disk gets FAT32 unless told otherwise.
const LARGE: u64 = 512 << 10;
/// The sectors up to which nothing is aligned to clusters.
const SMALL: u64 = 8192;
/// The most clusters of FAT12 and FAT16. A volume with fewer than the least
/// of FAT16 would be taken for FAT12, and some systems count two more.
const MAX_12: u64 = 4084;
const MIN_16: u64 = 4087;
const MAX_16: u64 = 65524;
const MAX_32: u64 = 0x0fff_fff4;
/// The most sectors that GEMDOS can count.
const GEMDOS_SECTORS: u64 = 65531;

/// The formats of floppy disks: kibibytes, sectors in a track, media type,
/// sectors in a cluster, and root entries.
const FLOPPIES: [(u64, u16, u8, usize, usize); 5] = [
    (360, 9, 0xfd, 2, 112),
    (720, 9, 0xf9, 2, 112),
    (1200, 15, 0xf9, 1, 224),
    (1440, 18, 0xf0, 1, 224),
    (2880, 36, 0xf0, 2, 224),
];

/// The geometry that the SD Card specification, part 2, gives a card: its
/// sectors at most, heads, and sectors in a track.
fn geometry(sectors: u64) -> (u16, u16) {
    const TABLE: [(u64, u16, u16); 9] = [
        (4096, 2, 16),
        (32768, 2, 32),
        (65536, 4, 32),
        (262_144, 8, 32),
        (524_288, 16, 32),
        (1_032_192, 16, 63),
        (2_064_384, 32, 63),
        (4_128_768, 64, 63),
        (8_257_536, 128, 63),
    ];
    let row = TABLE.iter().find(|row| sectors <= row.0);
    row.map_or((255, 63), |&(_, heads, track)| (heads, track))
}

/// The sectors in a cluster of FAT32 (DskTableFAT32 of the specification).
fn cluster_32(sectors: u64) -> usize {
    match sectors {
        0..=532_480 => 1,
        532_481..=16_777_216 => 8,
        16_777_217..=33_554_432 => 16,
        33_554_433..=67_108_864 => 32,
        _ => 64,
    }
}

/// The parts of a volume in front of its clusters.
struct Areas {
    total: u64,
    sector: u64,
    cluster: u64,
    /// The reserved sectors and the root directory.
    fixed: u64,
    fats: u64,
    step: u64,
}
impl Areas {
    fn clusters(&self, length: u64) -> u64 {
        let used = self.fixed + self.fats * length;
        self.total.saturating_sub(used) / self.cluster
    }
    /// The shortest table with an entry for each cluster that it leaves.
    fn fat_length(&self, width: u64) -> u64 {
        let fits = |steps: u64| {
            let length = steps * self.step;
            let entries = self.clusters(length) + 2;
            (entries * width).div_ceil(8) <= length * self.sector
        };
        let (mut low, mut high) = (1, self.total / self.step + 1);
        while low < high {
            let middle = (low + high) / 2;
            if fits(middle) {
                high = middle
            } else {
                low = middle + 1
            }
        }
        low * self.step
    }
}

impl Layout {
    /// Lay out `bytes` of space on a disk or partition of `disk` bytes, whose size alone
    /// decides the geometry and the width, as it does for the reference.
    pub fn new(bytes: u64, disk: u64, set: &Settings) -> Result<Self, Refusal> {
        const SIZE: Refusal = "Attempting to create a too small or a too large filesystem";
        const COUNT: Refusal =
            "Not enough or too many clusters for filesystem - try less or more sectors per cluster";
        let failure = if set.sectors_per_cluster.is_some() {
            COUNT
        } else {
            SIZE
        };
        const FIELD: Refusal = "Too many reserved sectors or root directory entries once they are \
                                aligned to clusters - try -a";
        let mut sector = set.sector.unwrap_or(512);
        let mut total = bytes / sector as u64;
        let whole = set.around.unwrap_or(disk);
        // A partition is no floppy disk, whatever its size.
        let floppy = FLOPPIES
            .iter()
            .find(|row| set.around.is_none() && row.0 == disk / 1024);
        let (heads, track) = set
            .geometry
            .or(floppy.map(|row| (2, row.1)))
            .unwrap_or_else(|| geometry(whole / sector as u64));
        if set.align {
            total -= total % u64::from(track);
        }
        let media = set.media.or(floppy.map(|row| row.2)).unwrap_or(0xf8);
        let drive = set.drive.unwrap_or(if media == 0xf8 { 0x80 } else { 0 });
        let wide = set.is_wide(disk);
        if wide && set.reserved.is_some_and(|count| count < 2) {
            return Err("On FAT32 at least 2 reserved sectors are needed.");
        }
        let width = if wide { Some(32) } else { set.width };
        let reserved = set.reserved.unwrap_or(if wide { 32 } else { 1 });
        if wide && total < reserved as u64 && set.sectors_per_cluster.is_none() {
            return Err("Too few blocks for viable filesystem");
        }
        let root_entries = match (wide, set.root_entries) {
            (true, _) => 0,
            (_, Some(entries)) => entries,
            _ => floppy.map_or(512, |row| row.4),
        };
        let mut layout = Self {
            atari: set.atari,
            heads,
            track,
            sector,
            total,
            media,
            drive,
            width: width.unwrap_or(16),
            sectors_per_cluster: 0,
            reserved,
            fats: set.fats,
            fat_length: 0,
            root_entries,
            clusters: 0,
            backup: 0,
            failure: None,
        };
        let limits = |width| match width {
            12 => 1..=MAX_12,
            16 => MIN_16..=MAX_16,
            _ => 1..=MAX_32,
        };
        if set.atari {
            if set.width.is_none() && !wide {
                // The sectors of the floppy disks.
                let is_floppy = matches!(total, 720 | 1440 | 2400 | 2880 | 5760);
                layout.width = if is_floppy { 12 } else { 16 };
            }
            let most = if layout.width == 12 { MAX_12 } else { MAX_16 };
            let all = total * sector as u64;
            layout.sectors_per_cluster = set.sectors_per_cluster.unwrap_or(2);
            loop {
                if sector > 16384 {
                    return Err("Would need a sector size > 16k, which GEMDOS can't work with");
                }
                layout.sector = sector;
                layout.total = all / sector as u64;
                let there = layout.fit(false);
                let entries = layout.fat_length * sector as u64 * 8 / layout.width as u64;
                let many = !there || layout.width != 32 && entries > most;
                if !many && (layout.total <= GEMDOS_SECTORS || set.sector.is_some()) {
                    break;
                }
                if set.sector.is_some() {
                    return Err("With this sector size, the maximum number of FAT entries would be exceeded.");
                }
                sector *= 2;
            }
            if layout.total >= GEMDOS_SECTORS {
                return Err("GEMDOS can't handle more than 65531 sectors");
            }
            if layout.clusters == 0 {
                layout.failure = Some(failure);
            }
        } else {
            let align = set.align && total > SMALL;
            let first = if wide {
                cluster_32(total)
            } else {
                floppy.map_or(4, |row| row.3)
            };
            let sizes: Vec<_> = match set.sectors_per_cluster {
                Some(one) => vec![one],
                None if wide => vec![first],
                None => (0..8).map(|n| first << n).filter(|&n| n <= 128).collect(),
            };
            let widths: &[usize] = match width {
                None => &[12, 16],
                Some(12) => &[12],
                Some(16) => &[16],
                _ => &[32],
            };
            let plain = layout.clone();
            let found = sizes.iter().any(|&size| {
                widths.iter().any(|&width| {
                    layout = plain.clone();
                    layout.width = width;
                    layout.sectors_per_cluster = size;
                    layout.fit(align) && limits(width).contains(&layout.clusters)
                })
            });
            let few = wide && layout.clusters < 65525;
            if !found || few && set.width.is_none() {
                let is_long = !layout.has_room_in_fields();
                layout.failure = Some(if is_long { FIELD } else { failure });
            }
        }
        Ok(layout)
    }

    /// Check that the clusters have a number that the width allows, and that there are clusters worth the name in `bytes`, and choose the place of the
    /// copy of the boot sector.
    pub fn finish(&mut self, bytes: u64, set: &Settings) -> Result<(), Refusal> {
        if let Some(why) = self.failure {
            return Err(why);
        }
        // Less than 32 KiB of clusters is no volume.
        let sector = self.sector as u64;
        if bytes / 1024 * 1024 / sector < self.data() + (32 << 10) / sector {
            return Err("Too few blocks for viable filesystem");
        }
        if self.width == 32 {
            self.place_backup(set.backup)?;
        }
        Ok(())
    }

    /// Whether a volume of FAT32 is so small that some systems take it for another width.
    pub fn is_narrow(&self) -> bool {
        self.width == 32 && !self.atari && self.clusters < 65525
    }

    /// Fill in the length of the tables and the clusters, for a width and a
    /// size of clusters. False if there is no room for the tables, or for a number
    /// in its field.
    fn fit(&mut self, align: bool) -> bool {
        let step = if align { self.sectors_per_cluster } else { 1 };
        let mut root = (self.root_entries * 32).div_ceil(self.sector);
        self.reserved = self.reserved.next_multiple_of(step);
        if self.width != 32 {
            // Its sectors are full, as the specification says.
            root = root.next_multiple_of(step);
            self.root_entries = root * self.sector / 32;
        }
        let areas = Areas {
            total: self.total,
            sector: self.sector as u64,
            cluster: self.sectors_per_cluster as u64,
            fixed: (self.reserved + root) as u64,
            fats: self.fats as u64,
            step: step as u64,
        };
        self.fat_length = areas.fat_length(self.width as u64);
        self.clusters = areas.clusters(self.fat_length);
        self.has_room_in_fields() && areas.fixed + areas.fats * self.fat_length <= self.total
    }
    /// The boot sector has 16 bits for each of these numbers.
    fn has_room_in_fields(&self) -> bool {
        self.reserved.max(self.root_entries) <= 0xffff
    }

    fn place_backup(&mut self, chosen: Option<usize>) -> Result<(), Refusal> {
        self.backup = match (chosen, self.reserved) {
            (Some(1), _) => {
                return Err("Backup boot sector must not be same as info sector (1)");
            }
            (Some(at), all) if at >= all => {
                return Err("Backup boot sector must be a reserved sector");
            }
            (Some(at), _) => at,
            (None, 2) => 0,
            (None, 3..=6) => (self.reserved - 2).max(2),
            (None, _) => 6,
        };
        Ok(())
    }

    pub fn root_sectors(&self) -> usize {
        (self.root_entries * 32).div_ceil(self.sector)
    }
    /// The first sector of the clusters.
    fn data(&self) -> u64 {
        self.reserved as u64 + self.fats as u64 * self.fat_length + self.root_sectors() as u64
    }
    fn fat(&self, copy: usize) -> u64 {
        (self.reserved as u64 + copy as u64 * self.fat_length) * self.sector as u64
    }

    /// The clusters with a kibibyte of the disk that is bad. The rest of the
    /// last cluster belongs to none. One that a file lists must not reach in front of
    /// the clusters. `is_read` says that the bad part was read, and is in them.
    pub fn bad_clusters(
        &self,
        block: u64,
        is_read: bool,
    ) -> Result<impl Iterator<Item = u64>, String> {
        let sector = self.sector as u64;
        let mut first = block * 1024 / sector;
        if is_read {
            first = first.max(self.data());
        }
        if first < self.data() {
            return Err(format!("Block number {block} is before data area"));
        }
        if first >= self.total {
            return Err(format!("Block number {block} is behind end of filesystem"));
        }
        let last = (block * 1024 + 1023) / sector;
        let cluster = |at: u64| (at - self.data()) / self.sectors_per_cluster as u64 + 2;
        let end = self.clusters + 2;
        Ok((cluster(first)..=cluster(last)).filter(move |&n| n < end))
    }

    /// The bytes that the volume takes.
    pub fn bytes(&self) -> u64 {
        self.total * self.sector as u64
    }
    /// Where the clusters begin and end, in bytes.
    pub fn data_bytes(&self) -> (u64, u64) {
        (self.data() * self.sector as u64, self.bytes())
    }

    /// Where the clusters begin, and the size of one, in bytes.
    fn span(&self) -> (u64, u64) {
        let sector = self.sector as u64;
        (
            self.data() * sector,
            self.sectors_per_cluster as u64 * sector,
        )
    }
}

/// What the user wrote on the volume, and what identifies it.
pub struct Contents<'a> {
    pub label: Option<[u8; names::LABEL]>,
    pub id: u32,
    pub stamp: Stamp,
    /// The sectors in front of the partition that the volume is in.
    pub hidden: u32,
    pub message: &'a [u8],
    /// Describe the whole disk as one partition in the table of the boot sector.
    pub table: bool,
}

/// What a computer runs that starts from the volume, 29 bytes of 8086 code:
/// show the text whose address follows the first `0xbe` with the teletype
/// call of interrupt 0x10, wait for a key with interrupt 0x16, and start
/// again with interrupt 0x19. The bytes are those of a volume that the
/// reference made.
const BOOT_CODE: [u8; 29] = [
    0x0e, 0x1f, 0xbe, 0, 0, 0xac, 0x22, 0xc0, 0x74, 0x0b, 0x56, 0xb4, 0x0e, 0xbb, 0x07, 0x00, 0xcd,
    0x10, 0x5e, 0xeb, 0xf0, 0x32, 0xe4, 0xcd, 0x16, 0xcd, 0x19, 0xeb, 0xfe,
];
/// The address that a boot sector is loaded at.
const LOADED: usize = 0x7c00;
/// What the code shows unless the user has another text.
pub const MESSAGE: &[u8] = b"This is not a bootable disk.  Please insert a bootable floppy and\r\n\
press any key to try again ... \r\n";

/// Where the table of partitions of a disk begins, with the number of the disk before it.
const TABLE: usize = 440;
/// Where the mark of a boot sector is.
const MARK: usize = 510;
/// The first bytes of the text in the boot sector of FAT12 and FAT16, and of FAT32.
const fn text_at(wide: bool) -> usize {
    if wide {
        119
    } else {
        91
    }
}
/// The bytes that a text can have in a boot sector, without the zero at its end.
pub const fn text_room(wide: bool, table: bool) -> usize {
    (if table { TABLE } else { MARK }) - text_at(wide) - 1
}

/// The partition that spans the disk (MBR entry: status, first sector, type,
/// last sector, and the range of sectors).
fn partition(layout: &Layout) -> [u8; 16] {
    let (heads, track) = (u64::from(layout.heads), u64::from(layout.track));
    let countable = heads < 255 && track < 64;
    let cylinder = layout.total / (heads * track);
    let addressed = countable && cylinder < 1024;
    let kind = match layout.width {
        32 => 0x0c,
        _ if !countable => 0x0e,
        12 if layout.total < 65536 => 0x01,
        _ if layout.total < 65536 => 0x04,
        _ if addressed => 0x06,
        _ => 0x0e,
    };
    let mut entry = [0; 16];
    entry[..5].copy_from_slice(&[0x80, 0, 1, 0, kind]);
    entry[5..8].copy_from_slice(&if addressed {
        let head = layout.total / track % heads;
        let sector = layout.total % track + 1;
        [
            head as u8,
            sector as u8 | (cylinder >> 8 << 6) as u8,
            cylinder as u8,
        ]
    } else {
        [0xfe, 0xff, 0xff]
    });
    entry[12..].copy_from_slice(&(layout.total as u32).to_le_bytes());
    entry
}

fn boot_sector(layout: &Layout, contents: &Contents, root: u64) -> Vec<u8> {
    let wide = layout.width == 32;
    let mut boot = vec![0; 512];
    boot[11..13].copy_from_slice(&(layout.sector as u16).to_le_bytes());
    boot[13] = layout.sectors_per_cluster as u8;
    put(&mut boot, 14, layout.reserved);
    boot[16] = layout.fats as u8;
    put(&mut boot, 17, layout.root_entries);
    if layout.total < 65536 {
        put(&mut boot, 19, layout.total as usize)
    } else {
        put32(&mut boot, 32, layout.total as usize)
    }
    boot[21] = layout.media;
    put(&mut boot, 24, layout.track.into());
    put(&mut boot, 26, layout.heads.into());
    put32(&mut boot, 28, contents.hidden as usize);
    let extended = if wide {
        put32(&mut boot, 36, layout.fat_length as usize);
        put32(&mut boot, 44, root as usize);
        put(&mut boot, 48, 1);
        put(&mut boot, 50, layout.backup);
        64
    } else {
        put(&mut boot, 22, layout.fat_length as usize);
        36
    };
    boot[extended] = layout.drive;
    if layout.atari {
        boot[..2].copy_from_slice(&[0x60, 0x1c]);
        boot[2..8].copy_from_slice(b"mkdosf");
        boot[8..11].copy_from_slice(&contents.id.to_le_bytes()[..3]);
    } else {
        boot[..3].copy_from_slice(&[0xeb, if wide { 0x58 } else { 0x3c }, 0x90]);
        boot[3..11].copy_from_slice(b"mkfs.fat");
        boot[extended + 2] = 0x29;
        put32(&mut boot, extended + 3, contents.id as usize);
        let label = contents.label.unwrap_or(names::NO_NAME);
        boot[extended + 7..extended + 18].copy_from_slice(&label);
        boot[extended + 18..extended + 26]
            .copy_from_slice(format!("FAT{}   ", layout.width).as_bytes());
        let text = text_at(wide);
        boot[extended + 26..text].copy_from_slice(&BOOT_CODE);
        put(&mut boot, extended + 29, LOADED + text);
        let shown =
            &contents.message[..contents.message.len().min(text_room(wide, contents.table))];
        boot[text..text + shown.len()].copy_from_slice(shown);
        put(&mut boot, MARK, 0xaa55);
    }
    if contents.table {
        put32(&mut boot, TABLE, contents.id as usize);
        put(&mut boot, TABLE + 4, 0);
        boot[TABLE + 6..TABLE + 22].copy_from_slice(&partition(layout));
    }
    boot
}

/// A new volume in a file that has no name, for a test.
#[cfg(test)]
pub fn sample(kibibytes: u64, set: &Settings, bad: &[u64]) -> File {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("fat-{}-{n}", std::process::id()));
    let mut file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    std::fs::remove_file(path).unwrap();
    let bytes = kibibytes * 1024;
    file.set_len(bytes).unwrap();
    let mut layout = Layout::new(bytes, bytes, set).unwrap();
    layout.finish(bytes, set).unwrap();
    let contents = Contents {
        label: None,
        id: 0x1234_abcd,
        stamp: Stamp::utc(1_426_325_213),
        hidden: 0,
        message: MESSAGE,
        table: false,
    };
    let bad = bad.iter().copied().collect();
    make(&mut file, 0, &layout, &contents, &bad).unwrap();
    file
}

fn write_at(file: &mut File, at: u64, bytes: &[u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(at))?;
    file.write_all(bytes)
}

/// Set entries in each copy of a table that was cleared before, so that
/// nothing has to be read.
fn set_entries(
    file: &mut File,
    offset: u64,
    layout: &Layout,
    values: &[(u64, u32)],
) -> io::Result<()> {
    // FAT12 has two entries in three bytes, so neighbors are put together.
    let mut bytes = BTreeMap::<u64, u8>::new();
    let width = layout.width as u64;
    for &(n, value) in values {
        let shifted = u64::from(value) << (n * width % 8);
        for (i, part) in shifted.to_le_bytes()[..(width as usize).div_ceil(8)]
            .iter()
            .enumerate()
        {
            *bytes.entry(n * width / 8 + i as u64).or_default() |= part;
        }
    }
    let mut runs: Vec<(u64, Vec<u8>)> = Vec::new();
    for (at, byte) in bytes {
        match runs.last_mut() {
            Some((start, run)) if *start + run.len() as u64 == at => run.push(byte),
            _ => runs.push((at, vec![byte])),
        }
    }
    for copy in 0..layout.fats {
        for (at, run) in &runs {
            write_at(file, offset + layout.fat(copy) + at, run)?;
        }
    }
    Ok(())
}

/// Write the volume at an offset of the file. The clusters in `bad` are marked as such. The boot sector
/// is written last, so that a volume that is not finished is not taken for one.
pub fn make(
    file: &mut File,
    offset: u64,
    layout: &Layout,
    contents: &Contents,
    bad: &BTreeSet<u64>,
) -> io::Result<()> {
    let wide = layout.width == 32;
    let (data, cluster) = layout.span();
    // The root directory of FAT32 has the first cluster that is not bad.
    let root = (2..layout.clusters + 2)
        .find(|n| !wide || !bad.contains(n))
        .ok_or_else(|| io::Error::other("every cluster is bad"))?;
    let clear = |file: &mut File, at: u64, mut left: u64| {
        file.seek(SeekFrom::Start(offset + at))?;
        let zeros = vec![0; left.min(1 << 20) as usize];
        while left > 0 {
            let now = left.min(zeros.len() as u64);
            file.write_all(&zeros[..now as usize])?;
            left -= now;
        }
        io::Result::Ok(())
    };
    clear(file, 0, data)?;
    let mut directory = data - (layout.root_sectors() * layout.sector) as u64;
    if wide {
        directory = data + (root - 2) * cluster;
        clear(file, directory, cluster)?;
    }
    let last = u32::MAX >> (32 - layout.width.min(28));
    let mut values = vec![(0, last & !0xff | u32::from(layout.media)), (1, last)];
    if wide {
        values.push((root, if layout.atari { last } else { last - 7 }));
    }
    values.extend(bad.iter().map(|&n| (n, last - 8)));
    set_entries(file, offset, layout, &values)?;
    if let Some(label) = contents.label {
        let mut entry = [0; 32];
        entry[..names::LABEL].copy_from_slice(&names::to_entry(label));
        entry[11] = 8;
        for (at, value) in [
            (14, contents.stamp.time),
            (16, contents.stamp.date),
            (18, contents.stamp.date),
            (22, contents.stamp.time),
            (24, contents.stamp.date),
        ] {
            put(&mut entry, at, value.into());
        }
        write_at(file, offset + directory, &entry)?;
    }
    let boot = boot_sector(layout, contents, root);
    let sector = layout.sector as u64;
    if wide {
        let mut info = [0; 512];
        put32(&mut info, 0, 0x4161_5252);
        put32(&mut info, 484, 0x6141_7272);
        put32(&mut info, 488, layout.clusters as usize - 1 - bad.len());
        put32(&mut info, 492, root as usize);
        put(&mut info, MARK, 0xaa55);
        write_at(file, offset + sector, &info)?;
        if layout.backup != 0 {
            let at = layout.backup as u64 * sector;
            write_at(file, offset + at, &boot)?;
            if layout.backup + 1 < layout.reserved {
                write_at(file, offset + at + sector, &info)?;
            }
        }
    }
    file.sync_data()?;
    write_at(file, offset, &boot)?;
    file.sync_all()
}
