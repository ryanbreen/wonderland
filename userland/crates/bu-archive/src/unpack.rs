use super::*;
use extract::{clean, policy, Root};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};

struct Body<'a, R> {
    inner: io::Take<&'a mut R>,
    check: Option<u32>,
}
impl<R: BufRead> BufRead for Body<'_, R> {
    fn fill_buf(&mut self) -> Result<&[u8]> {
        self.inner.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        if let Some(sum) = &mut self.check {
            // These bytes are there, so this reads nothing.
            if let Ok(bytes) = self.inner.fill_buf() {
                *sum = cpio::add(*sum, &bytes[..n]);
            }
        }
        self.inner.consume(n)
    }
}
impl<R: Read> Read for Body<'_, R> {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        let n = self.inner.read(b)?;
        if let Some(sum) = &mut self.check {
            *sum = cpio::add(*sum, &b[..n])
        }
        Ok(n)
    }
}
#[derive(Default)]
struct Group {
    aliases: Vec<Vec<u8>>,
    /// How many names came before the data.
    seen: u64,
    source: Option<Vec<u8>>,
    empty: Option<Entry>,
}
/// Notes whether any of a member's data has been taken.
struct Untouched<'a> {
    inner: &'a mut dyn BufRead,
    whole: bool,
}
impl BufRead for Untouched<'_> {
    fn fill_buf(&mut self) -> Result<&[u8]> {
        self.inner.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        self.whole &= n == 0;
        self.inner.consume(n)
    }
}
impl Read for Untouched<'_> {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        self.whole = false;
        self.inner.read(b)
    }
}
/// Extract one name of a file with several. Names wait until the data comes, which
/// the first name that can be created takes. The others become links to it.
fn link_group(
    root: &mut Root,
    o: &Options,
    e: &mut Entry,
    group: &mut Group,
    r: &mut dyn BufRead,
) -> Result<()> {
    let mut r = Untouched {
        inner: r,
        whole: true,
    };
    if let Some(source) = &group.source {
        e.hard = true;
        e.link = source.clone();
        if o.verbose {
            cpio::pass::linked(&root.said(source), &root.said(&e.name));
        }
        return root.add(o, e, &mut r);
    }
    group.seen += 1;
    if e.stored == 0 && group.seen < e.nlink {
        root.skipped = root.stays(o, e)?;
        if root.skipped {
            return Ok(());
        }
        group.aliases.push(std::mem::take(&mut e.name));
        group.empty = Some(Entry {
            mode: e.mode,
            uid: e.uid,
            gid: e.gid,
            mtime: e.mtime,
            ..Entry::default()
        });
        return Ok(());
    }
    group.empty = None;
    let mut failure = None;
    let mut skipped = false;
    let mut linked = Vec::new();
    let mut names = vec![std::mem::take(&mut e.name)];
    names.append(&mut group.aliases);
    for (n, name) in names.into_iter().enumerate() {
        e.name = name;
        let result = root.add(o, e, &mut r);
        if n == 0 {
            skipped = root.skipped || result.is_err();
        }
        match result {
            // Part of the data is gone, so no other name can have all of it.
            Err(err) if group.source.is_none() && !r.whole => return Err(err),
            Err(err) => drop(failure.get_or_insert(err)),
            Ok(()) if root.skipped => {}
            Ok(()) if group.source.is_some() => linked.push(e.name.clone()),
            Ok(()) => {
                group.source = Some(e.name.clone());
                e.hard = true;
                e.link = e.name.clone();
            }
        }
    }
    root.skipped = skipped;
    // The reference makes these links from the last name to the first.
    if let Some(source) = group.source.as_ref().filter(|_| o.verbose && !skipped) {
        for name in linked.iter().rev() {
            cpio::pass::linked(&root.said(source), &root.said(name));
        }
    }
    failure.map_or(Ok(()), Err)
}
/// The most memory for what a run has to remember, enough for tens of millions of files.
pub(super) const METADATA_LIMIT: usize = u32::MAX as usize;
fn charge(e: &Entry) -> usize {
    // A plain member retains only a name in the ordered set. Include
    // node slack and allocation overhead. Deferred groups also keep
    // attributes, a source name, and zero-sized aliases.
    if e.kind() == FILE && e.nlink <= 1 {
        96 + e.name.len()
    } else {
        768 + 2 * e.name.len() + e.link.len()
    }
}

#[test]
fn a_backup_of_many_files_fits() {
    let mut file = Entry {
        mode: FILE,
        name: b"f00000".to_vec(),
        ..Entry::default()
    };
    file.name.resize(100, b'a');
    assert!(20_000_000 * charge(&file) <= METADATA_LIMIT);
}

/// A directory that receives members, and the top directory still to be made in it.
struct Place<'a> {
    dir: &'a Path,
    root: Root,
    top: Option<&'a [u8]>,
}

pub fn run<R: Read>(o: &Options, r: &mut Input<BufReader<R>>, file: Option<&File>) -> Result<()> {
    // Names after a -C are unpacked in its directory, so each such directory is a root.
    let mut roots = Vec::<Place>::new();
    if o.op == b'x' && !o.verify && !o.extraction.streaming() {
        let mut dirs: Vec<&Path> = o.files.iter().map(|f| f.base.as_path()).collect();
        if !o.tar || dirs.is_empty() {
            dirs = vec![&o.dir];
        }
        for dir in dirs {
            if roots.iter().all(|place| place.dir != dir) {
                roots.push(Place {
                    dir,
                    root: Root::new(dir, o)?,
                    top: o.extraction.top.as_deref(),
                });
            }
        }
    }
    let mut failure = None;
    let stream = members(o, r, file, &mut roots, &mut failure);
    // Finalize completed members even if the next header or body was short.
    let mut finish = Ok(());
    for mut place in roots {
        if stream.is_ok() && failure.is_none() {
            finish = finish.and(place.root.finish_inventories(o));
        }
        finish = finish.and(place.root.finish());
    }
    if stream.is_ok() && finish.is_ok() && !o.tar {
        // The blocks count up to there, or to the end of a shorter archive.
        let ahead = r.reach.saturating_sub(r.pos);
        io::copy(&mut r.by_ref().take(ahead), &mut io::sink())?;
        o.blocks(r.pos)
    }
    // An archive that ends early is the last thing said, after the members' own errors.
    match failure {
        Some(failure) if stream.is_ok() || !told(&failure) => Err(failure),
        _ => stream.and(finish),
    }
}

pub(super) fn skip_payload(
    o: &Options,
    r: &mut Input<BufReader<impl Read>>,
    file: Option<&File>,
    stored: u64,
) -> Result<()> {
    // Only complete payload records qualify. Padding a short member
    // to a block does not make it seekable (seek and seek-long captures).
    let size = stored + pad(stored, 512);
    // The descriptor is ahead of the parser by the unread buffer.
    // Seek only over complete records known to exist. A short archive
    // must still fail the exact read.
    let buffered = r.inner.buffer().len();
    let record = o.blocking.size as u64;
    let jump = stored.saturating_sub(buffered as u64) / record * record;
    // It takes no longer to read a short member along with what follows it.
    let least = if o.reads_ahead() { 1 << 15 } else { 1 };
    let Some(mut file) = file.filter(|_| o.seek != Some(false) && jump >= least) else {
        return leap(r, size);
    };
    let meta = file.metadata()?;
    if !meta.is_file() || size > meta.len().saturating_sub(r.pos) {
        return leap(r, size);
    }
    file.seek(SeekFrom::Current(jump as i64))?;
    r.inner.consume(buffered);
    o.progress.run.set(0);
    r.pos += buffered as u64 + jump;
    let skipped = &o.progress.skipped;
    skipped.set(skipped.get() + jump);
    leap(r, size - buffered as u64 - jump)
}

pub(super) fn destination(o: &Options, name: &[u8]) -> Result<Vec<u8>> {
    if o.absolute {
        extract::rooted(name, o.strip)
    } else {
        clean(name, o.strip, o.absolute)
    }
}

/// Give a member of cpio the numbers that the names of its owners have here. Only the tar
/// formats have such names. `fail` hears why there is no answer, once for each name.
fn own(o: &Options, [users, groups]: &[extract::Accounts; 2], e: &mut Entry, mut fail: impl FnMut(io::Error)) {
    if o.numeric {
        return;
    }
    for (accounts, table, name, id, given) in [
        (users, Table::Users, &e.user, &mut e.uid, o.uid),
        (groups, Table::Groups, &e.group, &mut e.gid, o.gid),
    ] {
        if given.is_some() {
            continue;
        }
        *id = match accounts.resolve(table, name, *id) {
            Err(why) => {
                fail(why);
                extract::NOBODY
            }
            Ok(found) => found,
        }
    }
}

fn members<R: Read>(
    o: &Options,
    r: &mut Input<BufReader<R>>,
    file: Option<&File>,
    roots: &mut [Place],
    failure: &mut Option<io::Error>,
) -> Result<()> {
    let mut fmt = o.format;
    let mut global = tar::Pax::default();
    let mut links = BTreeMap::<Identity, Group>::new();
    // Charge retained names, link targets, and ordered-map overhead per
    // member. This bounds deferred metadata even on streams of tiny files.
    let mut budget = METADATA_LIMIT;
    let mut requests = selection::Requests::new(o);
    let accounts = [(); 2].map(|()| extract::Accounts::default());
    let is_root = bu_sys::user_ids().1 == 0;
    while !requests.complete() {
        let next = if o.tar {
            tar::next(r, &mut global, failure, o)?
        } else {
            cpio::next(o, r, &mut fmt)?
        };
        if std::mem::take(&mut r.damaged) {
            failure.get_or_insert_with(|| io::Error::other(super::Reported));
        }
        let Some(mut e) = next else { break };
        e.validate()?;
        let mut place = 0;
        let selected = if o.tar {
            let base = requests.select(&e)?;
            place = roots
                .iter()
                .position(|place| Some(place.dir) == base)
                .unwrap_or(0);
            base.is_some()
        } else {
            o.files.is_empty()
                || o.files
                    .iter()
                    .any(|p| bu_walk::matches_bytes(p.name(), &e.name, false))
                    != o.cpio.nonmatching
        };
        if o.op == b't' && selected {
            if !o.tar {
                // Without an answer, the list has the number.
                let ids = (e.uid, e.gid);
                own(o, &accounts, &mut e, |_| {});
                for (id, recorded) in [(&mut e.uid, ids.0), (&mut e.gid, ids.1)] {
                    if *id == extract::NOBODY {
                        *id = recorded;
                    }
                }
                // cpio lists every member of a tar archive as a file.
                e.letter = None;
                if o.cpio.relative {
                    let root = o.unrooted(&e.name, false)?;
                    e.name.drain(..root);
                }
            }
            o.preview(&mut e)?;
            if o.incremental && o.display.detailed {
                if let Some(data) = &e.dumpdir {
                    tar::dumpdir::list(data, o)?;
                }
            }
        }
        if o.tar && (o.op == b't' || !selected) {
            skip_payload(o, r, file, e.stored)?;
            continue;
        }
        let mut body = Body {
            inner: r.take(e.stored),
            check: e.check.map(|_| 0),
        };
        // In newc the data may be carried by an unselected final alias.
        // Only publish a previously selected name in that case.
        let shared = !o.tar && e.stored != 0 && e.nlink > 1;
        let pending = if !selected && shared {
            links.get_mut(&e.id).and_then(|group| group.aliases.pop())
        } else {
            None
        };
        let checked = e.check.map(|sum| (sum, e.name.clone()));
        if o.op == b'x' && o.verify && !o.tar && selected && e.kind() != SYM {
            cpio::pass::done(o, &e, &e.name)?;
        }
        if o.op == b'x' && !o.verify && (selected || pending.is_some()) {
            let label = pending.as_ref().unwrap_or(&e.name).clone();
            let mut full = false;
            let result = (|| -> Result<()> {
                let original =
                    (o.tar && o.verbose && !o.display.transformed).then(|| e.name.clone());
                if e.dumpdir.is_some() {
                    e.given.clone_from(&e.name);
                }
                let mut root_dir = false;
                let directory = e.kind() == DIR;
                let mut given = Vec::new();
                let mut place_of = |name| -> Result<Option<Vec<u8>>> {
                    let Some(name) = o.renamed(o.rewrite(name, 0)?)? else {
                        return Ok(None);
                    };
                    let mut name = name;
                    // Nearly every name of tar stays as it is, apart from the slash at the end.
                    let whole = o.tar && o.strip == 0 && !o.absolute;
                    let fits = !name.is_empty() && name.len() <= NAME_LIMIT && !name.contains(&0);
                    if whole && fits && extract::is_straight(&name) {
                        name.truncate(selection::trim_dir(&name).len());
                        return Ok(Some(name));
                    }
                    let mut climbs = name.split(|&c| c == b'/').any(|p| p == b"..");
                    if climbs && !o.tar && o.cpio.relative {
                        name.drain(..o.unrooted(&name, false)?);
                        climbs = false;
                    }
                    if o.tar || name.starts_with(b"/") && !climbs {
                        o.unrooted(&name, false)?;
                    }
                    if o.tar && climbs && !o.absolute {
                        let reason = "Member name contains '..'";
                        return Err(extract::refused(true, &name, reason));
                    }
                    if !o.tar {
                        given = selection::trim_dir(&name).to_vec();
                        if o.cpio.relative {
                            let root = given.iter().take_while(|&&c| c == b'/').count();
                            given.drain(..root);
                        }
                    }
                    // A name that --strip-components empties is no member, but with
                    // --one-top-level it still stands for that directory.
                    let own = if o.strip == 0 {
                        name.contains(&b'.')
                    } else {
                        o.extraction.top.is_some()
                    };
                    let spelled = name;
                    let mut name = destination(o, &spelled)?;
                    // Messages keep the dot that most archives of a directory start with.
                    let dotted = spelled.strip_prefix(b"./").map(selection::trim_dir);
                    if o.tar && !name.is_empty() && dotted == Some(&name) {
                        given = [b"./", &name[..]].concat();
                    }
                    root_dir = o.tar && directory && own && name.is_empty();
                    // cpio cannot make a file here, and then says so like for any name.
                    if name.is_empty() && !o.tar && !directory {
                        name.push(b'.');
                    }
                    // --strip-components leaves members out, and --transform does not.
                    if o.tar && !directory && name.is_empty() && o.strip == 0 && !own {
                        let reason = "the changed name is empty; not extracted";
                        return Err(extract::refused(true, &label, reason));
                    }
                    Ok(Some(name))
                };
                // A name that waited for the data was shown when it came.
                let mut named = pending.is_some();
                e.name = match pending {
                    Some(alias) => alias,
                    None => match place_of(std::mem::take(&mut e.name)) {
                        Ok(Some(name)) => name,
                        // The names accepted before this one still need its data.
                        other => {
                            let group = links.get_mut(&e.id).filter(|_| shared);
                            let alias = group.and_then(|group| group.aliases.pop());
                            named = alias.is_some();
                            match (other, alias) {
                                (Err(err), Some(alias)) => {
                                    failure.get_or_insert(err);
                                    alias
                                }
                                (_, Some(alias)) => alias,
                                (other, None) => return other.map(drop),
                            }
                        }
                    },
                };
                if e.hard {
                    let link = o.rewrite(std::mem::take(&mut e.link), 2)?;
                    let cut = if o.tar { o.unrooted(&link, true)? } else { 0 };
                    e.link = destination(o, &link[cut..])?;
                } else if e.kind() == SYM {
                    e.link = o.rewrite(std::mem::take(&mut e.link), 1)?
                }
                let mut place = roots.get_mut(place);
                let mut pending_top = place.as_ref().and_then(|place| place.top);
                if let Some(Place {
                    root: dest, top, ..
                }) = place.as_mut()
                {
                    // An exact non-directory match is the leaf itself. Only
                    // a directory or a child needs the top directory opened.
                    if let Some(name) = pending_top {
                        if root_dir || !e.name.is_empty() && (e.name != name || e.kind() == DIR) {
                            dest.enter_top(name)?;
                            pending_top = None;
                            *top = None;
                        }
                    }
                    if !e.name.is_empty() && pending_top.is_none() {
                        o.extraction.relative(&mut e.name);
                        if e.name.is_empty() {
                            if e.kind() != DIR {
                                return Err(bad("member would replace extraction directory"));
                            }
                            e.name.push(b'.');
                        } else if o.extraction.keep_link && !o.absolute {
                            let is_dir = e.kind() == DIR;
                            dest.resolve_links(&mut e.name, is_dir)?;
                        }
                    }
                    if e.hard && !e.link.is_empty() {
                        o.extraction.relative(&mut e.link);
                        if o.extraction.keep_link && !o.absolute {
                            dest.resolve_links(&mut e.link, false)?;
                        }
                    }
                }
                if root_dir && e.name.is_empty() {
                    e.name.push(b'.');
                }
                if o.incremental && e.name.is_empty() && e.dumpdir.is_some() {
                    if let Some(place) = place.as_mut() {
                        // Where a later backup is unpacked alone, nothing is there to be moved.
                        return place.root.restore(o, &e).or_else(|err| match err.kind() {
                            io::ErrorKind::NotFound => Ok(()),
                            _ => Err(err),
                        });
                    }
                }
                if !o.tar && e.name.is_empty() {
                    // The destination is there, and keeps its attributes.
                    cpio::pass::done(o, &e, b".")?;
                }
                if !e.name.is_empty() && o.confirm("extract", &e.name)? {
                    if o.verbose && o.tar {
                        let shown = original.unwrap_or_else(|| match &o.extraction.top {
                            Some(top) if e.name == b"." => top.clone(),
                            Some(top) => [top, b"/".as_slice(), &e.name].concat(),
                            None => e.name.clone(),
                        });
                        display::listing(o, &e, e.header_block + 1, &shown)?;
                    }
                    if e.letter == Some(b'M') {
                        let reason = "Cannot extract -- file is continued from another volume";
                        return Err(extract::refused(o.tar, &e.name, reason));
                    }
                    if !o.tar && e.letter == Some(b'V') {
                        return Ok(());
                    }
                    if let Some(letter) = e.letter {
                        policy::cast(o, &e.name, letter)?;
                    }
                    let shown = if o.tar || named { e.name.clone() } else { given.clone() };
                    // A file gets its owner only from root, or needs it for its set-ID bits.
                    let owned = is_root && !o.no_owner || e.mode & 0o6000 != 0;
                    if !o.tar && owned && place.is_some() {
                        // One without an answer keeps the owner that it gets.
                        own(o, &accounts, &mut e, |why| {
                            let why = why.to_string();
                            let told = report(&[b"cpio: ", &reporting::named(&shown), b": ", why.as_bytes(), b"\n"]);
                            failure.get_or_insert(told);
                        });
                    }
                    let mut swapped;
                    let mut body: &mut dyn BufRead = if o.tar || !o.cpio.swap_words && !o.cpio.swap_bytes {
                        &mut body
                    } else {
                        swapped = BufReader::new(o.swapped(&e, &mut body));
                        &mut swapped
                    };
                    let Some(Place { root: dest, .. }) = place else {
                        o.extraction.stream(o, &e, &mut body)?;
                        return if o.tar {
                            Ok(())
                        } else {
                            cpio::pass::done(o, &e, &shown)
                        };
                    };
                    if e.hard && e.link.is_empty() {
                        // What has the data is left out, as its name is empty.
                        let link = reporting::in_marks(&e.link);
                        let link = String::from_utf8_lossy(&link);
                        let reason = format!("Cannot hard link to {link}: No such file or directory");
                        return Err(extract::refused(o.tar, &e.name, &reason));
                    }
                    // A message about a file comes at once, and one about a directory or a
                    // link can come at the end.
                    let dotted = o.tar && given.strip_prefix(b"./") == Some(&e.name);
                    let stays = e.kind() != FILE;
                    let spelled = match dotted {
                        true if stays => given.len(),
                        false if shown != e.name => shown.len(),
                        _ => 0,
                    };
                    let Some(left) = budget.checked_sub(charge(&e) + spelled) else {
                        full = true;
                        return Err(bad("extraction metadata limit exceeded"));
                    };
                    budget = left;
                    if o.tar {
                        // A previous directory's failure must not reject this member.
                        dest.restore_before(&e.name, failure);
                        if dotted {
                            dest.show(&e.name, given);
                        }
                        let added = dest.add(o, &e, &mut body);
                        if dotted && !stays {
                            dest.forget(&e.name);
                        }
                        return added;
                    }
                    if !named {
                        dest.show(&e.name, shown.clone());
                    }
                    let added = if e.nlink > 1 && e.kind() == FILE {
                        let group = links.entry(e.id).or_default();
                        link_group(dest, o, &mut e, group, body)
                    } else {
                        let linked = e.hard && o.verbose;
                        dest.add(o, &e, &mut body).inspect(|()| {
                            if linked && !dest.skipped {
                                cpio::pass::linked(&dest.said(&e.link), &dest.said(&e.name));
                            }
                        })
                    };
                    // The name follows the reason why a member was not made, too.
                    if !named && added.as_ref().err().is_none_or(self::told) {
                        cpio::pass::done(o, &e, &shown)?;
                    }
                    added?
                }
                Ok(())
            })();
            // POSIX pax, Consequences of Errors. Drain rejected members
            // and complete the remaining directory and link work.
            match result {
                Err(err) if full || fatal(&err) => return Err(err),
                // The archive is short, which the rest of this body shows.
                Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {}
                Err(err) => {
                    let err = if told(&err) {
                        err
                    } else {
                        extract::refused(o.tar, &label, &bu_diag::file_error(&err))
                    };
                    failure.get_or_insert(err);
                }
                Ok(()) => {}
            }
        }
        let rest = body.inner.limit();
        leap(&mut body, rest)?;
        if let (Some(sum), Some((stored, name))) = (body.check, checked) {
            if sum != stored {
                // The reference goes on too, but does not fail.
                let reason = format!("checksum error (0x{sum:x}, should be 0x{stored:x})");
                failure.get_or_insert(extract::refused(false, &name, &reason));
            }
        }
        leap(r, pad(e.stored, fmt.unwrap_or(Format::Gnu).align()))?
    }
    if o.tar {
        requests.finish()?;
    }
    if let Some(Place { root: dest, .. }) = roots.first_mut() {
        // nlink includes names outside the archived subset. At the
        // trailer, a group with no data represents an empty inode.
        for mut group in links.into_values() {
            if let Some(mut e) = group.empty.take() {
                e.name = group
                    .aliases
                    .pop()
                    .ok_or_else(|| bad("missing cpio name"))?;
                e.nlink = 1;
                let label = e.name.clone();
                if let Err(err) = link_group(dest, o, &mut e, &mut group, &mut io::empty()) {
                    let err = if told(&err) {
                        err
                    } else {
                        extract::refused(false, &label, &bu_diag::file_error(&err))
                    };
                    failure.get_or_insert(err);
                }
            }
        }
    }
    Ok(())
}
