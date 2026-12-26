//! Powers to a whole number of any size, in bounded time and memory.
use super::{Nat, Number};

/// A power, or the sign of one that is too large to write out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Power {
    Number(Number),
    Infinite { negative: bool },
}

/// Digits times a power of ten, without zeros at the end.
#[derive(Clone)]
struct Float {
    digits: Nat,
    place: i64,
}

impl Float {
    /// The nearest number with at most WIDTH digits.
    fn new(mut digits: Nat, mut place: i64, width: usize) -> Self {
        let extra = digits.len().saturating_sub(width);
        if extra != 0 {
            let up = digits.digit(extra - 1) >= 5;
            digits = digits.drop_digits(extra);
            if up {
                digits = digits.add(&Nat::small(1));
            }
            place += extra as i64;
        }
        let zeros = (0..digits.len()).take_while(|&i| digits.digit(i) == 0);
        let zeros = zeros.count();
        if zeros != 0 {
            digits = digits.drop_digits(zeros);
            place += zeros as i64;
        }
        Self { digits, place }
    }
    fn is_one(&self) -> bool {
        self.place == 0 && self.digits == Nat::small(1)
    }
    /// The digits before the point, or minus the zeros right after it.
    fn order(&self) -> i64 {
        self.digits.len() as i64 + self.place
    }
    fn log10(&self) -> f64 {
        let below = self.digits.len().saturating_sub(17);
        let top = self.digits.drop_digits(below).to_u64().unwrap_or(1);
        (top as f64).log10() + below as f64 + self.place as f64
    }
}

impl Number {
    /// The digits before the point, or minus the zeros right after it. None for zero.
    pub fn order(&self) -> Option<i64> {
        (!self.is_zero()).then(|| self.mag.len() as i64 - self.scale as i64)
    }

    /// This number to a whole EXPONENT, or None if the exponent is a fraction.
    ///
    /// A whole number to a positive one is exact. Other powers have DIGITS digits. What
    /// takes more than LONGEST digits to write out is infinite or zero. The size and the
    /// sign come from the exact operands, before the memory for a result is taken.
    pub fn whole_power(&self, exponent: &Self, digits: usize, longest: usize) -> Option<Power> {
        if !exponent.mag.low_digits(exponent.scale).zero() {
            return None;
        }
        let count = exponent.mag.drop_digits(exponent.scale);
        let negative = self.negative && count.digit(0) % 2 == 1;
        let infinite = Some(Power::Infinite { negative });
        let number = |mag, scale| Some(Power::Number(Self::new(negative, mag, scale)));
        if count.zero() {
            return number(Nat::small(1), 0);
        }
        if self.is_zero() {
            return if exponent.negative {
                infinite
            } else {
                number(Nat::default(), 0)
            };
        }
        let base = Float::new(self.mag.clone(), -(self.scale as i64), usize::MAX);
        if base.place >= 0 && !exponent.negative {
            if base.is_one() {
                return number(base.digits, 0);
            }
            let fits = |&n: &u64| n as f64 * base.log10() <= longest as f64;
            return match count.to_u64().filter(fits) {
                Some(n) => number(
                    base.digits
                        .pow(n as usize)
                        .shift(base.place as usize * n as usize),
                    0,
                ),
                None => infinite,
            };
        }
        // Each round can lose a unit in the last digit, and the power multiplies the loss.
        // An exponent with many more digits than the base takes the result past any limit.
        let width = digits + count.len().min(digits + 10) + 3;
        let base = Float::new(base.digits, base.place, width);
        let limit = longest as i64;
        let mut power = Float::new(Nat::small(1), 0, width);
        if !base.is_one() {
            for i in (0..count.len()).rev() {
                let digit = count.digit(i);
                power = Float::new(
                    power.digits.pow(10).mul(&base.digits.pow(digit.into())),
                    power.place * 10 + base.place * i64::from(digit),
                    width,
                );
                // From here on it only gets farther from one.
                if power.order().abs() > limit + 1 {
                    break;
                }
            }
        }
        if exponent.negative {
            let places = power.digits.len() + width;
            let one = Nat::small(1).shift(places);
            let place = -power.place - places as i64;
            power = Float::new(one.div_rem(&power.digits).0, place, digits);
        } else {
            power = Float::new(power.digits, power.place, digits);
        }
        if power.order() > limit {
            return infinite;
        }
        if power.order() <= -limit {
            return number(Nat::default(), 0);
        }
        match usize::try_from(power.place) {
            Ok(zeros) => number(power.digits.shift(zeros), 0),
            Err(_) => number(power.digits, power.place.unsigned_abs() as usize),
        }
    }
}

#[test]
fn whole_powers_of_any_size() {
    let n = |s: &str| s.parse::<Number>().unwrap();
    let small = format!("0.{}1", "0".repeat(9_999));
    let huge = format!("1{}1", "0".repeat(5_000));
    let near = format!("0.{}", "9".repeat(100));
    // What gawk -M 5.2.1 of Debian 13 gives, but for the digits past its precision and the
    // powers of more than 10 million digits.
    for (base, exponent, expected) in [
        ("2", "100", "1267650600228229401496703205376"),
        ("2.0", "10.00", "1024"),
        ("-3.0", "3.0", "-27"),
        ("-3", "-3", "-.037037037037037037"),
        ("2", "-3", ".125"),
        (".1", "-3", "1000"),
        ("-1.5", "3", "-3.375"),
        ("1.5", "0", "1"),
        ("0", "0", "1"),
        ("0", "5", "0"),
        ("0", "-1", "inf"),
        ("2", ".5", "none"),
        ("-1", "100000000000000000000.0", "1"),
        ("-1.00", "100000000000000000001.0", "-1"),
        ("-1", "-100000000000000000001", "-1"),
        ("-1", &huge, "-1"),
        ("-2", "100000000000000000001", "-inf"),
        ("-2", "100000000000000000000", "inf"),
        ("-.5", "-100000000000000000001", "-inf"),
        ("-.5", "100000000000000000001", "0"),
        ("2", "-100000000000000000001", "0"),
        (".5", &huge, "0"),
        // The bound is on the digits to write out, and those are few here.
        ("1.0000001", "100000000", "22026.4547815773066"),
        ("1.00000000000000000001", "0", "1"),
        (&near, "100000000000", "1"),
        // Too many digits on one side or the other.
        (&small, "-100000", "inf"),
        (&small, "100000", "0"),
        ("10", "10000000", "long"),
        ("10", "10000001", "inf"),
        ("10", "-10000000", "long"),
        ("10", "-10000001", "0"),
    ] {
        let power = n(base).whole_power(&n(exponent), 18, 10_000_000);
        let text = match power {
            None => "none".into(),
            Some(Power::Infinite { negative }) => if negative { "-inf" } else { "inf" }.into(),
            Some(Power::Number(n)) if n.order().is_some_and(|n| n.abs() > 9_999_998) => {
                "long".into()
            }
            Some(Power::Number(n)) => n.to_string(),
        };
        assert_eq!(text, expected, "{base:.30} ^ {exponent:.30}");
    }
    // A power far below one keeps its digits.
    let Some(Power::Number(tiny)) = n("2").whole_power(&n("-2000"), 18, 10_000_000) else {
        panic!()
    };
    assert_eq!(tiny.order(), Some(-602));
    assert!(tiny.to_string().ends_with("0870980981621721668"));
}
