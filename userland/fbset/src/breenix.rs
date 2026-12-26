//! Breenix's own display. Its GPU offers whole modes, each a size and a scale,
//! so only the file of modes has dot clocks and sync intervals for an X server.
use crate::{
    modes, output,
    report::ends,
    work::{Change, Work},
    Failure,
};
use bu_sys::console::{self, frame::Settings, Display};
use std::{ffi::OsStr, fs, io, os::unix::ffi::OsStrExt};

// Breenix GPU scanout in gpu-abi, B8G8R8A8 and R8G8B8A8.
const DEPTH: u32 = 32;

fn display() -> Result<Display, Failure> {
    console::display().map_err(|e| format!("fbset: {}", bu_diag::file_error(&e)))
}

/// What the command line asks for that the GPU cannot do.
fn refusal(work: &Work) -> Option<&'static str> {
    if let Some(change) = work.changes.first() {
        return Some(match change {
            Change::Timing(..)
            | Change::Sync(..)
            | Change::CustomSync(_)
            | Change::Scan(..)
            | Change::Move(_)
            | Change::Step(_) => "the GPU sets whole modes, not individual timings",
            _ => "the GPU sets whole modes, not a size or a form of pixels alone",
        });
    }
    let options = [
        (work.test, "option '--test' is not supported"),
        (work.all, "option '-a' is not supported"),
        (work.verbose, "option '-v' is not supported"),
    ];
    let mut options = options.into_iter();
    options.find_map(|(asked, reason)| asked.then_some(reason))
}

/// Whether the GPU could show a mode of the file.
fn whole(mode: &Settings) -> bool {
    let [x, y, vx, vy, depth] = mode.geometry;
    x != 0 && y != 0 && (x, y) == (vx, vy) && depth == DEPTH && mode.scan == 0
}

/// A line for xorg.conf(5): MHz, and where each part ends.
fn modeline(mode: &Settings) -> Option<String> {
    let [x, y, ..] = mode.geometry;
    let [clock, left, right, upper, lower, hslen, vslen] = mode.timings;
    if clock == 0 {
        return None;
    }
    let mhz = 1_000_000.0 / f64::from(clock);
    let [_, h1, h2, ht] = ends([x, right, hslen, left]);
    let [_, v1, v2, vt] = ends([y, lower, vslen, upper]);
    let [h, v] = [1, 2].map(|bit| if mode.sync & bit != 0 { '+' } else { '-' });
    Some(format!(
        "Modeline \"{x}x{y}\" {mhz:.3} {x} {h1} {h2} {ht} {y} {v1} {v2} {vt} {h}HSync {v}VSync\n"
    ))
}

/// The mode `name` of the file. Without -db, the file may be missing.
fn listed(work: &Work, name: &OsStr) -> Result<Option<Settings>, Failure> {
    let path = work.database.as_deref();
    let shown = path.unwrap_or(OsStr::new(modes::DATABASE));
    let data = match fs::read(shown) {
        Ok(data) => data,
        Err(e) if path.is_none() && e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            let (path, reason) = (shown.to_string_lossy(), bu_diag::file_error(&e));
            return Err(format!("fbset: {path}: {reason}"));
        }
    };
    let entries = modes::read(&data, &shown.to_string_lossy(), false)?;
    match modes::find(&entries, name) {
        Some(mode) if !whole(&mode) => {
            Err("fbset: invalid or unsupported mode description".to_owned())
        }
        None if path.is_some() && work.mode.is_some() => Err(unknown(name)),
        found => Ok(found),
    }
}

fn unknown(name: &OsStr) -> Failure {
    let what = match name.as_bytes().starts_with(b"-") {
        true => "option",
        false => "mode",
    };
    format!("fbset: unknown {what}: {}", name.to_string_lossy())
}

pub fn run(work: &Work) -> Result<(), Failure> {
    if let Some(reason) = refusal(work) {
        return Err(format!("fbset: {reason}"));
    }
    let mut list = display()?;
    let mut selected = None;
    if work.mode.is_some() || work.xfree {
        let current = list.current_mode();
        let default = format!("{}x{}", current.width, current.height);
        let name = work.mode.as_deref().unwrap_or(OsStr::new(&default));
        selected = listed(work, name)?;
    }
    if let Some(name) = &work.mode {
        let size = selected.map(|mode| (mode.geometry[0], mode.geometry[1]));
        let index = list.modes.iter().position(|m| match size {
            Some(size) => size == (m.width, m.height),
            None => name.as_os_str() == OsStr::new(&format!("{}x{}", m.width, m.height)),
        });
        let index = index.ok_or_else(|| unknown(name))?;
        console::set_display_mode(index)
            .map_err(|e| format!("fbset: {}", bu_diag::file_error(&e)))?;
        list = display()?;
        if list.current != index {
            return Err("fbset: mode change did not take effect".to_owned());
        }
    }
    let m = list.current_mode();
    let (w, h) = (m.width, m.height);
    if work.xfree {
        let mode = selected.filter(|mode| mode.geometry[..2] == [w, h]);
        let line = mode.and_then(|mode| modeline(&mode));
        output(&line.unwrap_or_else(|| format!("Modes \"{w}x{h}\"\n")))?;
    } else if work.mode.is_none() || work.show || work.info {
        output(&format!(
            "mode \"{w}x{h}\"\n    geometry {w} {h} {w} {h} {DEPTH}\nendmode\n"
        ))?;
    }
    if work.info {
        let modes = list.modes.iter();
        let modes = modes.map(|mode| format!(" {}x{}", mode.width, mode.height));
        output(&format!(
            "Frame buffer: Breenix GPU\nMaximum: {}x{}\nScale: {}\nModes:{}\n",
            list.max_width,
            list.max_height,
            m.scale,
            modes.collect::<String>()
        ))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::parse;

    fn mode(rest: &str) -> Settings {
        let text = format!("mode \"a \u{e9}\"\n geometry 640 480 {rest}\nendmode\n");
        let modes = modes::read(text.as_bytes(), "file", false).unwrap();
        modes::find(&modes, OsStr::new("a \u{e9}")).unwrap()
    }

    #[test]
    fn a_mode_line_has_the_ends_of_each_part() {
        let timed = mode("640 480 32\n timings 40000 48 16 33 10 96 2\n vsync high");
        assert!(whole(&timed));
        assert_eq!(
            modeline(&timed).unwrap(),
            "Modeline \"640x480\" 25.000 640 656 752 800 480 490 492 525 -HSync +VSync\n"
        );
        // Only an X server needs the timings.
        let bare = mode("640 480 32");
        assert!(whole(&bare) && modeline(&bare).is_none());
        assert!(!whole(&mode("800 600 32")) && !whole(&mode("640 480 16")));
    }

    #[test]
    fn what_the_gpu_does_not_have_is_refused() {
        let line = |words: &str| {
            let words: Vec<_> = words.split(' ').map(Into::into).collect();
            refusal(&parse(&words).unwrap())
        };
        assert_eq!(line("-i -s -x -db file 640x480"), None);
        for words in ["-pixclock 1", "-xres 640", "-match", "--test", "-a m", "-v"] {
            assert!(line(words).is_some(), "{words}");
        }
    }
}
