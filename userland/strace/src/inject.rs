//! What -e inject= changes in a call.
use crate::options::{about, error_number, refuse, time, Refusal};
use crate::sets::{decimal, signal, Calls};

/// What a call that is not made returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Error(u16),
    Value(u64),
}

/// Bytes for the memory that one of the arguments points to.
type Poke = (usize, Vec<u8>);

#[derive(Clone, Debug)]
pub struct Injection {
    pub calls: Calls,
    pub answer: Option<Answer>,
    pub signal: Option<i32>,
    /// The call that is made in place of the one that is left out.
    pub instead: Option<u32>,
    /// In nanoseconds.
    pub delay_enter: Option<u64>,
    pub delay_exit: Option<u64>,
    pub poke_enter: Vec<Poke>,
    pub poke_exit: Vec<Poke>,
    first: u32,
    last: u32,
    step: u32,
}

impl Injection {
    /// `calls[:error=ERROR|:retval=VALUE][:signal=SIGNAL]...[:when=FIRST[..LAST][+[STEP]]]`
    pub fn parse(qualifier: &str, text: &[u8]) -> Result<Self, Refusal> {
        let mut parts = text.split(|&byte| byte == b':');
        let names = parts.next().unwrap_or_default();
        if names.split(|&byte| byte == b',').any(|name| name.ends_with(b"@32")) {
            return refuse(about("the calls of 32-bit programs cannot be changed: '", names, "'"));
        }
        let calls = Calls::parse(names)?;
        let mut injection = Self {
            calls,
            answer: None,
            signal: None,
            instead: None,
            delay_enter: None,
            delay_exit: None,
            poke_enter: Vec::new(),
            poke_exit: Vec::new(),
            first: 1,
            last: u32::MAX,
            step: 1,
        };
        let is_fault = qualifier == "fault";
        let good = parts.all(|part| injection.part(part, is_fault).is_some());
        if is_fault && injection.answer.is_none() {
            // ENOSYS.
            injection.answer = Some(Answer::Error(38));
        }
        let does_something = injection.answer.is_some()
            || injection.signal.is_some()
            || injection.delay_enter.is_some()
            || injection.delay_exit.is_some()
            || !injection.poke_enter.is_empty()
            || !injection.poke_exit.is_empty();
        if good && does_something {
            Ok(injection)
        } else {
            refuse(about(&format!("invalid {qualifier} argument '"), text, "'"))
        }
    }

    fn part(&mut self, part: &[u8], is_fault: bool) -> Option<()> {
        let at = part.iter().position(|&byte| byte == b'=')?;
        let value = &part[at + 1..];
        match &part[..at] {
            b"error" if self.answer.is_none() => self.answer = Some(Answer::Error(error_number(value)?)),
            b"retval" if self.answer.is_none() && !is_fault => {
                let text = std::str::from_utf8(value).ok()?;
                let number = match text.strip_prefix("0x") {
                    Some(digits) => u64::from_str_radix(digits, 16).ok()?,
                    None => text.parse::<i64>().map(|value| value as u64).or_else(|_| text.parse()).ok()?,
                };
                self.answer = Some(Answer::Value(number));
            }
            b"signal" if self.signal.is_none() => {
                let number = decimal(value).or_else(|| signal(value))?;
                self.signal = Some((1..=64).contains(&number).then_some(number as i32)?);
            }
            b"syscall" => {
                let name = std::str::from_utf8(value).ok()?;
                let signature = crate::signatures::TABLE.iter().find(|signature| signature.name == name)?;
                if signature.class & crate::signatures::PURE == 0 {
                    return None;
                }
                self.instead = Some(bu_calls::number(name)?);
            }
            b"delay_enter" => self.delay_enter = Some(time(value)?),
            b"delay_exit" => self.delay_exit = Some(time(value)?),
            b"poke_enter" => self.poke_enter = pokes(value)?,
            b"poke_exit" => self.poke_exit = pokes(value)?,
            b"when" => self.when(value)?,
            _ => return None,
        }
        Some(())
    }

    fn when(&mut self, text: &[u8]) -> Option<()> {
        let text = std::str::from_utf8(text).ok()?;
        let number = |text: &str, most: u32| decimal(text.as_bytes()).filter(|n| (1..=most).contains(n));
        let (range, step) = match text.split_once('+') {
            Some((range, step)) => (range, Some(step)),
            None => (text, None),
        };
        match range.split_once("..") {
            Some((first, last)) => {
                self.first = number(first, 65535)?;
                self.last = number(last, 65534)?;
            }
            None => {
                self.first = number(range, 65535)?;
                self.last = if step.is_some() { u32::MAX } else { self.first };
            }
        }
        self.step = match step {
            None | Some("") => 1,
            Some(step) => number(step, 65535)?,
        };
        (self.last >= self.first).then_some(())
    }

    /// Whether it is for this invocation of a call, counted from 1.
    pub fn is_due(&self, count: u32) -> bool {
        (self.first..=self.last).contains(&count) && (count - self.first).is_multiple_of(self.step)
    }

    /// A value that the program takes for an error.
    pub fn looks_like_error(&self) -> Option<(u64, u64)> {
        match self.answer {
            Some(Answer::Value(value)) if value > u64::MAX - 4096 => Some((value.wrapping_neg(), value)),
            _ => None,
        }
    }
}

/// `@arg1=HEX,@arg2=HEX...`
fn pokes(text: &[u8]) -> Option<Vec<Poke>> {
    text.split(|&byte| byte == b',')
        .map(|part| {
            let part = std::str::from_utf8(part).ok()?.strip_prefix("@arg")?;
            let (argument, digits) = part.split_once('=')?;
            let argument = decimal(argument.as_bytes()).filter(|n| (1..=6).contains(n))?;
            if digits.is_empty() || !digits.len().is_multiple_of(2) || !digits.is_ascii() {
                return None;
            }
            let bytes = (0..digits.len()).step_by(2).map(|at| u8::from_str_radix(&digits[at..at + 2], 16).ok());
            Some((argument as usize - 1, bytes.collect::<Option<Vec<u8>>>()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn due(when: &str) -> Vec<u32> {
        let text = format!("getpid:error=EIO:when={when}");
        let injection = Injection::parse("inject", text.as_bytes()).ok().unwrap();
        (1..12).filter(|&count| injection.is_due(count)).collect()
    }

    #[test]
    fn invocations_are_chosen() {
        assert_eq!(due("3"), [3]);
        assert_eq!(due("8+"), [8, 9, 10, 11]);
        assert_eq!(due("2+4"), [2, 6, 10]);
        assert_eq!(due("2..4"), [2, 3, 4]);
        assert_eq!(due("2..9+3"), [2, 5, 8]);
    }

    #[test]
    fn wrong_injections_are_refused() {
        for bad in [
            "read", "read@32:error=EIO", "read:foo=1", "read:error=NO", "read:error=0", "read:error=4096", "read:error=EIO:retval=1",
            "read:error=EIO:when=0", "read:error=EIO:when=5..3", "read:signal=99", "read:delay_enter=x",
            "read:syscall=read:error=EIO", "read:poke_enter=x", "read:poke_enter=@arg7=00", "read:poke_exit=@arg1=0",
        ] {
            assert!(Injection::parse("inject", bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
