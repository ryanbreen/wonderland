//! dialog(1): boxes on the terminal that ask and tell for a shell script.
#![forbid(unsafe_code)]

mod answer;
mod config;
mod dates;
mod files;
mod inputs;
mod lists;
mod meters;
mod options;
#[cfg(test)]
mod random;
mod text;
mod texts;
mod view;

use answer::{Answer, Place, Said};
use bu_boxes::{feed::Feed, has_colors, Area, Grid, InputMode, Stage, Style, Wishes};
use config::Config;
use options::{Code, Common, Flag, Kind, Run, Wanted, Whole};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, IsTerminal},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::FileTypeExt},
    },
    process::{Child, Command, ExitCode, Stdio},
};
use texts::{Message, Source, Tail};
use view::{End, Loaded, Set, View, Widget};

const NAME: bu_diag::Diagnostics<'static> = bu_diag::Diagnostics("dialog");
const ANSWER: &str = "cannot write the answer";

/// Runs dialog with argv, whose first item is the program name.
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let failed = |message: &str, hint: &str| {
        let message = bu_boxes::text::visible(message.as_bytes());
        bu_sys::eprintln!("dialog: {message}{hint}");
        ExitCode::from(status("DIALOG_ERROR", 255))
    };
    let arguments: Vec<OsString> = argv.skip(1).collect();
    let mut config = match Config::read() {
        Ok(config) => config,
        // They do not need its colors.
        Err(_) if matches!(&arguments[..], [one] if one == "--help" || one == "--version") => {
            Config::default()
        }
        Err(message) => return failed(&message, ""),
    };
    let whole = match options::read(arguments.into_iter(), &config) {
        Ok(Run::Help) => return NAME.report_help(options::HELP, 0),
        Ok(Run::Version) => return NAME.report_version(env!("CARGO_PKG_VERSION"), 0),
        Ok(Run::CreateRc(name)) => {
            return match config::write_sample(&config, name) {
                Ok(()) => ExitCode::SUCCESS,
                Err(message) => failed(&message, ""),
            };
        }
        Ok(Run::Boxes(whole)) => whole,
        Err(message) => {
            return failed(&message, "\nTry 'dialog --help' for more information.");
        }
    };
    if !config.colors || !has_colors() {
        config.without_colors();
    }
    match run(whole, &config) {
        Ok(status) => ExitCode::from(status),
        Err(message) => failed(&message, ""),
    }
}

/// The exit status that a variable of the environment has for an end, or its usual one.
fn status(name: &str, usual: u8) -> u8 {
    let own = std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok());
    own.map_or(usual, |n| n.rem_euclid(256) as u8)
}

fn status_of(end: End, common: &Common) -> u8 {
    match end {
        End::Button(Code::Ok) => status("DIALOG_OK", 0),
        End::Button(Code::Cancel) => status("DIALOG_CANCEL", 1),
        End::Button(Code::Extra) => status("DIALOG_EXTRA", 3),
        End::Button(Code::Help) => {
            let of_item =
                common.is(Flag::ItemHelp) && std::env::var_os("DIALOG_ITEM_HELP").is_some();
            let help = status("DIALOG_HELP", 2);
            if of_item {
                status("DIALOG_ITEM_HELP", help)
            } else {
                help
            }
        }
        End::Escape | End::Gone(_) => status("DIALOG_ESC", 255),
        End::Timeout => status("DIALOG_TIMEOUT", status("DIALOG_ESC", 255)),
    }
}

fn said(what: &str) -> impl Fn(io::Error) -> String + '_ {
    move |e| format!("{what}: {}", bu_diag::file_error(&e))
}

fn run(whole: Whole, config: &Config) -> Result<u8, String> {
    let output = whole.output.unwrap_or(2);
    let mut place = bu_sys::shell::duplicate_number(output)
        .map(|fd| Place::new(File::from(fd)))
        .map_err(said(&format!("cannot write to descriptor {output}")))?;
    // What a job says comes from standard input, also when the keys come from elsewhere.
    let input = io::stdin().as_fd().try_clone_to_owned().map(File::from);
    if let Some(fd) = whole.input {
        bu_sys::shell::replace(fd, 0).map_err(said(&format!("cannot read descriptor {fd}")))?;
    }
    let separator = whole.separate_widget.clone().or_else(|| {
        let own = &config.separate_widget;
        (!own.is_empty()).then(|| own.clone())
    });
    let mut answer = Answer::new(separator.unwrap_or_else(|| b"\t".to_vec()));
    for print in &whole.prints {
        let text = answer::print(print, screen_size());
        answer.text.extend(text);
    }
    if whole.boxes.is_empty() && !whole.erase {
        place.take(&mut answer, true).map_err(said(ANSWER))?;
        return Ok(0);
    }
    // The boxes never go where the answer does.
    let screen = io::stdout();
    let out = match screen.is_terminal() && output != 1 {
        true => screen.as_fd().try_clone_to_owned().map(File::from),
        false => File::options().read(true).write(true).open("/dev/tty"),
    }
    .map_err(said("cannot open the terminal"))?;
    let mut stage = open(&out, &whole).map_err(said("cannot open the terminal"))?;
    let mut input = Some(input);
    let mut end = boxes(
        &whole,
        config,
        &mut stage,
        (&mut answer, &mut place),
        &mut input,
    );
    if whole.erase && end.is_ok() {
        let blank = Grid::new(stage.rows, stage.columns, Style::PLAIN);
        let shown = stage.show(&blank).map_err(said("terminal"));
        end = shown.and(end);
    }
    let signal = match end {
        Ok((End::Gone(signal), _)) => signal,
        _ => None,
    };
    // The message has a line of its own.
    if end.is_err() && output == 2 && (place.has_text || !answer.text.is_empty()) {
        answer.text.push(b'\n');
    }
    // Whatever ended the last box, the answers before it count.
    let mut written = Ok(());
    stage.close(signal, || written = place.take(&mut answer, true));
    let (_, status) = end?;
    written.map_err(said(ANSWER)).map(|()| status)
}

/// The rows and columns of the terminal, without a box on it.
fn screen_size() -> (usize, usize) {
    let tty = File::open("/dev/tty").ok();
    let size = tty.and_then(|tty| bu_sys::terminal::window_size(tty.as_fd()).ok());
    size.filter(|s| s.ws_row > 0 && s.ws_col > 0)
        .map_or((24, 80), |s| (s.ws_row.into(), s.ws_col.into()))
}

fn open(out: &File, whole: &Whole) -> io::Result<Stage> {
    let wishes = |keys| Wishes {
        keys,
        mouse: whole
            .boxes
            .first()
            .is_some_and(|b| !b.common.is(Flag::NoMouse)),
        // Measured: without --keep-tite it draws on the screen of the caller, where the box of
        // --infobox stays and --clear alone has something to clear.
        alternate: whole
            .boxes
            .first()
            .is_some_and(|b| b.common.is(Flag::KeepTite)),
        free_row: false,
    };
    // `--input-fd` can name a file or a pipe with the keys. Else they come from the terminal.
    let keys = match whole.input.is_some() && !io::stdin().is_terminal() {
        true => InputMode::Stream,
        false => InputMode::Cbreak,
    };
    let needs_keys = |kind: Kind| {
        !matches!(
            kind,
            Kind::Info | Kind::Gauge | Kind::MixedGauge | Kind::Progress | Kind::TailBehind
        )
    };
    match Stage::open(out.try_clone()?, &wishes(Some(keys))) {
        // What only shows something can do so without a keyboard.
        Err(_) if !whole.boxes.iter().any(|b| needs_keys(b.kind)) => {
            Stage::open(out.try_clone()?, &wishes(None))
        }
        stage => stage,
    }
}

/// Show the boxes one after the other, and say how the last one ended.
fn boxes(
    whole: &Whole,
    config: &Config,
    stage: &mut Stage,
    (answer, place): (&mut Answer, &mut Place),
    input: &mut Option<io::Result<File>>,
) -> Result<(End, u8), String> {
    let mut last = (End::Button(Code::Ok), status("DIALOG_OK", 0));
    let mut behind = Vec::new();
    let mut base: Option<Grid> = None;
    let mut kept: Vec<(Area, Grid)> = Vec::new();
    for (i, wanted) in whole.boxes.iter().enumerate() {
        let common = &wanted.common;
        let mut view = View {
            base: Grid::new(
                stage.rows,
                stage.columns,
                config.style(config::Part::Screen),
            ),
            stage: &mut *stage,
            config,
            common,
            behind: &mut behind,
            last_key: None,
            is_help: false,
        };
        // The boxes before this one stay, unless the terminal has another size now.
        let size = (view.stage.rows, view.stage.columns);
        if let Some(base) = base.take().filter(|b| (b.rows, b.columns) == size) {
            view.base = base;
        }
        let mut under = std::mem::replace(&mut view.base, Grid::new(0, 0, Style::PLAIN));
        view.draw_backtitle(&mut under);
        view.base = under;
        let before = view.base.clone();
        let is_last = i + 1 == whole.boxes.len();
        let (end, area, said) = one(wanted, &mut view, answer, input, is_last)?;
        let status = status_of(end, common);
        answer.give(wanted, end, said.as_ref(), view.last_key.as_ref());
        place.take(answer, false).map_err(self::said(ANSWER))?;
        let now = std::mem::replace(&mut view.base, before);
        if common.is(Flag::KeepWindow) {
            kept.push((area, now.clone()));
        }
        base = Some(if common.is(Flag::Clear) {
            view.backdrop()
        } else {
            now
        });
        last = (end, status);
        if common.is(Flag::BeepAfter) && matches!(end, End::Button(_)) {
            stage.bell();
        }
        let goes_on = match end {
            End::Button(Code::Ok) => true,
            End::Button(_) => wanted.go_on,
            _ => false,
        };
        if !goes_on {
            break;
        }
    }
    // The boxes that asked for it come to the front again, the first one last.
    if let Some(mut grid) = base.filter(|_| !kept.is_empty()) {
        for (area, from) in kept.iter().rev() {
            grid.take(*area, from);
        }
        stage.show(&grid).map_err(said("terminal"))?;
    }
    Ok(last)
}

/// How a box ended, where it was, and what it has for the script, if it is one that asks.
type Shown = (End, Area, Option<Said>);

/// Show one box, and leave it on the screen of the view.
fn one(
    wanted: &Wanted,
    view: &mut View,
    answer: &mut Answer,
    input: &mut Option<io::Result<File>>,
    is_last: bool,
) -> Result<Shown, String> {
    let common = &wanted.common;
    let kind = wanted.kind;
    let size = |from: usize| -> Result<(i64, i64), String> {
        Ok((wanted.number(from, 0)?, wanted.number(from + 1, 0)?))
    };
    let show = |view: &mut View, widget: &mut dyn Widget, answer: &mut Answer| {
        if common.is(Flag::PrintSize) {
            widget.arrange(view);
            answer.size(widget.area());
        }
        let end = view.run(widget).map_err(said("terminal"))?;
        let end = view.sleep(widget, end).map_err(said("terminal"))?;
        view.base = view.over(widget);
        Ok::<Shown, String>((end, widget.area(), None))
    };
    let mut feed = || {
        let input = input.take().ok_or("standard input was read already")?;
        let input = input.map_err(said("standard input"))?;
        Ok::<_, String>(Source::new(
            (!input.is_terminal()).then(|| Feed::new(input)),
        ))
    };
    match kind {
        Kind::Message | Kind::YesNo => {
            let (height, width) = size(1)?;
            let set = if kind == Kind::YesNo {
                Set::YesNo
            } else {
                Set::Ok
            };
            show(
                view,
                &mut Message::new(common, wanted.text(0), height, width, set),
                answer,
            )
        }
        Kind::Info => {
            let (height, width) = size(1)?;
            let mut widget = Message::new(common, wanted.text(0), height, width, Set::None);
            at_once(view, &mut widget, answer)
        }
        Kind::MixedGauge => {
            let (height, width) = size(1)?;
            let mut widget = meters::Mixed::new(wanted, height, width, wanted.number(3, 0)?);
            at_once(view, &mut widget, answer)
        }
        Kind::File => {
            let (height, width) = size(1)?;
            let text = match read(view, wanted)? {
                Ok(text) => text,
                Err(end) => return Ok((end, Area::new(0, 0, 0, 0), None)),
            };
            show(
                view,
                &mut texts::File::new(common, &text, height, width),
                answer,
            )
        }
        Kind::Tail | Kind::TailBehind => {
            let (height, width) = size(1)?;
            let name = OsStr::from_bytes(wanted.text(0));
            let what = name.to_string_lossy();
            // To open a pipe can take forever, and it has no end to look at.
            if std::fs::metadata(name).is_ok_and(|m| m.file_type().is_fifo()) {
                return Err(format!("{what}: Illegal seek"));
            }
            let file = File::open(name).map_err(said(&what))?;
            let set = if kind == Kind::Tail {
                Set::Exit
            } else {
                Set::None
            };
            let mut tail = Tail::new(common, file, (height, width), set).map_err(said(&what))?;
            if kind == Kind::Tail {
                return show(view, &mut tail, answer);
            }
            if is_last {
                return at_once(view, &mut tail, answer);
            }
            tail.arrange(view);
            let area = tail.area();
            view.behind.push(tail);
            Ok((End::Button(Code::Ok), area, None))
        }
        Kind::Input | Kind::Password => {
            let (height, width) = size(1)?;
            let mut widget = inputs::Input::new(wanted, height, width);
            let (end, area, _) = show(view, &mut widget, answer)?;
            Ok((end, area, Some(widget.said())))
        }
        Kind::Edit => {
            let (height, width) = size(1)?;
            let text = match read(view, wanted)? {
                Ok(text) => text,
                Err(end) => return Ok((end, Area::new(0, 0, 0, 0), Some(Said::default()))),
            };
            let mut widget = inputs::Edit::new(common, &text, height, width);
            let (end, area, _) = show(view, &mut widget, answer)?;
            Ok((end, area, Some(widget.said())))
        }
        Kind::Menu | Kind::InputMenu | Kind::Checklist | Kind::Radiolist | Kind::TreeView => {
            let (height, width) = size(1)?;
            let mut widget = lists::List::new(wanted, [height, width, wanted.number(3, 0)?])?;
            let (end, area, _) = show(view, &mut widget, answer)?;
            Ok((end, area, Some(widget.said())))
        }
        Kind::BuildList => {
            let (height, width) = size(1)?;
            let mut widget = lists::Build::new(wanted, [height, width, wanted.number(3, 0)?])?;
            let (end, area, _) = show(view, &mut widget, answer)?;
            Ok((end, area, Some(widget.said())))
        }
        Kind::Form | Kind::PasswordForm | Kind::MixedForm => {
            let (height, width) = size(1)?;
            let mut widget = inputs::Form::new(wanted, [height, width, wanted.number(3, 0)?])?;
            let (end, area, _) = show(view, &mut widget, answer)?;
            Ok((end, area, Some(widget.said(end))))
        }
        Kind::Gauge => {
            let (height, width) = size(1)?;
            let mut widget =
                meters::Gauge::new(wanted, height, width, wanted.number(3, 0)?, feed()?);
            show(view, &mut widget, answer)
        }
        Kind::Pause => {
            let (height, width) = size(1)?;
            let mut widget = meters::Pause::new(wanted, height, width, wanted.number(3, 0)?);
            show(view, &mut widget, answer)
        }
        Kind::Range => {
            let (height, width) = size(1)?;
            let numbers = [
                wanted.number(3, 0)?,
                wanted.number(4, 0)?,
                wanted.number(5, 0)?,
            ];
            let mut widget = meters::Range::new(wanted, [height, width], numbers);
            let (end, area, _) = show(view, &mut widget, answer)?;
            let value = widget.value.to_string().into_bytes();
            Ok((end, area, Some(Said::text(value))))
        }
        Kind::Calendar => {
            let (height, width) = size(1)?;
            let date = [
                wanted.number(3, -1)?,
                wanted.number(4, -1)?,
                wanted.number(5, -1)?,
            ];
            let clock = dates::Clock::new();
            let mut widget = dates::Calendar::new(wanted, [height, width], date, clock)?;
            let (end, area, _) = show(view, &mut widget, answer)?;
            let format = common
                .date_format
                .clone()
                .unwrap_or_else(|| "%d/%m/%Y".into());
            let date = dates::Clock::new().format(&widget.wall, &format);
            Ok((end, area, Some(Said::text(date))))
        }
        Kind::Time => {
            let (height, width) = size(1)?;
            let time = [
                wanted.number(3, -1)?,
                wanted.number(4, -1)?,
                wanted.number(5, -1)?,
            ];
            let clock = dates::Clock::new();
            let mut widget = dates::Time::new(wanted, [height, width], time, clock.now());
            let (end, area, _) = show(view, &mut widget, answer)?;
            let format = common
                .time_format
                .clone()
                .unwrap_or_else(|| "%H:%M:%S".into());
            let time = clock.format(&widget.wall, &format);
            Ok((end, area, Some(Said::text(time))))
        }
        Kind::SelectFile | Kind::SelectDirectory => {
            let (height, width) = size(1)?;
            let mut widget = files::Files::new(wanted, height, width);
            let (end, area, _) = show(view, &mut widget, answer)?;
            Ok((end, area, Some(Said::text(widget.path.bytes()))))
        }
        Kind::Progress | Kind::Program => {
            let has_text = wanted.arguments.len() == 3;
            let text = if has_text { wanted.text(0) } else { b"" };
            let ends = kind == Kind::Progress;
            let size = size(usize::from(has_text))?;
            let mut widget = texts::Output::new(common, text, size, feed()?, ends);
            show(view, &mut widget, answer)
        }
        Kind::Command => {
            let has_text = wanted.arguments.len() == 4;
            let text = if has_text { wanted.text(0) } else { b"" };
            let at = usize::from(has_text);
            let size = size(at + 1)?;
            let (mut child, from) = start(wanted.text(at)).map_err(said("/bin/sh"))?;
            let source = Source::new(Some(Feed::new(from)));
            let mut widget = texts::Output::new(common, text, size, source, false);
            let end = show(view, &mut widget, answer);
            // Who left the box does not wait for the command.
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
                let _ = child.wait();
            }
            end
        }
    }
}

/// Show a box that waits for nothing.
fn at_once(view: &mut View, widget: &mut dyn Widget, answer: &mut Answer) -> Result<Shown, String> {
    widget.arrange(view);
    if view.common.is(Flag::PrintSize) {
        answer.size(widget.area());
    }
    view.show(widget).map_err(said("terminal"))?;
    let end = view.sleep(widget, End::Button(Code::Ok));
    view.base = view.over(widget);
    Ok((end.map_err(said("terminal"))?, widget.area(), None))
}

/// Run a command, whose output and errors come out of one pipe.
fn start(command: &[u8]) -> io::Result<(Child, io::PipeReader)> {
    let (from, to) = io::pipe()?;
    let child = Command::new("/bin/sh")
        .arg("-c")
        .arg(OsStr::from_bytes(command))
        .stdin(Stdio::null())
        .stdout(to.try_clone()?)
        .stderr(to)
        .spawn()?;
    Ok((child, from))
}

/// The file of a box, or how the box ended before it was read.
fn read(view: &mut View, wanted: &Wanted) -> Result<Result<Vec<u8>, End>, String> {
    let name = OsStr::from_bytes(wanted.text(0));
    match view.load(name).map_err(said("terminal"))? {
        Loaded::Text(text) => Ok(Ok(text)),
        Loaded::Failed(e) => Err(said(&name.to_string_lossy())(e)),
        Loaded::Ended(end) => Ok(Err(end)),
    }
}
