//! The requests that write to the journal, and have it replayed.
use super::super::super::check::Editor;
use super::open::Step;
use super::*;

/// The most blocks that one request can name: no journal has more.
const MOST: usize = 10_240_000;

/// Blocks as `5,7-9` names them.
fn listed(text: &[u8], blocks: usize) -> Result<Vec<usize>> {
    let wrong = || Error::other("Invalid argument while reading block list");
    let mut list = Vec::new();
    for part in text.split(|&c| c == b',').filter(|part| !part.is_empty()) {
        let (first, last) = match part.iter().position(|&c| c == b'-') {
            Some(at) => (natural(&part[..at]), natural(&part[at + 1..])),
            None => (natural(part), natural(part)),
        };
        let (first, last) = first.zip(last).ok_or_else(wrong)?;
        if last < first {
            return Err(wrong());
        }
        if last >= blocks as u64 {
            return Err(Error::other(Plain(
                "journal_write: Illegal block number while writing journal".into(),
            )));
        }
        if list.len() + (last - first) as usize >= MOST {
            return refuse("No space left on device while writing journal\n");
        }
        list.extend(first as usize..=last as usize);
    }
    Ok(list)
}
impl Session {
    /// Carry out a request about the journal, if it is one of these.
    pub(super) fn log(
        &mut self,
        ed: &mut Editor,
        (name, cmd): (&str, &str),
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<bool> {
        let mut plain = |text: &str| writeln!(out, "{text}").map(|_| true);
        match name {
            "journal_open" => {
                let (set, values, operands) = letters(cmd, "c", "vf", rest, false)?;
                if !operands.is_empty() {
                    return Err(usage());
                }
                if self.journal.is_some() {
                    return plain("Journal is already open.");
                }
                self.may_write()?;
                if ed.view().0.compat() & JOURNAL == 0 {
                    return plain("Journalling is not enabled on this filesystem.");
                }
                let given = |c: char| {
                    let found = values.iter().rev().find(|(name, _)| *name == c);
                    found.map(|(_, text)| *text)
                };
                let mut version = given('v').map_or(3, |text| natural(text).unwrap_or(0));
                let sums = set.contains('c');
                if !matches!(version, 2 | 3) {
                    writeln!(out, "Unknown journal csum v{version}")?;
                    version = 3;
                }
                let apart = given('f').map(|path| PathBuf::from(OsStr::from_bytes(path)));
                let (pen, late) = ed.open_log(sums.then_some(version as usize), apart.clone())?;
                if late {
                    writeln!(out, "Journal needs recovery, will not add csums.")?;
                } else if sums && ed.view().0.has_sums() {
                    writeln!(out, "Setting csum v{version}")?;
                }
                (self.journal, self.journal_at) = (Some(pen), apart);
            }
            "journal_close" => {
                let (_, _, operands) = letters(cmd, "", "", rest, false)?;
                if !operands.is_empty() {
                    return Err(usage());
                }
                if self.journal.take().is_none() {
                    return plain("Journal not open.");
                }
            }
            "journal_write" => {
                let (set, values, operands) = letters(cmd, "c", "br", rest, false)?;
                let Some(pen) = &mut self.journal else {
                    return plain("Journal not open.");
                };
                let d = ed.view().0;
                let (size, blocks) = (d.size, d.blocks);
                let list = |c: char| -> Result<Vec<usize>> {
                    let mut all = Vec::new();
                    for (_, text) in values.iter().filter(|(name, _)| *name == c) {
                        all.extend(listed(text, blocks)?);
                    }
                    Ok(all)
                };
                let (places, revoked) = (list('b')?, list('r')?);
                let mut data = Vec::new();
                if !places.is_empty() {
                    let &[path] = operands.as_slice() else {
                        return plain("Need a file to read blocks from.");
                    };
                    let what = "opening journal data file";
                    let mut file =
                        File::open(OsStr::from_bytes(path)).map_err(|e| during(&e, what))?;
                    if places.len() >= pen.room() {
                        return refuse("No space left on device while writing journal\n");
                    }
                    for place in places {
                        let mut block = vec![0; size];
                        file.read_exact(&mut block)
                            .map_err(|e| during(&e, "reading journal data file"))?;
                        data.push((place, block));
                    }
                }
                ed.log_transaction(pen, &data, &revoked, !set.contains('c'))?;
            }
            "journal_run" => {
                letters(cmd, "", "", rest, false)?;
                if self.journal.is_some() {
                    return plain("Please close the journal before recovering it.");
                }
                self.may_write()?;
                self.step = Step::Replay;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
