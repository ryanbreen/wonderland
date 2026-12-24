#![forbid(unsafe_code)]
mod draw;
mod node;
mod options;
mod rules;
#[cfg(test)]
mod tests;
mod text;

use bu_diag::Diagnostics;
use options::{Options, Request, Source};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, IsTerminal, Write},
    os::{fd::AsFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "Usage: tree [OPTION]... [DIRECTORY]...
Draw a hierarchy and count the entries shown.
What is listed:
  -a, -d, -l       Hidden names too, directories only, follow links to them
  -f, -x           Show each path from the top, stay on one file system
  -L N             Go N levels down
  -P, -I PATTERN   List only, or leave out, matching names (a|b for either)
  --ignore-case    Let -P, -I, and --gitignore take either case
  --matchdirs      Let -P match a directory and show what is in it
  --gitignore      Leave out what .gitignore files name
  --gitfile FILE   Read such a file as well
  --prune          Leave out empty directories
  --filelimit N    Do not open a directory of more than N entries
  -o FILE          Write to FILE
  --noreport       Leave out the counts at the end
What is shown of each:
  -p, -u, -g       Permissions, owner, group
  -s, -h, --si     Size in bytes, by powers of 1024, by powers of 1000
  --du             Size of directories with what is in them
  -D, --timefmt F  Time of the last change, in the format F
  -F               A character for the kind, as in ls -F
  --inodes, --device  Inode number, device number
  --metafirst      Put all that ahead of the lines
  -q, -N, -Q       Names with ? for control characters, as is, in quotes
Order:
  -v, -t, -c, -U   By version, change, status change, or not at all
  --sort WORD      name, version, size, mtime, ctime, or none
  -r, --dirsfirst, --filesfirst  Reversed, directories or files first
Form:
  -i, -A, -S       No lines, terminal lines, code page 437 lines
  -n, -C           Never color, always color
  --charset NAME   Draw lines for that character set
  -J, -X, -H BASE  JSON, XML, HTML with links that start with BASE
  -T TITLE, --nolinks, --hintro FILE, --houtro FILE  Change the HTML
  --hyperlink, --scheme S, --authority H  Terminal hyperlinks
Input:
  --fromfile, --fromtabfile  Read paths, or tab-indented names, from files
  --fflinks        Take \"a -> b\" in them as a link
  --opt-toggle     Let a repeated flag turn itself off
  --help, --version
";

impl Options {
    fn listed(&self) -> bool {
        self.source != Source::Disk
    }
}

/// The file of -o, with what it holds still there.
fn create(name: &Path) -> io::Result<fs::File> {
    let mut how = fs::OpenOptions::new();
    how.write(true).create(true).truncate(false).open(name)
}

/// What a file to read is, where a period stands for standard input.
fn identity(input: &Path) -> io::Result<fs::Metadata> {
    if input != Path::new(".") {
        return fs::metadata(input);
    }
    let fd = bu_sys::stdin()?.as_fd().try_clone_to_owned()?;
    fs::File::from(fd).metadata()
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("tree");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let (options, operands) = match options::parse(argv.skip(1).collect()) {
        Ok(Request::Help) => return diag.report_help(HELP, 0),
        Ok(Request::Version) => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
        Ok(Request::List(options, operands)) => (options, operands),
        Err(e) => return diag.error(e, 1),
    };
    if options.git_files.iter().any(|f| fs::File::open(f).is_err()) {
        return diag.error("Could not load gitignore file", 1);
    }
    for file in options.intro.iter().chain(&options.outro) {
        if let Err(e) = fs::File::open(file) {
            return diag.operand(file, bu_diag::file_error(&e));
        }
    }
    let mut roots: Vec<&Path> = operands.iter().map(Path::new).collect();
    if roots.is_empty() {
        roots.push(Path::new(OsStr::new(".")));
    }
    let tty = options.output.is_none() && io::stdout().is_terminal();
    let mut tree = draw::Tree::new(&options, tty);
    let result = match &options.output {
        Some(name) => {
            let mut read = options.git_files.clone();
            read.extend(options.intro.iter().chain(&options.outro).cloned());
            if options.listed() {
                read.extend(roots.iter().map(|root| root.to_path_buf()));
            }
            // Before the output is opened, which can take the last free descriptor.
            let known = |path: PathBuf| identity(&path).ok().map(|meta| (path, meta));
            let read: Vec<_> = read.into_iter().filter_map(known).collect();
            let Ok(file) = create(name) else {
                let name = name.display();
                return diag.error(format!("invalid filename '{name}'"), 1);
            };
            let output = match file.metadata() {
                Ok(output) => output,
                Err(e) => return diag.operand(name, bu_diag::file_error(&e)),
            };
            if output.is_file() {
                let same = |m: &fs::Metadata| (m.dev(), m.ino()) == (output.dev(), output.ino());
                if let Some((input, _)) = read.iter().find(|(_, meta)| same(meta)) {
                    return diag.operand(input, "input file is output file");
                }
                if let Err(e) = file.set_len(0) {
                    return diag.operand(name, bu_diag::file_error(&e));
                }
            }
            let mut out = io::BufWriter::new(file);
            tree.list(&mut out, &roots).and_then(|()| out.flush())
        }
        None => bu_diag::stdout(|out| tree.list(out, &roots)),
    };
    diag.finish(result, if tree.reader.errors == 0 { 0 } else { 2 })
}
