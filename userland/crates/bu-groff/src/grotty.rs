//! grotty(1): the formatter's output on a terminal.
use crate::output::{self, Color, Converted, Driver, Figure, Fonts, Input, State};
use bu_opt::{Arg::*, Spec};
use bu_roff::{Attributes, Device, Reach, Sheet, Terminal};
use std::{ffi::OsString, process::ExitCode, rc::Rc};

const NAME: &str = "grotty";
pub(crate) const SYNOPSIS: &str = "\
usage: grotty [-dfho] [-i | -r] [FILE...]
usage: grotty -c [-bBdfhouU] [FILE...]
usage: grotty {-v | --version}
usage: grotty --help
";
const HELP: &str = "
Print the output of troff -T utf8, -T latin1, or -T ascii in each FILE, or standard input,
on a terminal.

  -b                  with -c, print bold characters once
  -B                  with -c, do not underline bold and italic characters
  -c                  overstrike instead of using terminal control sequences
  -d                  leave out the lines that a document draws
  -f                  end a page whose last line is empty with a form feed
  -h                  use tabs for wide spaces
  -i                  slant italic text instead of underlining it
  -o                  print only the last of the characters in one place
  -r                  print italic text in reverse instead of underlining it
  -u                  with -c, do not underline
  -U                  with -c, only underline bold and italic characters
  -v, --version       show the version and exit
      --help          show this help and exit
";
pub(crate) const OPTIONS: &[Spec] = &[
    Spec::short_only("b", 'b'),
    Spec::short_only("B", 'B'),
    Spec::short_only("c", 'c'),
    Spec::short_only("d", 'd'),
    Spec::short_only("f", 'f'),
    Spec::short_value("F", 'F'),
    Spec::short_only("h", 'h'),
    Spec::short_only("i", 'i'),
    Spec::short_only("o", 'o'),
    Spec::short_only("r", 'r'),
    Spec::short_only("u", 'u'),
    Spec::short_only("U", 'U'),
    Spec::new("version", Some('v'), Flag),
    Spec::new("help", None, Flag),
];

pub(crate) fn plan(options: &[bu_opt::OptionValue<'_>]) -> Terminal {
    let mut terminal = Terminal {
        overstrike: std::env::var_os("GROFF_NO_SGR").is_some(),
        ..Terminal::default()
    };
    for option in options.iter().filter(|o| o.name.len() == 1) {
        option.name.chars().for_each(|c| _ = terminal.set(c));
    }
    terminal
}

struct Grotty {
    terminal: Terminal,
    device: Device,
    sheet: Sheet,
    /// How much a device's basic unit is in the 240 to an inch of a terminal's.
    inch: i64,
    out: Vec<u8>,
    errors: Vec<String>,
    /// What the device prints for an ASCII character, once it was asked.
    plain: Vec<Option<Rc<str>>>,
}

/// The number of one of a terminal's colors.
fn paint(color: Color) -> Option<u16> {
    if color == Color::Usual {
        return None;
    }
    let parts = color.rgb().map(|part| match part {
        0 => Some(0),
        u16::MAX => Some(1),
        _ => None,
    });
    match parts {
        [Some(r), Some(g), Some(b)] => Some(r + 2 * g + 4 * b),
        _ => None,
    }
}

impl Grotty {
    fn note(&mut self, done: Result<(), bu_roff::Outside>) {
        if let Err(why) = done {
            self.errors.push(format!("error: {why}"));
        }
    }

    fn put(&mut self, state: &State, fonts: &Fonts, text: &Rc<str>) {
        let font = fonts.name(state.font);
        let look = Attributes {
            bold: font.starts_with('B'),
            italic: font.ends_with('I'),
            color: paint(state.stroke),
            fill: paint(state.fill),
        };
        let done = self.sheet.print(state.h, state.v, text, look);
        self.note(done);
    }
}

impl Driver for Grotty {
    fn errors(&mut self) -> &mut Vec<String> {
        &mut self.errors
    }

    fn device(&mut self, name: &str) -> Result<(), String> {
        match Device::named(name) {
            Some(device) if !device.typesets() => {
                self.device = device;
                self.plain = vec![None; 128];
                Ok(())
            }
            _ => Err(format!("cannot load description of '{name}' device")),
        }
    }

    fn begin(&mut self, [inch, ..]: [i64; 3]) {
        self.inch = inch;
    }

    fn end_page(&mut self, length: i64) {
        self.sheet.render(
            length,
            self.device,
            self.terminal,
            false,
            &Reach::Any,
            &mut self.out,
        );
    }

    fn glyph(&mut self, state: &State, fonts: &Fonts, name: &str) -> i64 {
        let plain = match name.as_bytes() {
            [byte] => self.plain.get(usize::from(*byte)).cloned().flatten(),
            _ => None,
        };
        let text = plain.or_else(|| {
            let text: Rc<str> = bu_roff::printed(self.device, name)?.into();
            if let [byte] = name.as_bytes() {
                if let Some(place) = self.plain.get_mut(usize::from(*byte)) {
                    *place = Some(text.clone());
                }
            }
            Some(text)
        });
        match text {
            Some(text) => {
                self.put(state, fonts, &text);
                bu_roff::glyph_columns(&text) * self.inch / 10
            }
            None => {
                self.errors
                    .push(format!("error: the device has no '{name}'"));
                self.inch / 10
            }
        }
    }

    fn numbered(&mut self, state: &State, fonts: &Fonts, code: i64) -> i64 {
        let c = u32::try_from(code).ok().and_then(char::from_u32);
        let Some(c) = c else {
            return self.inch / 10;
        };
        let text = Rc::from(&*c.encode_utf8(&mut [0; 4]));
        self.put(state, fonts, &text);
        bu_roff::glyph_columns(&text) * self.inch / 10
    }

    fn figure(&mut self, state: &State, _fonts: &Fonts, figure: &Figure) {
        let at = (state.h, state.v);
        let look = Attributes {
            color: paint(state.stroke),
            fill: paint(state.fill),
            ..Attributes::default()
        };
        let done = match figure {
            Figure::Line([across, down]) => {
                if *across != 0 && *down != 0 {
                    self.errors
                        .push("warning: cannot draw diagonal line".into());
                }
                self.sheet.line(at, (at.0 + across, at.1 + down), look)
            }
            Figure::Polygon(sides, false) => self.sheet.polygon(at, sides, look),
            _ => {
                let what = match figure {
                    Figure::Ellipse([a, b], false) if a == b => 'c',
                    Figure::Ellipse([a, b], true) if a == b => 'C',
                    Figure::Ellipse(_, filled) => ['e', 'E'][usize::from(*filled)],
                    Figure::Arc(_) => 'a',
                    Figure::Spline(_) => '~',
                    _ => 'P',
                };
                let what = format!("warning: ignoring unsupported drawing command '{what}'");
                return self.errors.push(what);
            }
        };
        self.note(done);
    }

    fn thickness(&mut self) {
        self.errors
            .push("warning: ignoring unsupported drawing command 't'".into());
    }

    fn ink(&mut self, state: &State) {
        self.sheet.ink(state.h, state.v, paint(state.fill));
    }

    fn special(&mut self, state: &State, _fonts: &Fonts, command: &str) {
        let Some(command) = command.strip_prefix("tty:") else {
            let what = "X command without 'tty:' tag ignored";
            return self.errors.push(format!("error: {what}"));
        };
        let command = command.trim_start();
        match command.strip_prefix("link") {
            Some(target) if target.is_empty() || target.starts_with(' ') => {
                let target = String::from_utf8_lossy(&crate::source::bytes(target)).into_owned();
                let done = self.sheet.link(state.h, state.v, &target);
                self.note(done);
            }
            _ => {
                let word = command.split(' ').next().unwrap_or("");
                self.errors
                    .push(format!("warning: unrecognized X command '{word}' ignored"));
            }
        }
    }
}

/// The documents as a terminal's text, and what is wrong with them.
pub fn convert(terminal: Terminal, inputs: &[Input]) -> Result<Converted, String> {
    let mut driver = Grotty {
        terminal,
        device: Device::Utf8,
        sheet: Sheet::default(),
        inch: 240,
        out: Vec::new(),
        errors: Vec::new(),
        plain: Vec::new(),
    };
    for input in inputs {
        output::drive(input, &mut driver, &Reach::Any)?;
    }
    Ok((driver.out, driver.errors))
}

pub fn main(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    output::main(
        NAME,
        SYNOPSIS,
        HELP,
        OPTIONS,
        argv,
        version,
        |parsed, inputs| convert(plan(&parsed.options), inputs),
    )
}
