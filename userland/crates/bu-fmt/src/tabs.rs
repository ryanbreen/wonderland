//! Explicit tab stops followed by either absolute or relative repeats.
pub struct Stops {
    points: Vec<usize>,
    repeat: Option<(usize, usize)>,
}

/// The stops of the options -t as they are read.
#[derive(Default)]
struct Reading {
    points: Vec<usize>,
    /// The sizes after / and +. A size of 0 counts as none.
    multiples: usize,
    steps: usize,
    errors: Vec<String>,
}
impl Reading {
    /// Read one list. A / or + counts for all that follows it in the list.
    fn list(&mut self, list: &[u8], quote: &impl Fn(&[u8]) -> String) {
        let (mut multiple, mut step) = (false, false);
        let mut rest = list;
        // A number is complete at a separator and at the end.
        let mut number = None;
        while let [c, after @ ..] = rest {
            match c {
                b',' | b' ' | b'\t' => self.stop(number.take(), multiple, step),
                b'/' | b'+' => {
                    if number.is_some() {
                        let (c, rest) = (char::from(*c), quote(rest));
                        self.errors
                            .push(format!("'{c}' specifier not at start of number: {rest}"));
                    }
                    multiple = *c == b'/';
                    step = !multiple;
                }
                b'0'..=b'9' => {
                    let end = rest.iter().position(|b| !b.is_ascii_digit());
                    let (digits, after) = rest.split_at(end.unwrap_or(rest.len()));
                    let value = digits.iter().try_fold(0isize, |n, b| {
                        n.checked_mul(10)?.checked_add(isize::from(b - b'0'))
                    });
                    if value.is_none() {
                        self.errors
                            .push(format!("tab stop is too large {}", quote(digits)));
                    }
                    number = value.map(isize::unsigned_abs);
                    rest = after;
                    continue;
                }
                _ => {
                    self.errors.push(format!(
                        "tab size contains invalid character(s): {}",
                        quote(rest)
                    ));
                    return;
                }
            }
            rest = after;
        }
        if self.errors.is_empty() {
            self.stop(number, multiple, step)
        }
    }

    fn stop(&mut self, number: Option<usize>, multiple: bool, step: bool) {
        let Some(n) = number else { return };
        let (size, mark) = match (multiple, step) {
            (true, _) => (&mut self.multiples, '/'),
            (_, true) => (&mut self.steps, '+'),
            _ => return self.points.push(n),
        };
        if *size != 0 {
            self.errors.push(format!(
                "'{mark}' specifier only allowed with the last value"
            ));
        }
        *size = n;
    }
}

impl Stops {
    /// The lists of all the options -t, or what is wrong with the first bad one.
    pub fn parse<'a>(
        lists: impl IntoIterator<Item = &'a [u8]>,
        quote: impl Fn(&[u8]) -> String,
    ) -> Result<Self, Vec<String>> {
        let mut all = Reading::default();
        for list in lists {
            all.list(list, &quote);
            if !all.errors.is_empty() {
                return Err(all.errors);
            }
        }
        let mut points = all.points;
        if points.contains(&0) {
            return Err(vec!["tab size cannot be 0".into()]);
        }
        if !points.is_sorted_by(|a, b| a < b) {
            return Err(vec!["tab sizes must be ascending".into()]);
        }
        let repeat = match (all.multiples, all.steps) {
            (0, 0) if points.len() <= 1 => Some((0, points.pop().unwrap_or(8))),
            (0, 0) => None,
            (n, 0) => Some((0, n)),
            (0, n) => Some((points.last().copied().unwrap_or(0), n)),
            _ => {
                let text = "'/' specifier is mutually exclusive with '+'";
                return Err(vec![text.into()]);
            }
        };
        Ok(Self { points, repeat })
    }
    pub fn next(&self, col: usize) -> Option<usize> {
        if let Some(&stop) = self.points.get(self.points.partition_point(|&n| n <= col)) {
            return Some(stop);
        }
        let (origin, step) = self.repeat?;
        col.checked_add(step - (col - origin) % step)
    }
}
