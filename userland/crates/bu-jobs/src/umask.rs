//! The mask of the bits that new files lose, as the built-in command `umask` has it. Its symbolic
//! modes name permissions to allow.

/// The mask that this process has now.
pub fn current() -> u32 {
    // The only way to read the mask is to replace it.
    let mask = bu_sys::replace_umask(0o777);
    bu_sys::replace_umask(mask);
    mask
}

/// Set the mask by an operand of `umask`. An error is a message without the name of the command.
pub fn set(mode: &[u8]) -> Result<(), Vec<u8>> {
    let next = if mode.first().is_some_and(u8::is_ascii_digit) {
        let octal = std::str::from_utf8(mode).ok();
        let octal = octal.and_then(|s| u32::from_str_radix(s, 8).ok());
        octal
            .filter(|&m| m <= 0o7777)
            .ok_or_else(|| [mode, b": octal number out of range"].concat())
    } else {
        apply(mode, !current() & 0o777, true).map(|allowed| !allowed & 0o777)
    };
    bu_sys::replace_umask(next? & 0o777);
    Ok(())
}

/// The permissions that a mask allows, such as `u=rwx,g=rx,o=rx`.
pub fn symbolic(mask: u32) -> String {
    let class = |name: char, shift: u32| {
        let bits = !mask >> shift;
        let letters = [(4, 'r'), (2, 'w'), (1, 'x')];
        let set = letters.into_iter().filter(|(bit, _)| bits & bit != 0);
        format!("{name}={}", set.map(|(_, c)| c).collect::<String>())
    };
    [class('u', 6), class('g', 3), class('o', 0)].join(",")
}

/// Apply `who op permissions` clauses to permissions. With `more`, they can have other letters
/// than `r`, `w`, and `x`. An error is a message.
pub fn apply(mode: &[u8], mut allowed: u32, more: bool) -> Result<u32, Vec<u8>> {
    let invalid = |b: Option<&u8>, what: &str| {
        let found = b.map_or(&[][..], std::slice::from_ref);
        Err([
            b"`",
            found,
            format!("': invalid symbolic mode {what}").as_bytes(),
        ]
        .concat())
    };
    for clause in mode.split(|&b| b == b',') {
        let mut who = 0;
        let mut rest = clause;
        while let Some((&b, after)) = rest.split_first() {
            who |= match b {
                b'u' => 0o700,
                b'g' => 0o070,
                b'o' => 0o007,
                b'a' => 0o777,
                _ => break,
            };
            rest = after;
        }
        if who == 0 {
            who = 0o777;
        }
        let Some((&(b'+' | b'-' | b'='), _)) = rest.split_first() else {
            return invalid(rest.first(), "operator");
        };
        while let Some((&operator, after)) = rest.split_first() {
            let before = allowed;
            let mut bits = 0;
            rest = after;
            while let Some((&b, after)) = rest.split_first() {
                bits |= match b {
                    b'r' => 0o444,
                    b'w' => 0o222,
                    b'x' => 0o111,
                    b'X' | b's' | b't' | b'u' | b'g' | b'o' if !more => {
                        return invalid(Some(&b), "character")
                    }
                    b'X' if before & 0o111 != 0 => 0o111,
                    // These have no meaning for a file mode mask.
                    b'X' | b's' | b't' => 0,
                    b'u' => (before >> 6 & 7) * 0o111,
                    b'g' => (before >> 3 & 7) * 0o111,
                    b'o' => (before & 7) * 0o111,
                    b'+' | b'-' | b'=' => break,
                    _ => return invalid(Some(&b), "character"),
                };
                rest = after;
            }
            bits &= who;
            allowed = match operator {
                b'+' => allowed | bits,
                b'-' => allowed & !bits,
                _ => allowed & !who | bits,
            };
        }
    }
    Ok(allowed)
}
