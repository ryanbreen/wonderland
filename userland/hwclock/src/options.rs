//! What the options ask for, checked in the order of the reference.
use crate::{adj::Scale, complain, date, number, Failed, Outcome, NAME};
use bu_opt::{Arg::*, Spec};
use bu_time::Zone;
use std::{
    ffi::{OsStr, OsString},
    io::Write,
    path::Path,
};

/// In the order that a message on an ambiguous option lists them.
pub const OPTIONS: &[Spec] = &[
    Spec::new("help", Some('h'), Flag),
    Spec::new("show", Some('r'), Flag),
    Spec::new("get", None, Flag),
    Spec::new("adjust", Some('a'), Flag),
    Spec::new("adjfile", None, Required),
    Spec::new("debug", Some('D'), Flag),
    Spec::new("directisa", None, Flag),
    Spec::new("date", None, Required),
    Spec::new("delay", None, Required),
    Spec::new("hctosys", Some('s'), Flag),
    Spec::new("localtime", Some('l'), Flag),
    Spec::new("noadjfile", None, Flag),
    Spec::new("param-get", None, Required),
    Spec::new("param-set", None, Required),
    Spec::new("param-index", None, Required),
    Spec::new("predict", None, Flag),
    Spec::new("rtc", Some('f'), Required),
    Spec::new("systohc", Some('w'), Flag),
    Spec::new("set", None, Flag),
    Spec::new("systz", None, Flag),
    Spec::new("test", None, Flag),
    Spec::new("utc", Some('u'), Flag),
    Spec::new("update-drift", None, Flag),
    Spec::new("version", Some('V'), Flag),
    Spec::new("verbose", Some('v'), Flag),
    Spec::new("vl-read", None, Flag),
    Spec::new("vl-clear", None, Flag),
];
pub const HELP: &str = "\
Usage: hwclock [FUNCTION] [OPTION]...
Read or set the hardware clock.

Functions, of which -r is the default:
  -r, --show           print the time of the hardware clock
      --get            print it with its drift corrected
  -s, --hctosys        set the system clock from the hardware clock
  -w, --systohc        set the hardware clock from the system clock
      --set            set the hardware clock to the time of --date
  -a, --adjust         correct the drift of the hardware clock
      --systz          set the time zone of the kernel
      --predict        print what the hardware clock will show at --date
      --param-get=PARAM        print a parameter of the hardware clock
      --param-set=PARAM=VALUE  set a parameter
      --vl-read        print the warnings of a low voltage
      --vl-clear       clear them

Options:
  -u, --utc            the hardware clock has UTC
  -l, --localtime      the hardware clock has local time
  -f, --rtc=DEVICE     the hardware clock, instead of /dev/rtc0
      --directisa      use the ports of a PC's clock, not its device
      --date=TIME      the time for --set and --predict
      --delay=SECONDS  how far into a second to set the hardware clock
      --update-drift   learn the drift while setting the clock
      --adjfile=FILE   the drift and the scale, instead of /etc/adjtime
      --noadjfile      use no such file, but -u or -l
      --param-index=N  the index of a parameter that has several
      --test           change nothing, and explain, as -v does
  -v, --verbose        explain what is done
  -D, --debug          an old name of -v that does nothing
  -h, --help           show this help
  -V, --version        show the version

PARAM is features, correction, bsm, or a number. Numbers may start with 0x.
";
const ADJTIME: &str = "/etc/adjtime";
const FUNCTIONS: &str = "--adjust --show --hctosys --systohc --get --predict --set --systz";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Function {
    #[default]
    Show,
    Get,
    ToSystem,
    FromSystem,
    Set,
    Adjust,
    Zone,
    Predict,
}

#[derive(Default)]
pub struct Options<'a> {
    pub function: Function,
    pub scale: Option<Scale>,
    pub device: Option<&'a OsStr>,
    pub adjfile: Option<&'a Path>,
    pub date: Option<i64>,
    pub delay: Option<f64>,
    pub parameter: Option<&'a OsStr>,
    pub assignment: Option<&'a OsStr>,
    pub index: u32,
    pub voltage: bool,
    pub clear: bool,
    pub learn: bool,
    pub test: bool,
    pub verbose: bool,
}

/// What the options say, or nothing after --help and --version.
pub fn read<'a>(
    args: &'a [OsString],
    zone: &Zone,
    now: i64,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Outcome<Option<Options<'a>>> {
    let (parsed, rest) = bu_opt::getopt_partial(OPTIONS, args);
    let mut options = Options {
        adjfile: Some(Path::new(ADJTIME)),
        ..Options::default()
    };
    let (mut date, mut function, mut file) = (None, None, None);
    let mut unused = false;
    // The first of these excludes the others of its group.
    let conflict = |err: &mut dyn Write, names: &str| {
        Err(complain(
            err,
            format_args!("mutually exclusive arguments: {names}"),
        ))
    };
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        let shown = value.to_string_lossy();
        let chosen = match option.name {
            "show" => Some(Function::Show),
            "get" => Some(Function::Get),
            "hctosys" => Some(Function::ToSystem),
            "systohc" => Some(Function::FromSystem),
            "set" => Some(Function::Set),
            "adjust" => Some(Function::Adjust),
            "systz" => Some(Function::Zone),
            "predict" => Some(Function::Predict),
            _ => None,
        };
        if chosen.is_some() {
            if function.is_some() && function != chosen {
                return conflict(err, FUNCTIONS);
            }
            function = chosen;
            continue;
        }
        match option.name {
            "help" => {
                let _ = out.write_all(HELP.as_bytes());
                return Ok(None);
            }
            "version" => {
                let line = bu_diag::version_line(NAME, env!("CARGO_PKG_VERSION"));
                let _ = writeln!(out, "{line}");
                return Ok(None);
            }
            "utc" | "localtime" => {
                let local = option.name == "localtime";
                let scale = Some(if local { Scale::Local } else { Scale::Utc });
                if options.scale.is_some() && options.scale != scale {
                    return conflict(err, "--localtime --utc");
                }
                options.scale = scale;
            }
            "adjfile" | "noadjfile" | "update-drift" => {
                file = (option.name == "adjfile")
                    .then(|| Path::new(value))
                    .or(file);
                unused |= option.name == "noadjfile";
                options.learn |= option.name == "update-drift";
                if unused && file.is_some() {
                    return conflict(err, "--adjfile --noadjfile");
                }
                if unused && options.learn {
                    return conflict(err, "--noadjfile --update-drift");
                }
            }
            "rtc" => options.device = Some(value),
            "date" => date = Some(value),
            "delay" => match number::leading(&shown) {
                Some((delay, length)) if length == shown.len() => {
                    // -1 is what the reference has for no delay.
                    options.delay = Some(delay).filter(|&delay| delay != -1.0);
                }
                _ => {
                    // Infinity has no digits when it is written out.
                    let great = shown.trim_start().parse().is_ok_and(f64::is_infinite)
                        && shown.contains(|c: char| c.is_ascii_digit());
                    let range = if great {
                        ": Numerical result out of range"
                    } else {
                        ""
                    };
                    let text = format_args!("invalid --delay argument: '{shown}'{range}");
                    return Err(complain(err, text));
                }
            },
            "param-get" => options.parameter = Some(value),
            "param-set" => options.assignment = Some(value),
            "param-index" => match shown.trim_ascii_start().parse() {
                Ok(index) => options.index = index,
                Err(e) => {
                    use std::num::IntErrorKind::{InvalidDigit, PosOverflow};
                    let negative = shown
                        .strip_prefix('-')
                        .is_some_and(|n| n.parse::<u64>().is_ok());
                    let range = *e.kind() == PosOverflow || (*e.kind() == InvalidDigit && negative);
                    let range = if range {
                        ": Numerical result out of range"
                    } else {
                        ""
                    };
                    let text = format_args!("failed to parse param-index: '{shown}'{range}");
                    return Err(complain(err, text));
                }
            },
            "vl-read" => options.voltage = true,
            "vl-clear" => options.clear = true,
            "test" => (options.test, options.verbose) = (true, true),
            "verbose" => options.verbose = true,
            "debug" => {
                complain(err, "use --verbose, --debug has been deprecated.");
            }
            // Only the clock of a PC has ports, and other systems' hwclock ignores the
            // option too.
            _ => {
                if cfg!(target_arch = "x86_64") {
                    let text = "--directisa is not supported; use the clock's device";
                    return Err(complain(err, text));
                }
            }
        }
    }
    let usage = |err: &mut dyn Write, reason: &OsStr| {
        let _ = write!(err, "{NAME}: ");
        let _ = err.write_all(reason.as_encoded_bytes());
        let _ = writeln!(err, "\nTry '{NAME} --help' for more information.");
        Err(Failed)
    };
    if let Err(reason) = rest {
        return usage(err, &reason);
    }
    if !parsed.operands.is_empty() {
        return usage(err, OsStr::new("too many arguments"));
    }
    options.function = function.unwrap_or_default();
    if options.learn && !matches!(options.function, Function::Set | Function::FromSystem) {
        return Err(complain(err, "--update-drift requires --set or --systohc"));
    }
    if unused && options.scale.is_none() {
        let text = "With --noadjfile, you must specify either --utc or --localtime";
        return Err(complain(err, text));
    }
    if unused {
        options.adjfile = None;
    } else if file.is_some() {
        options.adjfile = file;
    }
    if matches!(options.function, Function::Set | Function::Predict) {
        let Some(date) = date else {
            return Err(complain(err, "--date is required for --set or --predict"));
        };
        options.date = date.to_str().and_then(|text| date::parse(text, zone, now));
        if options.date.is_none() {
            let text = format!("invalid date '{}'", date.to_string_lossy());
            return Err(complain(err, text));
        }
    }
    Ok(Some(options))
}
