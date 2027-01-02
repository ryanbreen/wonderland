//! fbset(1): show and change the settings of a frame buffer device, with the
//! modes of fb.modes(5). The words and the statuses are those of Debian's
//! fbset 2.1, seen from outside. Breenix's own display is its GPU's, which has
//! whole modes, so it has a file of its own.
#![forbid(unsafe_code)]
mod breenix;
mod facts;
mod modes;
mod report;
#[cfg(test)]
mod tests;
mod work;

use bu_sys::console::frame::{self, Reach, Settings};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Write},
    process::ExitCode,
};
use work::{Stop, Work};

const HELP: &str = "Usage: fbset [OPTION]... [MODE]
Show the settings of a frame buffer device, or change them to MODE, a mode in
/etc/fb.modes, and to what the options say.

  -h, --help            show this help
  -V, --version         show the version
  -s, --show            show the settings, also after a change
  -i, --info            show them, and what the device is
  -x, --xfree86         show them in the form that an X server reads
  -v, --verbose         say what is done
      --test            change nothing, and say whether the settings would do
  -a, --all             change each console on the device
  -fb DEVICE            use this device, not /dev/fb0
  -db FILE              read the modes in FILE, not in /etc/fb.modes

  -xres N, -yres N      the size that is shown, in pixels
  -vxres N, -vyres N    the virtual size
  -depth N              the bits of a pixel
  -g, --geometry XRES YRES VXRES VYRES DEPTH
                        the five above
  -match                make the virtual size as high as the one that is shown
  -rgba R,G,B,A         the bits of each color, as LENGTH or LENGTH/OFFSET
  -nonstd N             a form of pixels that only the driver knows
  -grayscale BOOL       gray, not colors
  -accel BOOL           let the hardware draw text

  -pixclock N           the length of a pixel in picoseconds
  -left N, -right N, -upper N, -lower N
                        the margins, in pixels or lines
  -hslen N, -vslen N    the lengths of the horizontal and the vertical sync
  -t, --timings PIXCLOCK LEFT RIGHT UPPER LOWER HSLEN VSLEN
                        the seven above
  -hsync LEVEL, -vsync LEVEL, -csync LEVEL
                        the level of a sync signal: low or high
  -gsync BOOL, -extsync BOOL, -bcast BOOL
                        sync on green, sync from outside, and broadcast timings
  -sync N               more sync flags, which only the driver knows
  -laced BOOL           draw every other line in turn
  -double BOOL          draw each line twice
  -move left|right|up|down
                        move the picture
  -step N               how far, not 8 pixels or 2 lines

BOOL is true or false.
";

/// A line for standard error. The status is 1.
type Failure = String;

fn output(text: &str) -> Result<(), Failure> {
    let written = bu_sys::stdout().write_all(text.as_bytes());
    written.map_err(|e| format!("fbset: write error: {}", bu_diag::file_error(&e)))
}

fn refused(request: &str, e: &io::Error) -> Failure {
    format!("ioctl {request}: {}", bu_diag::file_error(e))
}

/// Show or change the settings of a frame buffer device.
fn device(work: &Work) -> Result<(), Failure> {
    let note = |text: String| match work.verbose {
        true => output(&text),
        false => Ok(()),
    };
    if work.verbose {
        let version = bu_diag::version_line("fbset", env!("CARGO_PKG_VERSION"));
        output(&format!("{version}\n\n"))?;
    }
    let path = work.device.as_deref().unwrap_or(OsStr::new("/dev/fb0"));
    let shown = path.to_string_lossy();
    note(format!("Opening frame buffer device `{shown}'\n"))?;
    let fd = File::open(path).map_err(|e| format!("open {shown}: {}", bu_diag::file_error(&e)))?;
    let mut settings = match &work.mode {
        Some(name) => {
            let database = OsStr::new(modes::DATABASE);
            let database = work.database.as_deref().unwrap_or(database);
            let shown = database.to_string_lossy();
            note(format!("Reading mode database from file `{shown}'\n"))?;
            let modes = modes::load(database)?;
            let shown = name.to_string_lossy();
            let mode = modes::find(&modes, name).ok_or(format!("Unknown video mode `{shown}'"))?;
            note(format!("Using video mode `{shown}'\n"))?;
            mode
        }
        None => {
            note(format!("Using current video mode from `{shown}'\n"))?;
            frame::settings(&fd).map_err(|e| refused("FBIOGET_VSCREENINFO", &e))?
        }
    };
    let changed = work.mode.is_some() || !work.changes.is_empty();
    if changed {
        work::apply(&work.changes, &mut settings)?;
        note(format!("Setting video mode to `{shown}'\n"))?;
        // --test wins, so that it never changes anything.
        let reach = match (work.test, work.all) {
            (true, _) => Reach::Test,
            (false, true) => Reach::All,
            (false, false) => Reach::Shown,
        };
        settings =
            frame::change(&fd, &settings, reach).map_err(|e| refused("FBIOPUT_VSCREENINFO", &e))?;
    }
    if !changed || work.show || work.info {
        output(&show(&settings, work.xfree))?;
    }
    if work.info {
        note("Getting further frame buffer information\n".to_owned())?;
        let facts = frame::facts(&fd).map_err(|e| refused("FBIOGET_FSCREENINFO", &e))?;
        output(&facts::text(&facts))?;
    }
    Ok(())
}

fn show(settings: &Settings, xfree: bool) -> String {
    match xfree {
        true => report::xfree(settings),
        false => report::mode(settings),
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    let done = match work::parse(&args) {
        Ok(work) if cfg!(target_os = "breenix") && work.device.is_none() => breenix::run(&work),
        Ok(work) if cfg!(target_os = "macos") && work.device.is_none() => {
            Err("fbset: not supported on macOS".into())
        }
        Ok(work) => device(&work),
        // The original answers a line that it cannot read in the same way.
        Err(Stop::Help) => output(HELP),
        Err(Stop::Version) => {
            let version = bu_diag::version_line("fbset", env!("CARGO_PKG_VERSION"));
            output(&format!("{version}\n"))
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            bu_sys::eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
