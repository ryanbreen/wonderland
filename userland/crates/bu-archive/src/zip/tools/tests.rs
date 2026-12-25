use super::*;
use std::io::Cursor;

#[test]
fn edit_and_extract_binary_member() {
    let input = b"test\xff\0".repeat(300);
    let item = Item::new(
        b"bin\xfe".to_vec(),
        Input::Bytes(input.clone()),
        0o100644,
        946684800,
        6,
    )
    .unwrap();
    assert_eq!(item.entry.method, 8);
    let mut archive = Archive {
        items: vec![item],
        ..Default::default()
    };
    archive.edit(b"@ bin\xfe\n@=new\xff\nline\n@ (comment above this line)\n@ (zip file comment below this line)\nnote\n").unwrap();
    let mut buffer = Vec::new();
    archive
        .write(record::Output::Stream(&mut buffer), &[0])
        .unwrap();
    let mut source = Cursor::new(buffer);
    let mut work = Work {
        limit: u64::MAX,
        steps: 0,
    };
    let dir = directory::Directory::read(&mut source, &mut work).unwrap();
    assert_eq!(dir.comment, b"note");
    let member = &dir.entries[0];
    assert_eq!(member.method, 8);
    assert_eq!(member.name, b"new\xff");
    assert_eq!(member.comment, b"line");
    let mut output = Vec::new();
    member
        .decode(&mut source, &mut output, &mut work, None)
        .unwrap();
    assert_eq!(output, input);
}

#[test]
fn a_set_of_files_is_placed_whole_or_not_at_all() {
    let dir = std::env::temp_dir().join(format!("zip-place-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let set = |names: [&str; 3]| {
        names.map(|name| {
            let staged = dir.join(name.replace('/', "-") + ".new");
            let (guard, mut file) = bu_sys::ScratchFile::create(staged).unwrap();
            file.write_all(b"new").unwrap();
            (guard, dir.join(name))
        })
    };
    let names = || {
        let entries = fs::read_dir(&dir).unwrap();
        let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name()).collect();
        names.sort();
        names
    };
    fs::write(dir.join("a"), b"old").unwrap();
    // The third name lies in a directory that is missing.
    assert!(volumes::place(set(["a", "b", "absent/c"]).into()).is_err());
    assert_eq!(names(), ["a"]);
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"old");
    volumes::place(set(["a", "b", "c"]).into()).unwrap();
    assert_eq!(names(), ["a", "b", "c"]);
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"new");
    fs::remove_dir_all(&dir).unwrap();
}

/// The reference writes the list of -i over what a link of its name leads to.
#[test]
fn a_new_list_spares_what_an_older_one_led_to() {
    let dir = std::env::temp_dir().join(format!("zip-list-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let item = Item::new(b"f".to_vec(), Input::Bytes(vec![]), FILE | 0o644, 0, 6).unwrap();
    let mut archive = Archive {
        items: vec![item],
        ..Default::default()
    };
    archive.save(&dir.join("a.zip"), &[0], Onto::Nothing).unwrap();
    let (list, saved) = (dir.join("zipsplit.idx"), dir.join("saved"));
    fs::write(&saved, b"mine").unwrap();
    std::os::unix::fs::symlink("saved", &list).unwrap();
    // A part of an earlier split.
    let part = dir.join("a1.zip");
    fs::write(&part, b"old").unwrap();
    let args = ["zipsplit".as_ref(), "-ib".as_ref(), dir.as_os_str()];
    let args = args.into_iter().map(OsString::from);
    execute("zipsplit", args.chain([dir.join("a.zip").into()])).unwrap();
    assert_eq!(fs::read(&list).unwrap(), b"    1 f\n");
    assert_eq!(fs::read(&saved).unwrap(), b"mine");
    assert!(fs::read(&part).unwrap().starts_with(b"PK\x03\x04"));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 4);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_password_opens_what_it_sealed() {
    let bytes = |n: u32| {
        (0..n)
            .map(|i| (i.wrapping_mul(i) >> 7) as u8)
            .collect::<Vec<_>>()
    };
    let inputs = [bytes(0), bytes(500), bytes(200_000)];
    let mut archive = Archive {
        password: Some(b"secret".to_vec()),
        ..Default::default()
    };
    for (i, input) in inputs.iter().enumerate() {
        let name = vec![b'a' + i as u8];
        let input = Input::Bytes(input.clone());
        let item = Item::new(name, input, 0o100644, 946684800, 6);
        archive.items.push(item.unwrap());
    }
    let mut buffer = Vec::new();
    let out = record::Output::Stream(&mut buffer);
    archive.write(out, &[0, 1, 2]).unwrap();
    let mut source = Cursor::new(buffer);
    let mut work = Work {
        limit: u64::MAX,
        steps: 0,
    };
    let dir = directory::Directory::read(&mut source, &mut work).unwrap();
    for (e, input) in dir.entries.iter().zip(&inputs) {
        let mut read = |password: Option<&[u8]>| {
            let mut output = Vec::new();
            e.decode(&mut source, &mut output, &mut work, password)
                .map(|()| output)
        };
        assert_eq!(read(Some(b"secret")).unwrap(), *input);
        assert!(read(None).is_err());
        // One password in 256 passes the first check, and then the CRC or
        // the sizes refuse it.
        if !input.is_empty() {
            assert!((0..20u8).all(|n| read(Some(&[n])).is_err()));
        }
    }
}

#[test]
fn a_part_is_never_larger_than_its_limit() {
    let dir = std::env::temp_dir().join(format!("zipsplit-limit-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let program = dir.join("program");
    fs::write(&program, [b'#'; 5000]).unwrap();
    let pipe = dir.join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    // The descriptor behind an encrypted entry counts, a program before the archive
    // stays out of the parts, and so do the wide fields of an entry that came from a
    // pipe, whose size was not known in time.
    for (password, stub, piped, size) in [
        (None, 0, false, 1000),
        (Some("secret"), 0, false, 1028),
        (None, 5000, false, 1000),
        (None, 0, true, 70100),
        (Some("secret"), 0, true, 70128),
    ] {
        let input = if piped {
            let pipe = pipe.clone();
            std::thread::spawn(move || fs::write(pipe, [7; 70000]).unwrap());
            Input::File(dir.join("pipe"))
        } else {
            Input::Bytes(vec![7; 900])
        };
        let mut archive = Archive {
            items: vec![Item::new(b"a".to_vec(), input, 0o100644, 946684800, 0).unwrap()],
            password: password.map(|p| p.as_bytes().to_vec()),
            source: Some(Source::new(File::open(&program).unwrap()).unwrap()),
            stub,
            ..Default::default()
        };
        let whole = dir.join("whole.zip");
        let mut bytes = Vec::new();
        archive
            .write(record::Output::Stream(&mut bytes), &[0])
            .unwrap();
        fs::write(&whole, bytes).unwrap();
        let mut archive = Archive::open(Source::new(File::open(&whole).unwrap()).unwrap()).unwrap();
        let mut args = Args {
            flags: b"q".to_vec(),
            dir: dir.clone(),
            limit: size - 1,
            ..Default::default()
        };
        assert!(archive.split(&whole, &args).is_err());
        args.limit = size;
        archive.split(&whole, &args).unwrap();
        let part = dir.join("whole1.zip");
        assert_eq!(
            fs::metadata(&part).unwrap().len(),
            size,
            "{password:?} {stub} {piped}"
        );
        fs::remove_file(part).unwrap();
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// Counts what an archive takes, without its bytes.
struct Tally(u64);
impl Write for Tally {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        self.0 += data.len() as u64;
        Ok(data.len())
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

#[test]
fn a_part_counts_offsets_beyond_4_gib() {
    let path = std::env::temp_dir().join(format!("zipsplit-far-{}", std::process::id()));
    let file = File::create(&path).unwrap();
    // The data is a hole that every member shares.
    file.set_len(1 << 32).unwrap();
    let half = 1 << 31;
    // Two halves push what follows them out of reach of 32 bits. A member of 4 GiB has
    // the wide fields already.
    for sizes in [&[half, half, 10, 10][..], &[10, half, half], &[1 << 32, 10]] {
        let item = |&size: &u64| {
            let item = Item::new(b"a".to_vec(), Input::Stdin, 0o100644, 946684800, 0);
            let mut entry = item.unwrap().entry;
            (entry.size, entry.compressed) = (size, size);
            Item::original(entry)
        };
        let mut archive = Archive {
            items: sizes.iter().map(item).collect(),
            comment: b"note".to_vec(),
            source: Some(Source::new(File::open(&path).unwrap()).unwrap()),
            ..Default::default()
        };
        let all: Vec<usize> = (0..sizes.len()).collect();
        let mut tally = Tally(0);
        archive
            .write(record::Output::Stream(&mut tally), &all)
            .unwrap();
        let source = archive.source.as_mut().unwrap();
        let costs: Result<Vec<_>> = archive.items.iter().map(|i| i.cost(source)).collect();
        let costs = costs.unwrap();
        // The order in which a part gets its members does not matter.
        for spare in [0, 1, 1000] {
            let mut part = record::Part::default();
            let mut take = |&i: &usize| part.take(i, &costs, 4, tally.0 + spare);
            assert!(all.iter().rev().all(&mut take), "{sizes:?}");
            assert_eq!(part.indices, all);
        }
        let mut part = record::Part::default();
        let mut take = |&i: &usize| part.take(i, &costs, 4, tally.0 - 1);
        assert!(!all.iter().all(&mut take), "{sizes:?}");
    }
    fs::remove_file(path).unwrap();
}
