//! The QCOW2 format, from the description that QEMU publishes, "Qcow2 Image File
//! Format" (docs/interop/qcow2.txt). An image is made of clusters. The header leads to
//! a table of the first level, that to tables of the second, and those to the data. A
//! table of its own leads to blocks with a count of the uses of each cluster. Numbers
//! begin with their highest byte.
use super::super::super::layout::Fault;
use super::*;

const MAGIC: u32 = 0x5146_49fb;
/// The cluster has one use, so that it can be written in place.
const COPIED: u64 = 1 << 63;
const COMPRESSED: u64 = 1 << 62;
/// In version 3: the cluster is zeros, whatever it leads to.
const ZEROS: u64 = 1;
const PLACE: u64 = 0x00ff_ffff_ffff_fe00;
/// The extension of the header that says, in our images, that all blocks could be read,
/// and that those of zeros have clusters, too. Others pass over one that they do not know.
const COMPLETE: u32 = 0x576f_6e64;
const DAMAGED: Fault = Fault("The QCOW2 image is damaged", 1);

fn big(b: &[u8], at: usize) -> usize {
    (0..8).fold(0, |n, i| n << 8 | usize::from(b[at + i]))
}
fn small(b: &[u8], at: usize) -> usize {
    (0..4).fold(0, |n, i| n << 8 | usize::from(b[at + i]))
}
fn bytes(table: &[u64]) -> Vec<u8> {
    table.iter().flat_map(|entry| entry.to_be_bytes()).collect()
}

/// What an image holds, and where.
pub(super) struct Image {
    pub cluster: usize,
    pub size: usize,
    pub pieces: Vec<Piece>,
    /// Nothing is missing among the pieces, also no zeros.
    pub complete: bool,
}
pub(super) fn is_one(f: &mut File) -> Result<bool> {
    let mut start = [0; 4];
    f.seek(io::SeekFrom::Start(0))?;
    Ok(f.read_exact(&mut start).is_ok() && start == MAGIC.to_be_bytes())
}
pub(super) fn read_map(f: &mut File) -> Result<Image> {
    let header = read(f, 0, 72)?;
    let version = small(&header, 4);
    let kind = |text: &str| Err(Error::other(format!("{text} is not supported")));
    if !matches!(version, 2 | 3) {
        return kind("this version of the QCOW2 format");
    }
    if big(&header, 8) != 0 {
        return kind("a QCOW2 image that needs another one");
    }
    if small(&header, 32) != 0 {
        return kind("an encrypted QCOW2 image");
    }
    // Bit 0 says that the counts of uses may be wrong, which are not read here.
    if version == 3 && big(&read(f, 72, 8)?, 0) & !1 != 0 {
        return kind("a feature of the QCOW2 image");
    }
    let (bits, size) = (small(&header, 20), big(&header, 24));
    let damaged = || Error::from(DAMAGED);
    if !(9..=21).contains(&bits) || size > i64::MAX as usize || !size.is_multiple_of(512) {
        return Err(damaged());
    }
    let cluster = 1 << bits;
    let per = cluster / 8;
    let complete = version == 2 && small(&read(f, 72, 4)?, 0) == COMPLETE as usize;
    let held = bu_probe::size(f)? as usize;
    let count = size.div_ceil(cluster * per);
    let (listed, at) = (small(&header, 36), big(&header, 40));
    if listed < count || at % cluster != 0 || at.checked_add(count * 8).is_none_or(|end| end > held)
    {
        return Err(damaged());
    }
    // Each cluster has one use, so that there are no more than the file has room for.
    let mut left = held.div_ceil(cluster);
    let mut place = |entry: u64| {
        let place = (entry & PLACE) as usize;
        left = left.checked_sub(1).ok_or_else(damaged)?;
        if place % cluster != 0 || place >= held {
            return Err(damaged());
        }
        Ok(place)
    };
    let mut pieces: Vec<Piece> = Vec::new();
    let first = read(f, at, count * 8)?;
    for i in 0..count {
        let entry = big(&first, i * 8) as u64;
        if entry & PLACE == 0 {
            continue;
        }
        let second = read(f, place(entry)?, cluster)?;
        for j in 0..per {
            let entry = big(&second, j * 8) as u64;
            if entry & COMPRESSED != 0 {
                return kind("a compressed QCOW2 image");
            }
            let from = if version == 3 && entry & ZEROS != 0 {
                None
            } else if entry & PLACE == 0 {
                continue;
            } else {
                Some(place(entry)?)
            };
            let at = (i * per + j) * cluster;
            if at >= size {
                return Err(damaged());
            }
            match pieces.last_mut() {
                Some(last)
                    if last.at + last.len == at
                        && from == last.from.map(|from| from + last.len) =>
                {
                    last.len += cluster;
                }
                _ => pieces.push(Piece {
                    at,
                    from,
                    len: cluster,
                }),
            }
        }
    }
    // The volume can end within a cluster.
    if let Some(last) = pieces.last_mut() {
        last.len = last.len.min(size - last.at);
    }
    let cluster = cluster.min(1 << size.trailing_zeros().min(21));
    Ok(Image {
        cluster,
        size,
        pieces,
        complete,
    })
}

/// Writes an image to an empty file. The data comes in order.
pub(super) struct Writer {
    to: File,
    cluster: usize,
    size: usize,
    /// The next cluster that is free.
    next: usize,
    first: Vec<u64>,
    /// A table of the second level, and which one it is.
    second: Option<(usize, Vec<u64>)>,
}
impl Writer {
    pub fn new(to: File, cluster: usize, size: usize) -> Result<Self> {
        let count = size.div_ceil(cluster * (cluster / 8));
        Ok(Self {
            to,
            cluster,
            size,
            next: 1 + (count * 8).div_ceil(cluster),
            first: vec![0; count],
            second: None,
        })
    }
    fn take(&mut self, count: usize) -> usize {
        self.next += count;
        (self.next - count) * self.cluster
    }
    fn close(&mut self) -> Result<()> {
        if let Some((i, table)) = self.second.take() {
            let place = (self.first[i] & PLACE) as usize;
            write(&mut self.to, place, &bytes(&table))?;
        }
        Ok(())
    }
    pub fn put(&mut self, at: usize, data: &[u8]) -> Result<()> {
        let (cluster, per) = (self.cluster, self.cluster / 8);
        let mut at = at / cluster;
        let mut data = data;
        while !data.is_empty() {
            let (i, j) = (at / per, at % per);
            if self.second.as_ref().is_none_or(|&(open, _)| open != i) {
                self.close()?;
                self.first[i] = self.take(1) as u64 | COPIED;
                self.second = Some((i, vec![0; per]));
            }
            let count = (data.len() / cluster).min(per - j);
            let (part, rest) = data.split_at(count * cluster);
            let place = self.take(count);
            // Zeros have their clusters, and are holes in the file.
            let blank = |one: &[u8]| one.iter().all(|&b| b == 0);
            let clusters: Vec<_> = part.chunks(cluster).collect();
            let mut to = place;
            for run in clusters.chunk_by(|a, b| blank(a) == blank(b)) {
                if !blank(run[0]) {
                    write(&mut self.to, to, &run.concat())?;
                }
                to += run.len() * cluster;
            }
            if let Some((_, table)) = &mut self.second {
                for (k, entry) in table[j..j + count].iter_mut().enumerate() {
                    *entry = (place + k * cluster) as u64 | COPIED;
                }
            }
            (at, data) = (at + count, rest);
        }
        Ok(())
    }
    /// Write what leads to the data, and whether that is all there should be.
    pub fn finish(mut self, whole: bool) -> Result<()> {
        self.close()?;
        let cluster = self.cluster;
        // The counts are 2 bytes each, and there is one for their own blocks, too.
        let (mut blocks, mut tables) = (0, 0);
        loop {
            let needed = (self.next + blocks + tables).div_ceil(cluster / 2);
            if needed == blocks {
                break;
            }
            blocks = needed;
            tables = (blocks * 8).div_ceil(cluster);
        }
        let table = self.take(tables);
        let place = self.take(blocks);
        let list: Vec<_> = (0..blocks).map(|i| (place + i * cluster) as u64).collect();
        write(&mut self.to, table, &bytes(&list))?;
        let mut counts = [0, 1].repeat(self.next);
        counts.resize(blocks * cluster, 0);
        write(&mut self.to, place, &counts)?;
        self.to.set_len((self.next * cluster) as u64)?;
        write(&mut self.to, cluster, &bytes(&self.first))?;
        // Until it has its header, it is no image.
        self.to.sync_data()?;
        let mut header = Vec::new();
        for number in [MAGIC, 2, 0, 0, 0, cluster.trailing_zeros()] {
            header.extend(number.to_be_bytes());
        }
        header.extend((self.size as u64).to_be_bytes());
        header.extend([0; 4]);
        header.extend((self.first.len() as u32).to_be_bytes());
        header.extend((cluster as u64).to_be_bytes());
        header.extend((table as u64).to_be_bytes());
        header.extend((tables as u32).to_be_bytes());
        header.extend([0; 12]);
        header.extend(if whole { COMPLETE } else { 0 }.to_be_bytes());
        header.extend([0; 4]);
        write(&mut self.to, 0, &header)?;
        self.to.sync_all()
    }
}

#[test]
fn the_list_of_bad_blocks_is_metadata() {
    let (mut f, _, _) = crate::admin::check::tests::volume("listed");
    let mut whole = read(&mut f, 0, 4 << 20).unwrap();
    // Thirteen of them, the last by way of a list.
    let node = long(&whole, 2048 + 8) << 10;
    for i in 0..12 {
        put32(&mut whole, node + 40 + i * 4, 3500 + i);
    }
    put32(&mut whole, node + 40 + 48, 3600);
    put32(&mut whole, 3600 << 10, 3512);
    whole[3500 << 10..3513 << 10].fill(b'b');
    let names = ["listed", "listed-raw"];
    let names = names
        .map(|name| std::env::temp_dir().join(format!("bu-ext2-{name}-{}", std::process::id())));
    std::fs::write(&names[0], &whole).unwrap();
    let args: Vec<_> = names.iter().map(|name| name.clone().into()).collect();
    run(&[&["-r".into()], &args[..]].concat(), &mut Vec::new()).unwrap();
    let raw = std::fs::read(&names[1]).unwrap();
    for name in names {
        std::fs::remove_file(name).unwrap();
    }
    assert!(raw[3600 << 10..3601 << 10] == whole[3600 << 10..3601 << 10]);
    assert!(raw[3500 << 10..3513 << 10].iter().all(|&b| b == 0));
}

/// The one of macOS, which tests can set there with a program of the system.
#[cfg(target_os = "macos")]
#[test]
fn a_new_image_keeps_the_access_control_list() {
    let (mut f, _, _) = crate::admin::check::tests::volume("kept");
    let whole = read(&mut f, 0, 4 << 20).unwrap();
    let [disk, image, model] = ["disk", "image", "model"].map(|name| {
        std::env::temp_dir().join(format!("bu-ext2-kept-{name}-{}", std::process::id()))
    });
    std::fs::write(&disk, &whole).unwrap();
    for file in [&image, &model] {
        std::fs::write(file, "older").unwrap();
        let mut chmod = std::process::Command::new("/bin/chmod");
        let done = chmod
            .args(["+a", "group:daemon deny read"])
            .arg(file)
            .status();
        assert!(done.unwrap().success());
    }
    let args = [disk.clone().into(), image.clone().into()];
    run(&args, &mut Vec::new()).unwrap();
    let new = bu_sys::acl::Held::from(File::open(&image).unwrap());
    assert!(std::fs::metadata(&image).unwrap().len() > 1024);
    assert!(new.same_extended(&model).unwrap());
    for file in [disk, image, model] {
        std::fs::remove_file(file).unwrap();
    }
}

#[test]
fn an_image_leads_back_to_the_volume() {
    let (mut f, _, _) = crate::admin::check::tests::volume("images");
    let top = std::env::temp_dir().join(format!("bu-ext2-images-{}", std::process::id()));
    std::fs::create_dir(&top).unwrap();
    let whole = read(&mut f, 0, 4 << 20).unwrap();
    std::fs::write(top.join("disk"), &whole).unwrap();
    let make = |kind: &str, from: &str, to: &str| {
        let args = [kind.into(), top.join(from).into(), top.join(to).into()];
        let args: Vec<OsString> = args.into_iter().filter(|arg| arg != "").collect();
        let mut said = Vec::new();
        run(&args, &mut said).unwrap();
        (std::fs::read(top.join(to)).unwrap(), said)
    };
    // The file has its data in the blocks 3000 and 3001.
    let (raw, _) = make("-r", "disk", "raw");
    assert!(raw[..3000 << 10] == whole[..3000 << 10] && raw.len() == whole.len());
    assert!(raw[3000 << 10..3002 << 10].iter().all(|&b| b == 0));
    assert!(make("-ra", "disk", "all").0 == whole);
    // Only what differs is written again, also where the volume has zeros.
    let same = || {
        let (all, said) = make("-rac", "disk", "all");
        assert!(all == whole);
        let said = String::from_utf8(said).unwrap();
        let count = said.strip_suffix(" blocks already contained the data to be copied\n");
        count.unwrap().parse::<usize>().unwrap()
    };
    let most = same();
    let mut older = whole.clone();
    older[2048] ^= 1;
    older[3001 << 10 | 1000] ^= 1;
    std::fs::write(top.join("all"), older).unwrap();
    assert_eq!(same(), most - 2);
    make("-Qa", "disk", "packed");
    assert!(make("-r", "packed", "again").0 == whole);
    // Zeros in a file are written over what is there, and nothing else goes there.
    let mut zeros = whole.clone();
    zeros[3000 << 10..3001 << 10].fill(0);
    std::fs::write(top.join("disk"), &zeros).unwrap();
    make("-Qa", "disk", "packed");
    std::fs::write(top.join("used"), vec![0xff; 4 << 20]).unwrap();
    let (used, _) = make("-rc", "packed", "used");
    assert!(used[3000 << 10..3002 << 10] == zeros[3000 << 10..3002 << 10]);
    assert!(used[4000 << 10..4001 << 10].iter().all(|&b| b == 0xff));
    std::fs::write(top.join("disk"), &whole).unwrap();
    // Another program's clusters can be larger than what is read at once, or than
    // the volume.
    let cluster = 2 << 20;
    let size = 3 << 20;
    let mut large = vec![0; 5 * cluster];
    let words = [MAGIC, 2, 0, 0, 0, 21, 0, size, 0, 1, 0, cluster as u32];
    for (i, word) in words.into_iter().enumerate() {
        large[i * 4..][..4].copy_from_slice(&word.to_be_bytes());
    }
    large[cluster..cluster + 8].copy_from_slice(&(COPIED | 4 << 20).to_be_bytes());
    for i in 0..2 {
        let place = COPIED | ((3 + i) * cluster) as u64;
        large[2 * cluster + i * 8..][..8].copy_from_slice(&place.to_be_bytes());
    }
    large[3 * cluster..].copy_from_slice(&whole);
    std::fs::write(top.join("large"), &large).unwrap();
    assert!(make("-r", "large", "cut").0 == whole[..size as usize]);
    // Such an image does not say what the clusters are that it lacks.
    let args = ["-rc", "large", "used"].map(|arg| top.join(arg).into_os_string());
    let args = [&["-rc".into()], &args[1..]].concat();
    assert!(run(&args, &mut Vec::new()).is_err());
    assert!(std::fs::read(top.join("used")).unwrap() == used);
    // One that lacks blocks replaces no older one, and neither a used file gets it.
    let run_in = |args: [&str; 3]| {
        let names = [args[1], args[2]].map(|name| top.join(name).into_os_string());
        run(&[&[args[0].into()], &names[..]].concat(), &mut Vec::new())
    };
    let of = |name: &str| std::fs::read(top.join(name)).unwrap();
    std::fs::write(top.join("part"), &whole[..3001 << 10]).unwrap();
    let older = of("packed");
    assert!(run_in(["-Qa", "part", "packed"]).is_err());
    assert!(of("packed") == older && of("packed.new-1") != older);
    assert!(run_in(["-rc", "packed.new-1", "used"]).is_err());
    assert!(of("used") == used);
    make("-r", "packed.new-1", "again");
    // By a link, too, the file itself is replaced, and keeps its mode. Its other name
    // keeps the older one.
    use std::os::unix::fs::{symlink, PermissionsExt};
    let mode = std::fs::Permissions::from_mode(0o640);
    std::fs::set_permissions(top.join("packed"), mode).unwrap();
    std::fs::hard_link(top.join("packed"), top.join("kept")).unwrap();
    symlink("packed", top.join("link")).unwrap();
    make("-Qa", "disk", "link");
    let meta = std::fs::symlink_metadata(top.join("packed")).unwrap();
    assert_eq!(meta.permissions().mode() & 0o7777, 0o640);
    assert!(top.join("link").is_symlink() && of("kept") == older && of("packed") != older);
    // The packed form has no gaps, and what reads it finds the volume in it.
    make("", "disk", "short");
    let mut short = File::open(top.join("short")).unwrap();
    // One that cannot be made anew stays: here the disk ends within the inodes.
    let older = std::fs::read(top.join("short")).unwrap();
    let table = long(&whole, 2048 + 8) + long(&whole, 1024 + 40) * 128 / 1024;
    std::fs::write(top.join("disk"), &whole[..(table << 10) - 100]).unwrap();
    let args = ["disk", "short"].map(|name| top.join(name).into_os_string());
    // Where the folder takes no new file, it is written over, but not then either.
    for mode in [0o700, 0o500] {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&top, mode).unwrap();
        assert!(run(&args, &mut Vec::new()).is_err());
        assert!(of("short") == older && !top.join("short.new-1").exists());
    }
    std::fs::set_permissions(&top, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(&top).unwrap();
    let packed = Disk::saved(&mut short, How::default()).unwrap();
    let disk = Disk::open(&mut f, How::default()).unwrap();
    assert!(packed.sb == disk.sb && packed.blocks == disk.blocks);
    let maps = |disk: &Disk, f: &mut File| {
        let group = disk.group(f, 0).unwrap();
        disk.block_map(f, 0, &group).unwrap()
    };
    assert!(maps(&packed, &mut short) == maps(&disk, &mut f));
}
