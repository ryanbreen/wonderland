#![forbid(unsafe_code)]
use bu_bytes::Charset;
use bu_diag::Diagnostics;
use bu_fmt::escape;
use bu_nls::{numbers, Numbers};
use bu_opt::{Arg, Spec};
use bu_quote::Style;
use bu_time::{Timestamp, Zone};
use std::{
    cell::RefCell,
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Usage: stat [OPTION]... FILE...
Show metadata for each named file, or use - for standard input.
  -L, --dereference      Inspect link targets
  -f, --file-system      Describe the containing volume
  -c, --format=FMT       Print FMT and a newline for each operand
      --printf=FMT       Process backslash escapes and omit the extra newline
      --cached=MODE      Request default, always or never caching
  -t, --terse            Print a compact record
      --help             Display this text
      --version          Print the release

File fields: %n name, %N quoted name and link target, %s bytes, %i inode,
%a octal mode, %A permissions, %f raw mode, %F type, %h links, %b blocks,
%B bytes/block, %o I/O size, %u %g numeric owner/group, %U %G names,
%d %D device, %r %R special device, %t %T major/minor, %m mount,
%w %x %y %z birth, access, modification and change times (uppercase for seconds).
Volume fields: %n name, %i ID, %t %T type, %l name limit, %s %S block sizes,
%b %f %a total, free and available blocks, %c %d total and free inodes.
";
const OPTIONS: &[Spec] = &[
    Spec::new("dereference", Some('L'), Arg::Flag),
    Spec::new("file-system", Some('f'), Arg::Flag),
    Spec::new("cached", None, Arg::Required),
    Spec::new("format", Some('c'), Arg::Required),
    Spec::new("printf", None, Arg::Required),
    Spec::new("terse", Some('t'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

const DIAG: Diagnostics<'static> = Diagnostics("stat");

enum Record {
    File(fs::Metadata),
    Volume(bu_sys::FsStatus),
}
impl Record {
    fn read(path: &Path, volume: bool, follow: bool) -> io::Result<Self> {
        if path == Path::new("-") {
            let fd = io::stdin();
            return fs::File::from(fd.as_fd().try_clone_to_owned()?)
                .metadata()
                .map(Self::File);
        }
        if volume {
            bu_sys::statfs(path).map(Self::Volume)
        } else if follow {
            fs::metadata(path).map(Self::File)
        } else {
            fs::symlink_metadata(path).map(Self::File)
        }
    }

    fn layout(&self, terse: bool) -> &'static str {
        match (self,terse){
            (Self::Volume(_),true)=>"%n %i %l %t %s %S %b %f %a %c %d",
            (Self::File(_),true)=>"%n %s %b %f %u %g %D %i %h %t %T %X %Y %Z %W %o",
            (Self::Volume(_),false)=>"  File: \"%n\"\n    ID: %-8i Namelen: %-7l Type: %T\nBlock size: %-10s Fundamental block size: %S\nBlocks: Total: %-10b Free: %-10f Available: %a\nInodes: Total: %-10c Free: %d",
            (Self::File(m),false) if matches!(m.mode()&0o170000,0o020000|0o060000)=>
                "  File: %N\n  Size: %-10s\tBlocks: %-10b IO Block: %-6o %F\nDevice: %Hd,%Ld\tInode: %-10i  Links: %-5h Device type: %Hr,%Lr\nAccess: (%04a/%A)  Uid: (%5u/%8U)   Gid: (%5g/%8G)\nAccess: %x\nModify: %y\nChange: %z\n Birth: %w",
            (Self::File(_),false)=>
                "  File: %N\n  Size: %-10s\tBlocks: %-10b IO Block: %-6o %F\nDevice: %Hd,%Ld\tInode: %-10i  Links: %h\nAccess: (%04a/%A)  Uid: (%5u/%8U)   Gid: (%5g/%8G)\nAccess: %x\nModify: %y\nChange: %z\n Birth: %w",
        }
    }
}

fn volume_type(kind: u64) -> String {
    match kind {
        0x002f => "qnx4",
        0x0033 => "z3fold",
        0x0187 => "autofs",
        0x07c0 => "jffs",
        0x1373 => "devfs",
        0x137d => "ext",
        0x137f => "minix",
        0x138f => "minix (30 char.)",
        0x1cd1 => "devpts",
        0x2468 => "minix v2",
        0x2478 => "minix v2 (30 char.)",
        0x3434 => "nilfs",
        0x4000 | 0x4004 | 0x9660 => "isofs",
        0x4244 => "hfs",
        0x482b => "hfs+",
        0x4858 => "hfsx",
        0x4d44 => "msdos",
        0x4d5a => "minix3",
        0x517b => "smb",
        0x564c => "novell",
        0x6969 => "nfs",
        0x7275 => "romfs",
        0x72b6 => "jffs2",
        0x9fa0 => "proc",
        0x9fa1 => "openprom",
        0x9fa2 => "usbdevfs",
        0xadf5 => "adfs",
        0xadff => "affs",
        0xef51 => "ext2",
        0xef53 => "ext2/ext3",
        0xf15f => "ecryptfs",
        0x00011954 | 0x54190100 => "ufs",
        0x0027e0eb => "cgroupfs",
        0x00414a53 => "efs",
        0x00c0ffee => "hostfs",
        0x00c36400 => "ceph",
        0x01021994 => "tmpfs",
        0x01021997 => "v9fs",
        0x01161970 => "gfs/gfs2",
        0x012fd16d => "xia",
        0x012ff7b4 => "xenix",
        0x012ff7b5 => "sysv4",
        0x012ff7b6 => "sysv2",
        0x012ff7b7 => "coh",
        0x013111a8 => "ibrix",
        0x07655821 => "rdt",
        0x09041934 => "anon-inode FS",
        0x0bad1dea => "futexfs",
        0x0bd00bd0 => "lustre",
        0x11307854 => "inodefs",
        0x13661366 => "balloon-kvm-fs",
        0x15013346 => "udf",
        0x19800202 => "mqueue",
        0x19830326 => "fhgfs",
        0x1badface => "bfs",
        0x2011bab0 => "exfat",
        0x24051905 => "ubifs",
        0x28cd3d45 => "cramfs",
        0x2bad1dea => "inotifyfs",
        0x2fc12fc1 => "zfs",
        0x3153464a => "jfs",
        0x42465331 => "befs",
        0x42494e4d => "binfmt_misc",
        0x43415d53 => "smackfs",
        0x444d4142 => "dma-buf-fs",
        0x453dcd28 => "cramfs-wend",
        0x454d444d => "devmem",
        0x47504653 => "gpfs",
        0x50494446 => "pidfs",
        0x50495045 => "pipefs",
        0x52654973 => "reiserfs",
        0x5345434d => "secretmem",
        0x5346314d => "m1fs",
        0x5346414f => "afs",
        0x53464846 => "wslfs",
        0x5346544e => "ntfs",
        0x534f434b => "sockfs",
        0x565a4653 => "vzfs",
        0x58295829 => "zsmallocfs",
        0x58465342 => "xfs",
        0x5a3c69f0 => "aafs",
        0x5a4f4653 => "zonefs",
        0x5dca2df5 => "sdcardfs",
        0x61636673 => "acfs",
        0x6165676c => "pstorefs",
        0x61756673 => "aufs",
        0x62646576 => "bdevfs",
        0x62656570 => "configfs",
        0x62656572 => "sysfs",
        0x63677270 => "cgroup2fs",
        0x64626720 => "debugfs",
        0x64646178 => "daxfs",
        0x65735543 => "fusectl",
        0x65735546 => "fuse",
        0x67596969 => "rpc_pipefs",
        0x68191122 => "qnx6",
        0x6b414653 => "k-afs",
        0x6c6f6f70 => "binderfs",
        0x6e667364 => "nfsd",
        0x6e736673 => "nsfs",
        0x73636673 => "securityfs",
        0x73717368 => "squashfs",
        0x73727279 => "btrfs_test",
        0x73757245 => "coda",
        0x7461636f => "ocfs2",
        0x74726163 => "tracefs",
        0x786f4256 => "vboxsf",
        0x794c7630 => "overlayfs",
        0x7c7c6673 => "prl_fs",
        0x858458f6 => "ramfs",
        0x9123683e => "btrfs",
        0x958458f6 => "hugetlbfs",
        0xa501fcf5 => "vxfs",
        0xaad7aaea => "panfs",
        0xabba1974 => "xenfs",
        0xbacbacbc => "vmhgfs",
        0xbeefdead => "snfs",
        0xc7571590 => "ppc-cmm-fs",
        0xc97e8168 => "logfs",
        0xca451a4e => "bcachefs",
        0xcafe4a11 => "bpf_fs",
        0xde5e81e4 => "efivarfs",
        0xe0f5e1e2 => "erofs",
        0xf2f52010 => "f2fs",
        0xf97cff8c => "selinux",
        0xf995e849 => "hpfs",
        0xfe534d42 => "smb2",
        0xff534d42 => "cifs",
        n if n == u64::from_le_bytes(*b"BREENFSS") => "breenfs",
        _ => return format!("UNKNOWN (0x{kind:x})"),
    }
    .into()
}

fn kind(m: &fs::Metadata) -> &'static str {
    match m.mode() & 0o170000 {
        0o010000 => "fifo",
        0o020000 => "character special file",
        0o040000 => "directory",
        0o060000 => "block special file",
        0o100000 if m.len() == 0 => "regular empty file",
        0o100000 => "regular file",
        0o120000 => "symbolic link",
        0o140000 => "socket",
        _ => "unknown",
    }
}

fn mount_name(path: &Path, link: bool) -> Option<std::ffi::OsString> {
    let physical = if link {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .ok()?
    } else {
        path.canonicalize().ok()?
    };
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    {
        bu_sys::mount_target(&physical).ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    bu_sys::mounts()
        .ok()?
        .into_iter()
        .map(|m| m.target)
        .filter(|target| physical.starts_with(target))
        .max_by_key(|target| target.len())
}

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub use bu_sys::device::{major, minor};
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
pub fn major(dev: u64) -> u64 {
    ((dev >> 8) & 0xfff) | ((dev >> 32) & 0xfffff000)
}
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
pub fn minor(dev: u64) -> u64 {
    (dev & 0xff) | ((dev >> 12) & 0xffffff00)
}

struct Field<'a> {
    flags: &'a str,
    width: usize,
    precision: Option<usize>,
    layout: &'a str,
    numbers: &'a Numbers,
}
impl<'a> Field<'a> {
    fn parse(input: &mut &'a [u8], numbers: &'a Numbers) -> io::Result<Self> {
        let start = *input;
        fn take<'b>(input: &mut &'b [u8], allowed: &[u8]) -> &'b str {
            let n = input.iter().take_while(|b| allowed.contains(b)).count();
            let (first, rest) = input.split_at(n);
            *input = rest;
            std::str::from_utf8(first).expect("ASCII option")
        }
        fn count(digits: &str) -> io::Result<usize> {
            if digits.is_empty() {
                return Ok(0);
            }
            digits
                .parse()
                .ok()
                .filter(|n| *n <= 1_000_000)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "field too wide"))
        }
        let flags = take(input, b"#0-+ '");
        let width = count(take(input, b"0123456789"))?;
        let precision = if input.first() == Some(&b'.') {
            *input = &input[1..];
            Some(count(take(input, b"0123456789"))?)
        } else {
            None
        };
        let layout = std::str::from_utf8(&start[..start.len() - input.len()]).unwrap();
        Ok(Self {
            flags,
            width,
            precision,
            layout,
            numbers,
        })
    }
    fn number(&self, n: u64, base: char) -> Vec<u8> {
        if self.layout.is_empty() {
            return match base {
                'x' => format!("{n:x}"),
                'o' => format!("{n:o}"),
                _ => n.to_string(),
            }
            .into_bytes();
        }
        let numbers = if base == 'u' {
            self.numbers
        } else {
            &numbers::C
        };
        bu_fmt::number_in(&format!("%{}{base}", self.layout), &n.to_string(), numbers)
            .expect("checked numeric field")
    }
    fn write_name(&self, out: &mut impl Write, mut bytes: &[u8]) -> io::Result<()> {
        if let Some(limit) = self.precision {
            bytes = &bytes[..limit.min(bytes.len())];
        }
        let padding = self.width.saturating_sub(bytes.len());
        if !self.flags.contains('-') {
            bu_io::pad(out, b' ', padding)?;
        }
        out.write_all(bytes)?;
        if self.flags.contains('-') {
            bu_io::pad(out, b' ', padding)?;
        }
        Ok(())
    }
    fn text(&self, mut value: String) -> Vec<u8> {
        if let Some(mut limit) = self.precision {
            limit = limit.min(value.len());
            while !value.is_char_boundary(limit) {
                limit -= 1;
            }
            value.truncate(limit);
        }
        self.pad(value.into_bytes(), false)
    }
    fn pad(&self, mut value: Vec<u8>, numeric: bool) -> Vec<u8> {
        let n = self.width.saturating_sub(value.len());
        if self.flags.contains('-') {
            value.resize(value.len() + n, b' ');
        } else {
            let zeros = numeric && self.flags.contains('0');
            let is_signed = matches!(value.first(), Some(b'-' | b'+' | b' '));
            let at = usize::from(zeros && is_signed);
            let fill = if zeros { b'0' } else { b' ' };
            value.splice(at..at, std::iter::repeat_n(fill, n));
        }
        value
    }
    fn time(&self, zone: &Zone, sec: i64, nano: i64, human: bool) -> Vec<u8> {
        if human {
            return self.text(
                Timestamp::new(sec, nano as u32)
                    .and_then(|t| zone.format(t, "%F %T.%N %z"))
                    .unwrap_or_else(|_| sec.to_string()),
            );
        }
        // A bare point requests all nine digits. Drop sub-precision units
        // before taking the magnitude, rounding negative times downward.
        let p = if self.layout.ends_with('.') {
            9
        } else {
            self.precision.unwrap_or_default()
        };
        let nanos = i128::from(sec) * 1_000_000_000 + i128::from(nano);
        let unit = 10i128.pow(9 - p.min(9) as u32);
        let nanos = nanos.div_euclid(unit) * unit;
        let mut value = if nanos < 0 {
            "-"
        } else if self.flags.contains('+') {
            "+"
        } else if self.flags.contains(' ') {
            " "
        } else {
            ""
        }
        .to_owned();
        if p == 0 {
            value.push_str(&sec.unsigned_abs().to_string());
            return self.pad(self.localize(&value), true);
        }
        value.push_str(&(nanos.abs() / 1_000_000_000).to_string());
        value.push('.');
        value.push_str(&format!("{:09}", nanos.abs() % 1_000_000_000)[..p.min(9)]);
        value.push_str(&"0".repeat(p.saturating_sub(9)));
        self.pad(self.localize(&value), true)
    }
    fn localize(&self, number: &str) -> Vec<u8> {
        let is_grouped = self.flags.contains('\'');
        self.numbers
            .localize(number.as_bytes(), is_grouped)
            .into_owned()
    }

    fn volume(&self, s: &bu_sys::FsStatus, code: u8) -> Vec<u8> {
        let value = match code {
            b'a' => s.f_bavail,
            b'b' => s.f_blocks,
            b'c' => s.f_files,
            b'd' => s.f_ffree,
            b'f' => s.f_bfree,
            b'i' => {
                return self.number(
                    u64::from(s.f_fsid[1] as u32) | (u64::from(s.f_fsid[0] as u32) << 32),
                    'x',
                )
            }
            b'l' => s.f_namelen as u64,
            b's' => s.f_bsize as u64,
            b'S' => {
                if s.f_frsize == 0 {
                    s.f_bsize as u64
                } else {
                    s.f_frsize as u64
                }
            }
            b't' => return self.number(s.f_type as u64, 'x'),
            b'T' => return self.text(volume_type(s.f_type as u64)),
            _ => return "?".into(),
        };
        self.number(value, 'u')
    }

    fn file(&self, _path: &Path, m: &fs::Metadata, code: u8, modifier: u8, zone: &Zone) -> Vec<u8> {
        let value = match code {
            b'a' => return self.number(u64::from(m.mode() & 0o7777), 'o'),
            b'A' => return self.text(bu_sys::mode_string(m.mode())),
            b'b' => m.blocks(),
            b'B' => 512,
            b'd' | b'r' => {
                let dev = if code == b'd' { m.dev() } else { m.rdev() };
                match modifier {
                    b'H' => major(dev),
                    b'L' => minor(dev),
                    _ => dev,
                }
            }
            b'D' => return self.number(m.dev(), 'x'),
            b'R' => return self.number(m.rdev(), 'x'),
            b'f' => return self.number(m.mode().into(), 'x'),
            b'F' => return self.text(kind(m).into()),
            b'g' => m.gid().into(),

            b'h' => m.nlink(),
            b'i' => m.ino(),

            b'o' => m.blksize(),
            b's' => m.len(),
            b't' => return self.number(major(m.rdev()), 'x'),
            b'T' => return self.number(minor(m.rdev()), 'x'),
            b'u' => m.uid().into(),

            b'w' | b'W' => {
                let Ok(created) = m.created() else {
                    #[cfg(target_os = "linux")]
                    if let Some((sec, ns)) =
                        bu_sys::birth_time((_path != Path::new("-")).then_some(_path), m)
                    {
                        return self.time(zone, sec, ns, code == b'w');
                    }
                    return if code == b'w' {
                        self.text("-".into())
                    } else {
                        self.time(zone, 0, 0, false)
                    };
                };
                let nanos = match created.duration_since(std::time::UNIX_EPOCH) {
                    Ok(t) => t.as_nanos() as i128,
                    Err(e) => -(e.duration().as_nanos() as i128),
                };
                return self.time(
                    zone,
                    nanos.div_euclid(1_000_000_000) as i64,
                    nanos.rem_euclid(1_000_000_000) as i64,
                    code == b'w',
                );
            }
            b'x' | b'X' => return self.time(zone, m.atime(), m.atime_nsec(), code == b'x'),
            b'y' | b'Y' => return self.time(zone, m.mtime(), m.mtime_nsec(), code == b'y'),
            b'z' | b'Z' => return self.time(zone, m.ctime(), m.ctime_nsec(), code == b'z'),
            _ => return "?".into(),
        };
        self.number(value, 'u')
    }
}

struct Format<'a> {
    custom: Option<&'a [u8]>,
    terse: bool,
    escapes: bool,
    zone: Zone,
    numbers: Numbers,
    quote: Option<Style>,
    /// The last owner and the last group that had a name to look up, which most files share.
    names: [RefCell<Option<Known>>; 2],
}

/// The number of a user or a group, and the name.
type Known = (u32, Option<std::ffi::OsString>);

impl Format<'_> {
    /// The name that `find` has for a number, which is asked for a number in a row once.
    fn name_of(
        &self,
        group: bool,
        id: u32,
        find: fn(u32) -> Option<std::ffi::OsString>,
    ) -> Option<std::ffi::OsString> {
        let mut known = self.names[usize::from(group)].borrow_mut();
        match &*known {
            Some((last, name)) if *last == id => name.clone(),
            _ => known.insert((id, find(id))).1.clone(),
        }
    }

    fn render(&self, out: &mut impl Write, path: &Path, record: &Record) -> io::Result<bool> {
        let mut input = self
            .custom
            .unwrap_or_else(|| record.layout(self.terse).as_bytes());
        // A bare %N enables quoting for the entire custom format.
        let quote_names = self.custom.is_some() && input.windows(2).any(|w| w == b"%N");
        let name = path.as_os_str().as_encoded_bytes();
        let mut failed = false;
        while let Some((&byte, tail)) = input.split_first() {
            input = tail;
            if self.escapes && byte == b'\\' {
                let hex = input.get(1).is_some_and(u8::is_ascii_hexdigit);
                let known = match input.first() {
                    Some(b'x') => hex,
                    Some(c) => b"abefnrtv01234567\\\"".contains(c),
                    None => false,
                };
                if !known {
                    out.flush()?;
                    let Some((&letter, tail)) = input.split_first() else {
                        DIAG.error("warning: backslash at end of format", 0);
                        out.write_all(b"\\")?;
                        break;
                    };
                    let letter = [letter];
                    DIAG.error(
                        format!(
                            "warning: unrecognized escape '\\{}'",
                            String::from_utf8_lossy(&letter)
                        ),
                        0,
                    );
                    out.write_all(&letter)?;
                    input = tail;
                    continue;
                }
                let format = escape::Mode::Format(Charset::of_locale());
                if !escape::one(out, &mut input, format)? {
                    break;
                }
                continue;
            }
            if byte != b'%' {
                out.write_all(&[byte])?;
                continue;
            }
            let field = Field::parse(&mut input, &self.numbers)?;
            if (input.first() == Some(&b'I'))
                || (!field.layout.is_empty() && matches!(input.first(), None | Some(b'%')))
            {
                let suffix = input
                    .first()
                    .map_or(String::new(), |&c| char::from(c).to_string());
                let text = format!("‘%{}{suffix}’: invalid directive", field.layout);
                out.flush()?;
                return Err(io::Error::other(text));
            }
            let modifier = match input {
                [c @ (b'H' | b'L'), b'd' | b'r', ..] => {
                    input = &input[1..];
                    *c
                }
                _ => 0,
            };
            let Some((&code, rest)) = input.split_first() else {
                out.write_all(b"%")?;
                break;
            };
            input = rest;
            #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "linux"))]
            if let (b'T', Record::Volume(s)) = (code, record) {
                if let Some(kind) = s.type_name() {
                    // stat calls the Linux overlay mount type overlayfs.
                    #[cfg(target_os = "linux")]
                    let kind = if kind == "overlay" {
                        std::ffi::OsStr::new("overlayfs")
                    } else {
                        kind
                    };
                    field.write_name(out, kind.as_encoded_bytes())?;
                    continue;
                }
            }
            let value = match code {
                b'G' | b'U' | b'm' if matches!(record, Record::File(_)) => {
                    let Record::File(m) = record else {
                        unreachable!()
                    };
                    let text = match code {
                        b'G' => self.name_of(true, m.gid(), bu_sys::group_name),
                        b'U' => self.name_of(false, m.uid(), bu_sys::owner_name),
                        _ => mount_name(path, m.is_symlink()),
                    }
                    .unwrap_or_else(|| {
                        if code == b'm' {
                            "?".into()
                        } else {
                            "UNKNOWN".into()
                        }
                    });
                    field.write_name(out, text.as_encoded_bytes())?;
                    continue;
                }
                b'%' => "%".into(),
                b'n' => {
                    field.write_name(out, name)?;
                    continue;
                }
                b'N' if matches!(record, Record::File(_)) => {
                    let quote = |bytes: &[u8]| {
                        if !quote_names {
                            bytes.to_vec()
                        } else if let Some(style) = self.quote {
                            style.quote_bytes(bytes)
                        } else {
                            bu_quote::diagnostic(OsStr::from_bytes(bytes)).as_bytes().to_vec()
                        }
                    };
                    field.write_name(out, &quote(name))?;
                    if matches!(record, Record::File(m) if m.is_symlink()) {
                        let target = fs::read_link(path)?;
                        out.write_all(b" -> ")?;
                        field.write_name(out, &quote(target.as_os_str().as_encoded_bytes()))?;
                    }
                    continue;
                }
                b'C' if matches!(record, Record::File(_)) => {
                    DIAG.error(
                        format!(
                            "failed to get security context of {}: No data available",
                            bu_quote::diagnostic(path)
                        ),
                        1,
                    );
                    failed = true;
                    "?".into()
                }
                _ => match record {
                    Record::Volume(s) => field.volume(s, code),
                    Record::File(m) => field.file(path, m, code, modifier, &self.zone),
                },
            };
            out.write_all(&value)?;
        }
        if !self.escapes {
            writeln!(out)?;
        }
        Ok(failed)
    }
}

/// The style that QUOTING_STYLE names, or a part of whose name it is.
fn quoting_style() -> Option<Style> {
    let value = std::env::var_os("QUOTING_STYLE")?;
    let names: Vec<_> = Style::NAMES.iter().map(|(name, _)| [*name]).collect();
    let choices: Vec<_> = names.iter().map(|name| name.as_slice()).collect();
    match bu_choice::choose("QUOTING_STYLE", &value, &choices) {
        Ok(name) => Style::parse(name),
        Err(_) => {
            let text = "ignoring invalid value of environment variable QUOTING_STYLE";
            DIAG.error(format!("{text}: {}", bu_quote::locale(&value)), 0);
            None
        }
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        return DIAG.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(e) => return DIAG.usage(e, 1),
    };
    let mut volume = false;
    let mut follow = false;
    let mut format = Format {
        custom: None,
        terse: false,
        escapes: false,
        numbers: Numbers::current(),
        zone: Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc()),
        quote: None,
        names: Default::default(),
    };
    for option in parsed.options {
        let value = option.value.and_then(|s| s.to_str()).unwrap_or_default();
        match option.name {
            "help" => return DIAG.report_help(HELP, 0),
            "version" => return DIAG.report_version(env!("CARGO_PKG_VERSION"), 0),
            "file-system" => volume = true,
            "dereference" => follow = true,
            "format" | "printf" => {
                format.custom = option.value.map(|v| v.as_encoded_bytes());
                format.escapes = option.name == "printf";
            }
            "terse" => format.terse = true,
            "cached" => {
                // Breenix reads coherent local metadata. There is no separate
                // remote attribute cache policy for stat to override.
                let modes: bu_choice::Choices = &[&["default"], &["never"], &["always"]];
                if let Err(e) = bu_choice::choose("--cached", value, modes) {
                    return DIAG.usage(e, 1);
                }
            }
            _ => unreachable!(),
        }
    }
    if parsed.operands.is_empty() {
        return DIAG.usage("missing operand", 1);
    }
    // Only %N quotes, and only it reads the variable.
    if format
        .custom
        .is_some_and(|f| f.windows(2).any(|w| w == b"%N"))
    {
        format.quote = quoting_style();
    }
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        for operand in parsed.operands {
            let path = Path::new(operand);
            if volume && path == Path::new("-") {
                let _ = out.flush();
                DIAG.error(
                    "using '-' to denote standard input does not work in file system mode",
                    1,
                );
                failed = true;
                continue;
            }
            match Record::read(path, volume, follow) {
                Ok(record) => failed |= format.render(out, path, &record)?,
                Err(e) => {
                    let action = if volume {
                        "read file system information for"
                    } else {
                        "statx"
                    };
                    let _ = out.flush();
                    DIAG.error(
                        format!(
                            "cannot {action} {}: {}",
                            bu_quote::diagnostic(path),
                            bu_diag::file_error(&e)
                        ),
                        1,
                    );
                    failed = true;
                }
            }
        }
        Ok(())
    });
    DIAG.finish(result, u8::from(failed))
}

#[test]
fn name_precision_counts_bytes() {
    let mut out = Vec::new();
    Field::parse(&mut b".1n".as_slice(), &numbers::C)
        .unwrap()
        .write_name(&mut out, "é".as_bytes())
        .unwrap();
    assert_eq!(out, b"\xc3");
}
