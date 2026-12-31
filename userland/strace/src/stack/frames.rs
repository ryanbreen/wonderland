//! How a function that is not done found its caller: the call frame instructions of DWARF 5, section 6.4, in the form
//! that .eh_frame gives them (Linux Standard Base Core 5.0, section 10.6), and the expressions of section 2.5.
use std::rc::Rc;

/// The registers that a frame can say something about: those of whole numbers, by their numbers in DWARF.
pub const COUNT: usize = 33;
/// The largest record that is read.
pub const LARGEST: u64 = 1 << 18;

/// Take some of the steps that are left for a walk, if there are so many.
pub fn spend(steps: &mut u64, count: u64) -> Option<()> {
    let left = steps.checked_sub(count);
    *steps = left.unwrap_or(0);
    left.map(drop)
}

/// Bytes with a place in the memory of the file, read from the front.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    pub bytes: &'a [u8],
    pub address: u64,
}
impl<'a> Reader<'a> {
    pub fn take(&mut self, count: u64) -> Option<&'a [u8]> {
        let (first, rest) = self.bytes.split_at_checked(usize::try_from(count).ok()?)?;
        self.bytes = rest;
        self.address = self.address.wrapping_add(count);
        Some(first)
    }
    /// A number of up to 8 bytes, the lowest one first.
    pub fn number(&mut self, size: u64) -> Option<u64> {
        let bytes = self.take(size)?;
        Some(bytes.iter().rev().fold(0, |value, &byte| value << 8 | u64::from(byte)))
    }
    fn signed(&mut self, size: u64) -> Option<u64> {
        let unused = 64 - 8 * size as u32;
        self.number(size).map(|value| ((value << unused) as i64 >> unused) as u64)
    }
    fn unsigned_leb(&mut self) -> Option<u64> {
        self.leb().map(|(value, _)| value)
    }
    fn signed_leb(&mut self) -> Option<i64> {
        let (value, bits) = self.leb()?;
        let unused = 64u32.saturating_sub(bits);
        Some((value << unused) as i64 >> unused)
    }
    /// The value of LEB128, and how many bits it had.
    fn leb(&mut self) -> Option<(u64, u32)> {
        let (mut value, mut bits) = (0u64, 0u32);
        // 64 bits have 10 bytes. Some compilers fill a number up, but none so far.
        for _ in 0..16 {
            let byte = self.number(1)?;
            if bits < 64 {
                value |= (byte & 0x7f) << bits;
            }
            bits = bits.saturating_add(7);
            if byte & 0x80 == 0 {
                return Some((value, bits.min(64)));
            }
        }
        None
    }
    /// A pointer in one of the encodings of DW_EH_PE_*. `data` is what the offsets of .eh_frame_hdr count from.
    pub fn pointer(&mut self, encoding: u8, data: u64) -> Option<u64> {
        let base = match encoding & 0x70 {
            0x00 => 0,
            0x10 => self.address,
            0x30 => data,
            _ => return None,
        };
        let value = match encoding & 0x0f {
            0x00 | 0x04 | 0x0c => self.number(8)?,
            0x01 => self.unsigned_leb()?,
            0x02 => self.number(2)?,
            0x03 => self.number(4)?,
            0x09 => self.signed_leb()? as u64,
            0x0a => self.signed(2)?,
            0x0b => self.signed(4)?,
            _ => return None,
        };
        Some(base.wrapping_add(value))
    }
    /// The next record, without its length, or None at the end.
    pub fn record(&mut self) -> Option<Reader<'a>> {
        let mut length = self.number(4)?;
        if length == u64::from(u32::MAX) {
            length = self.number(8)?;
        }
        let address = self.address;
        let bytes = self.take(length).filter(|_| length > 0)?;
        Some(Reader { bytes, address })
    }
}

/// How a register gets the value that it had in the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    Same,
    /// The function did not keep it. For the return address: there is no caller.
    Lost,
    /// It is in memory, this far from the frame's address.
    At(i64),
    /// It is the frame's address and this.
    Is(i64),
    Register(usize),
    /// It is in memory, where an expression says.
    AtExpression(Rc<[u8]>),
    IsExpression(Rc<[u8]>),
}
/// The address of a frame: what the stack pointer was before the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    Register(usize, i64),
    Expression(Rc<[u8]>),
}
/// What holds at one instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub frame: Frame,
    pub rules: Vec<Rule>,
    /// The register with the return address.
    pub back: usize,
    /// The frame is that of a signal, so its caller did not call, and goes on at the very instruction.
    pub is_signal: bool,
}

/// What functions have in common: a CIE.
struct Common<'a> {
    code: u64,
    data: i64,
    back: usize,
    encoding: u8,
    has_length: bool,
    is_signal: bool,
    program: Reader<'a>,
}
impl<'a> Common<'a> {
    /// `record` is that of the CIE, from its ID on.
    fn read(mut record: Reader<'a>) -> Option<Self> {
        if record.number(4)? != 0 {
            return None;
        }
        let version = record.number(1)?;
        let end = record.bytes.iter().take(32).position(|&byte| byte == 0)? as u64;
        let letters = record.take(end)?;
        record.take(1)?;
        if version == 4 {
            // The sizes of an address and of a segment.
            record.take(2)?;
        }
        let code = record.unsigned_leb()?;
        let data = record.signed_leb()?;
        let back = if version == 1 { record.number(1)? } else { record.unsigned_leb()? };
        let mut common = Self {
            code,
            data,
            back: usize::try_from(back).ok().filter(|&back| back < COUNT)?,
            encoding: 0,
            has_length: false,
            is_signal: false,
            program: record,
        };
        if let Some(letters) = letters.strip_prefix(b"z") {
            let length = record.unsigned_leb()?;
            let address = record.address;
            let mut data = Reader { bytes: record.take(length)?, address };
            for letter in letters {
                match letter {
                    b'R' => common.encoding = data.number(1)? as u8,
                    b'L' => drop(data.take(1)?),
                    b'P' => {
                        let encoding = data.number(1)? as u8;
                        data.pointer(encoding & 0x0f, 0)?;
                    }
                    b'S' => common.is_signal = true,
                    // The return address is signed with the other key. Only its lower bits are used here anyway.
                    b'B' => {}
                    _ => return None,
                }
            }
            common.has_length = true;
            common.program = record;
        } else if !letters.is_empty() {
            return None;
        }
        Some(common)
    }
}

/// The place of the CIE of a record, from its ID on, or None if the record is a CIE itself.
pub fn common_place(record: Reader<'_>) -> Option<u64> {
    let mut start = record;
    let back = start.number(4)?;
    (back != 0).then(|| record.address.wrapping_sub(back))
}

/// The first instruction that a record is about, and the number of bytes from there on.
fn reach(mut record: Reader<'_>, encoding: u8) -> Option<(u64, u64, Reader<'_>)> {
    record.take(4)?;
    let start = record.pointer(encoding, 0)?;
    let length = record.pointer(encoding & 0x0f, 0)?;
    Some((start, length, record))
}
/// The first instruction that a record is about, for a table of them.
pub fn start(record: Reader<'_>, common: Reader<'_>) -> Option<u64> {
    let common = Common::read(common)?;
    reach(record, common.encoding).map(|(start, ..)| start)
}

/// What holds at `target`, if the record is about it.
pub fn row(record: Reader<'_>, common: Reader<'_>, target: u64, steps: &mut u64) -> Option<Row> {
    let common = Common::read(common)?;
    let (start, length, mut record) = reach(record, common.encoding)?;
    if target.wrapping_sub(start) >= length {
        return None;
    }
    if common.has_length {
        let length = record.unsigned_leb()?;
        record.take(length)?;
    }
    let first = State { frame: Frame::Register(COUNT, 0), rules: vec![Rule::Same; COUNT] };
    let initial = run(&common, common.program, first, None, start..u64::MAX, steps)?;
    let state = run(&common, record, initial.clone(), Some(&initial), start..target, steps)?;
    if matches!(state.frame, Frame::Register(register, _) if register >= COUNT) {
        return None;
    }
    Some(Row { frame: state.frame, rules: state.rules, back: common.back, is_signal: common.is_signal })
}

#[derive(Clone)]
struct State {
    frame: Frame,
    rules: Vec<Rule>,
}
impl State {
    fn set(&mut self, register: u64, rule: Rule) {
        // Those of floating point are of no use here.
        if let Some(place) = usize::try_from(register).ok().and_then(|register| self.rules.get_mut(register)) {
            *place = rule;
        }
    }
}

/// Follow the instructions from the start of a range as far as those that hold at its end.
fn run(
    common: &Common<'_>,
    mut program: Reader<'_>,
    mut state: State,
    initial: Option<&State>,
    range: std::ops::Range<u64>,
    steps: &mut u64,
) -> Option<State> {
    let (mut at, target) = (range.start, range.end);
    let mut kept: Vec<State> = Vec::new();
    while !program.bytes.is_empty() {
        spend(steps, 1)?;
        let code = program.number(1)?;
        let low = code & 0x3f;
        let scaled = |offset: i64| offset.wrapping_mul(common.data);
        let restored = |register: u64| {
            let rules = &initial?.rules;
            Some(usize::try_from(register).ok().and_then(|register| rules.get(register)).cloned().unwrap_or(Rule::Same))
        };
        let register = |number: u64| usize::try_from(number).ok().filter(|&number| number < COUNT);
        let advance = match code {
            0x40..=0x7f => Some(low),
            0x02 => Some(program.number(1)?),
            0x03 => Some(program.number(2)?),
            0x04 => Some(program.number(4)?),
            _ => None,
        };
        if let Some(advance) = advance {
            at = at.wrapping_add(advance.wrapping_mul(common.code));
            if at > target {
                return Some(state);
            }
            continue;
        }
        match code {
            0x00 => {}
            0x01 => {
                at = program.pointer(common.encoding, 0)?;
                if at > target {
                    return Some(state);
                }
            }
            0x80..=0xbf => {
                let offset = program.unsigned_leb()? as i64;
                state.set(low, Rule::At(scaled(offset)));
            }
            0xc0..=0xff => state.set(low, restored(low)?),
            0x05 => {
                let number = program.unsigned_leb()?;
                let offset = program.unsigned_leb()? as i64;
                state.set(number, Rule::At(scaled(offset)));
            }
            0x06 => {
                let number = program.unsigned_leb()?;
                state.set(number, restored(number)?);
            }
            0x07 => state.set(program.unsigned_leb()?, Rule::Lost),
            0x08 => state.set(program.unsigned_leb()?, Rule::Same),
            0x09 => {
                let number = program.unsigned_leb()?;
                let other = register(program.unsigned_leb()?)?;
                state.set(number, Rule::Register(other));
            }
            0x0a => {
                if kept.len() == 64 {
                    return None;
                }
                spend(steps, COUNT as u64)?;
                kept.push(state.clone());
            }
            0x0b => state = kept.pop()?,
            0x0c => {
                let number = register(program.unsigned_leb()?)?;
                state.frame = Frame::Register(number, program.unsigned_leb()? as i64);
            }
            0x0d => {
                let number = register(program.unsigned_leb()?)?;
                let Frame::Register(_, offset) = state.frame else {
                    return None;
                };
                state.frame = Frame::Register(number, offset);
            }
            0x0e | 0x13 => {
                let offset =
                    if code == 0x0e { program.unsigned_leb()? as i64 } else { scaled(program.signed_leb()?) };
                let Frame::Register(number, _) = state.frame else {
                    return None;
                };
                state.frame = Frame::Register(number, offset);
            }
            0x0f => state.frame = Frame::Expression(expression(&mut program)?),
            0x10 => {
                let number = program.unsigned_leb()?;
                state.set(number, Rule::AtExpression(expression(&mut program)?));
            }
            0x11 => {
                let number = program.unsigned_leb()?;
                state.set(number, Rule::At(scaled(program.signed_leb()?)));
            }
            0x12 => {
                let number = register(program.unsigned_leb()?)?;
                state.frame = Frame::Register(number, scaled(program.signed_leb()?));
            }
            0x14 => {
                let number = program.unsigned_leb()?;
                state.set(number, Rule::Is(scaled(program.unsigned_leb()? as i64)));
            }
            0x15 => {
                let number = program.unsigned_leb()?;
                state.set(number, Rule::Is(scaled(program.signed_leb()?)));
            }
            0x16 => {
                let number = program.unsigned_leb()?;
                state.set(number, Rule::IsExpression(expression(&mut program)?));
            }
            // The return address is signed from here on, or no longer: the upper bits are taken off in any case.
            0x2d => {}
            // How much of the stack the arguments take, which a frame's address has in it already.
            0x2e => drop(program.unsigned_leb()?),
            0x2f => {
                let number = program.unsigned_leb()?;
                let offset = program.unsigned_leb()? as i64;
                state.set(number, Rule::At(scaled(offset).wrapping_neg()));
            }
            _ => return None,
        }
    }
    Some(state)
}
fn expression(program: &mut Reader<'_>) -> Option<Rc<[u8]>> {
    let length = program.unsigned_leb()?;
    program.take(length).map(Rc::from)
}

/// The value of an expression, whose stack begins with `first`.
pub fn evaluate(
    expression: &[u8],
    first: Option<u64>,
    registers: &[Option<u64>; COUNT],
    word: &mut dyn FnMut(u64) -> Option<u64>,
    steps: &mut u64,
) -> Option<u64> {
    let mut program = Reader { bytes: expression, address: 0 };
    let mut stack: Vec<u64> = first.into_iter().collect();
    // No expression of a frame needs many steps, and one that goes back must end as well.
    for _ in 0..1000 {
        if program.bytes.is_empty() {
            return stack.pop();
        }
        if stack.len() > 64 {
            return None;
        }
        spend(steps, 1)?;
        let code = program.number(1)?;
        let register = |number: u64| *registers.get(usize::try_from(number).ok()?)?;
        let value = match code {
            // DW_OP_deref.
            0x06 => {
                // The kernel is asked for what is far from the last one.
                spend(steps, 100)?;
                word(stack.pop()?)?
            }
            0x08 => program.number(1)?,
            0x09 => program.signed(1)?,
            0x0a => program.number(2)?,
            0x0b => program.signed(2)?,
            0x0c => program.number(4)?,
            0x0d => program.signed(4)?,
            0x03 | 0x0e | 0x0f => program.number(8)?,
            0x10 => program.unsigned_leb()?,
            0x11 => program.signed_leb()? as u64,
            // DW_OP_dup, _drop, _over, _pick, _swap, and _rot.
            0x12 => *stack.last()?,
            0x13 => {
                stack.pop()?;
                continue;
            }
            0x14 | 0x15 => {
                let from = if code == 0x14 { 1 } else { program.number(1)? as usize };
                *stack.iter().rev().nth(from)?
            }
            0x16 | 0x17 => {
                let count = if code == 0x16 { 2 } else { 3 };
                let from = stack.len().checked_sub(count)?;
                stack[from..].rotate_right(1);
                continue;
            }
            // DW_OP_abs, _neg, and _not.
            0x19 => (stack.pop()? as i64).wrapping_abs() as u64,
            0x1f => stack.pop()?.wrapping_neg(),
            0x20 => !stack.pop()?,
            0x23 => stack.pop()?.wrapping_add(program.unsigned_leb()?),
            0x1a..=0x1e | 0x21 | 0x22 | 0x24..=0x27 | 0x29..=0x2e => {
                let (b, a) = (stack.pop()?, stack.pop()?);
                let shift = u32::try_from(b).unwrap_or(u32::MAX);
                match code {
                    0x1a => a & b,
                    0x1b => (a as i64).checked_div(b as i64)? as u64,
                    0x1c => a.wrapping_sub(b),
                    0x1d => a.checked_rem(b)?,
                    0x1e => a.wrapping_mul(b),
                    0x21 => a | b,
                    0x22 => a.wrapping_add(b),
                    0x24 => a.checked_shl(shift).unwrap_or(0),
                    0x25 => a.checked_shr(shift).unwrap_or(0),
                    0x26 => (a as i64 >> shift.min(63)) as u64,
                    0x27 => a ^ b,
                    0x29 => u64::from(a == b),
                    0x2a => u64::from(a as i64 >= b as i64),
                    0x2b => u64::from(a as i64 > b as i64),
                    0x2c => u64::from(a as i64 <= b as i64),
                    0x2d => u64::from((a as i64) < b as i64),
                    _ => u64::from(a != b),
                }
            }
            // DW_OP_bra and _skip.
            0x28 | 0x2f => {
                let offset = program.signed(2)? as i64;
                if code == 0x2f || stack.pop()? != 0 {
                    let at = i64::try_from(program.address).ok()?.checked_add(offset)?;
                    let rest = expression.get(usize::try_from(at).ok()?..)?;
                    program = Reader { bytes: rest, address: at as u64 };
                }
                continue;
            }
            0x30..=0x4f => code - 0x30,
            0x50..=0x6f => register(code - 0x50)?,
            0x70..=0x8f => register(code - 0x70)?.wrapping_add(program.signed_leb()? as u64),
            0x90 => register(program.unsigned_leb()?)?,
            0x92 => {
                let number = program.unsigned_leb()?;
                register(number)?.wrapping_add(program.signed_leb()? as u64)
            }
            0x96 => continue,
            _ => return None,
        };
        stack.push(value);
    }
    None
}
