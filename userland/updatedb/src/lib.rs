//! A database of path names for locate, from find's search of the paths.
#![forbid(unsafe_code)]
mod scan;

use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, BufWriter, Write},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "Usage: updatedb [OPTION]...
Write a database of path names for locate.
  --localpaths='PATH...'    Search these directories (/).
  --netpaths='PATH...'      Search these network directories too.
  --prunepaths='REGEX...'   Leave out directories whose whole path matches.
  --prunefs='TYPE...'       Leave out file systems of these types.
  --findoptions='OPTION...' Search with these options of find.
  --localuser=USER          Search the local directories as USER.
  --netuser=USER            Search the network directories as USER (daemon).
  --output=FILE             Replace FILE, not /var/cache/locate/locatedb.
  --dbformat=FORMAT         Write the format LOCATE02 or slocate.
  --help                    Show this summary.
  --version                 Print the release.
";

const OPTIONS: &[Spec] = &[
    Spec::new("localpaths", None, Arg::Required),
    Spec::new("netpaths", None, Arg::Required),
    Spec::new("prunepaths", None, Arg::Required),
    Spec::new("prunefs", None, Arg::Required),
    Spec::new("findoptions", None, Arg::Required),
    Spec::new("localuser", None, Arg::Required),
    Spec::new("netuser", None, Arg::Required),
    Spec::new("output", None, Arg::Required),
    Spec::new("dbformat", None, Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = bu_diag::Diagnostics("updatedb");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    // The reference reads its words in order: --help or --version answers
    // before a later word it does not take, and such a word is refused
    // before a later --help. Only the options ahead of the first operand count.
    let cut = match bu_opt::parse_native(OPTIONS, &args, true, |_| false) {
        Ok(p) => p
            .operands
            .first()
            .and_then(|word| args.iter().position(|a| std::ptr::eq(a.as_os_str(), *word)))
            .unwrap_or(args.len()),
        Err(_) => args.len(),
    };
    // It takes no option by the start of its name.
    let short = args[..cut].iter().position(|a| match a.as_bytes() {
        [b'-', b'-', word @ ..] if !word.is_empty() => {
            let name = word.split(|&b| b == b'=').next();
            !OPTIONS.iter().any(|o| Some(o.name().as_bytes()) == name)
        }
        _ => false,
    });
    let cut = short.unwrap_or(cut);
    let (ahead, error) = bu_opt::getopt_partial(OPTIONS, &args[..cut]);
    for o in &ahead.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    if let Err(e) = error {
        return match unknown(&args[..cut]) {
            Some(word) => invalid(&diag, word),
            None => diag.usage_os(&e, 1),
        };
    }
    // The reference names any word it does not take, operands included.
    if let Some(word) = args.get(cut) {
        return invalid(&diag, word);
    }
    match run(ahead) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Bare(text)) => {
            bu_sys::eprintln!("{text}");
            ExitCode::FAILURE
        }
        Err(Failure::Said(text, status)) => diag.error(text, status),
    }
}

/// The first option word that names no option, for the reference's wording.
fn unknown(args: &[OsString]) -> Option<&OsStr> {
    args.iter()
        .map(OsString::as_os_str)
        .take_while(|a| a.as_bytes() != b"--")
        .find(|a| match a.as_bytes() {
            [b'-', b'-', word @ ..] => bu_opt::long_option(OPTIONS, word).is_err(),
            [b'-', flags @ ..] => !flags.is_empty() && flags.iter().any(|&c| c != b'v'),
            _ => false,
        })
}

fn invalid(diag: &bu_diag::Diagnostics, word: &OsStr) -> ExitCode {
    let mut reason = OsString::from("invalid option ");
    let name = match word.as_bytes() {
        long @ [b'-', b'-', ..] => long.split(|&b| b == b'=').next().unwrap_or(long),
        other => other,
    };
    reason.push(OsStr::from_bytes(name));
    diag.usage_os(&reason, 1)
}

/// What stopped the command, with its status or in the reference's bare form.
enum Failure {
    Said(String, u8),
    Bare(String),
}
impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self::Said(text, 1)
    }
}

fn words(s: &OsStr) -> impl Iterator<Item = &OsStr> {
    s.as_bytes()
        .split(u8::is_ascii_whitespace)
        .filter(|b| !b.is_empty())
        .map(OsStr::from_bytes)
}

#[derive(Clone, Copy)]
enum Format {
    Locate02,
    Slocate,
}

/// Each name is stored as the change in the length of the prefix that it
/// shares with the one before, and then the rest of it. A long change is a
/// big-endian word behind the byte 128.
fn encode(mut out: impl Write, names: &[&[u8]], format: Format) -> io::Result<()> {
    out.write_all(match format {
        Format::Locate02 => b"\0LOCATE02\0",
        // The level of security: locate shows only what its caller can see.
        Format::Slocate => b"1",
    })?;
    let mut prior: &[u8] = b"";
    let mut shared = 0i32;
    for name in names {
        let n = prior
            .iter()
            .zip(*name)
            .take_while(|(a, b)| a == b)
            .count()
            .min(i16::MAX as usize);
        let delta = n as i32 - shared;
        if (-127..=127).contains(&delta) {
            out.write_all(&[delta as u8])?
        } else {
            out.write_all(&[128])?;
            out.write_all(&(delta as i16).to_be_bytes())?
        }
        out.write_all(&name[n..])?;
        out.write_all(&[0])?;
        shared = n as i32;
        prior = name;
    }
    out.flush()
}

/// Put the names in `dest` at once, so that a reader finds the old ones or the
/// new ones.
fn store(dest: &Path, names: &[&[u8]], format: Format, mode: u32) -> io::Result<()> {
    let temp = dest.with_file_name(format!(".locatedb.{}", std::process::id()));
    let (guard, file) = bu_sys::ScratchFile::create(temp)?;
    encode(BufWriter::new(&file), names, format)?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.sync_all()?;
    fs::rename(guard.path(), dest)
}

fn run(p: Parsed) -> Result<(), Failure> {
    // The last of an option counts, and then the variable that stands for it.
    let setting = |option: &str, variable: &str, default: &str| {
        let given = p.options.iter().rev().find(|o| o.name == option);
        let value = given.and_then(|o| o.value.map(OsStr::to_owned));
        value
            .or_else(|| std::env::var_os(variable))
            .unwrap_or_else(|| default.into())
    };
    let option = |name: &str| {
        let given = p.options.iter().rev().find(|o| o.name == name);
        given.and_then(|o| o.value)
    };
    let format = match option("dbformat").unwrap_or_default().as_bytes() {
        b"" | b"LOCATE02" => Format::Locate02,
        b"slocate" => Format::Slocate,
        other => {
            return Err(Failure::Bare(format!(
                "Unsupported locate database format {}: Supported formats are:\n\
                 LOCATE02, slocate",
                String::from_utf8_lossy(other)
            )))
        }
    };
    let prune = setting(
        "prunepaths",
        "PRUNEPATHS",
        "/afs /amd /proc /sfs /tmp /usr/tmp /var/tmp",
    );
    let options = setting("findoptions", "FINDOPTIONS", "");
    // A -regextype among the options is also that of these expressions. In some
    // types a group has no backslashes, and one with them would match nothing.
    let mut syntax = OsStr::new("emacs");
    let mut given = words(&options);
    while let Some(word) = given.next() {
        if word == "-regextype" {
            syntax = given.next().unwrap_or(syntax);
        }
    }
    let plain = [
        "awk",
        "egrep",
        "gnu-awk",
        "posix-awk",
        "posix-egrep",
        "posix-extended",
    ];
    let [open, or, close] = if plain.iter().any(|&name| syntax == name) {
        ["(^", "|", "$)"]
    } else {
        [r"\(^", r"\|", r"$\)"]
    };
    let mut regex = OsString::new();
    for path in words(&prune) {
        if path.as_bytes().ends_with(b"/") {
            let path = path.to_string_lossy();
            return Err(format!("{path}: pruned paths should not contain trailing slashes").into());
        }
        if !regex.is_empty() {
            regex.push(or);
        }
        regex.push(open);
        regex.push(path);
        regex.push(close);
    }
    if regex.is_empty() {
        regex.push(open);
        regex.push(close);
    }
    let types = setting(
        "prunefs",
        "PRUNEFS",
        "9P NFS afs autofs cifs coda devfs devpts ftpfs fuse.s3fs iso9660 mfs \
         ncpfs nfs nfs4 proc shfs smbfs sysfs",
    );
    let local = setting("localpaths", "SEARCHPATHS", "/");
    let net = setting("netpaths", "NETPATHS", "");
    let output = option("output").filter(|o| !o.is_empty());
    let dest = Path::new(output.unwrap_or(OsStr::new("/var/cache/locate/locatedb")));
    let failed = |e: io::Error| format!("{}: {}", dest.display(), bu_diag::file_error(&e));
    // The search leaves the directory that a relative name starts from.
    let dest: PathBuf = std::path::absolute(dest).map_err(failed)?;

    let expression = |paths: &OsStr, types: &OsStr| {
        let mut args: Vec<OsString> = words(paths)
            .chain(words(&options))
            .map(Into::into)
            .collect();
        args.push("(".into());
        for kind in words(types) {
            args.extend(["-fstype".into(), kind.into(), "-o".into()]);
        }
        args.extend(["-type", "d", "-regextype"].map(Into::into));
        args.extend([syntax.into(), "-regex".into()]);
        args.push(regex.clone());
        args.extend([")", "-prune", "-o", "-print0"].map(Into::into));
        args
    };
    // FreeBSD's own database has what the user nobody can see. So a search for root is one as
    // nobody there, and only root can read what another user found.
    let is_root = bu_sys::user_ids().1 == 0;
    let careful = cfg!(target_os = "freebsd") && is_root;
    // Everybody can read the system's own database. On Breenix it has only what everybody can see.
    let is_shared = output.is_none() && cfg!(target_os = "breenix") && is_root;
    let local_default = if careful || is_shared { "nobody" } else { "" };
    let net_default = if careful { "nobody" } else { "daemon" };
    let mut mode = 0o644;
    let mut found = Vec::new();
    if words(&local).next().is_some() {
        let name = setting("localuser", "LOCALUSER", local_default);
        if careful && name != "nobody" {
            mode = 0o600;
        }
        scan::scan(&expression(&local, &types), scan::local_user(&name)?, &mut found)?;
    }
    if words(&net).next().is_some() {
        let name = setting("netuser", "NETUSER", net_default);
        if careful && name != "nobody" {
            mode = 0o600;
        }
        scan::scan(&expression(&net, OsStr::new("")), scan::net_user(&name)?, &mut found)?;
    }
    let mut names: Vec<&[u8]> = found
        .split(|&b| b == 0)
        .filter(|name| !name.is_empty())
        .collect();
    names.sort_unstable();
    // Debian's package makes the folder. FreeBSD has none until somebody does.
    if cfg!(target_os = "freebsd") && output.is_none() {
        if let Some(folder) = dest.parent().filter(|folder| !folder.exists()) {
            fs::create_dir(folder).map_err(failed)?;
            fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).map_err(failed)?;
        }
    }
    store(&dest, &names, format, mode).map_err(|e| {
        Failure::Said(
            format!("{}: {}", dest.display(), bu_diag::file_error(&e)),
            2,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::main;
    use std::process::ExitCode;

    fn status(args: &[&str]) -> ExitCode {
        main(["updatedb"].iter().chain(args).map(Into::into))
    }

    /// The reference reads its words in order (manual probe in the pinned
    /// image; suite cases operand and operand-help pin the refusals).
    #[test]
    fn help_and_version_answer_before_a_later_word_they_do_not_take() {
        assert_eq!(status(&["--help", "extra"]), ExitCode::SUCCESS);
        assert_eq!(status(&["--version", "extra"]), ExitCode::SUCCESS);
        assert_eq!(status(&["--help", "--bogus"]), ExitCode::SUCCESS);
        assert_eq!(status(&["extra", "--help"]), ExitCode::from(1));
        assert_eq!(status(&["--bogus", "--version"]), ExitCode::from(1));
    }
}
