//! ncdu(1): what takes the space in a folder, from the largest item to the smallest.
#![forbid(unsafe_code)]
mod browser;
mod export;
mod grid;
mod import;
mod item;
mod options;
mod output;
mod page;
mod refresh;
mod remove;
mod scan;
mod text;
mod tree;
mod ui;
mod watch;

use browser::Browser;
use item::Sink;
use options::{complain, Run, Settings};
use output::Output;
use page::Page;
use scan::Top;
use std::{
    ffi::OsString,
    fs::File,
    io::{self, BufWriter, IsTerminal},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::Path,
    process::ExitCode,
    time::SystemTime,
};
use tree::{Builder, Tree};
use ui::{Progress, Ui};
use watch::{Line, Quiet, Stop, Watch};

const NAME: bu_diag::Diagnostics<'static> = bu_diag::Diagnostics("ncdu");

/// Runs ncdu with argv, whose first item is the program name.
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let settings = match options::read(argv.skip(1), Path::new("/etc/ncdu.conf")) {
        Ok(Run::Help) => return NAME.report_help(options::HELP, 0),
        Ok(Run::Version) => return NAME.report_version(env!("CARGO_PKG_VERSION"), 0),
        Ok(Run::Go(settings)) => settings,
        Err(message) => {
            complain(&message);
            return ExitCode::FAILURE;
        }
    };
    let said = match run(*settings) {
        Ok(()) | Err(Stop::Quit) => return ExitCode::SUCCESS,
        // The reader has enough, or the terminal is gone.
        Err(Stop::Output(e)) if e.kind() == io::ErrorKind::BrokenPipe => None,
        Err(Stop::Signal) => None,
        Err(Stop::Said(text)) => (!text.is_empty()).then_some(text),
        Err(Stop::Output(e)) => Some(format!("Output error: {}.", bu_diag::file_error(&e))),
        Err(Stop::Terminal(e)) => Some(format!("Terminal error: {}.", bu_diag::file_error(&e))),
    };
    if let Some(text) = said {
        complain(&text);
    }
    ExitCode::FAILURE
}

enum Source {
    Folder(OsString),
    Import(OsString, File),
}

/// The folder that was scanned, which stays open, and how much of it could not be read.
type Read = (Option<Top>, u64);

/// Fill the sink from the folder or the export.
fn fill(
    source: Source,
    settings: &Settings,
    sink: &mut dyn Sink,
    watch: &mut dyn Watch,
) -> Result<Read, Stop> {
    match source {
        Source::Folder(path) => {
            let top = Top::open(Path::new(&path)).map_err(Stop::Said)?;
            let report = scan::scan(&top, &settings.scan, sink, watch)?;
            Ok((Some(top), report.lost))
        }
        Source::Import(_, file) => import::import(file, sink, watch).map(|()| (None, 0)),
    }
}

/// The same, with what the user sees meanwhile.
fn read(
    source: Source,
    settings: &Settings,
    progress: u8,
    sink: &mut dyn Sink,
    ui: &mut Option<Ui>,
) -> Result<Read, Stop> {
    let sentence = |stop| match stop {
        Stop::Said(text) if !text.ends_with('.') => Stop::Said(text + "."),
        stop => stop,
    };
    let with_size = settings.export.is_none();
    if progress == 0 {
        return fill(source, settings, sink, &mut Quiet).map_err(sentence);
    }
    if progress == 1 {
        let si = with_size.then_some(settings.view.si);
        // A line in the export itself would spoil it.
        let to_stderr = settings.export.as_ref().is_some_and(|path| path == "-");
        let out: Box<dyn io::Write> = match to_stderr {
            true => Box::new(io::stderr()),
            false => Box::new(io::stdout()),
        };
        let mut line = Line::new(out, settings.slow, si);
        let result = fill(source, settings, sink, &mut line);
        line.end();
        return result.map_err(sentence);
    }
    let name = match &source {
        Source::Folder(path) | Source::Import(path, _) => path.clone(),
    };
    let is_import = matches!(source, Source::Import(..));
    let ui = match ui {
        Some(ui) => ui,
        None => {
            // An export can go to standard output, and the screen would spoil it there.
            let direct = settings.export.is_some() && !io::stdout().is_terminal();
            ui.insert(Ui::open(settings.view.scheme, direct).map_err(Stop::Said)?)
        }
    };
    let mut progress = Progress::new(ui, &settings.view, is_import, with_size, settings.slow);
    match fill(source, settings, sink, &mut progress) {
        Err(Stop::Said(reason)) => {
            progress.failed(name.as_bytes(), reason.trim_end_matches('.'))?;
            // It was said already.
            Err(Stop::Said(String::new()))
        }
        result => result,
    }
}

fn run(mut settings: Settings) -> Result<(), Stop> {
    let is_import = settings.import.is_some();
    let from_stdin = settings.import.as_ref().is_some_and(|path| path == "-");
    let progress = settings.progress.unwrap_or(match &settings.export {
        Some(path) if path == "-" => 0,
        Some(_) => 1,
        None => 2,
    });
    if settings.export.is_none() || progress == 2 {
        if !from_stdin && !io::stdin().is_terminal() {
            let text = "Standard input is not a TTY. Did you mean to import a file using '-f -'?";
            return Err(Stop::Said(text.into()));
        }
        // It is no use to scan for a long time first.
        let term = std::env::var_os("TERM").filter(|term| !term.is_empty());
        let term = term.unwrap_or("unknown".into());
        if term.to_str().and_then(bu_screen::entry).is_none() {
            return Err(Stop::Said(format!(
                "Error opening terminal: {}.",
                text::visible(term.as_bytes(), 0)
            )));
        }
    }
    let cannot_open = |path: &OsString| {
        let path = path.clone();
        move |e: io::Error| Stop::Said(options::cannot_open(path.as_bytes(), &e))
    };
    let source = match &settings.import {
        Some(path) if from_stdin => {
            let stdin = io::stdin().as_fd().try_clone_to_owned();
            Source::Import(path.clone(), stdin.map_err(cannot_open(path))?.into())
        }
        Some(path) => Source::Import(path.clone(), File::open(path).map_err(cannot_open(path))?),
        None => Source::Folder(settings.folder.clone().unwrap_or(".".into())),
    };
    let mut ui = None;
    if let Some(path) = &settings.export {
        let output = Output::open(path).map_err(cannot_open(path))?;
        settings.scan.own = output.own();
        let out = BufWriter::with_capacity(1 << 16, &output.file);
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let time = now.map_or(0, |now| now.as_secs());
        let mut exporter = export::Exporter::new(out, time, settings.scan.extended);
        return match read(source, &settings, progress, &mut exporter, &mut ui) {
            Ok((_, lost)) => {
                let done = exporter.finish().and_then(|()| output.finish());
                done.map_err(Stop::Output)?;
                match lost {
                    0 => Ok(()),
                    1 => Err("1 item could not be read. The export marks it.".into()),
                    n => Err(format!(
                        "{n} items could not be read. The export marks them."
                    )),
                }
                .map_err(Stop::Said)
            }
            Err(stop) => {
                // On standard output, what is there can still be of use.
                let _ = exporter.stop();
                // It is no export without its end, whoever has ended it.
                Err(match stop {
                    Stop::Quit => Stop::Said(String::new()),
                    stop => stop,
                })
            }
        };
    }
    let mut tree = Tree::new(settings.scan.extended);
    let mut sink = Builder::new(&mut tree);
    let (top, _) = read(source, &settings, progress, &mut sink, &mut ui)?;
    tree.root = sink.top;
    tree.count();
    let Some(root) = tree.root else {
        return Ok(());
    };
    let ui = match ui {
        Some(ui) => ui,
        None => Ui::open(settings.view.scheme, false).map_err(Stop::Said)?,
    };
    let page = Page::new(settings.view, is_import, root);
    let mut browser = Browser {
        ui,
        tree,
        page,
        top,
        options: settings.scan,
        slow: settings.slow,
    };
    let end = browser.run();
    // A large tree is not taken apart item by item: the process ends.
    let Browser { ui, tree, .. } = browser;
    drop(ui);
    std::mem::forget(tree);
    end
}
