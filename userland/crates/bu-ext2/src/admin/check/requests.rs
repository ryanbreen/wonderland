//! Requests to debugfs that are made up here: those that keep a volume whole leave nothing for
//! e2fsck to find, and no others end the session, whatever the volume holds.
use super::super::layout::*;
use super::super::*;
use super::cuts::{tree, Chance, Tree};
use super::{check, Event, Mode, Request};
use crate::features::{CLUSTERS, DIR_INDEX, DIR_NLINK, EXTRA_ISIZE, EXT_ATTR, INLINE};
use crate::{Format, Ground};
use std::collections::BTreeSet;
use std::time::Instant;

const FILES: [&str; 6] = [
    "small",
    "big",
    "holes",
    "folder/one",
    "folder/two",
    "attributes",
];

struct Volume {
    image: PathBuf,
    /// Files outside the volume to write into it: a small one, and a big one.
    sources: [PathBuf; 2],
    script: PathBuf,
}
impl Volume {
    fn new(name: &str) -> Self {
        let at = |what: &str| {
            let name = format!("bu-ext2-requests-{name}-{what}-{}", std::process::id());
            std::env::temp_dir().join(name)
        };
        let sources = [at("small"), at("big")];
        fs::write(&sources[0], b"a few words\n").unwrap();
        let data: Vec<_> = (0..30_000usize).map(|i| (i / 9) as u8 | 1).collect();
        fs::write(&sources[1], data).unwrap();
        Self {
            image: at("image"),
            sources,
            script: at("script"),
        }
    }
    fn ask(&self, lines: &[String]) -> Result<String> {
        self.session("-w", lines)
    }
    fn session(&self, option: &str, lines: &[String]) -> Result<String> {
        fs::write(&self.script, lines.join("\n")).unwrap();
        let args: Vec<OsString> = vec![
            option.into(),
            "-f".into(),
            self.script.clone().into(),
            self.image.clone().into(),
        ];
        let mut out = Vec::new();
        run("debugfs", "", &args, &mut out)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }
    fn fill(&self, options: &Format) {
        let mut f = File::create(&self.image).unwrap();
        f.set_len((options.blocks * options.size) as u64).unwrap();
        let options = Format {
            uuid: bu_uuid::Uuid([1; 16]),
            time: 1_700_000_000,
            ..options.clone()
        };
        let plan = options.plan().unwrap();
        plan.write(Ground::fresh(&mut f)).unwrap();
        let [small, big] = self.sources.each_ref().map(|path| path.display());
        let mut lines = vec!["mkdir folder".to_string(), "mkdir empty".into()];
        for (i, name) in FILES.iter().enumerate() {
            let source = if i % 3 == 0 { &small } else { &big };
            lines.push(format!("write {source} {name}"));
        }
        lines.push("punch holes 3 7".into());
        lines.push("symlink link small".into());
        lines.push(format!("ea_set attributes user.long {}", "v".repeat(300)));
        self.ask(&lines).unwrap();
        self.sound().unwrap();
    }
    fn open(&self) -> File {
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).open(&self.image).unwrap()
    }
    /// Whether e2fsck finds nothing.
    fn sound(&self) -> std::result::Result<Tree, String> {
        let mut f = self.open();
        let mut left = String::new();
        let request = Request {
            force: true,
            ..Request::new(Mode::Read, now().unwrap() + 10)
        };
        let report = check(&mut f, request, |_, event| {
            match event {
                Event::Problem(problem) => left.push_str(&problem.text),
                Event::Line(text) | Event::Settled(text, _) => left.push_str(text),
                _ => {}
            }
            Ok(false)
        });
        match report {
            Ok(report) if !report.errors && left.is_empty() => {
                tree(&mut f).map_err(|e| e.to_string())
            }
            Ok(_) => Err(left),
            Err(e) => Err(e.to_string()),
        }
    }
}
impl Drop for Volume {
    fn drop(&mut self) {
        for path in self.sources.iter().chain([&self.image, &self.script]) {
            let _ = fs::remove_file(path);
        }
    }
}

fn volumes() -> Vec<(&'static str, Format<'static>)> {
    let old = Format {
        blocks: 4096,
        count: Some(192),
        per: Some(2048),
        compat: EXT_ATTR | DIR_INDEX,
        incompat: FILETYPE,
        restrict: SPARSE | LARGE_FILE,
        ..Format::default()
    };
    let new = Format {
        inode: 256,
        flex: 4,
        compat: old.compat | JOURNAL,
        incompat: FILETYPE | EXTENTS | WIDE | FLEX,
        restrict: old.restrict | METADATA_SUMS | EXTRA_ISIZE | DIR_NLINK,
        journal: Some(1024),
        ..old.clone()
    };
    let with = |incompat: usize, restrict: usize| Format {
        incompat: new.incompat | incompat,
        restrict: new.restrict | restrict,
        ..new.clone()
    };
    vec![
        ("old", old.clone()),
        (
            "groups",
            Format {
                restrict: old.restrict | GROUP_SUMS,
                ..old.clone()
            },
        ),
        ("new", new.clone()),
        ("values", with(EA_INODES, 0)),
        ("inline", with(INLINE, 0)),
        (
            "clusters",
            Format {
                cluster: 4,
                blocks: 16384,
                per: Some(8192),
                ..with(0, CLUSTERS)
            },
        ),
        (
            "large",
            Format {
                size: 4096,
                blocks: 2048,
                per: None,
                ..new.clone()
            },
        ),
    ]
}

/// A request after which the volume is as whole as before, and the file that it may change.
fn sound_request(chance: &mut Chance, volume: &Volume, new: &mut Vec<String>) -> (String, String) {
    let mut some = |list: &[&str]| list[chance.below(list.len())].to_string();
    let file = some(&FILES);
    let prefix = some(&["user", "trusted", "security", "gnu"]);
    let folder = some(&["", "folder/", "empty/"]);
    let source = volume.sources[chance.below(2)].display();
    let i = chance.below(1 << 20);
    let (a, b) = (chance.below(30), chance.below(12));
    let value = |chance: &mut Chance| "w".repeat(1 << chance.below(12) | chance.below(7));
    let line = match chance.below(12) {
        0 | 1 => format!("ea_set {file} {prefix}.{} {}", i % 6, value(chance)),
        2 => format!("ea_rm {file} {prefix}.{} user.long", i % 6),
        3 | 4 => format!("punch {file} {a} {}", a + b),
        5 => format!("punch {file} {a}"),
        // Without extents, blocks past the end of a file would be too many.
        6 | 7 => format!("fallocate {file} {} {}", a % 5, a % 5 + b % 3),
        8 => return (format!("expand_dir /{folder}"), String::new()),
        9 => {
            let name = format!("{folder}made-{i}");
            new.push(name.clone());
            return (format!("write {source} {name}"), name);
        }
        10 if !new.is_empty() => {
            let name = new.swap_remove(chance.below(new.len()));
            return (format!("rm {name}"), name);
        }
        _ => {
            let name = format!("{folder}made-{i}");
            let kind = [
                format!("mkdir {name}"),
                format!("symlink {name} {}", value(chance)),
                format!("mknod {name} c 4 {}", i % 300),
                format!("bmap -a {file} {}", a % 6),
            ];
            let i = chance.below(4);
            let named = if i == 3 { file } else { name };
            return (kind[i].clone(), named);
        }
    };
    (line, file)
}

#[test]
fn requests_leave_a_volume_whole() {
    let rounds = std::env::var("REQUEST_ROUNDS").map_or(12, |n| n.parse().unwrap());
    for (name, format) in volumes() {
        let volume = Volume::new(name);
        volume.fill(&format);
        let start = fs::read(&volume.image).unwrap();
        let before = volume.sound().unwrap();
        for round in 0..rounds {
            fs::write(&volume.image, &start).unwrap();
            let mut chance = Chance(0x1234_5678_9abc_def1 ^ (round as u64 + 1) << 20);
            let (mut lines, mut new, mut touched) = (Vec::new(), Vec::new(), BTreeSet::new());
            for _ in 0..chance.below(40) + 1 {
                let (mut line, file) = sound_request(&mut chance, &volume, &mut new);
                // Blocks past the end of a file are too many, unless they were never written.
                let extents = matches!(name, "new" | "values" | "clusters");
                let short = file == "small" || file == "folder/one";
                if short && (line.starts_with("bmap") || line.starts_with("fall") && !extents) {
                    line = "ls".into();
                }
                lines.push(line);
                touched.insert(format!("/{file}").into_bytes());
            }
            let said = volume.ask(&lines).unwrap();
            let now = volume.sound().unwrap_or_else(|left| {
                // The first request after which something is wrong.
                let first = (1..=lines.len()).find(|&n| {
                    fs::write(&volume.image, &start).unwrap();
                    volume.ask(&lines[..n]).unwrap();
                    volume.sound().is_err()
                });
                let lines = lines[..first.unwrap_or(lines.len())].join("\n");
                panic!("{name} {round}: {left}\n{lines}\n{said}")
            });
            for (path, thing) in &before {
                let folder = [&b""[..], b"/folder", b"/empty"].contains(&&path[..]);
                assert!(
                    folder || touched.contains(path) || now.get(path) == Some(thing),
                    "{name} {round}: {}",
                    String::from_utf8_lossy(path)
                );
            }
        }
    }
}

/// Any request, with operands that may make no sense.
fn any_request(chance: &mut Chance, blocks: usize) -> String {
    let mut some = |list: &[&str]| list[chance.below(list.len())].to_string();
    let file = some(&[
        "small",
        "big",
        "holes",
        "folder",
        "folder/one",
        "link",
        "<2>",
        "<7>",
        "<8>",
        "<1>",
        "<0>",
        "<99999>",
        "none",
        "/",
        "empty",
        "attributes",
        "<11>",
        "<14>",
        "<192>",
    ]);
    let field = some(&[
        "mode",
        "size",
        "blocks",
        "flags",
        "file_acl",
        "extra_isize",
        "bmap[0]",
        "block[IND]",
        "block[0]",
        "block[2]",
        "block[4]",
        "links_count",
        "checksum",
        "size_high",
        "dtime",
        "generation",
        "uid",
        "block[DIND]",
        "block[TIND]",
        "bmap[3]",
    ]);
    let of_super = some(&[
        "inodes_count",
        "blocks_count",
        "first_data_block",
        "log_block_size",
        "log_cluster_size",
        "blocks_per_group",
        "clusters_per_group",
        "inodes_per_group",
        "inode_size",
        "desc_size",
        "feature_compat",
        "feature_incompat",
        "feature_ro_compat",
        "journal_inum",
        "last_orphan",
        "free_blocks_count",
        "free_inodes_count",
        "reserved_gdt_blocks",
        "first_ino",
        "rev_level",
        "first_meta_bg",
        "log_groups_per_flex",
        "mmp_block",
        "usr_quota_inum",
        "orphan_file_inum",
        "checksum_seed",
        "checksum",
        "state",
        "checksum_type",
        "want_extra_isize",
        "hash_seed",
        "mkfs_time",
        "wtime",
        "jnl_blocks[2]",
        "magic",
        "blocks_count_hi",
        "kbytes_written",
    ]);
    let of_group = some(&[
        "block_bitmap",
        "inode_bitmap",
        "inode_table",
        "free_blocks_count",
        "free_inodes_count",
        "used_dirs_count",
        "flags",
        "itable_unused",
        "checksum",
        "block_bitmap_csum",
        "inode_bitmap_csum",
        "inode_table_hi",
    ]);
    let bits = some(&[
        "extent",
        "64bit",
        "metadata_csum",
        "uninit_bg",
        "bigalloc",
        "inline_data",
        "flex_bg",
        "has_journal",
        "dir_index",
        "ea_inode",
        "quota",
        "mmp",
        "meta_bg",
        "sparse_super",
        "resize_inode",
        "needs_recovery",
        "journal_dev",
        "encrypt",
        "casefold",
        "orphan_file",
    ]);
    let number = match chance.below(9) {
        0 => usize::MAX - chance.below(3),
        1 => u32::MAX as usize - chance.below(3) + 1,
        2 => 1 << chance.below(63),
        3 | 4 => chance.below(blocks + 3),
        _ => chance.below(40),
    };
    let (n, m) = (chance.below(blocks + 3), chance.below(40));
    let i = chance.below(9);
    match chance.below(56) {
        0 => format!("ssv {of_super} {number}"),
        1 => format!("set_bg {} {of_group} {number}", i % 3),
        2 => format!("set_bg {} checksum calc", i % 3),
        3 | 4 => format!("sif {file} {field} {number}"),
        5 => format!("feature {}{bits}", ["", "-", "^"][i % 3]),
        6 => format!("ea_set {file} user.{i} {}", "v".repeat(1 << m % 11)),
        7 => format!(
            "ea_set -r {file} system.{} v",
            ["posix_acl_access", "data", "x"][i % 3]
        ),
        8 => format!("ea_rm {file} user.{i} system.data"),
        9 => format!("ea_list {file}"),
        10 => format!("ea_get {file} user.{i}"),
        11 | 12 => format!("punch {file} {m} {number}"),
        13 => format!("punch {file} {m}"),
        14 | 15 => format!("fallocate {file} {m} {number}"),
        16 => format!("fallocate {file} {m}"),
        17 => format!("bmap -a {file} {number}"),
        18 => format!("bmap {file} {m} {n}"),
        19 => format!("bmap {file} {number}"),
        20 => format!("expand_dir {file}"),
        21 => format!("freeb {n} {m}"),
        22 => format!("setb {n} {number}"),
        23 => format!("testb {number} {m}"),
        24 => format!("freei {file} {m}"),
        25 => format!("seti {file} {number}"),
        26 => format!("ffb {m} {number}"),
        27 => format!("ffi {file} {m}"),
        28 => format!("copy_inode {file} <{}>", chance.below(200)),
        29 => format!("clri {file}"),
        30 => format!("zap -o {} -l {m} -p {i} {n}", chance.below(1100)),
        31 => format!("zap -b {} {}", chance.below(9000), chance.below(70)),
        32 => format!("zap -f {file} -p {i} {m}"),
        33 => format!("id {} {file}", ["-b", "-e", "-x", ""][i % 4]),
        34 => format!("bd {} {number}", ["-x", ""][i % 2]),
        35 => format!("bd -f {file} {m}"),
        36 => format!("extents {file}"),
        37 => format!("filefrag {}", ["-r", "-d", "-v", "small"][i % 4]),
        38 => "freefrag".into(),
        39 => format!("dirsearch {file} one"),
        40 => "stats".into(),
        41 => "orphan".into(),
        42 => format!("dirty {}", ["-clean", ""][i % 2]),
        43 => format!("lq {}", ["user", "group", "project"][i % 3]),
        44 => format!("dump_mmp {n}"),
        45 => format!("smmp {} {number}", ["seq", "magic", "clear"][i % 3]),
        46 => format!("jo {}", ["-c", "-c -v 2", ""][i % 3]),
        47 => format!("jw -r {n}-{}", n + m),
        48 => format!("jw -b {n} /dev/zero"),
        49 => ["jc", "jr"][i % 2].into(),
        50 => format!("stat {file}"),
        51 => format!("mkdir folder/new-{m}"),
        52 => format!("rm {file}"),
        53 => format!("chroot {file}"),
        54 => format!("htree {file}"),
        _ => ["dump_unused", "logdump -a", "lsdel", "ls -l", "blocks <8>"][i % 5].into(),
    }
}

#[test]
fn no_request_ends_a_session_by_a_crash() {
    let rounds = std::env::var("REQUEST_ROUNDS").map_or(25, |n| n.parse().unwrap());
    for (name, format) in volumes() {
        let volume = Volume::new(&format!("any-{name}"));
        volume.fill(&format);
        let start = fs::read(&volume.image).unwrap();
        for round in 0..rounds {
            let mut bytes = start.clone();
            let mut chance = Chance(0x0fed_cba9_8765_4321 ^ (round as u64 + 1) << 20);
            if round % 2 == 1 {
                // Damage where the volume describes itself.
                for _ in 0..chance.below(12) + 1 {
                    let at = 1024 + chance.below(90 * format.size);
                    bytes[at] = [0, 0xff, bytes[at] ^ 1, 7][chance.below(4)];
                }
            }
            if chance.below(8) == 0 {
                bytes.truncate((40 + chance.below(200)) * 1024);
            }
            fs::write(&volume.image, &bytes).unwrap();
            let option = ["-w", "-w", "-w", "-n", "-c"][chance.below(5)];
            let lines: Vec<_> = (0..chance.below(30) + 1)
                .map(|_| any_request(&mut chance, format.blocks))
                .collect();
            // This is seen only if the session ends by a crash.
            bu_sys::println!("{name} {round} {option}:\n{}", lines.join("\n"));
            let begun = Instant::now();
            // It can end with a volume that is too damaged to go on with.
            let _ = volume.session(option, &lines);
            let took = begun.elapsed().as_secs();
            assert!(took < 20, "{name} {round}: {took} s\n{}", lines.join("\n"));
        }
    }
}
