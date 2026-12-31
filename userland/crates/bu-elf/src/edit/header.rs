//! Field edits keep the rest of the input byte-for-byte, including padding.
use super::*;

fn code(field: &str, value: &[u8]) -> Result<u16> {
    let v = value.to_ascii_lowercase();
    let table: &[(&[u8], u16)] = match field {
        "mach" => &[
            (b"none", 0),
            (b"i386", 3),
            (b"iamcu", 6),
            (b"l1om", 180),
            (b"k1om", 181),
            (b"x86-64", 62),
        ],
        "type" => &[(b"none", 0), (b"rel", 1), (b"exec", 2), (b"dyn", 3)],
        "osabi" => &[
            (b"none", 0),
            (b"hpux", 1),
            (b"netbsd", 2),
            (b"gnu", 3),
            (b"linux", 3),
            (b"solaris", 6),
            (b"aix", 7),
            (b"irix", 8),
            (b"freebsd", 9),
            (b"tru64", 10),
            (b"modesto", 11),
            (b"openbsd", 12),
            (b"openvms", 13),
            (b"nsk", 14),
            (b"aros", 15),
            (b"fenixos", 16),
        ],
        "feature" => &[(b"ibt", 1), (b"shstk", 2), (b"lam_u48", 4), (b"lam_u57", 8)],
        _ => {
            return u8::try_from(number(value)?)
                .map(u16::from)
                .map_err(|_| bad("invalid ABI version"))
        }
    };
    table
        .iter()
        .find(|(name, _)| *name == v)
        .map(|(_, n)| *n)
        .ok_or_else(|| bad("invalid ELF field value"))
}

/// The one class, ELFCLASS32 or ELFCLASS64, that the files of a machine have. The
/// files of x86-64 have either, and `none` says nothing.
fn class(machine: u16) -> Option<u8> {
    match machine {
        3 | 6 => Some(1),
        180 | 181 => Some(2),
        _ => None,
    }
}

/// Change the header of the file `label`.
pub(super) fn update(data: &[u8], args: &Args, label: &[u8]) -> Result<Vec<u8>> {
    let Some(l) = crate::Layout::of(data).filter(|l| data.len() >= l.file_header()) else {
        return Err(bad("invalid ELF header"));
    };
    let unmatched = |field: &str, is: u16, wanted: u16| {
        let why = format!(": Unmatched {field}: {is} is not {wanted}");
        args.report(&[b"Error: ", label, why.as_bytes()].concat())
    };
    for way in ["input", "output"] {
        let Some(v) = args.get(&format!("{way}-mach")) else {
            continue;
        };
        if let Some(wanted) = class(code("mach", v)?).filter(|&c| c != data[4]) {
            let field = format!("{way} EI_CLASS");
            return Err(unmatched(&field, data[4].into(), wanted.into()));
        }
    }
    let mut output = data.to_vec();
    let mut changed = false;
    for (name, field, offset, size) in [
        ("mach", "e_machine", 18, 2),
        ("type", "e_type", 16, 2),
        ("osabi", "EI_OSABI", 7, 1),
        ("abiversion", "EI_ABIVERSION", 8, 1),
    ] {
        if let Some(v) = args.get(&format!("input-{name}")) {
            let wanted = code(name, v)?;
            let is = l.number(&data[offset..offset + size]) as u16;
            if is != wanted {
                return Err(unmatched(field, is, wanted));
            }
        }
        if let Some(v) = args.get(&format!("output-{name}")) {
            l.put(&mut output[offset..offset + size], code(name, v)?.into());
            changed = true;
        }
    }
    if args.has("enable-x86-feature") || args.has("disable-x86-feature") {
        let elf = Elf::parse(data).map_err(bad)?;
        if !matches!(elf.machine, 3 | 6 | 62) || !matches!(elf.kind, 2 | 3) {
            return Err(bad("expected x86 executable or shared library"));
        }
        let sec = elf
            .section(b".note.gnu.property")
            .ok_or_else(|| bad("missing GNU property note"))?;
        let note = sec.data;
        if note.len() < 16 || &note[..4] != b"\x04\0\0\0" || &note[8..16] != b"\x05\0\0\0GNU\0" {
            return Err(bad("invalid GNU property note"));
        }
        let end = 16 + l.word(note, 4) as usize;
        if end > note.len() {
            return Err(bad("truncated GNU property note"));
        }
        let mut at = 16;
        let mut found = false;
        while at + 8 <= end {
            let size = l.word(note, at + 4) as usize;
            if at + 8 + size > end {
                return Err(bad("truncated feature"));
            }
            // GNU_PROPERTY_X86_FEATURE_1_AND, AMD64 ABI chapter 5.
            if l.word(note, at) == 0xc0000002 && size == 4 {
                let mut value = l.word(note, at + 8);
                for field in args.values("enable-x86-feature") {
                    value |= u32::from(code("feature", field)?)
                }
                for field in args.values("disable-x86-feature") {
                    value &= !u32::from(code("feature", field)?)
                }
                let start = sec.offset as usize + at + 8;
                l.put_word(&mut output, start, value);
                found = true;
            }
            at += 8 + size.next_multiple_of(l.address_size());
        }
        if !found {
            return Err(bad("missing x86 feature word"));
        }
        changed = true;
    }
    if !changed {
        return Err(bad("select at least one output field"));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guard_precedes_edit() {
        let mut input = [0; 64];
        input[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        input[16] = 2;
        let args = Args::parse(
            "elfedit",
            ["--input-type=rel", "--output-osabi=Linux"]
                .into_iter()
                .map(OsString::from),
        )
        .unwrap();
        assert!(update(&input, &args, b"f").is_err());
        input[16] = 1;
        let actual = update(&input, &args, b"f").unwrap();
        input[7] = 3;
        assert_eq!(actual, input);
    }
}
