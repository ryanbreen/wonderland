//! The types of files: how to know one by its name or its first line, and the options that go
//! with it. The names of the types are those of Vim's reference manual, filetype.txt; the rules
//! are from how the programs that read these files find them, and from their grammars.

/// A type, what the names of its files end in after a dot, the whole names that it has, the
/// programs that a first line names for it, its options, and those for :filetype indent.
struct Kind(
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// Comments as C has them, and as C++ and those after it have them too.
macro_rules! blocks {
    () => {
        r"comments=sO:*\ -,mO:*\ \ ,exO:*/,s1:/*,mb:*,ex:*/"
    };
}
macro_rules! code {
    () => {
        "formatoptions-=t formatoptions+=croql "
    };
}
macro_rules! hash {
    () => {
        "formatoptions-=t formatoptions+=croql comments=b:#"
    };
}
const PLAIN: &str = "autoindent";
const BRACES: &str = "cindent";

const KINDS: &[Kind] = &[
    Kind(
        "c",
        "c",
        "",
        "tcc",
        concat!(code!(), blocks!(), ",://"),
        BRACES,
    ),
    Kind(
        "cpp",
        "cc cpp cxx c++ h hh hpp hxx h++ ipp tpp inl",
        "",
        "",
        concat!(code!(), blocks!(), ",:///,://"),
        BRACES,
    ),
    Kind(
        "sh",
        "sh bash ksh env bats ebuild",
        ".bashrc .bash_profile .bash_login .bash_logout .bash_aliases .profile .kshrc .env \
         bashrc profile bash.bashrc PKGBUILD APKBUILD",
        "sh bash dash ksh mksh ash",
        hash!(),
        PLAIN,
    ),
    Kind(
        "zsh",
        "zsh",
        ".zshrc .zshenv .zprofile .zlogin .zlogout zshrc zshenv zprofile",
        "zsh",
        hash!(),
        PLAIN,
    ),
    Kind(
        "python",
        "py pyi pyw",
        "SConstruct SConscript .pythonrc",
        "python python2 python3 pypy pypy3",
        r"expandtab shiftwidth=4 softtabstop=4 tabstop=4 comments=b:#,fb:- ",
        PLAIN,
    ),
    Kind(
        "rust",
        "rs",
        "",
        "",
        concat!(
            "expandtab shiftwidth=4 softtabstop=4 textwidth=99 formatoptions-=t \
             formatoptions+=croqnlj comments=s0:/*!,ex:*/,s1:/*,mb:*,ex:*/,:///,://!,://"
        ),
        BRACES,
    ),
    Kind(
        "go",
        "go",
        "",
        "",
        "noexpandtab shiftwidth=0 softtabstop=0 formatoptions-=t comments=s1:/*,mb:*,ex:*/,://",
        BRACES,
    ),
    Kind(
        "gomod",
        "",
        "go.mod",
        "",
        "formatoptions-=t comments=://",
        PLAIN,
    ),
    Kind(
        "javascript",
        "js mjs cjs es6",
        "",
        "node nodejs bun",
        concat!(code!(), blocks!(), ",://"),
        BRACES,
    ),
    Kind(
        "javascriptreact",
        "jsx",
        "",
        "",
        concat!(code!(), blocks!(), ",://"),
        BRACES,
    ),
    Kind(
        "typescript",
        "ts mts cts",
        "",
        "deno ts-node",
        concat!(code!(), blocks!(), ",://"),
        BRACES,
    ),
    Kind(
        "typescriptreact",
        "tsx",
        "",
        "",
        concat!(code!(), blocks!(), ",://"),
        BRACES,
    ),
    Kind(
        "java",
        "java jav",
        "",
        "",
        concat!(code!(), blocks!(), ",://"),
        BRACES,
    ),
    Kind(
        "json",
        "json webmanifest geojson ipynb har",
        ".babelrc .eslintrc .prettierrc composer.lock flake.lock",
        "",
        "formatoptions-=t comments=",
        BRACES,
    ),
    Kind(
        "jsonc",
        "jsonc json5",
        "tsconfig.json jsconfig.json",
        "",
        "formatoptions-=t comments=s1:/*,mb:*,ex:*/,://",
        BRACES,
    ),
    Kind(
        "yaml",
        "yaml yml",
        ".clang-format .clang-tidy .clangd",
        "",
        "expandtab shiftwidth=2 softtabstop=2 formatoptions-=t formatoptions+=croql comments=:#",
        PLAIN,
    ),
    Kind(
        "toml",
        "toml",
        "Cargo.lock Pipfile poetry.lock uv.lock",
        "",
        "comments=:#",
        PLAIN,
    ),
    Kind(
        "dosini",
        "ini inf",
        ".npmrc .pypirc setup.cfg php.ini",
        "",
        "formatoptions-=t formatoptions+=croql comments=:;,:#",
        PLAIN,
    ),
    Kind("desktop", "desktop directory", "", "", "comments=:#", PLAIN),
    Kind(
        "gitconfig",
        "gitconfig",
        ".gitconfig .gitmodules",
        "",
        "formatoptions-=t formatoptions+=croql comments=:#,:;",
        PLAIN,
    ),
    Kind(
        "editorconfig",
        "",
        ".editorconfig",
        "",
        "comments=:#,:;",
        PLAIN,
    ),
    Kind(
        "markdown",
        "md markdown mdown mkd mkdn mdwn",
        "",
        "",
        "expandtab shiftwidth=4 softtabstop=4 tabstop=4 formatoptions+=ln formatoptions-=r \
         formatoptions-=o comments=fb:*,fb:-,fb:+,n:>",
        PLAIN,
    ),
    Kind(
        "html",
        "html htm shtml",
        "",
        "",
        r"comments=s:<!--,m:\ \ \ \ ,e:-->",
        PLAIN,
    ),
    Kind(
        "xml",
        "xml xsl xslt rss atom plist",
        "",
        "",
        "formatoptions-=t formatoptions+=croql comments=s:<!--,e:-->",
        PLAIN,
    ),
    Kind(
        "svg",
        "svg",
        "",
        "",
        "formatoptions-=t formatoptions+=croql comments=s:<!--,e:-->",
        PLAIN,
    ),
    Kind(
        "css",
        "css",
        "",
        "",
        "iskeyword+=- formatoptions-=t formatoptions+=croql comments=s1:/*,mb:*,ex:*/",
        BRACES,
    ),
    Kind(
        "scss",
        "scss",
        "",
        "",
        "expandtab shiftwidth=2 softtabstop=2 comments=s1:/*,mb:*,ex:*/,://",
        BRACES,
    ),
    Kind(
        "sql",
        "sql",
        "",
        "",
        "formatoptions-=t comments=s1:/*,mb:*,ex:*/,:--,://",
        PLAIN,
    ),
    Kind(
        "make",
        "mk mak make dsp",
        "makefile Makefile GNUmakefile Makefile.am Makefile.in",
        "make gmake",
        "noexpandtab shiftwidth=0 softtabstop=0 formatoptions-=t formatoptions+=croql comments=b:#",
        PLAIN,
    ),
    Kind(
        "cmake",
        "cmake",
        "CMakeLists.txt",
        "",
        "comments=b:#",
        PLAIN,
    ),
    Kind(
        "dockerfile",
        "dockerfile containerfile",
        "Dockerfile Containerfile dockerfile",
        "",
        "comments=:#",
        PLAIN,
    ),
    Kind("diff", "diff patch rej", "", "", "", ""),
    Kind(
        "gitcommit",
        "",
        "COMMIT_EDITMSG MERGE_MSG TAG_EDITMSG NOTES_EDITMSG SQUASH_MSG EDIT_DESCRIPTION",
        "",
        "textwidth=72 formatoptions-=c formatoptions-=r formatoptions-=o formatoptions-=q \
         formatoptions+=tln comments=:#",
        PLAIN,
    ),
    Kind(
        "gitrebase",
        "",
        "git-rebase-todo",
        "",
        "formatoptions-=t comments=:#",
        "",
    ),
    Kind(
        "gitignore",
        "",
        ".gitignore .dockerignore .ignore",
        "",
        "comments=:#",
        "",
    ),
    Kind(
        "nginx",
        "nginx nginxconf",
        "nginx.conf",
        "",
        "comments=:#",
        BRACES,
    ),
    Kind(
        "sshconfig",
        "",
        "ssh_config",
        "",
        "formatoptions-=t formatoptions+=croql comments=:#",
        PLAIN,
    ),
    Kind(
        "sshdconfig",
        "",
        "sshd_config",
        "",
        "formatoptions-=t formatoptions+=croql comments=:#",
        PLAIN,
    ),
    Kind("sudoers", "", "sudoers sudoers.tmp", "", "comments=:#", ""),
    Kind("crontab", "", "crontab", "", "comments=:#", ""),
    Kind(
        "passwd",
        "",
        "passwd passwd- passwd.edit shadow shadow- shadow.edit",
        "",
        "",
        "",
    ),
    Kind(
        "group",
        "",
        "group group- group.edit gshadow gshadow-",
        "",
        "",
        "",
    ),
    Kind("fstab", "", "fstab mtab", "", "comments=:#", ""),
    Kind(
        "hostsaccess",
        "",
        "hosts.allow hosts.deny",
        "",
        "comments=:#",
        "",
    ),
    Kind("resolv", "", "resolv.conf", "", "comments=:#", ""),
    Kind(
        "systemd",
        "service socket timer target mount automount slice path network netdev link",
        "",
        "",
        "formatoptions-=t comments=:#,:;",
        "",
    ),
    Kind(
        "conf",
        "conf",
        "",
        "",
        "formatoptions-=t formatoptions+=croql comments=:#",
        PLAIN,
    ),
    Kind(
        "vim",
        "vim vimrc exrc",
        ".vimrc .exrc vimrc _vimrc .gvimrc",
        "",
        "textwidth=78 formatoptions-=t formatoptions+=croql iskeyword+=# comments=:\\\"",
        PLAIN,
    ),
    Kind(
        "ruby",
        "rb rbw gemspec rake ru",
        "Rakefile Gemfile Vagrantfile Podfile Brewfile .irbrc",
        "ruby",
        "expandtab shiftwidth=2 softtabstop=2 formatoptions-=t formatoptions+=croql comments=b:#",
        PLAIN,
    ),
    Kind(
        "perl",
        "pl pm plx",
        "",
        "perl",
        "formatoptions-=t formatoptions+=croql comments=:#",
        PLAIN,
    ),
    Kind(
        "php",
        "php phtml php3 php4 php5",
        "",
        "php",
        r"formatoptions-=t formatoptions+=croql comments=s1:/*,mb:*,ex:*/,://,:#",
        PLAIN,
    ),
    Kind(
        "lua",
        "lua rockspec",
        "",
        "lua luajit",
        "formatoptions-=t formatoptions+=croql comments=:---,:--",
        PLAIN,
    ),
    Kind("awk", "awk gawk", "", "awk gawk mawk nawk", hash!(), PLAIN),
    Kind("sed", "sed", "", "sed", hash!(), PLAIN),
    Kind(
        "tcl",
        "tcl tk itcl",
        "",
        "tclsh wish expect",
        "comments=:#",
        PLAIN,
    ),
    Kind(
        "terraform",
        "tf tfvars",
        "",
        "",
        "expandtab shiftwidth=2 softtabstop=2 tabstop=2 comments=://,:#",
        PLAIN,
    ),
    Kind(
        "mail",
        "eml",
        "",
        "",
        "textwidth=72 formatoptions+=tcql",
        "",
    ),
    Kind(
        "text",
        "txt text",
        "README INSTALL LICENSE",
        "",
        "comments=fb:-,fb:*,n:>",
        "",
    ),
];

fn has(words: &str, wanted: &str) -> bool {
    words.split_ascii_whitespace().any(|word| word == wanted)
}

/// The type of a file that has some name and starts with some lines.
pub(crate) fn type_of(name: &[u8], first: &[u8], second: &[u8]) -> Option<&'static str> {
    let path = String::from_utf8_lossy(name);
    // A copy has the type of the file that it is one of.
    let mut path = &path[..];
    for end in [
        "~",
        ".bak",
        ".orig",
        ".old",
        ".new",
        ".dpkg-dist",
        ".dpkg-old",
        ".rpmnew",
    ] {
        path = path.strip_suffix(end).unwrap_or(path);
    }
    let base = path.rsplit('/').next().unwrap_or_default();
    let named = |test: &dyn Fn(&Kind) -> bool| KINDS.iter().find(|kind| test(kind)).map(|k| k.0);
    if let Some(kind) = named(&|kind| has(kind.2, base)) {
        return Some(kind);
    }
    // What a folder says of its files.
    let within = |folder: &str| path.split('/').rev().skip(1).any(|part| part == folder);
    let above = path.rsplit('/').nth(1).unwrap_or_default();
    let by_place = match (above, base) {
        ("sudoers.d", _) => Some("sudoers"),
        ("cron.d", _) => Some("crontab"),
        (".ssh", "config") => Some("sshconfig"),
        (".git", "config") => Some("gitconfig"),
        _ if base.starts_with("crontab.") => Some("crontab"),
        _ if base.starts_with("Dockerfile.") => Some("dockerfile"),
        _ if base.starts_with("bash-fc") => Some("sh"),
        _ if within("nginx") => Some("nginx"),
        _ if within("systemd") && base.ends_with(".conf") => Some("systemd"),
        _ => None,
    };
    if by_place.is_some() {
        return by_place;
    }
    if let Some((_, end)) = base.rsplit_once('.') {
        // The names of some systems are in capitals.
        let small = end.to_ascii_lowercase();
        if let Some(kind) = named(&|kind| has(kind.1, end) || has(kind.1, &small)) {
            return Some(kind);
        }
    }
    by_line(first, second, &|program| {
        named(&|kind| has(kind.3, program))
    })
}

/// The same from the first lines alone.
fn by_line(
    first: &[u8],
    second: &[u8],
    named: &dyn Fn(&str) -> Option<&'static str>,
) -> Option<&'static str> {
    let line = String::from_utf8_lossy(first);
    if let Some(rest) = line.strip_prefix("#!") {
        // The program is after env, its options, and the variables that it sets.
        let mut words = rest.split_ascii_whitespace();
        let base = |word: &str| word.rsplit('/').next().unwrap_or_default().to_owned();
        let mut program = base(words.next().unwrap_or_default());
        if program == "env" {
            let mut words = words.filter(|word| !word.starts_with('-') && !word.contains('='));
            program = base(words.next().unwrap_or_default());
        }
        if let Some(kind) = named(&program) {
            return Some(kind);
        }
        // A version can come after the name.
        let bare = program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        return named(bare).or(Some("conf"));
    }
    let low = line.trim_start_matches('\u{feff}').to_ascii_lowercase();
    if low.starts_with("<?xml") {
        return Some("xml");
    }
    if low.starts_with("<!doctype html") || low.starts_with("<html") {
        return Some("html");
    }
    if low.starts_with("<?php") {
        return Some("php");
    }
    let from = |line: &[u8], start: &[u8]| line.starts_with(start);
    if from(first, b"diff --git ") || from(first, b"--- ") && from(second, b"+++ ") {
        return Some("diff");
    }
    if from(first, b"%YAML") || first == b"---" {
        return Some("yaml");
    }
    if from(first, b"#") {
        return Some("conf");
    }
    None
}

fn kind(name: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|kind| kind.0 == name)
}
/// The options that :filetype plugin gives the files of a type, as :setlocal takes them.
pub(crate) fn settings(name: &str) -> &'static str {
    kind(name).map_or("", |kind| kind.4)
}
/// The options that :filetype indent gives them.
pub(crate) fn indents(name: &str) -> &'static str {
    kind(name).map_or("", |kind| kind.5)
}
/// The types that have a name here, for the command line.
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    KINDS.iter().map(|kind| kind.0)
}

#[cfg(test)]
mod tests {
    use super::type_of;

    #[test]
    fn a_name_a_folder_or_the_first_line_tells_the_type() {
        let cases: [(&str, &str, Option<&str>); 14] = [
            ("src/main.rs", "", Some("rust")),
            ("a.H", "", Some("cpp")),
            ("Makefile", "", Some("make")),
            ("Makefile.bak", "", Some("make")),
            ("/etc/sudoers.d/x", "", Some("sudoers")),
            ("/etc/nginx/sites-available/default", "", Some("nginx")),
            ("run", "#!/usr/bin/env -S python3.11 -u", Some("python")),
            ("run", "#! /bin/sh -e", Some("sh")),
            ("run", "#!/usr/bin/env FOO=1 node", Some("javascript")),
            ("x", "<!DOCTYPE html>", Some("html")),
            ("x", "# a comment", Some("conf")),
            ("x", "text", None),
            (".git/config", "", Some("gitconfig")),
            ("config", "", None),
        ];
        for (name, line, kind) in cases {
            assert_eq!(
                type_of(name.as_bytes(), line.as_bytes(), b""),
                kind,
                "{name} {line}"
            );
        }
    }
}
