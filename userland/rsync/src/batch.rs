//! Batches: a file with all that a sender says as data, which --read-batch takes in the place of a sender, and the
//! script beside it that does so.
use crate::{
    begin, far,
    link::{In, Record},
    options::Options,
    say::{Quit, Say, Shown},
    source::absolute,
    trust::{self, Want},
};
use bu_rsync::{
    plan::{batch as bit, can, Agreed, Squeeze},
    wire::{Source, Writer},
};
use std::{fs::File, io, os::fd::AsFd, os::unix::fs::FileTypeExt};

/// The options that the first number of a batch tells of, in the order in which -v tells of them.
fn options(o: &Options) -> [(u32, &'static str, bool); 15] {
    [
        (bit::RECURSIVE, "recurse (-r)", o.recursive),
        (bit::OWNER, "owner (-o)", o.owner),
        (bit::GROUP, "group (-g)", o.group),
        (bit::LINKS, "links (-l)", o.links),
        (bit::DEVICES, "devices (-D)", o.devices),
        (bit::HARD_LINKS, "hard-links (-H)", o.hard_links),
        (bit::CHECKSUM, "checksum (-c)", o.checksum),
        (bit::DIRS, "dirs (-d)", o.takes_folders()),
        (bit::COMPRESS, "compress (-z)", o.compress > 0),
        (bit::ICONV, "iconv", o.iconv.is_some()),
        (bit::ACLS, "acls (-A)", o.acls),
        (bit::XATTRS, "xattrs (-X)", o.xattrs > 0),
        (bit::INPLACE, "inplace", o.inplace),
        (bit::APPEND, "append", o.append == 1),
        (bit::VERIFY, "append-verify", o.append > 1),
    ]
}

/// The file NAME and what went wrong with it.
fn no_file(name: &[u8], e: &io::Error) -> String {
    let (reason, number) = (bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
    format!("rsync: [Receiver] Batch file \"{}\" open error: {reason} ({number})", Shown(&full(name)))
}
fn full(name: &[u8]) -> Vec<u8> {
    if name.is_empty() { [&absolute(b"")[..], b"/"].concat() } else { absolute(name) }
}

/// A batch and its script, both still empty: what they begin with depends on the protocol.
pub struct Empty<'a> {
    record: Record,
    script: File,
    beside: Vec<u8>,
    dest: &'a [u8],
}
fn failed(code: u8, place: &'static str, name: &[u8], e: &io::Error) -> Quit {
    Quit::saying(code, place, no_file(name, e)).of("Receiver")
}
/// Make the batch that the user asked for and its script, which reads it into DEST.
pub fn create<'a>(o: &Options, dest: &'a [u8]) -> Result<Option<Empty<'a>>, Quit> {
    let Some(name) = &o.write_batch else { return Ok(None) };
    // What no other side can change is refused before one is asked.
    script(o, dest, o.protocol.unwrap_or(begin::NEWEST))?;
    if name.is_empty() {
        return Err(failed(11, "batch.c(271)", name, &io::Error::from_raw_os_error(22)));
    }
    let beside = [name, &b".sh"[..]].concat();
    let (script, new) = trust::fresh(&beside, 0o700).map_err(|e| failed(3, "batch.c(257)", &beside, &e))?;
    let mut fresh = Vec::from_iter(new);
    let (file, new) = trust::fresh(name, 0o600).map_err(|e| failed(11, "batch.c(271)", name, &e))?;
    fresh.extend(new);
    if o.copy_as.is_some() {
        // The user that makes the copy may not be able to do this later.
        fresh.drain(..).try_for_each(trust::Fresh::settle).map_err(|e| failed(11, "batch.c(271)", name, &e))?;
    }
    Ok(Some(Empty { record: Record::new(file, fresh), script, beside, dest }))
}
/// The words of this run, with another option for the batch, and without the sources and the rules, which come behind.
fn script(o: &Options, dest: &[u8], protocol: i32) -> Result<Vec<u8>, Quit> {
    fn quoted(text: &mut Vec<u8>, word: &[u8]) {
        text.push(b'\'');
        word.iter().for_each(|b| if *b == b'\'' { text.extend_from_slice(b"'\\''") } else { text.push(*b) });
        text.push(b'\'');
    }
    // A reader that knows only the old protocols has no other option for the rules, and would take a newer one for the name
    // of a file.
    let old = protocol < 29;
    let rules = match old {
        false => o.rules.written(),
        true => o.rules.written_before_29(o.delete_excluded).map_err(|rule| {
            let text = format!("cannot write the filter rule \"{}\" to a batch replay script of protocol {protocol}", Shown(&rule));
            Quit::usage(text, "batch.c(229)")
        })?,
    };
    let mut text = Vec::new();
    for (n, (name, words)) in o.words.iter().enumerate() {
        match *name {
            "files-from" | "filter" | "exclude" | "include" | "exclude-from" | "include-from" => continue,
            "write-batch" | "only-write-batch" => {
                text.extend_from_slice(b" --read-batch");
                text.push(if words.len() > 1 { b' ' } else { b'=' });
                let first = &words[0];
                let value = first.iter().position(|b| *b == b'=').map_or(&b""[..], |at| &first[at + 1..]);
                quoted(&mut text, words.get(1).map_or(value, |word| word));
                continue;
            }
            _ => {}
        }
        for word in words {
            text.extend_from_slice(if text.is_empty() { b"" } else { b" " });
            let name = word.iter().position(|b| *b == b'=').filter(|_| word.starts_with(b"--") && std::ptr::eq(word, &words[0]));
            let (name, value) = word.split_at(name.map_or(0, |at| at + 1));
            text.extend_from_slice(name);
            quoted(&mut text, value);
        }
        if n == 0 && !rules.is_empty() {
            text.extend_from_slice(if old { b" --exclude-from='-'" } else { b" --filter='._-'" });
        }
    }
    text.extend_from_slice(b" ${1:-");
    quoted(&mut text, dest);
    text.push(b'}');
    if !rules.is_empty() {
        text.extend_from_slice(b" <<'#E#'\n");
        for rule in &rules {
            if rule.contains(&b'\n') {
                let text = "cannot write a filter rule containing a newline to the batch replay script";
                return Err(Quit::usage(text, "batch.c(229)"));
            }
            text.extend_from_slice(rule);
            text.push(if o.from0 { 0 } else { b'\n' });
        }
        text.extend_from_slice(if o.from0 { b";\n#E#" } else { b"#E#" });
    }
    text.push(b'\n');
    Ok(text)
}
impl Empty<'_> {
    /// Write the script, and what a batch begins with. The data of the sender follow it. The rules of O are still those of
    /// the user.
    pub fn start(self, o: &Options, a: &Agreed) -> Result<Record, Quit> {
        let text = script(o, self.dest, a.protocol)?;
        io::Write::write_all(&mut &self.script, &text).map_err(|e| failed(3, "batch.c(257)", &self.beside, &e))?;
        let mut record = self.record;
        record.put(&head(o, a));
        Ok(record)
    }
}
fn head(o: &Options, a: &Agreed) -> Vec<u8> {
    let has = options(o).into_iter().filter(|(bit, _, yes)| if *bit == bit::COMPRESS { a.squeeze != Squeeze::None } else { *yes });
    let mut w = Writer(Vec::new());
    w.int(has.map(|(bit, ..)| bit).sum::<u32>().cast_signed());
    w.int(a.protocol);
    if a.protocol >= 30 {
        w.varint(a.can.cast_signed());
    }
    w.int(a.seed);
    w.0
}

/// Open the batch that takes the place of a sender.
pub fn find(name: &[u8]) -> Result<File, Quit> {
    if name == b"-" {
        return io::stdin().as_fd().try_clone_to_owned().map(File::from).map_err(|_| Quit::new(11, "batch.c(271)"));
    }
    let file = if name.is_empty() { Err(io::Error::from_raw_os_error(22)) } else { trust::open(name, Want::File) };
    let file = file.map_err(|e| Quit::saying(11, "batch.c(271)", no_file(name, &e)))?;
    if !file.metadata().is_ok_and(|look| look.is_file() || look.file_type().is_fifo()) {
        let text = format!("Batch file \"{}\" is neither a regular file nor a FIFO", Shown(&full(name)));
        return Err(Quit::saying(11, "batch.c(281)", text));
    }
    Ok(file)
}
/// Read what a batch begins with, and take the options that it tells of.
pub fn agree(o: &mut Options, say: &Say, from: &mut In) -> Result<Agreed, Quit> {
    let bits = from.get(|r| r.int())?.cast_unsigned();
    let protocol = from.get(|r| r.int())?;
    let newest = o.protocol.unwrap_or(begin::NEWEST);
    if protocol > newest {
        let text = format!("The protocol version in the batch file is too new ({protocol} > {newest}).");
        return Err(Quit::saying(2, "compat.c(614)", text));
    }
    begin::check_version(protocol, protocol)?;
    let flags = if protocol >= 30 { from.get(|r| r.varint())?.cast_unsigned() } else { 0 };
    let seed = from.get(|r| r.int())?;
    let parts = flags & can::PARTS != 0;
    let wrong = |text: &str, place| Err(Quit::usage(text, place));
    let alone = o.dirs == Some(true) && !o.recursive;
    let fits = !parts || far::wants_parts(o, true);
    for (bit, name, own) in options(o) {
        let has = bits & bit != 0;
        // The first nine bits are all that a file of 29 and below tells of.
        if protocol < 30 && bit >= bit::ICONV {
            continue;
        }
        // -r and -d are more than what the bit asks for, and are told of even so.
        let told = bit == bit::RECURSIVE && o.recursive_alone || bit == bit::DIRS && alone;
        if has == own && !(has && told) {
            continue;
        }
        match bit {
            bit::RECURSIVE => o.recursive = has,
            bit::OWNER => o.owner = has,
            bit::GROUP => o.group = has,
            bit::LINKS => o.links = has,
            bit::DEVICES => o.devices = has,
            bit::HARD_LINKS => o.hard_links = has,
            bit::CHECKSUM => o.checksum = has,
            bit::DIRS => o.dirs = Some(has),
            bit::COMPRESS if has => o.compress = 1,
            bit::COMPRESS => (o.compress, o.compress_choice) = (0, None),
            bit::ICONV if has => return wrong("Please specify the --iconv option to use this batch file.", "batch.c(141)"),
            bit::ICONV => return wrong("Do not specify the --iconv option to use this batch file.", "batch.c(141)"),
            bit::ACLS => o.acls = has,
            bit::XATTRS => o.xattrs = has.into(),
            bit::INPLACE => o.inplace = has,
            _ if has => o.append = if bit == bit::VERIFY { 2 } else { 1 },
            _ => o.append = 0,
        }
        if o.verbose > 0 {
            say.line(format_args!("{} the --{name} option to match the batchfile.", if has { "Setting" } else { "Clearing" }));
        }
    }
    if !fits {
        return wrong("Incompatible options specified for inc-recursive batch file.", "compat.c(785)");
    }
    begin::check(o)?;
    // The blocks of old files are what the batch is made of.
    o.whole = Some(false);
    let mut a = begin::plain(o, protocol, true);
    (a.can, a.seed) = (flags, seed);
    begin::choose(o, &mut a);
    Ok(a)
}
