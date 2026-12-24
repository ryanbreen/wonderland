//! A loop device belongs to the whole machine, so these tests lay out /sys and
//! /dev in a directory and put a fake driver behind them.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

struct Fake {
    root: PathBuf,
    attached: BTreeMap<u32, Status>,
    /// Another process that attaches the file to loop3 right after us, once.
    rival: bool,
    /// One that attaches it to this device right before we open another.
    late: Option<u32>,
    /// Devices that go away when they are opened.
    vanishing: BTreeSet<u32>,
    attaches: u32,
}

impl Fake {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("bu-loop-{name}-{}", std::process::id()));
        fs::create_dir_all(root.join("dev")).unwrap();
        for n in 0..4 {
            fs::create_dir_all(root.join(format!("sys/block/loop{n}"))).unwrap();
            fs::write(root.join(format!("sys/block/loop{n}/dev")), format!("7:{n}\n")).unwrap();
            fs::write(root.join(format!("dev/loop{n}")), "").unwrap();
        }
        fs::write(root.join("img"), vec![0; 8192]).unwrap();
        let root = fs::canonicalize(root).unwrap();
        Self { root, attached: BTreeMap::new(), rival: false, late: None, vanishing: BTreeSet::new(), attaches: 0 }
    }
    fn add(&mut self, n: u32, offset: u64, size_limit: u64) {
        let node = fs::metadata(self.root.join("img")).unwrap();
        let flags = loopdev::AUTOCLEAR;
        let status = Status { device: node.dev(), inode: node.ino(), offset, size_limit, flags, ..Status::default() };
        self.attached.insert(n, status);
    }
    fn share(&mut self, device: Option<&str>, part: (u64, u64), mounted: &[(u64, u64)]) -> Result<PathBuf, NoDevice> {
        let (root, setup) = (self.root.clone(), Setup { offset: part.0, size_limit: part.1, ..Setup::default() });
        let mut loops = Loops { root: &root, kernel: self };
        loops.share(device.map(Path::new), &root.join("img"), &setup, &|| Ok(mounted.to_vec())).map(|held| held.device)
    }
}
impl Drop for Fake {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn number_of(device: &Path) -> u32 {
    number(device).unwrap().1
}
impl Kernel for Fake {
    fn status(&mut self, device: &Path) -> io::Result<Status> {
        self.attached.get(&number_of(device)).cloned().ok_or(io::ErrorKind::NotFound.into())
    }
    fn attach(&mut self, device: &Path, _: &Path, setup: &Setup) -> Result<File, Refused> {
        self.attaches += 1;
        let n = number_of(device);
        if self.attached.contains_key(&n) {
            return Err(Refused::Attach(io::ErrorKind::ResourceBusy.into()));
        }
        self.add(n, setup.offset, setup.size_limit);
        if std::mem::take(&mut self.rival) {
            // Ours detaches itself when it closes.
            self.attached.remove(&n);
            self.add(3, 0, 0);
        }
        File::open(&self.root).map_err(Refused::Open)
    }
    fn open(&mut self, device: &Path) -> io::Result<File> {
        if self.vanishing.remove(&number_of(device)) {
            self.attached.remove(&number_of(device));
        }
        if let Some(n) = self.late.take() {
            self.add(n, 0, 0);
        }
        File::open(&self.root)
    }
    fn free_device(&mut self) -> io::Result<u32> {
        Ok((0..).find(|n| !self.attached.contains_key(n)).unwrap())
    }
    fn detach(&mut self, _: &Path) -> io::Result<()> {
        unreachable!()
    }
    fn refresh_size(&mut self, _: &Path) -> io::Result<()> {
        unreachable!()
    }
    fn set_sector_size(&mut self, _: &Path, _: u64) -> io::Result<()> {
        unreachable!()
    }
    fn set_direct_io(&mut self, _: &Path, _: bool) -> io::Result<()> {
        unreachable!()
    }
    fn add_device(&mut self, _: u32) -> io::Result<()> {
        Ok(())
    }
}

/// Two devices that write the same bytes corrupt the file.
#[test]
fn a_file_is_shown_by_one_device() {
    let mut fake = Fake::new("one");
    let device = |n: u32| PathBuf::from(format!("/dev/loop{n}"));
    assert_eq!(fake.share(None, (1024, 1024), &[]).unwrap(), device(0));
    assert_eq!(fake.share(None, (1024, 1024), &[]).unwrap(), device(0));
    assert_eq!(fake.attaches, 1);
    for part in [(0, 0), (2047, 0), (0, 1025), (1024, 0)] {
        assert!(matches!(fake.share(None, part, &[]), Err(NoDevice::Overlap)), "{part:?}");
    }
    assert!(matches!(fake.share(Some("/dev/loop2"), (1024, 1024), &[]), Err(NoDevice::Overlap)));
    assert_eq!(fake.share(Some("/dev/loop2"), (2048, 0), &[]).unwrap(), device(2));
    // Of two that are there already, the one that is mounted.
    fake.attached.clear();
    fake.add(1, 0, 0);
    fake.add(3, 0, 0);
    assert_eq!(fake.share(None, (0, 0), &[(8, 1), (7, 3)]).unwrap(), device(3));
    // Of two that somebody attached by hand, the first.
    fake.attached.values_mut().for_each(|status| status.flags = 0);
    assert_eq!(fake.share(None, (0, 0), &[]).unwrap(), device(1));
    // Neither, where it is not known which one is mounted.
    let root = fake.root.clone();
    let mut loops = Loops { root: &root, kernel: &mut fake };
    let unread = || Err(io::ErrorKind::InvalidData.into());
    let found = loops.share(None, &root.join("img"), &Setup::default(), &unread);
    assert!(matches!(found, Err(NoDevice::Failed(_))));
}

#[test]
fn a_link_to_a_device_is_that_device() {
    let mut fake = Fake::new("link");
    std::os::unix::fs::symlink("loop2", fake.root.join("dev/mine")).unwrap();
    assert_eq!(fake.share(Some("/dev/mine"), (0, 0), &[]).unwrap(), PathBuf::from("/dev/loop2"));
    assert_eq!(fake.attaches, 1);
}

#[test]
fn a_race_for_the_file_ends_with_one_device() {
    let mut fake = Fake::new("race");
    fake.rival = true;
    assert_eq!(fake.share(None, (0, 0), &[]).unwrap(), PathBuf::from("/dev/loop3"));
    assert_eq!((fake.attached.len(), fake.attaches), (1, 1));
    // One that lets go of the file before it is held is no use.
    fake.vanishing.insert(3);
    assert_eq!(fake.share(None, (0, 0), &[]).unwrap(), PathBuf::from("/dev/loop0"));
}

/// While two mounts have a device each, a third must not keep one of them.
#[test]
fn a_third_mount_does_not_settle_a_race() {
    let mut fake = Fake::new("third");
    fake.add(0, 0, 0);
    fake.late = Some(3);
    assert!(matches!(fake.share(None, (0, 0), &[]), Err(NoDevice::Overlap)));
    assert_eq!(fake.share(None, (0, 0), &[(7, 3)]).unwrap(), PathBuf::from("/dev/loop3"));
}
