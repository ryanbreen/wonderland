//! The settings as an entry of fb.modes, and as a mode of an X server.
use crate::work::{NAMED_SYNC, SYNC};
use bu_sys::console::frame::{Settings, DOUBLE, INTERLACED};
use std::fmt::Write;

/// A number of the driver as fbset shows it. Some cards take a margin below 0,
/// and files of modes have it as 4294967256 for -40.
fn signed(n: u32) -> i32 {
    n as i32
}

/// The frequencies of the pixels, the lines, and the pictures, in hertz.
/// fb.modes(5) has the sums.
fn rates(settings: &Settings) -> Option<[f64; 3]> {
    let [x, y, ..] = settings.geometry.map(|n| f64::from(signed(n)));
    let [clock, margins @ ..] = settings.timings;
    let [left, right, upper, lower, hslen, vslen] = margins.map(|n| f64::from(signed(n)));
    if clock == 0 {
        return None;
    }
    let (across, down) = (left + x + right + hslen, upper + y + lower + vslen);
    if across == 0.0 || down == 0.0 {
        return Some([0.0; 3]);
    }
    let pixels = 1e12 / f64::from(clock);
    let lines = pixels / across;
    let pictures = lines / down;
    let pictures = match settings.scan {
        INTERLACED => pictures * 2.0,
        DOUBLE => pictures / 2.0,
        _ => pictures,
    };
    Some([pixels, lines, pictures])
}

fn write_rates(out: &mut String, rates: Option<[f64; 3]>) {
    if let Some([pixels, lines, pictures]) = rates {
        let (pixels, lines) = (pixels / 1e6, lines / 1e3);
        let _ = writeln!(
            out,
            "    # D: {pixels:.3} MHz, H: {lines:.3} kHz, V: {pictures:.3} Hz"
        );
    }
}

/// An entry of fb.modes, which gives the same settings back when it is read. The
/// original leaves accel out when it is off, and reads that as on.
pub fn mode(settings: &Settings) -> String {
    let rates = rates(settings);
    let [x, y, vx, vy, depth] = settings.geometry.map(signed);
    let rate = rates.map_or(String::new(), |[.., v]| format!("-{}", (v + 0.5).floor()));
    let mut out = format!("\nmode \"{x}x{y}{rate}\"\n");
    write_rates(&mut out, rates);
    let timings = settings.timings.map(|n| signed(n).to_string()).join(" ");
    let _ = writeln!(out, "    geometry {x} {y} {vx} {vy} {depth}");
    let _ = writeln!(out, "    timings {timings}");
    for (name, bit) in SYNC {
        let level = match name {
            "hsync" | "vsync" | "csync" => "high",
            _ => "true",
        };
        if settings.sync & bit != 0 {
            let _ = writeln!(out, "    {name} {level}");
        }
    }
    let custom = settings.sync & !NAMED_SYNC;
    if custom != 0 {
        let _ = writeln!(out, "    sync {custom:#x}");
    }
    let lines = [
        ("laced", settings.scan == INTERLACED),
        ("double", settings.scan == DOUBLE),
    ];
    for (name, _) in lines.iter().filter(|(_, on)| *on) {
        let _ = writeln!(out, "    {name} true");
    }
    if settings.nonstd != 0 {
        let _ = writeln!(out, "    nonstd {}", settings.nonstd);
    }
    let _ = writeln!(out, "    accel {}", settings.accel != 0);
    if settings.grayscale != 0 {
        let _ = writeln!(out, "    grayscale true");
    }
    let colors = settings.colors;
    let colors = colors.map(|color| format!("{}/{}", color.length, color.offset));
    let _ = writeln!(out, "    rgba {}\nendmode\n", colors.join(","));
    out
}

/// The numbers of an X mode line for one direction: where the picture, the
/// margin after it, the sync, and the margin before it end.
pub fn ends([size, after, sync, before]: [u32; 4]) -> [i64; 4] {
    let mut end = 0;
    [size, after, sync, before].map(|part| {
        end += i64::from(signed(part));
        end
    })
}

/// A Mode section for xorg.conf(5).
pub fn xfree(settings: &Settings) -> String {
    let [x, y, ..] = settings.geometry;
    let (width, height) = (signed(x), signed(y));
    let [clock, left, right, upper, lower, hslen, vslen] = settings.timings;
    let mut out = format!("\nMode \"{width}x{height}\"\n");
    let rates = rates(settings);
    write_rates(&mut out, rates);
    let clock = match clock {
        0 => "Unknown".to_owned(),
        // The original's is always one more in the last place.
        _ => format!("{:.3}", rates.map_or(0.0, |r| r[0]) / 1e6 + 0.001),
    };
    let across = ends([x, right, hslen, left]).map(|n| n.to_string());
    let down = ends([y, lower, vslen, upper]).map(|n| n.to_string());
    let _ = writeln!(out, "    DotClock {clock}");
    let _ = writeln!(out, "    HTimings {}", across.join(" "));
    let _ = writeln!(out, "    VTimings {}", down.join(" "));
    out += "    Flags   ";
    match settings.scan {
        INTERLACED => out += " \"Interlace\"",
        DOUBLE => out += " \"DoubleScan\"",
        _ => {}
    }
    let on = |name: &str| {
        let mut flags = SYNC.iter();
        flags.any(|(other, bit)| *other == name && settings.sync & bit != 0)
    };
    for (name, flag) in [("hsync", "HSync"), ("vsync", "VSync")] {
        let _ = write!(out, " \"{}{flag}\"", if on(name) { '+' } else { '-' });
    }
    if on("csync") {
        out += " \"Composite\"";
    }
    let warn = |out: &mut String, what: &str| {
        let _ = writeln!(out, "    # Warning: XFree86 doesn't support {what}\n");
    };
    if on("extsync") {
        warn(&mut out, "extsync");
    }
    if on("bcast") {
        out += " \"bcast\"";
    }
    if settings.sync & !NAMED_SYNC != 0 {
        warn(&mut out, "custom sync values");
    }
    if settings.accel != 0 {
        warn(&mut out, "accel");
    }
    if settings.grayscale != 0 {
        warn(&mut out, "grayscale");
    }
    out += "\nEndMode\n\n";
    out
}
