use crate::{modes, report, work::*};
use bu_sys::console::frame::{Color, Settings, DOUBLE, INTERLACED};
use std::ffi::OsStr;

const VGA: &str = "mode \"m\"\n geometry 640 480 640 960 16\n timings 39722 48 16 33 10 96 2\n";

fn read(text: &str) -> Result<Vec<modes::Entry>, String> {
    modes::read(text.as_bytes(), "file", true)
}

fn vga(options: &str) -> Settings {
    let modes = read(&format!("{VGA}{options}\nendmode")).unwrap();
    modes::find(&modes, OsStr::new("m")).unwrap()
}

fn after(line: &str, mut settings: Settings) -> Result<Settings, String> {
    let words: Vec<_> = line.split(' ').map(Into::into).collect();
    apply(&parse(&words).unwrap().changes, &mut settings).map(|()| settings)
}

#[test]
fn numbers_are_those_of_strtoul() {
    for (text, value, rest) in [
        ("640", 640, ""),
        (" +0x1Fg", 31, "g"),
        ("010", 8, ""),
        ("09", 0, "9"),
        ("0x", 0, "x"),
        ("-1", u32::MAX, ""),
        ("x", 0, "x"),
        ("", 0, ""),
        ("4294967297", 1, ""),
        ("99999999999999999999", u32::MAX, ""),
    ] {
        assert_eq!(number(text.as_bytes()), (value, rest.as_bytes()), "{text}");
    }
}

#[test]
fn a_mode_is_shown_as_the_file_has_it() {
    // Each line of the report, but for the frequencies, is one of the file's.
    let options = "hsync high\n vsync high\n csync high\n gsync high\n extsync true
        bcast true\n sync 0x140\n laced true\n nonstd 7\n grayscale true
        rgba 5/11,6/5,5/0,8/16";
    let mode = vga(options);
    let shown = report::mode(&mode);
    assert_eq!(
        shown,
        "\nmode \"640x480-120\"\n    # D: 25.175 MHz, H: 31.469 kHz, V: 119.881 Hz
    geometry 640 480 640 960 16\n    timings 39722 48 16 33 10 96 2
    hsync high\n    vsync high\n    csync high\n    gsync true\n    extsync true
    bcast true\n    sync 0x140\n    laced true\n    nonstd 7\n    accel true
    grayscale true\n    rgba 5/11,6/5,5/0,8/16\nendmode\n\n"
    );
    // What was off is off again, and a margin below 0 comes back too.
    let mut other = vga("accel false\n gsync false\n double true");
    other.timings[1] = 40u32.wrapping_neg();
    for mode in [mode, vga(""), other] {
        let again = read(&report::mode(&mode)).unwrap();
        assert_eq!(again[0].1, mode);
    }
}

#[test]
fn an_x_mode_has_the_ends_of_each_part() {
    let expected = "\nMode \"640x480\"\n    # D: 25.175 MHz, H: 31.469 kHz, V: 29.970 Hz
    DotClock 25.176\n    HTimings 640 656 752 800\n    VTimings 480 490 492 525
    Flags    \"DoubleScan\" \"+HSync\" \"-VSync\" \"Composite\"\nEndMode\n\n";
    let mode = vga("double true hsync high csync high accel false");
    assert_eq!(report::xfree(&mode), expected);
}

#[test]
fn a_device_without_timings_has_no_frequency() {
    let mut mode = vga("");
    mode.timings = [0; 7];
    let shown = report::mode(&mode);
    assert!(
        shown.starts_with("\nmode \"640x480\"\n    geometry"),
        "{shown}"
    );
    assert!(report::xfree(&mode).contains("    DotClock Unknown\n"));
    // A margin may be below 0.
    let mut mode = vga("");
    mode.timings[1] = 40u32.wrapping_neg();
    let shown = report::mode(&mode);
    assert!(shown.contains("V: 67.349 Hz\n"), "{shown}");
    assert!(shown.contains("timings 39722 -40 16 33"), "{shown}");
    // Nor is there a division by 0.
    (mode.timings, mode.geometry[0]) = ([25000, 0, 0, 0, 0, 0, 0], 0);
    assert!(report::mode(&mode).starts_with("\nmode \"0x480-0\"\n"));
}

#[test]
fn a_file_of_modes_is_read_whole() {
    let two = format!(
        "# c\n{VGA}hsync HIGH vsync high endmode Mode\"n#\"geometry 1 2 3 0x10
        010 timings 1 2 3 4 5 6 7 endmode"
    );
    let modes = read(&two).unwrap();
    assert_eq!(modes[0].1.sync, 3);
    assert_eq!(modes[1].0, b"n#");
    assert_eq!(modes[1].1.geometry, [1, 2, 3, 16, 8]);
    assert_eq!(vga("laced true double true").scan, INTERLACED);
    assert_eq!(vga("sync 3 hsync low").sync, 2);
    assert_eq!(vga("hsync high sync 0x100").sync, 0x101);
    assert_eq!((vga("").accel, vga("accel false").accel), (1, 0));
    for (options, error) in [
        ("hsync true", "file:4: syntax error"),
        ("hsync", "file:5: syntax error"),
        ("gsync 1", "file:4: syntax error"),
        ("nonstd -", "file:4: Invalid token `-'"),
        ("nostd 5", "file:4: Unknown keyword `nostd'"),
        ("hsync = high", "file:4: Invalid token `='"),
        ("hsync high\r", "file:4: Invalid token `\\r'"),
        ("rgba 8", "file:4: syntax error"),
        ("mode \"x", "file:4: syntax error"),
    ] {
        let found = read(&format!("{VGA}{options}\nendmode\n")).unwrap_err();
        assert_eq!(found, error, "{options}");
    }
    assert_eq!(read(VGA).unwrap_err(), "file:4: syntax error");
    let twice = format!("{VGA}endmode\n{VGA}endmode\n");
    assert_eq!(read(&twice).unwrap_err(), "file:8: Duplicate mode name `m'");
    let twice = twice.replace("\"m\"", "\"\x1b[2J\"");
    assert_eq!(
        read(&twice).unwrap_err(),
        "file:8: Duplicate mode name `?[2J'"
    );
    assert_eq!(read("# nothing\n"), Ok(vec![]));
}

#[test]
fn options_change_one_setting_each() {
    let mode = vga("hsync high");
    let line = "-sync 0x100 -left 100 -move left -step 90 -match -vyres 5 -double yes -accel 0";
    let changed = after(line, mode).unwrap();
    let expected = Settings {
        geometry: [640, 480, 640, 480, 16],
        timings: [39722, 10, 106, 33, 10, 96, 2],
        sync: 0x101,
        scan: DOUBLE,
        accel: 0,
        ..mode
    };
    assert_eq!(changed, expected);
    let colors = after("-rgba 8/16,8/8,8", mode).unwrap().colors;
    let color = |length, offset| Color { length, offset };
    assert_eq!(
        colors,
        [color(8, 16), color(8, 8), color(8, 0), color(0, 0)]
    );
    for (line, error) in [
        ("-move left -step 49", "The left margin cannot be negative"),
        ("-move down -step 11", "The lower margin cannot be negative"),
        ("-move side", "Invalid direction `side'"),
        ("-hsync t", "Invalid value `t'"),
        (
            "-rgba 1/2/3",
            "Bad RGBA syntax, rL/rO,gL/gO,bL/bO,tL/tO or rL,gL,bL,tL",
        ),
    ] {
        assert_eq!(after(line, mode).unwrap_err(), error);
    }
}

#[test]
fn a_word_that_is_no_option_is_the_mode() {
    let line = |words: &str| {
        let words: Vec<_> = words.split(' ').map(Into::into).collect();
        parse(&words)
    };
    assert_eq!(line("-s --bogus").unwrap().mode, Some("--bogus".into()));
    let numbers = line("-g 1 2 3 4 -5").unwrap().changes;
    assert_eq!(numbers[4], Change::Geometry(4, 5u32.wrapping_neg()));
    for words in ["a b", "-xres", "-t 1 2 3", "-fb", "-hsync bad -h"] {
        assert_eq!(line(words).unwrap_err(), Stop::Help, "{words}");
    }
}
