use super::*;
use extract::{clean, Root};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};

struct Body<'a, R> {
    inner: io::Take<&'a mut R>,
    check: Option<u32>,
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
    source: Option<Vec<u8>>,
    empty: Option<Entry>,
}
fn link_group(
    root: &mut Root,
    o: &Options,
    e: &mut Entry,
    group: &mut Group,
    mut r: &mut dyn Read,
) -> Result<()> {
    if let Some(source) = &group.source {
        e.hard = true;
        e.link = source.clone();
        if o.verbose {
            cpio::pass::linked(&e.name, source);
        }
        return root.add(o, e, &mut r);
    }
    if e.stored == 0 && (group.aliases.len() as u64 + 1) < e.nlink {
        group.aliases.push(std::mem::take(&mut e.name));
        root.skipped = false;
        group.empty = Some(Entry {
            mode: e.mode,
            uid: e.uid,
            gid: e.gid,
            mtime: e.mtime,
            ..Entry::default()
        });
        return Ok(());
    }
    if let Some(first) = group
        .aliases
        .first()
        .filter(|_| o.verbose && !e.name.is_empty())
    {
        cpio::pass::linked(&e.name, first);
    }
    root.add(o, e, &mut r)?;
    group.empty = None;
    group.source = Some(e.name.clone());
    e.hard = true;
    e.link = e.name.clone();
    for alias in group.aliases.drain(..) {
        e.name = alias;
        root.add(o, e, &mut r)?
    }
    Ok(())
}
pub(super) const METADATA_LIMIT: usize = 16 * 1024 * 1024;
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
fn ordinary_files_fit_without_unbounding_long_paths() {
    let mut file = Entry {
        mode: FILE,
        name: b"f00000".to_vec(),
        ..Entry::default()
    };
    assert!(50_000 * charge(&file) <= METADATA_LIMIT);
    file.name.resize(PATH_LIMIT, b'a');
    assert!(50_000 * charge(&file) > METADATA_LIMIT);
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
    for place in roots {
        finish = finish.and(place.root.finish());
    }
    if stream.is_ok() && finish.is_ok() && !o.tar {
        o.blocks(r.pos)
    }
    failure.map_or(Ok(()), Err).and(stream).and(finish)
}

fn skip_payload(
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
    let Some(mut file) = file.filter(|_| o.seek != Some(false) && jump != 0) else {
        return skip(r, size);
    };
    let meta = file.metadata()?;
    if !meta.is_file() || size > meta.len().saturating_sub(r.pos) {
        return skip(r, size);
    }
    file.seek(SeekFrom::Current(jump as i64))?;
    r.inner.consume(buffered);
    r.pos += buffered as u64 + jump;
    let skipped = &o.progress.skipped;
    skipped.set(skipped.get() + jump);
    skip(r, size - buffered as u64 - jump)
}

fn destination(o: &Options, name: &[u8]) -> Result<Vec<u8>> {
    if o.absolute {
        extract::rooted(name, o.strip)
    } else {
        clean(name, o.strip, o.absolute)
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
    while !requests.complete() {
        let next = if o.tar {
            tar::next(r, &mut global, failure, o)?
        } else {
            cpio::next(r, &mut fmt)?
        };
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
        let pending = if !selected && !o.tar && e.stored != 0 && e.nlink > 1 {
            links.get_mut(&e.id).and_then(|group| group.aliases.pop())
        } else {
            None
        };
        if o.op == b'x' && !o.verify && (selected || pending.is_some()) {
            let result = (|| -> Result<()> {
                let original =
                    (o.tar && o.verbose && !o.display.transformed).then(|| e.name.clone());
                let root_dir = e.kind() == DIR
                    && (o.incremental && e.dumpdir.is_some() || !e.xattrs.is_empty())
                    && o.strip == 0
                    && e.name
                        .split(|&c| c == b'/')
                        .all(|part| part.is_empty() || part == b".")
                    && e.name.contains(&b'.');
                e.name = match pending {
                    Some(alias) => alias,
                    None => {
                        let name = o.rewrite(std::mem::take(&mut e.name), 0)?;
                        let Some(name) = o.renamed(name)? else {
                            return Ok(());
                        };
                        let climbs = name.split(|&c| c == b'/').any(|p| p == b"..");
                        if o.tar || name.starts_with(b"/") && !climbs {
                            o.unrooted(&name, false)?;
                        }
                        if o.tar && climbs && !o.absolute {
                            let reason = "Member name contains '..'";
                            return Err(extract::refused(&name, reason));
                        }
                        destination(o, &name)?
                    }
                };
                if e.hard {
                    let link = o.rewrite(std::mem::take(&mut e.link), 2)?;
                    let cut = if o.tar { o.unrooted(&link, true)? } else { 0 };
                    e.link = destination(o, &link[cut..])?;
                    if e.link.is_empty() {
                        return Ok(());
                    }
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
                    if e.hard {
                        o.extraction.relative(&mut e.link);
                        if o.extraction.keep_link && !o.absolute {
                            dest.resolve_links(&mut e.link, false)?;
                        }
                    }
                }
                if root_dir && e.name.is_empty() {
                    if let Some(Place { root: dest, .. }) = place.as_mut() {
                        if o.confirm("extract", b".")? {
                            if o.incremental {
                                dest.restore(o, &e)?;
                            }
                            dest.root_xattrs(o, &e);
                        }
                    }
                }
                if !e.name.is_empty() && o.confirm("extract", &e.name)? {
                    if o.verbose && o.tar {
                        display::listing(
                            o,
                            &e,
                            e.header_block + 1,
                            original.as_deref().unwrap_or(&e.name),
                        )?;
                    }
                    let shown = e.name.clone();
                    let mut swapped;
                    let mut body: &mut dyn Read = if o.tar {
                        &mut body
                    } else {
                        swapped = o.swapped(&e, &mut body);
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
                    budget = budget
                        .checked_sub(charge(&e))
                        .ok_or_else(|| bad("extraction metadata limit exceeded"))?;
                    if !o.tar && e.nlink > 1 && e.kind() == FILE {
                        let group = links.entry(e.id).or_default();
                        link_group(dest, o, &mut e, group, body)?
                    } else {
                        if o.tar {
                            // A previous directory's failure must not reject this member.
                            dest.restore_before(&e.name, failure);
                        }
                        dest.add(o, &e, &mut body)?
                    }
                    if !o.tar && !dest.skipped {
                        cpio::pass::done(o, &e, &shown)?;
                    }
                }
                Ok(())
            })();
            // POSIX pax, Consequences of Errors. Drain rejected members
            // and complete the remaining directory and link work.
            if let Err(err) = result {
                failure.get_or_insert(err);
            }
        }
        io::copy(&mut body, &mut io::sink())?;
        if body.inner.limit() != 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if body.check != e.check {
            return Err(bad("cpio checksum mismatch"));
        }
        skip(r, pad(e.stored, fmt.unwrap_or(Format::Gnu).align()))?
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
                if let Err(err) = link_group(dest, o, &mut e, &mut group, &mut io::empty()) {
                    failure.get_or_insert(err);
                }
            }
        }
    }
    Ok(())
}
