//! Receivers without a port: what each says at a time that is known, and what
//! comes of bytes that nobody meant.
use super::*;

/// 2026-12-31 23:59:58 UTC, and of the week that began on December 27.
const NOW: i64 = 1_798_761_598 * NS;
/// The time of this host when the text came, which is 250 ms late.
const AT: i64 = NOW - 250_000_000;

fn device(line: &str) -> Device {
    let mut commands = crate::config::line(format!("refclock {line}").as_bytes()).unwrap();
    match commands.pop() {
        Some(crate::config::Command::Source(source)) => source.clock.unwrap(),
        other => panic!("{line}: {other:?}"),
    }
}
/// What a driver says of some bytes, and the bytes that it sent.
fn talk(line: &str, bytes: &[u8]) -> (Vec<Word>, Vec<u8>) {
    let (tell, words) = mpsc::channel();
    let mut talk = Talk::new(tell);
    let mut driver = device(line).driver().unwrap();
    driver.start(&mut talk);
    driver.poll(&mut talk);
    driver.second(1, &mut talk);
    talk.fired = if std::mem::take(&mut talk.fire) { AT } else { 0 };
    bytes.iter().for_each(|byte| driver.take(*byte, AT, &mut talk));
    (words.try_iter().filter(|word| !matches!(word, Word::Line(_) | Word::Count(_))).collect(), talk.out)
}
/// How far ahead the receiver was in milliseconds, or what was wrong.
fn heard(line: &str, bytes: &[u8]) -> Vec<Result<(i64, u8), Wrong>> {
    let one = |word| match word {
        Word::Time(offset, leap, gps) => Ok(((offset - if gps { AHEAD * NS } else { 0 }) / 1_000_000, leap)),
        Word::Wrong(what) => Err(what),
        other => panic!("{line}: {other:?}"),
    };
    talk(line, bytes).0.into_iter().map(one).collect()
}
fn nmea(body: &str) -> Vec<u8> {
    let sum = body.bytes().fold(0, |sum, byte| sum ^ byte);
    format!("${body}*{sum:02X}\r\n").into_bytes()
}
fn tsip(data: &[&[u8]]) -> Vec<u8> {
    let mut out = vec![0x10];
    for byte in data.concat() {
        out.extend(std::iter::repeat_n(byte, if byte == 0x10 { 2 } else { 1 }));
    }
    out.extend([0x10, 3]);
    out
}
/// The time of an HP 58503A after its prompt, with five signs about its state.
fn hp(time: &str, state: &str) -> Vec<u8> {
    let body = format!("T2{time}{state}");
    let sum = body.bytes().fold(0u8, |sum, byte| sum.wrapping_add(byte));
    format!("scpi > {body}{sum:02X}\r\nscpi > ").into_bytes()
}
fn taip() -> Vec<u8> {
    let body = ">RTM2359580003112202618106100000;*";
    format!("{body}{:02X}<", body.bytes().fold(0, |sum, byte| sum ^ byte)).into_bytes()
}
/// Primary and supplemental packets of a ThunderBolt.
fn thunder(flags: u8, state: u8, alone: u32) -> Vec<u8> {
    let first = [&[0x8f, 0xab, 0, 0, 0, 0, 0, 0, 0, 18, flags, 58, 59, 23, 31, 12][..], &2026u16.to_be_bytes()];
    let mut second = vec![0x8f, 0xac, 7, state, 100];
    second.extend(alone.to_be_bytes());
    second.resize(69, 0);
    [tsip(&first), tsip(&[&second])].concat()
}
/// 8F-AD with a part of a second, a state, and the bits about UTC.
fn event(count: u16, part: f64, state: u8, bits: u8) -> Vec<u8> {
    let (count, part, year) = (count.to_be_bytes(), part.to_be_bytes(), 2026u16.to_be_bytes());
    tsip(&[&[0x8f, 0xad], &count, &part, &[23, 59, 58, 31, 12], &year, &[state, bits, 0xff, 0xff]])
}
/// 46 and 41: the health, the week, its seconds, and the difference to UTC.
fn position(state: u8, ahead: f32) -> Vec<u8> {
    // Day 4 of the week 2451.
    let seconds = (4 * 86400 + 86398 + 18) as f32;
    let time = tsip(&[&[0x41], &seconds.to_be_bytes(), &2451i16.to_be_bytes(), &ahead.to_be_bytes()]);
    [tsip(&[&[0x46, state, 0]]), time].concat()
}

#[test]
fn what_each_receiver_says() {
    let good = Ok((250, 0));
    let text = |text: &str| text.as_bytes().to_vec();
    let mut changed = nmea("GPRMC,235958,A,1,N,1,W,0,0,311226,,");
    changed[8] = b'2';
    let cases: Vec<(&str, Vec<u8>, Vec<Result<(i64, u8), Wrong>>)> = vec![
        ("nmea", nmea("GPRMC,235958.00,A,1,N,1,W,0,0,311226,,"), vec![good]),
        // Ten bits for the weeks end in 19.6 years.
        ("nmea", nmea("GPRMC,235958,A,1,N,1,W,0,0,170507,,"), vec![good]),
        ("nmea", nmea("GNGGA,235958.500,1,N,1,W,1,05,2.0,17.0,M,-25.7,M,,0000"), vec![Ok((750, 0))]),
        ("nmea", nmea("GPGLL,1,N,1,W,235958,A"), vec![good]),
        ("nmea", nmea("GPZDA,235958,31,12,2026,00,00"), vec![good]),
        ("nmea", nmea("GPZDG,000016.00,01,01,2027,4.5,1"), vec![good]),
        ("nmea", nmea("PGRMF,1,2,311226,235958,18,1,N,1,W,A,2,0,0,1,1"), vec![good]),
        ("nmea", nmea("GPRMC,235958,V,1,N,1,W,0,0,311226,,"), vec![Err(Wrong::Signal)]),
        ("nmea", nmea("GPRMC,235958,A,1,N,1,W,0,0,321226,,"), vec![Err(Wrong::Date)]),
        // One digit changed on the way.
        ("nmea", changed, vec![Err(Wrong::Format)]),
        ("nmea", text("$GPRMC,235958,A,1,N,1,W,0,0,311226,,\r\n"), vec![Err(Wrong::Format)]),
        // One a second is enough, and the mode says which.
        ("nmea", [nmea("GPGLL,1,N,1,W,235958,A"), nmea("GPZDA,235958,31,12,2026,,")].concat(), vec![good]),
        ("nmea mode 8", nmea("GPGLL,1,N,1,W,235958,A"), vec![]),
        ("spectracom", text("\r\n  26 365 23:59:58.000 LS\r\n"), vec![Ok((250, 1))]),
        ("spectracom", text("\r\n   365 23:59:58  TZ=00\r\n"), vec![good]),
        ("spectracom", text("\r\n? 26 365 23:59:58.000  S\r\n"), vec![Err(Wrong::Signal)]),
        ("arbiter", text("\r\n  26 365 23:59:58.000   \r\n"), vec![good]),
        ("arbiter", text("\r\nF\r\n  26 365 23:59:58.000   \r\n"), vec![Err(Wrong::Signal)]),
        ("arbiter", text("\r\n? 26 365 23:59:58.000   \r\n"), vec![Err(Wrong::Signal)]),
        ("hpgps", hp("20261231235958", "30+00"), vec![Ok((250, 1))]),
        ("hpgps", [text("scpi > +1,+0\r\n"), hp("20270101005958", "30000")].concat(), vec![good]),
        ("hpgps", text("scpi > T2202612312359583000055\r\n"), vec![Err(Wrong::Format)]),
        ("zyfer", text("!TIME,2026,365,23,59,58,2,4,1\r\n"), vec![good]),
        ("zyfer", text("!TIME,2027,001,00,00,16,1,4,1\r\n"), vec![good]),
        ("zyfer", text("!TIME,2026,365,23,59,58,2,9,0\r\n"), vec![Err(Wrong::Signal)]),
        ("jjy subtype 1", text("08:59:58\r\n2027/01/01 FRI\r\n08:59:58\r\n"), vec![good]),
        // Midnight came between the answers.
        ("jjy subtype 5", text("23:59:59\r\n2027/01/01\r\n00:00:00\r\n"), vec![]),
        ("jjy subtype 2", text("\x02J27010150859582\x03"), vec![Ok((450, 0))]),
        ("jjy subtype 3", text("27010150859580000\r"), vec![Ok((-250, 0))]),
        ("jjy subtype 4", text("OK 27/01/01 5 08:59:58\r"), vec![good]),
        ("jjy subtype 6", b"\x022701015085958\x03\x02\xe5\x03".to_vec(), vec![good]),
        ("generic", text("\x02D:01.01.27;T:5;U:00.59.58;    \x03"), vec![good]),
        ("generic", text("\x02D:01.01.27;T:5;U:00.59.58;#*  \x03"), vec![Err(Wrong::Signal)]),
        ("generic subtype 22", text("\x02D:01.01.27;T:5;U:00.59.58;#*  \x03"), vec![good]),
        ("generic subtype 7", text("\x0231.12.26; 4; 23:59:58; U    A \x03"), vec![Ok((250, 1))]),
        ("generic subtype 7", text("\x0201.01.27; 5; 00:59:58; +01:00;        ; 5N 9E 1m\x03"), vec![good]),
        ("generic subtype 3", text("27-01-01-00-59-58-00\r"), vec![good]),
        ("generic subtype 3", text("27-01-01-01-59-58-01\r"), vec![good]),
        ("generic subtype 3", text("27-01-01-00-59-58-04\r"), vec![Err(Wrong::Signal)]),
        ("generic subtype 4", vec![0, 59, 58, 0, 1, 1, 27, 3, 8, 0, 0xfc], vec![good]),
        ("generic subtype 9", taip(), vec![good]),
        ("generic subtype 10", position(0, 18.0), vec![good]),
        ("generic subtype 12", text("\x02CC235958311226\n\r\x03"), vec![good]),
        ("generic subtype 12", text("\x0204235958311226\n\r\x03"), vec![Err(Wrong::Signal)]),
        ("generic subtype 13", text("T:26:12:31:4:23:59:58\r\n"), vec![good]),
        ("generic subtype 15", text("\x028595321321624\x03"), vec![good]),
        ("trimble subtype 2", thunder(3, 0, 0), vec![good]),
        ("trimble subtype 5", thunder(3, 0, 0), vec![good]),
        ("trimble subtype 2", thunder(2, 0, 0), vec![Err(Wrong::Signal)]),
        ("trimble subtype 2", thunder(3, 2, 60), vec![Err(Wrong::Signal)]),
        ("trimble subtype 2 time2 60", thunder(3, 2, 60), vec![good]),
        ("trimble subtype 2 time2 60", thunder(3, 2, 61), vec![Err(Wrong::Signal)]),
        ("trimble", event(1, 0.5, 0, 0x21), vec![Ok((750, 1))]),
        ("trimble", event(1, 0.5, 9, 1), vec![Err(Wrong::Signal)]),
        ("trimble", event(0, 0.0, 0, 1), vec![]),
        ("trimble subtype 6", position(0, 18.0), vec![good]),
        ("trimble subtype 7", position(0, 18.0), vec![good]),
        ("trimble subtype 7", position(8, 18.0), vec![Err(Wrong::Signal)]),
        ("trimble subtype 7", position(0, 0.0), vec![Err(Wrong::Signal)]),
    ];
    for (line, bytes, wanted) in cases {
        assert_eq!(heard(line, &bytes), wanted, "{line}: {}", shown(&bytes));
    }
}

#[test]
fn pulses_of_dcf77() {
    // The minute of 2027-01-01 01:00 CET, whose marks begin at 00:59:00.
    let mut bits = [0; 59];
    let mut put = |at: usize, value: u32, count: usize| {
        let digits = value / 10 << 4 | value % 10;
        (0..count).for_each(|n| bits[at + n] = (digits >> n & 1) as u8);
    };
    let fields = [(18, 1, 1), (20, 1, 1), (21, 0, 7), (29, 1, 6), (36, 1, 6), (42, 5, 3), (45, 1, 5), (50, 27, 8)];
    fields.into_iter().for_each(|(at, value, count)| put(at, value, count));
    for (parity, from) in [(28, 21), (35, 29), (58, 36)] {
        bits[parity] = bits[from..parity].iter().sum::<u8>() % 2;
    }
    let play = |bits: &[u8]| {
        let (tell, words) = mpsc::channel();
        let mut talk = Talk::new(tell);
        let mut driver = device("generic subtype 5").driver().unwrap();
        // One minute that began before this, all of the next, and two pulses.
        let minute = bits.iter().enumerate().map(|(second, bit)| (second as i64, *bit));
        let marks = [(-3, 0), (-2, 1)].into_iter().chain(minute).chain([(60, 0), (61, 0)]);
        for (second, bit) in marks {
            driver.take(if bit == 0 { 0xf0 } else { 0 }, NOW - (58 - second) * NS, &mut talk);
        }
        words.try_iter().filter(|word| !matches!(word, Word::Line(_))).collect::<Vec<_>>()
    };
    // The receiver was right, so nothing is between it and this host.
    assert_eq!(play(&bits), [Word::Time(0, 0, false), Word::Time(0, 0, false)]);
    bits[21] ^= 1;
    assert_eq!(play(&bits), [Word::Wrong(Wrong::Format)]);
}

#[test]
fn nothing_that_comes_is_too_much() {
    let lines = ["nmea", "spectracom", "arbiter", "hpgps", "zyfer", "jjy subtype 1", "jjy subtype 2",
        "jjy subtype 3", "jjy subtype 4", "jjy subtype 6", "generic", "generic subtype 3",
        "generic subtype 4", "generic subtype 5", "generic subtype 7", "generic subtype 9",
        "generic subtype 10", "generic subtype 12", "generic subtype 13", "generic subtype 15",
        "trimble", "trimble subtype 2", "trimble subtype 6", "trimble subtype 7"];
    let seeds = [nmea("GPRMC,235958.00,A,1,N,1,W,0,0,311226,,"), nmea("GPZDA,235958,31,12,2026,00,00"),
        b"\r\n  26 365 23:59:58.000 LS\r\n".to_vec(), hp("20261231235958", "30000"),
        b"!TIME,2026,365,23,59,58,2,4,1\r\n".to_vec(), b"08:59:58\r\n2027/01/01\r\n08:59:58\r\n".to_vec(),
        b"\x02J27010150859582\x03".to_vec(), b"OK 27/01/01 5 08:59:58\r".to_vec(),
        b"\x02D:01.01.27;T:5;U:00.59.58;    \x03".to_vec(), b"\x0231.12.26; 4; 23:59:58; +01:00;    \x03".to_vec(),
        b"27-01-01-00-59-58-00\r".to_vec(), taip(),
        b"\x02CC235958311226\n\r\x03".to_vec(), b"T:26:12:31:4:23:59:58\r\n".to_vec(),
        b"\x028595321321624\x03".to_vec(), thunder(3, 0, 0), event(1, 0.5, 0, 1), position(0, 18.0)];
    bu_damage::run("clocks", 20_000, 1 << 20, &seeds, |bytes| {
        for line in lines {
            // Whatever is said has a time that a clock can have.
            for word in talk(line, bytes).0 {
                if let Word::Time(offset, leap, _) = word {
                    assert!(offset.abs() < i64::MAX / 2 && leap < 3, "{line}: {}", shown(bytes));
                }
            }
        }
        text::hidden(bytes);
    });
}
#[test]
fn a_poll_takes_the_middle_of_what_was_heard() {
    let mut unit = Unit::open(device("local time1 0.5")).0;
    assert_eq!(unit.gather(), (None, None));
    assert_eq!((unit.status(), unit.state(), unit.silent), (0x11, "clk_no_reply", 1));
    for offset in [10, 11, 12, 900, -900] {
        unit.add(offset * 1_000_000, 0);
    }
    let measured = unit.gather().0.unwrap();
    assert!((measured.offset - 0.511).abs() < 1e-9, "{measured:?}");
    assert!((measured.jitter - 0.000_816).abs() < 1e-6, "{measured:?}");
    assert_eq!((unit.status(), unit.is_ready()), (0x20, false));
    // The place of the user is not for everybody.
    let line = nmea("GPRMC,235958.00,A,3726.0785,N,12212.2605,W,0,0,311226,,");
    assert_eq!(text::hidden(&line), b"$GPRMC,235958.00,A,_,_,_,_,0,0,311226,,");
}
#[test]
fn why_a_receiver_does_not_come_back_is_told_once() {
    let path = std::env::temp_dir().join(format!("ntpd-gone-{}", std::process::id()));
    let how = device("nmea").driver().unwrap().port();
    let port = Port { path: path.clone(), how, signals: (None, None), by_data: false };
    // It is away, and then something is there that cannot be opened.
    let mut told = Vec::new();
    let mut again = || port.again(&mut told).unwrap_err().is_some();
    assert_eq!([again(), again()], [true, false]);
    std::fs::create_dir(&path).unwrap();
    assert_eq!([again(), again()], [true, false]);
    std::fs::remove_dir(&path).unwrap();
    assert!(!again());
}
#[cfg(target_os = "linux")]
#[test]
fn a_receiver_that_comes_back_is_found_between_orders() {
    let mut own = device("nmea");
    let path = std::env::temp_dir().join(format!("ntpd-back-{}", std::process::id()));
    own.path = Some(path.clone());
    let mut unit = Unit::open(own).0;
    // The daemon gives an order each second with minpoll 0, which is more often than the thread tries.
    std::os::unix::fs::symlink("/dev/ptmx", &path).unwrap();
    let end = Instant::now() + 2 * AGAIN;
    let mut back = false;
    while !back && Instant::now() < end {
        unit.gather();
        std::thread::sleep(Duration::from_millis(500));
        back = unit.hear(0).log.iter().any(|text| text.contains("again"));
    }
    std::fs::remove_file(path).unwrap();
    assert!(back);
}
