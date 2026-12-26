//! Parameterized strings (terminfo(5), "Parameterized Strings"). Inactive
//! branches are parsed without evaluating their stack operations.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parameter {
    Number(i32),
    Text(Vec<u8>),
}
impl Parameter {
    fn number(&self) -> i32 {
        match self {
            Self::Number(n) => *n,
            Self::Text(_) => 0,
        }
    }
}

/// How many parameters a string takes, and which of them are texts.
pub fn parameters(template: &[u8]) -> [Option<bool>; 9] {
    let mut kinds = [None; 9];
    let mut count = 0;
    for (at, pair) in template.windows(3).enumerate() {
        if let [b'%', b'p', digit @ b'1'..=b'9'] = pair {
            let index = usize::from(digit - b'1');
            let next = &template[at + 3..];
            let text = next.starts_with(b"%s") || next.starts_with(b"%l");
            kinds[index] = Some(text || kinds[index] == Some(true));
            count = count.max(index + 1);
        }
    }
    for kind in &mut kinds[..count] {
        kind.get_or_insert(false);
    }
    kinds
}

/// `None` for a string that is not well formed.
pub fn expand(template: &[u8], given: &[Parameter]) -> Option<Vec<u8>> {
    use Parameter::{Number, Text};
    let mut args = [const { Number(0) }; 9];
    for (slot, value) in args.iter_mut().zip(given) {
        *slot = value.clone();
    }
    let mut variables = [const { Number(0) }; 128];
    let mut input = template.iter().copied().peekable();
    let mut output = Vec::new();
    // An empty stack gives zeros.
    let mut stack: Vec<Parameter> = Vec::new();
    let mut branches = Vec::new();
    let mut active = true;
    let pop = |stack: &mut Vec<Parameter>| stack.pop().unwrap_or(Number(0));
    while let Some(byte) = input.next() {
        if byte != b'%' {
            if active {
                output.push(byte)
            }
            continue;
        }
        let op = input.next()?;
        // The operand of each operation is read in an inactive branch too.
        match op {
            b'?' => branches.push((active, false)),
            b't' => {
                let (_, taken) = branches.last_mut()?;
                if active {
                    active = pop(&mut stack).number() != 0;
                    *taken |= active
                }
            }
            b'e' => {
                let (parent, taken) = *branches.last()?;
                active = parent && !taken
            }
            b';' => active = branches.pop()?.0,
            b'{' => {
                let negative = input.next_if_eq(&b'-').is_some();
                let mut n = 0i32;
                loop {
                    let c = input.next()?;
                    if c == b'}' {
                        break;
                    }
                    if !c.is_ascii_digit() {
                        return None;
                    }
                    n = n.checked_mul(10)?.checked_add(i32::from(c - b'0'))?;
                }
                if active {
                    stack.push(Number(if negative { -n } else { n }))
                }
            }
            b'\'' => {
                let byte = input.next()?;
                if input.next()? != b'\'' {
                    return None;
                }
                if active {
                    stack.push(Number(byte.into()));
                }
            }
            b'p' => {
                let i = input.next()?.checked_sub(b'1')?;
                if active {
                    stack.push(args.get(usize::from(i))?.clone())
                }
            }
            b'P' | b'g' => {
                let slot = variables.get_mut(usize::from(input.next()?))?;
                match op {
                    _ if !active => (),
                    b'P' => *slot = pop(&mut stack),
                    _ => stack.push(slot.clone()),
                }
            }
            b'0'..=b'9' | b':' | b'.' | b'#' | b' ' | b'd' | b'o' | b'x' | b'X' | b's' => {
                let mut spec = vec![b'%'];
                let mut c = op;
                while c.is_ascii_digit() || b":.#+- ".contains(&c) {
                    // A colon lets a flag follow that is an operation by itself.
                    if c != b':' {
                        spec.push(c)
                    }
                    c = input.next()?;
                }
                if !b"doxXs".contains(&c) {
                    return None;
                }
                spec.push(c);
                if active {
                    formatted(&mut output, &spec, pop(&mut stack))?
                }
            }
            _ if !active => (),
            b'%' => output.push(b'%'),
            b'i' => {
                for v in &mut args[..2] {
                    if let Number(n) = v {
                        *n = n.wrapping_add(1)
                    }
                }
            }
            // A string cannot hold a NUL, so 0 is sent as 0200.
            b'c' => output.push(match pop(&mut stack).number() as u8 {
                0 => 0o200,
                byte => byte,
            }),
            b'l' => {
                let length = match pop(&mut stack) {
                    Text(text) => i32::try_from(text.len()).ok()?,
                    Number(_) => 0,
                };
                stack.push(Number(length))
            }
            b'!' | b'~' => {
                let n = pop(&mut stack).number();
                stack.push(Number(if op == b'!' { i32::from(n == 0) } else { !n }));
            }
            b'<' | b'>' | b'=' | b'A' | b'O' | b'+' | b'-' | b'*' | b'/' | b'm' | b'&' | b'|'
            | b'^' => {
                let b = pop(&mut stack).number();
                let a = pop(&mut stack).number();
                stack.push(Number(match op {
                    b'<' => i32::from(a < b),
                    b'>' => i32::from(a > b),
                    b'=' => i32::from(a == b),
                    b'A' => i32::from(a != 0 && b != 0),
                    b'O' => i32::from(a != 0 || b != 0),
                    b'+' => a.wrapping_add(b),
                    b'-' => a.wrapping_sub(b),
                    b'*' => a.wrapping_mul(b),
                    b'/' if b == 0 => 0,
                    b'/' => a.wrapping_div(b),
                    b'm' if b == 0 => 0,
                    b'm' => a.wrapping_rem(b),
                    b'&' => a & b,
                    b'|' => a | b,
                    _ => a ^ b,
                }))
            }
            // Some strings, such as u8, are patterns and hold other letters.
            _ => (),
        }
    }
    // A final `%;` can be left out.
    Some(output)
}

/// One printf conversion of a number or a text.
fn formatted(out: &mut Vec<u8>, spec: &[u8], value: Parameter) -> Option<()> {
    let (&code, spec) = spec[1..].split_last()?;
    let spec = std::str::from_utf8(spec).ok()?;
    let rest = spec.trim_start_matches(['-', '+', '#', ' ', '0']);
    let flags = &spec[..spec.len() - rest.len()];
    let (width, precision) = match rest.split_once('.') {
        Some((width, precision)) => (width, Some(precision)),
        None => (rest, None),
    };
    let number = |s: &str| match s {
        "" => Some(0),
        s => s.parse::<usize>().ok().filter(|&n| n <= 4096),
    };
    let width = number(width)?;
    let precision = precision.map(number).map_or(Some(None), |p| p.map(Some))?;
    let mut sign = "";
    let mut body = match (code, value) {
        (b's', Parameter::Text(mut text)) => {
            text.truncate(precision.unwrap_or(usize::MAX));
            text
        }
        (_, value) => {
            let n = value.number();
            let digits = match code {
                b'o' => format!("{n:o}"),
                b'x' => format!("{n:x}"),
                b'X' => format!("{n:X}"),
                _ => {
                    sign = match n {
                        ..0 => "-",
                        _ if flags.contains('+') => "+",
                        _ if flags.contains(' ') => " ",
                        _ => "",
                    };
                    n.unsigned_abs().to_string()
                }
            };
            let prefix = match code {
                b'x' if flags.contains('#') && n != 0 => "0x",
                b'X' if flags.contains('#') && n != 0 => "0X",
                b'o' if flags.contains('#') && n != 0 => "0",
                _ => "",
            };
            let taken = sign.len() + prefix.len();
            let zeros = match precision {
                Some(p) => p,
                None if flags.contains('0') && !flags.contains('-') => width.saturating_sub(taken),
                None => 0,
            };
            format!("{prefix}{digits:0>zeros$}").into_bytes()
        }
    };
    body.splice(..0, sign.bytes());
    let blanks = std::iter::repeat_n(b' ', width.saturating_sub(body.len()));
    if flags.contains('-') {
        out.extend(body);
        out.extend(blanks);
    } else {
        out.extend(blanks);
        out.extend(body);
    }
    Some(())
}

#[test]
fn formats_and_variables() {
    use Parameter::{Number, Text};
    for (template, args, expected) in [
        (&b"%'A'%02d"[..], vec![], &b"65"[..]),
        (
            b"%p1%03d|%p1%:-4d|%p1%.2x|%p1%:+d",
            vec![Number(7)],
            b"007|7   |07|+7",
        ),
        (b"%p1%Pa%ga%ga%*%d", vec![Number(6)], b"36"),
        (b"%p1%l%d:%p1%s", vec![Text(b"abc".to_vec())], b"3:abc"),
        (b"%?%p1%!%tno%e%p1%d", vec![Number(0)], b"no"),
        (b"%p1%c", vec![Number(0)], b"\x80"),
        (b"%d", vec![], b"0"),
    ] {
        assert_eq!(expand(template, &args).unwrap(), expected, "{template:?}");
    }
    let counts = |t: &[u8]| parameters(t).into_iter().flatten().collect::<Vec<_>>();
    assert_eq!(counts(b"\x1b]52;%p1%s;%p2%s\x07"), [true, true]);
    assert_eq!(counts(b"%p2%d"), [false, false]);
}
