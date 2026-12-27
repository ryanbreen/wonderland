//! A writer that keeps a transfer at or below an average rate.
use std::{
    io::{self, Write},
    thread,
    time::{Duration, Instant},
};

/// The shortest pause.
const SHORT: Duration = Duration::from_millis(10);

/// The rate of a transfer, and how far it is.
#[derive(Clone)]
pub struct Pace {
    /// Bytes for each second, or None for no limit.
    rate: Option<u64>,
    /// When the transfer has to end.
    deadline: Option<Instant>,
    start: Instant,
    written: u64,
    /// How many more bytes go out at once, though they count.
    lead: usize,
}
impl Pace {
    pub fn new(rate: Option<u64>, deadline: Option<Instant>) -> Self {
        Self {
            rate: rate.filter(|rate| *rate > 0),
            deadline,
            start: Instant::now(),
            written: 0,
            lead: 0,
        }
    }
    /// The average counts from this time on.
    pub fn since(mut self, start: Instant) -> Self {
        self.start = start;
        self
    }
    /// Let the bytes of the first second go out at once, if there is a rate, and
    /// tell how many that is.
    pub fn ahead(&mut self) -> Option<usize> {
        self.lead = usize::try_from(self.rate?).unwrap_or(usize::MAX);
        Some(self.lead)
    }
    fn left(&self) -> Option<Duration> {
        let left = |end: Instant| end.saturating_duration_since(Instant::now());
        self.deadline.map(left)
    }
    /// Wait for as long as the rate asks after what went before, and write a part of the
    /// data. Nothing waits behind the last part.
    pub fn write(
        &mut self,
        data: &[u8],
        write: impl FnOnce(&[u8]) -> io::Result<usize>,
    ) -> io::Result<usize> {
        if self.left().is_some_and(|left| left.is_zero()) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let Some(rate) = self.rate else {
            return write(data);
        };
        if self.lead > 0 {
            let n = write(&data[..data.len().min(self.lead)])?;
            self.lead -= n;
            self.written += n as u64;
            return Ok(n);
        }
        let due =
            Duration::try_from_secs_f64(self.written as f64 / rate as f64).unwrap_or(Duration::MAX);
        let pause = due.saturating_sub(self.start.elapsed());
        // A high rate asks for many short ones. They add up to one that is worth a sleep.
        if pause >= SHORT {
            if let Some(left) = self.left().filter(|left| *left <= pause) {
                thread::sleep(left);
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(pause);
        }
        // Small steps keep the pauses short and the rate even.
        let step = usize::try_from(rate / 4).unwrap_or(usize::MAX).max(1);
        let n = write(&data[..data.len().min(step)])?;
        self.written += n as u64;
        Ok(n)
    }
}

pub struct Paced<W> {
    out: W,
    pace: Pace,
    /// Whether what waits still goes out when the time is over.
    whole: bool,
    /// They did.
    over: bool,
}
impl<W: Write> Paced<W> {
    pub fn new(out: W, rate: Option<u64>, deadline: Option<Instant>) -> Self {
        let pace = Pace::new(rate, deadline);
        Self {
            out,
            pace,
            whole: false,
            over: false,
        }
    }
    /// The bytes are here already, and only the rate holds them. So none is lost at the
    /// deadline.
    pub fn whole(mut self) -> Self {
        self.whole = true;
        self
    }
    /// The average counts from this time on.
    pub fn since(mut self, start: Instant) -> Self {
        self.pace = self.pace.since(start);
        self
    }
}
impl<W: Write> Write for Paced<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.over {
            // A BufWriter gives the bytes of a failed write once more when it goes.
            return Err(io::ErrorKind::TimedOut.into());
        }
        let result = self.pace.write(data, |data| self.out.write(data));
        if self.whole && matches!(&result, Err(e) if e.kind() == io::ErrorKind::TimedOut) {
            self.over = true;
            self.out.write_all(data)?;
        }
        result
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

#[test]
fn rate_and_deadline() {
    let start = Instant::now();
    let mut out = Paced::new(Vec::new(), Some(1000), None);
    out.write_all(&[7; 501]).unwrap();
    assert!(start.elapsed() >= Duration::from_millis(490));
    assert_eq!(out.out, [7; 501]);
    // What fits into the time is a success, and no pause comes after it.
    let end = Instant::now() + Duration::from_millis(50);
    let mut out = Paced::new(io::sink(), Some(1000), Some(end));
    out.write_all(&[7; 250]).unwrap();
    assert!(Instant::now() < end);
    // What the time before allows goes out at once.
    let before = Instant::now() - Duration::from_secs(1);
    let mut out = Paced::new(io::sink(), Some(1000), None).since(before);
    let start = Instant::now();
    out.write_all(&[7; 1000]).unwrap();
    assert!(start.elapsed() < Duration::from_millis(500));
    let mut pace = Pace::new(Some(1000), None);
    assert_eq!(pace.ahead(), Some(1000));
    let start = Instant::now();
    assert_eq!(pace.write(&[7; 1100], |data| Ok(data.len())).unwrap(), 1000);
    assert!(start.elapsed() < Duration::from_millis(500));
    pace.write(&[7; 100], |data| Ok(data.len())).unwrap();
    assert!(start.elapsed() >= Duration::from_millis(990));
    assert_eq!(Pace::new(None, None).ahead(), None);
    let end = Instant::now() + Duration::from_millis(50);
    let mut late = Paced::new(io::sink(), Some(10), Some(end));
    let error = late.write_all(&[0; 1000]).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    // What has come goes out all the same, where the caller asks for that.
    let mut late = Paced::new(Vec::new(), Some(10), Some(end)).whole();
    let error = late.write_all(&[7; 1000]).unwrap_err();
    assert_eq!(
        (error.kind(), late.out.len()),
        (io::ErrorKind::TimedOut, 1000)
    );
    // They go out only once, also when a buffer in front tries again.
    assert!(late.write_all(&[7; 1000]).is_err());
    assert_eq!(late.out, [7; 1000]);
    // A deadline that is closer than the shortest pause counts too.
    let end = Instant::now() + SHORT / 2;
    let mut late = Paced::new(io::sink(), Some(100), Some(end));
    let error = late.write_all(&[0; 1000]).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
}
