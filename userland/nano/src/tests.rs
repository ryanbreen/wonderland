use super::*;
use buffer::{Kind, Saved};
use editor::save_failure;
#[test]
fn character_deletion_and_undo_preserve_invalid_bytes() {
    let mut b = Buffer {
        data: b"a\xff\xc3\xa9".to_vec(),
        pos: 4,
        ..Buffer::default()
    };
    b.change(b.prev()..b.pos, b"", Kind::Delete, false);
    assert_eq!(b.data, b"a\xff");
    b.undo(false);
    assert_eq!(b.data, b"a\xff\xc3\xa9");
    b.undo(true);
    assert_eq!(b.data, b"a\xff");
}
#[test]
fn the_cursor_never_stands_inside_a_character() {
    // What is deleted, or put in, can leave bytes that are one character with their neighbors.
    for (data, range, text, then) in [
        (&b"\xc3 \xa9x"[..], 1..2, &b""[..], 2),
        (b"\xa9x", 0..0, b"\xc3", 2),
        (b"a\xffb", 1..2, b"\xc3\xa9", 3),
    ] {
        let mut b = Buffer {
            data: data.to_vec(),
            pos: range.start,
            mark: Some(range.end),
            ..Buffer::default()
        };
        b.change(range, text, Kind::Paste, false);
        assert_eq!(b.pos, then, "{data:?}");
        assert!(b.data.is_boundary(b.mark.unwrap()), "{data:?}");
        b.undo(false);
        b.undo(true);
        assert_eq!(b.pos, then, "{data:?}");
    }
}
#[test]
fn piped_text_goes_on_at_its_end() {
    let o = Config::default();
    let mut b = Buffer::piped(b"one\r\ntwo".to_vec(), &o);
    b.finish(&o);
    assert_eq!((&b.data[..], b.pos), (&b"one\ntwo\n"[..], 7));
    assert!(b.dirty() && !Buffer::piped(vec![], &o).dirty());
}
#[test]
fn restricted_writes_are_confined_to_the_original_file() {
    let dir = env::temp_dir().join(format!("nano-save-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    // APFS refuses a name that is not UTF-8.
    let raw: &[u8] = if cfg!(target_os = "macos") {
        b"raw"
    } else {
        b"raw\xff"
    };
    let p = dir.join(OsStr::from_bytes(raw));
    let other = dir.join("other");
    fs::write(&other, b"keep").unwrap();
    let mut b = Buffer {
        data: b"text\xff".to_vec(),
        ..Buffer::default()
    };
    let o = Config {
        restricted: true,
        backup: true,
        ..Config::default()
    };
    assert!(b.save(&other, &o).is_err());
    b.save(&p, &o).unwrap();
    assert!(b.save(&other, &o).is_err());
    assert_eq!(fs::read(&p).unwrap(), b"text\xff\n");
    assert_eq!(fs::read(&other).unwrap(), b"keep");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn save_replaces_target_without_modifying_old_inode() {
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    let dir = env::temp_dir().join(format!("nano-link-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let p = dir.join("doc");
    let link = dir.join("link");
    fs::write(&p, b"old").unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
    symlink("doc", &link).unwrap();
    let mut old = fs::File::open(&p).unwrap();
    let o = Config::default();
    let mut b = Buffer::open(link.clone(), &o).unwrap();
    b.insert(b"new");
    b.save(&link, &o).unwrap();
    let mut original = vec![];
    old.read_to_end(&mut original).unwrap();
    let meta = fs::metadata(&p).unwrap();
    assert!(link.is_symlink());
    assert_eq!(meta.mode() & 0o777, 0o640);
    assert_eq!(meta.uid(), old.metadata().unwrap().uid());
    assert_eq!(fs::read(&p).unwrap(), b"newold\n");
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(original, b"old");
}

fn keys(b: &mut Buffer, o: &Config, input: &[u8]) -> bool {
    // The text stays as the test gives it, with no newline put at its end.
    let o = Config {
        noeol: true,
        ..o.clone()
    };
    let mut e = Editor::new(o, vec![std::mem::take(b)]);
    let mut d = Decoder::whole();
    d.push(input);
    let mut closed = false;
    while let Some(k) = d.take_distinct_lf(true) {
        closed = matches!(e.key(k), Outcome::Quit);
        if closed {
            break;
        }
    }
    *b = e.bufs.swap_remove(0);
    closed
}
#[test]
fn the_marked_text_has_what_replaces_an_empty_match_at_its_start() {
    // As in the original, from both ends: Alt+A, a replacement of ^ in lines 2 and 3, and a cut.
    for select in [
        "\x1b[B\x1ba\x1b[B\x1b[B",
        "\x1b[B\x1b[B\x1b[B\x1ba\x1b[A\x1b[A",
    ] {
        let mut b = Buffer {
            data: b"one\ntwo\nthree\nfour\n".to_vec(),
            ..Default::default()
        };
        let input = [select, "\x1c\x1br^\r# \ra\x0b"].concat();
        keys(&mut b, &Config::default(), input.as_bytes());
        let text = String::from_utf8(b.data).unwrap();
        assert_eq!(text, "one\n# four\n", "{select:?}");
    }
}
#[test]
fn only_what_moves_lets_go_of_the_text_marked_with_shift() {
    // Cut line 2 up to its third character, after a key that goes nowhere, and one that moves.
    let cut = |keys_between: &[u8]| {
        let mut b = Buffer {
            data: b"one\ntwo\nthree\n".to_vec(),
            pos: 4,
            ..Default::default()
        };
        let input = [b"\x1b[1;2C\x1b[1;2C", keys_between, b"\x0b"].concat();
        keys(&mut b, &Config::default(), &input);
        String::from_utf8(b.data).unwrap()
    };
    // Alt+D, Alt+X, Control+C, a search that is given up or finds nothing, and the line it is on.
    for keys in [
        &b""[..],
        b"\x1bd",
        b"\x1bx",
        b"\x03\x03",
        b"\x17\x03",
        b"\x17zzz\r",
        b"\x1f2\r",
    ] {
        assert_eq!(cut(keys), "one\no\nthree\n", "{keys:?}");
    }
    for keys in [&b"\x1b[D"[..], b"\x1f1\r\x1f2\r", b"\x17hree\r\x1f2\r"] {
        assert_eq!(cut(keys), "one\nthree\n", "{keys:?}");
    }
}
#[test]
fn the_search_prompt_goes_to_the_first_and_the_last_line() {
    let mut b = Buffer {
        data: b"one\ntwo\nthree".to_vec(),
        pos: 4,
        ..Default::default()
    };
    keys(&mut b, &Config::default(), b"\x17\x19A\x17\x16Z");
    assert_eq!(b.data.as_slice(), b"Aone\ntwo\nthreeZ");
}
#[test]
fn review_replace() {
    let mut b = Buffer {
        data: b"cat cat cat".to_vec(),
        ..Default::default()
    };
    keys(&mut b, &Config::default(), b"\x1ccat\rdog\rYNA");
    assert_eq!(b.data, b"dog cat dog");
}

/// vim's swap file for a document, as far as nano reads it, and text that
/// only it has.
fn swap_file() -> Vec<u8> {
    let mut data = vec![0; 8192];
    data[..9].copy_from_slice(b"b0VIM 9.1");
    data[28..33].copy_from_slice(b"alice");
    data[4096..4103].copy_from_slice(b"unsaved");
    data
}
#[test]
fn a_lock_file_of_another_program_is_never_replaced() {
    let s = Scratch::new("swap");
    let (doc, new, swap) = (
        s.0.join("work/doc"),
        s.0.join("work/new"),
        s.0.join("work/.doc.swp"),
    );
    fs::write(&swap, swap_file()).unwrap();
    let o = Config {
        lock: true,
        ..Config::default()
    };
    // Open the document in spite of the lock, save it, and leave.
    let mut e = Editor::new(o.clone(), vec![Buffer::open(doc.clone(), &o).unwrap()]);
    e.take_locks();
    for k in [b'y', b'X', 19, 24] {
        e.key(Key::Byte(k));
    }
    drop(e);
    assert_eq!(fs::read(&doc).unwrap(), b"Xold\n");
    assert_eq!(fs::read(&swap).unwrap(), swap_file());
    // Save another document over it.
    fs::write(&new, b"").unwrap();
    let mut e = Editor::new(o.clone(), vec![Buffer::open(new, &o).unwrap()]);
    e.take_locks();
    e.key(Key::Byte(b'Z'));
    e.key(Key::Byte(15));
    e.prompt = doc.as_os_str().as_bytes().to_vec();
    for k in [Key::Enter, Key::Byte(b'y'), Key::Byte(b'y')] {
        e.key(k);
    }
    let status = e.status.take().map(|s| s.text).unwrap_or_default();
    assert_eq!(status, b"Someone else is also editing this file");
    drop(e);
    assert_eq!(fs::read(&doc).unwrap(), b"Z\n");
    assert_eq!(fs::read(&swap).unwrap(), swap_file());
    // The lock of another nano holds nothing, and is replaced.
    let mut old = swap_file();
    old[2..12].copy_from_slice(b"nano 8.4\0\0");
    fs::write(&swap, old).unwrap();
    assert!(files::lock(&doc, "1", false).unwrap().is_none());
    let lock = files::lock(&doc, "1", true).unwrap();
    assert!(lock.is_some() && fs::read(&swap).unwrap().starts_with(b"b0nano 1\0"));
}
#[test]
fn every_changed_buffer_is_recovered_when_one_cannot_be() {
    let s = Scratch::new("recover");
    let o = Config::default();
    let changed = |path: &str| {
        let mut b = Buffer {
            path: s.0.join(path),
            ..Buffer::empty()
        };
        b.insert(path.as_bytes());
        b
    };
    let bufs = ["missing/a", "work/b", "missing/c", "work/d"].map(changed);
    let kept = s.0.join("kept");
    fs::create_dir(&kept).unwrap();
    let said = recover(&Editor::new(o, bufs.into()), &kept);
    // One whose own directory refuses it goes to the directory for temporary files.
    assert_eq!(fs::read(kept.join("a.save")).unwrap(), b"missing/a\n");
    assert_eq!(fs::read(kept.join("c.save")).unwrap(), b"missing/c\n");
    let said = String::from_utf8(said).unwrap();
    assert_eq!(said.matches("\nBuffer written to ").count(), 4, "{said}");
    assert_eq!(fs::read(s.0.join("work/b.save")).unwrap(), b"work/b\n");
    assert_eq!(fs::read(s.0.join("work/d.save")).unwrap(), b"work/d\n");
}
#[test]
fn a_rescued_text_is_private_and_a_restricted_editor_keeps_none() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let s = Scratch::new("private");
    let copies = s.0.join("copies");
    let rescue = |path: &str, restricted| {
        let mut b = Buffer {
            path: s.0.join(path),
            ..Buffer::empty()
        };
        b.insert(b"new");
        let o = Config {
            restricted,
            ..Config::default()
        };
        String::from_utf8(b.recover(&o, &copies)).unwrap()
    };
    let private = |path: &str| {
        let path = s.0.join(path);
        let mode = fs::symlink_metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o600, "{path:?}");
        assert_eq!(fs::read(path).unwrap(), b"new\n");
    };
    let set = |mode| fs::set_permissions(s.0.join("work/doc"), fs::Permissions::from_mode(mode));
    set(0o644).unwrap();
    assert_eq!(rescue("work/doc", true) + &rescue("missing/doc", true), "");
    assert_eq!(fs::read_dir(s.0.join("work")).unwrap().count(), 1);
    assert_eq!(s.copies(), 0);
    rescue("work/doc", false);
    private("work/doc.save");
    // A link in the way is not followed, wherever it leads.
    symlink("doc", s.0.join("work/doc.save.1")).unwrap();
    symlink("nothing", s.0.join("work/doc.save.2")).unwrap();
    assert!(rescue("work/doc", false).ends_with("/work/doc.save.3\n"));
    private("work/doc.save.3");
    assert_eq!(fs::read(s.0.join("work/doc")).unwrap(), b"old\n");
    assert!(!s.0.join("work/nothing").exists());
    symlink("../work/nothing", copies.join("doc.save")).unwrap();
    assert!(rescue("missing/doc", false).contains("Error writing"));
    private("copies/doc.save.1");
    assert!(!s.0.join("work/nothing").exists());
    // The name goes to the terminal, which must not act on it, and neither on a value.
    assert_eq!(
        view::visible(b"\n\xff\x9b\xc3\xa9"),
        b"^J\xff\xef\xbf\xbd\xc3\xa9"
    );
    let said = rescue("work/a\x1b[7m\u{9b}b", false);
    assert!(said.ends_with("/work/a^[[7m^[b.save\n"), "{said:?}");
}
#[test]
fn a_name_below_home_may_have_more_slashes() {
    let home = files::home().unwrap();
    for name in ["~/notes", "~//notes", "~///notes"] {
        assert_eq!(files::real(name.as_bytes()), home.join("notes"));
    }
    for name in ["~", "~/", "~//"] {
        assert_eq!(files::real(name.as_bytes()), home);
    }
    assert_eq!(files::real(b"//notes"), Path::new("//notes"));
}
/// Replace every match, from the start of each line.
fn replace_all(text: &[u8], query: &[u8], with: &[u8], after: &[u8]) {
    let starts = (0..=text.len()).filter(|&at| at == 0 || text[at - 1] == 10);
    for at in starts {
        let mut b = Buffer::empty();
        b.data = text.to_vec();
        b.pos = at;
        let o = Config {
            regex: query != b"\n",
            ..Config::default()
        };
        let mut e = Editor::new(o, vec![b]);
        // No key puts a newline into an answer, but the last pattern may have one.
        let typed = if query == b"\n" { b"" } else { query };
        e.query = query.to_vec();
        for k in [
            Key::Byte(28),
            Key::Paste(typed.to_vec()),
            Key::Enter,
            Key::Paste(with.to_vec()),
            Key::Enter,
            Key::Byte(b'a'),
        ] {
            e.key(k);
        }
        assert_eq!(e.bufs[0].data, after, "{query:?} from {at}");
    }
}
#[test]
fn replacing_every_match_ends() {
    replace_all(b"a\nb\n", b"^", b"# ", b"# a\n# b\n");
    replace_all(b"a\n\nb\n", b"$", b";", b"a;\n;\nb;\n");
    replace_all(b"axb\ny\n", b"x*", b"-", b"-a-b-\n-y-\n");
    // Empty text has no match, so the answer is typed.
    replace_all(b"", b"^", b"#", b"a\n");
    // A paste can put a newline into the prompt.
    replace_all(b"a\nb\n", b"\n", b"n", b"anbn\n");
}

#[test]
fn review_undo() {
    let mut b = Buffer::default();
    keys(&mut b, &Config::default(), "helloé\x1bu".as_bytes());
    assert!(b.data.is_empty());
    b.undo(true);
    assert_eq!(b.data, "helloé".as_bytes());
}

#[test]
fn review_mixed() {
    let p = env::temp_dir().join(format!("mixed-{}", std::process::id()));
    let o = Config::default();
    fs::write(&p, b"a\nb\r\n").unwrap();
    let mut b = Buffer::open(p.clone(), &o).unwrap();
    b.insert(b"X");
    b.save(&p, &o).unwrap();
    let data = fs::read(&p).unwrap();
    fs::remove_file(p).unwrap();
    assert_eq!(data, b"Xa\nb\n");
}

#[test]
fn review_conflict() {
    let p = env::temp_dir().join(format!("changed-{}", std::process::id()));
    let o = Config::default();
    fs::write(&p, b"old\n").unwrap();
    let mut b = Buffer::open(p.clone(), &o).unwrap();
    fs::write(&p, b"new\n").unwrap();
    keys(&mut b, &o, b"X\x13");
    let data = fs::read(&p).unwrap();
    fs::remove_file(p).unwrap();
    assert_eq!(data, b"new\n");
}

#[test]
fn review_exit() {
    let p = env::temp_dir().join(format!("exit-{}", std::process::id()));
    let mut b = Buffer {
        path: p.clone(),
        ..Default::default()
    };
    let closed = keys(&mut b, &Config::default(), b"X\x18y");
    if p.exists() {
        fs::remove_file(p).unwrap()
    }
    assert!(!closed);
}

#[test]
fn review_position() {
    for (arg, pos) in [("+,3", 2), ("+/second", 6)] {
        let (_, v) = config(
            &["-I".into(), arg.into(), "suite/inputs/position".into()],
            false,
            "0.0.0",
        )
        .unwrap()
        .unwrap();
        assert_eq!((v.len(), v[0].pos), (1, pos));
    }
}

#[test]
fn review_keys() {
    let mut b = Buffer {
        data: b"one two\nthree\n".to_vec(),
        ..Default::default()
    };
    // Justifying leaves the cursor after the paragraph, as the reference does.
    keys(
        &mut b,
        &Config::default(),
        b"\x0a\x10\x01\x1b[1;5CX\x11one\r",
    );
    assert_eq!(b.data, b"one Xtwo three\n");
    assert_eq!(b.pos, 0);
}

#[test]
fn replace_all_wraps_once_from_the_cursor() {
    let text = b"a cat\nb cat\nc cat\n";
    for pos in [0, 6, text.len()] {
        let mut b = Buffer {
            data: text.to_vec(),
            pos,
            ..Default::default()
        };
        keys(&mut b, &Config::default(), b"\x1ccat\rdog\rA");
        assert_eq!(b.data, b"a dog\nb dog\nc dog\n", "cursor at {pos}");
    }
    // A replacement that contains the pattern ends at the starting match.
    let mut b = Buffer {
        data: b"cat x cat".to_vec(),
        pos: 4,
        ..Default::default()
    };
    keys(&mut b, &Config::default(), b"\x1ccat\rcatcat\rA");
    assert_eq!(b.data, b"catcat x catcat");
}

#[test]
fn replace_all_replaces_a_match_that_spans_the_cursor_once() {
    // The match under the cursor begins before it, so the sweep reaches it
    // only after the wrap, and the "A" must answer it rather than be typed.
    for (text, pos, want) in [
        (&b"cat cat"[..], 1, &b"dog dog"[..]),
        (b"cat", 1, b"dog"),
        (b"cat", 2, b"dog"),
    ] {
        let mut b = Buffer {
            data: text.to_vec(),
            pos,
            ..Default::default()
        };
        keys(&mut b, &Config::default(), b"\x1ccat\rdog\rA");
        let shown = text.escape_ascii();
        assert_eq!(b.data, want, "{shown} with the cursor at {pos}");
    }
}

#[test]
fn replace_all_skips_a_wrapped_match_that_reaches_past_the_start() {
    // From offset 1, "ab" is replaced by "b", giving "ab". After the wrap,
    // that "ab" starts before the first replaced match but ends in it.
    let mut b = Buffer {
        data: b"aab".to_vec(),
        pos: 1,
        ..Default::default()
    };
    keys(&mut b, &Config::default(), b"\x1cab\rb\rA");
    assert_eq!(b.data, b"ab");
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("nano-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("copies")).unwrap();
        fs::create_dir(dir.join("work")).unwrap();
        fs::write(dir.join("work/doc"), b"old\n").unwrap();
        Self(dir)
    }
    fn lock(&self) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(self.0.join("work"), fs::Permissions::from_mode(0o555)).unwrap();
    }
    fn copies(&self) -> usize {
        fs::read_dir(self.0.join("copies")).unwrap().count()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(self.0.join("work"), fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn inode(p: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(p).unwrap().ino()
}

#[test]
fn save_writes_in_place_when_the_directory_refuses_a_temporary_file() {
    let s = Scratch::new("locked");
    let doc = s.0.join("work/doc");
    let before = inode(&doc);
    s.lock();
    let o = Config::default();
    let mut b = Buffer::open(doc.clone(), &o).unwrap();
    b.insert(b"new ");
    let method = b
        .save_by(&doc, &o, bu_sys::user_ids().1, &s.0.join("copies"))
        .unwrap();
    assert!(
        matches!(method, Saved::InPlace),
        "the test needs a non-root account"
    );
    assert_eq!(fs::read(&doc).unwrap(), b"new old\n");
    assert_eq!(inode(&doc), before);
    assert_eq!(s.copies(), 0);
    assert!(!b.dirty());
}

#[test]
fn save_writes_in_place_over_a_file_owned_by_another_user() {
    use std::os::unix::fs::MetadataExt;
    let s = Scratch::new("owner");
    let doc = s.0.join("work/doc");
    let before = inode(&doc);
    let owner = fs::metadata(&doc).unwrap().uid();
    let o = Config::default();
    let mut b = Buffer::open(doc.clone(), &o).unwrap();
    b.change(0..b.data.len(), b"x", Kind::Replacement, false);
    // The account saving is not the file's owner, so a rename would hand the
    // file to the account or fail to restore its owner.
    let method = b
        .save_by(&doc, &o, owner.wrapping_add(1).max(1), &s.0.join("copies"))
        .unwrap();
    assert!(matches!(method, Saved::InPlace));
    assert_eq!(fs::read(&doc).unwrap(), b"x\n");
    assert_eq!(inode(&doc), before);
    assert_eq!(s.copies(), 0);
}

#[test]
fn in_place_save_keeps_the_original_when_no_copy_can_be_made() {
    let s = Scratch::new("nocopy");
    let doc = s.0.join("work/doc");
    s.lock();
    let o = Config::default();
    let mut b = Buffer::open(doc.clone(), &o).unwrap();
    b.insert(b"new ");
    let missing = s.0.join("absent");
    assert!(b.save_by(&doc, &o, bu_sys::user_ids().1, &missing).is_err());
    assert_eq!(fs::read(&doc).unwrap(), b"old\n");
    assert!(b.dirty());
}

/// Open `doc` and save "new old\n" over it in place, as an account that does
/// not own it, with `overwrite` standing in for the in-place write.
fn save_in_place_with(
    s: &Scratch,
    overwrite: impl FnOnce(&mut fs::File, &[u8]) -> io::Result<()>,
) -> (Buffer, io::Result<Saved>) {
    use std::os::unix::fs::MetadataExt;
    let doc = s.0.join("work/doc");
    let owner = fs::metadata(&doc).unwrap().uid();
    let o = Config::default();
    let mut b = Buffer::open(doc.clone(), &o).unwrap();
    b.insert(b"new ");
    let euid = owner.wrapping_add(1).max(1);
    let result = b.save_with(&doc, &o, euid, &s.0.join("copies"), overwrite);
    (b, result)
}
fn only_copy(s: &Scratch) -> PathBuf {
    let copies = fs::read_dir(s.0.join("copies"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(copies.len(), 1, "{copies:?}");
    copies[0].clone()
}

#[test]
fn a_full_disk_during_an_in_place_write_keeps_and_names_the_copy() {
    let s = Scratch::new("enospc");
    let (b, result) = save_in_place_with(&s, |out, bytes| {
        out.write_all(&bytes[..3])?;
        Err(io::ErrorKind::StorageFull.into())
    });
    let e = result.err().expect("the injected failure must surface");
    let copy = only_copy(&s);
    assert_eq!(fs::read(&copy).unwrap(), b"new old\n");
    // The target was overwritten part way, so the copy is the only full text.
    assert_eq!(fs::read(s.0.join("work/doc")).unwrap(), b"new\n");
    let status = save_failure(Path::new("doc"), &e);
    assert!(
        status.ends_with(copy.as_os_str().as_bytes()),
        "{}",
        String::from_utf8_lossy(&status)
    );
    assert!(b.dirty());
}

#[test]
fn an_interrupted_in_place_write_keeps_the_copy() {
    let s = Scratch::new("interrupted");
    // What there is part way through the write, which is what a process that dies there leaves.
    let (_, result) = save_in_place_with(&s, |out, bytes| {
        out.write_all(&bytes[..3])?;
        assert_eq!(fs::read(only_copy(&s)).unwrap(), b"new old\n");
        Err(io::ErrorKind::Interrupted.into())
    });
    assert!(result.is_err());
    assert_eq!(fs::read(only_copy(&s)).unwrap(), b"new old\n");
    // A failed sync, which can report an interruption, keeps it too.
    let s = Scratch::new("sync");
    let (_, result) = save_in_place_with(&s, |out, bytes| {
        out.write_all(bytes)?;
        Err(io::ErrorKind::Interrupted.into())
    });
    let e = result.err().expect("the injected failure must surface");
    let copy = only_copy(&s);
    assert_eq!(fs::read(&copy).unwrap(), b"new old\n");
    assert!(save_failure(Path::new("doc"), &e).ends_with(copy.as_os_str().as_bytes()));
}

/// Where a panic unwinds, nothing on its way out may take the copy along.
#[cfg(panic = "unwind")]
#[test]
fn a_panic_in_an_in_place_write_keeps_the_copy() {
    let s = Scratch::new("panic");
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        save_in_place_with(&s, |out, bytes| {
            out.write_all(&bytes[..3]).unwrap();
            panic!("interrupted")
        })
    }));
    assert!(died.is_err());
    assert_eq!(fs::read(only_copy(&s)).unwrap(), b"new old\n");
}

#[test]
fn a_failed_reopen_after_the_copy_is_synced_keeps_and_names_it() {
    let s = Scratch::new("reopen");
    // The target is gone by the time it is opened for the in-place write.
    let gone = s.0.join("work/gone");
    let result = buffer::write_in_place(&gone, b"new old\n", &s.0.join("copies"), |_, _| {
        panic!("nothing may be written without an open target")
    });
    let e = result.expect_err("the failed open must surface");
    assert_eq!(e.kind(), io::ErrorKind::NotFound);
    let copy = only_copy(&s);
    assert_eq!(fs::read(&copy).unwrap(), b"new old\n");
    assert!(save_failure(Path::new("doc"), &e).ends_with(copy.as_os_str().as_bytes()));
}

#[test]
fn the_copy_goes_only_after_the_in_place_write_is_synced() {
    let s = Scratch::new("synced");
    let copies = s.0.join("copies");
    let (b, result) = save_in_place_with(&s, |out, bytes| {
        buffer::overwrite(out, bytes)?;
        // The write is complete and synced, and the copy is still there.
        let left = fs::read_dir(&copies).unwrap().count();
        assert_eq!(left, 1);
        Ok(())
    });
    assert!(matches!(result, Ok(Saved::InPlace)));
    assert_eq!(fs::read(s.0.join("work/doc")).unwrap(), b"new old\n");
    assert_eq!(s.copies(), 0);
    assert!(!b.dirty());
}

#[test]
fn save_keeps_hard_links_together() {
    let s = Scratch::new("links");
    let doc = s.0.join("work/doc");
    let other = s.0.join("work/other");
    fs::hard_link(&doc, &other).unwrap();
    let o = Config::default();
    let mut b = Buffer::open(doc.clone(), &o).unwrap();
    b.insert(b"new ");
    let method = b
        .save_by(&doc, &o, bu_sys::user_ids().1, &s.0.join("copies"))
        .unwrap();
    assert!(matches!(method, Saved::InPlace));
    assert_eq!(fs::read(&other).unwrap(), b"new old\n");
    assert_eq!(s.copies(), 0);
}

fn typed(rc: &[&str], text: &str) -> Editor {
    let mut o = Config {
        tab: 8,
        fill: -8,
        ..Config::default()
    };
    for line in rc {
        let (command, rest) = line.split_once(' ').unwrap();
        o.keys.change(command == "bind", rest.as_bytes()).unwrap();
    }
    let b = Buffer {
        data: text.into(),
        ..Buffer::default()
    };
    Editor::new(o, vec![b])
}
fn lines(e: &Editor, cols: usize) -> String {
    let rows = menus::help_rows(e.menu(), &e.o, cols);
    let text = rows.map(|r| {
        String::from_utf8(r.render())
            .unwrap()
            .replace("\x1b[7m", "")
    });
    text.join("/").replace("\x1b[m", "")
}
/// Every key of the help lines is the first one of a function of its menu, with and without -/, so
/// that the lines follow a nanorc file.
#[test]
fn the_help_lines_name_keys_of_functions() {
    use menus::Menu::*;
    let mut o = Config::default();
    for modern in [false, true] {
        o.modern = modern;
        for menu in [
            Main { several: false },
            Search,
            SearchToReplace,
            ReplaceWith,
            Write,
            Insert,
            Execute,
            GoTo,
            Viewer,
            Browser,
            GoToDirectory,
            FindFile,
        ] {
            for (key, label) in menus::hints(menu, &o) {
                let mut keys = keymap::Keymap::default();
                assert_eq!(keys.now(menu.bit(), key, modern).as_deref(), Some(key));
                // The arrows and their like cannot be bound.
                if keys.change(false, format!("{key} all").as_bytes()).is_ok() {
                    let now = keys.now(menu.bit(), key, modern);
                    assert_ne!(now.as_deref(), Some(key), "{label}, {menu:?}, {modern}");
                }
            }
        }
    }
}
#[test]
fn a_bound_key_does_the_function_of_its_menu() {
    let mut e = typed(
        &[
            "bind ^A cut main",
            "bind F5 \"{end}!{{}\" main",
            "bind M-Q casesens search",
            "unbind ^K main",
        ],
        "one\ntwo\n",
    );
    e.key(Key::Function(5));
    assert_eq!(e.bufs[0].data, b"one!{\ntwo\n");
    e.key(Key::Byte(1));
    e.key(Key::Byte(11));
    assert_eq!(e.bufs[0].data, b"two\n");
    assert_eq!(e.status.as_ref().unwrap().text, b"Unbound key: ^K");
    assert!(lines(&e, 80).contains("^A Cut"));
    e.key(Key::Byte(23));
    e.key(Key::Escape);
    e.key(Key::Byte(b'q'));
    assert!(e.case);
    assert!(lines(&e, 80).contains("M-Q Case Sens"));
}
#[test]
fn no_file_takes_away_the_last_way_out() {
    let mut keys = keymap::Keymap::default();
    for line in ["^X all", "^C search"] {
        keys.change(false, line.as_bytes()).unwrap();
    }
    assert_eq!(keys.locked_in(false), None);
    keys.change(false, b"F2 main").unwrap();
    assert!(keys.locked_in(false).unwrap().contains("'Exit'"));
    keys.change(true, b"^Q exit main").unwrap();
    assert_eq!(keys.locked_in(false), None);
    keys.change(true, b"^C exit all").unwrap();
    assert!(keys.locked_in(false).unwrap().contains("'Cancel'"));
    // A text that names itself ends.
    let mut e = typed(&["bind ^A \"x\x01\" main"], "");
    e.key(Key::Byte(1));
    assert!(e.bufs[0].data.starts_with(b"xx"));
}
#[test]
fn a_bound_key_cancels_a_yes_or_no_question() {
    let mut e = typed(&["bind M-N cancel yesno"], "one\n");
    for key in [Key::Byte(b'x'), Key::Byte(24), Key::Escape] {
        assert!(e.key(key) == Outcome::Key);
    }
    assert!(e.key(Key::Byte(b'n')) == Outcome::Key);
    assert_eq!(e.status.as_ref().unwrap().text, b"Cancelled");
    assert_eq!(e.bufs[0].data, b"xone\n");
}
