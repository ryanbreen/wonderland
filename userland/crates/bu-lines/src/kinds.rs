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
/// The rules of the type itself, which vi has.
macro_rules! own {
    ($kind:literal) => {
        concat!("autoindent indentexpr=", $kind)
    };
}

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
        "sh bash ksh env bats ebuild eclass install",
        ".bashrc .bash_profile .bash_login .bash_logout .bash_aliases .profile .kshrc .env .envrc .xprofile \
         bashrc profile bash.bashrc PKGBUILD APKBUILD",
        "sh bash dash ksh mksh ash",
        hash!(),
        own!("sh"),
    ),
    Kind(
        "zsh",
        "zsh",
        ".zshrc .zshenv .zprofile .zlogin .zlogout zshrc zshenv zprofile",
        "zsh",
        hash!(),
        own!("zsh"),
    ),
    Kind(
        "python",
        "py pyi pyw",
        "SConstruct SConscript .pythonrc",
        "python python2 python3 pypy pypy3",
        r"expandtab shiftwidth=4 softtabstop=4 tabstop=4 comments=b:#,fb:- ",
        own!("python"),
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
        own!("rust"),
    ),
    Kind(
        "go",
        "go",
        "",
        "",
        "noexpandtab shiftwidth=0 softtabstop=0 formatoptions-=t comments=s1:/*,mb:*,ex:*/,://",
        own!("go"),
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
        own!("javascript"),
    ),
    Kind(
        "javascriptreact",
        "jsx",
        "",
        "",
        concat!(code!(), blocks!(), ",://"),
        own!("javascriptreact"),
    ),
    Kind(
        "typescript",
        "ts mts cts",
        "",
        "deno ts-node",
        concat!(code!(), blocks!(), ",://"),
        own!("typescript"),
    ),
    Kind(
        "typescriptreact",
        "tsx",
        "",
        "",
        concat!(code!(), blocks!(), ",://"),
        own!("typescriptreact"),
    ),
    Kind(
        "java",
        "java jav",
        "",
        "",
        concat!(code!(), blocks!(), ",://"),
        "cindent cinoptions=j1",
    ),
    Kind(
        "json",
        "json webmanifest geojson ipynb har",
        ".prettierrc .stylelintrc Pipfile.lock composer.lock flake.lock",
        "",
        "formatoptions-=t comments=",
        own!("json"),
    ),
    Kind(
        "jsonc",
        "jsonc",
        "tsconfig.json jsconfig.json .babelrc .eslintrc",
        "",
        "formatoptions-=t comments=s1:/*,mb:*,ex:*/,://",
        own!("jsonc"),
    ),
    Kind(
        "yaml",
        "yaml yml",
        ".clang-format .clang-tidy .clangd",
        "",
        "expandtab shiftwidth=2 softtabstop=2 formatoptions-=t formatoptions+=croql comments=:#",
        own!("yaml"),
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
        r"comments=s:<!--,m:\ \ \ \ ,e:--> matchpairs+=<:>",
        own!("html"),
    ),
    Kind(
        "xml",
        "xml rss atom plist csproj ui",
        "",
        "",
        "formatoptions-=t formatoptions+=croql comments=s:<!--,e:-->",
        own!("xml"),
    ),
    Kind(
        "svg",
        "svg",
        "",
        "",
        "formatoptions-=t formatoptions+=croql comments=s:<!--,e:-->",
        own!("svg"),
    ),
    Kind(
        "css",
        "css",
        "",
        "",
        "iskeyword+=- formatoptions-=t formatoptions+=croql comments=s1:/*,mb:*,ex:*/",
        own!("css"),
    ),
    Kind(
        "scss",
        "scss",
        "",
        "",
        "expandtab shiftwidth=2 softtabstop=2 comments=s1:/*,mb:*,ex:*/,://",
        own!("scss"),
    ),
    Kind(
        "sql",
        "sql",
        "",
        "",
        "formatoptions-=t comments=s1:/*,mb:*,ex:*/,:--,://",
        own!("sql"),
    ),
    Kind(
        "make",
        "mk mak make dsp",
        "makefile Makefile GNUmakefile Makefile.am Makefile.in",
        "make gmake",
        "noexpandtab shiftwidth=0 softtabstop=0 formatoptions-=t formatoptions+=croql comments=b:#",
        own!("make"),
    ),
    Kind(
        "cmake",
        "cmake",
        "CMakeLists.txt",
        "",
        "comments=b:#",
        own!("cmake"),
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
        own!("nginx"),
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
        own!("vim"),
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
        own!("perl"),
    ),
    Kind(
        "php",
        "php phtml php3 php4 php5",
        "",
        "php",
        r"formatoptions-=t formatoptions+=croql comments=s1:/*,mb:*,ex:*/,://,:#",
        own!("php"),
    ),
    Kind(
        "lua",
        "lua rockspec",
        "",
        "lua luajit",
        "formatoptions-=t formatoptions+=croql comments=:---,:--",
        own!("lua"),
    ),
    Kind("awk", "awk gawk", "", "awk gawk mawk nawk", hash!(), own!("awk")),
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
        own!("terraform"),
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
        "README INSTALL LICENSE COPYING AUTHORS",
        "",
        "comments=fb:-,fb:*,n:>",
        "",
    ),
];

/// Types with little of their own: their options, those for :filetype indent, and with each type
/// what its names end in, and after a slash its whole names.
const MORE: &[(&str, &str, &str)] = &[
    (
        concat!(code!(), blocks!(), ",:///,://"),
        BRACES,
        "arduino=ino,pde cuda=cu,cuh thrift=thrift",
    ),
    (
        concat!(code!(), blocks!(), ",:///,://"),
        "cindent cinoptions=j1",
        "cs=cs,csx",
    ),
    (
        concat!(code!(), blocks!(), ",://"),
        own!("kotlin"),
        "kotlin=kt,kts,ktm",
    ),
    (
        concat!(code!(), blocks!(), ",://"),
        own!("groovy"),
        "groovy=groovy,gradle,/Jenkinsfile",
    ),
    (
        concat!("expandtab shiftwidth=4 softtabstop=4 ", blocks!(), ",:///,://"),
        own!("swift"),
        "swift=swift",
    ),
    (
        concat!("expandtab shiftwidth=2 softtabstop=2 ", code!(), blocks!(), ",://"),
        own!("scala"),
        "scala=scala,sc",
    ),
    (blocks!(), own!("dart"), "dart=dart"),
    (
        concat!("expandtab shiftwidth=4 softtabstop=4 ", code!(), "comments=:///,://!,://"),
        own!("zig"),
        "zig=zig,zon",
    ),
    (
        concat!("expandtab shiftwidth=2 ", code!(), "comments=s1:/*,mb:*,ex:*/,://"),
        BRACES,
        "proto=proto",
    ),
    (concat!(code!(), "comments=://"), own!("less"), "less=less"),
    (
        concat!(code!(), blocks!(), ",://"),
        PLAIN,
        "verilog=v,vh systemverilog=sv,svh dts=dts,dtsi,dtso,its yacc=y,yy typst=typ \
         ld=ld,lds",
    ),
    (
        concat!(code!(), blocks!(), ",://"),
        own!("json"),
        "json5=json5",
    ),
    ("", BRACES, "glsl=glsl,vert,frag,comp,geom,tesc,tese"),
    (
        concat!(code!(), "comments=s1fl:{-,mb:-,ex:-},:--"),
        "",
        "haskell=hs,hsc,hs-boot",
    ),
    (
        "expandtab formatoptions+=croql comments=fb:..",
        PLAIN,
        "rst=rst",
    ),
    (
        "expandtab shiftwidth=2 softtabstop=2 formatoptions-=t comments=:#",
        own!("terraform"),
        "hcl=hcl",
    ),
    (hash!(), own!("make"), "automake=am"),
    (
        "formatoptions-=t formatoptions+=cq comments=:#',:###,:##,:#",
        PLAIN,
        "r=r,rprofile,/.Rprofile rmd=rmd",
    ),
    (
        "expandtab shiftwidth=2 softtabstop=2 formatoptions-=t comments=:#",
        PLAIN,
        "elixir=ex,exs graphql=graphql,gql,graphqls meson=/meson.build,/meson_options.txt",
    ),
    (
        "expandtab shiftwidth=2 softtabstop=2 formatoptions-=t comments=n:;",
        PLAIN,
        "clojure=clj,cljs,cljc,edn",
    ),
    (
        "formatoptions-=t comments=:;;;;,:;;;,:;;,:;,sr:#|,mb:|,ex:|#",
        PLAIN,
        "lisp=el,lisp,cl,lsp,/.emacs scheme=scm,ss racket=rkt",
    ),
    (
        hash!(),
        PLAIN,
        "julia=jl config=/configure.ac,/configure.in bzl=bzl,bazel,/BUILD,/WORKSPACE \
         readline=/.inputrc,/inputrc eruby=erb kconfig=/Kconfig,/Kconfig.debug tcsh=tcsh,/.tcshrc \
         fish=fish just=just,/justfile,/Justfile",
    ),
    (
        hash!(),
        "",
        "apache=/.htaccess,/httpd.conf,/apache2.conf csh=csh,/.cshrc,/.login nanorc=/.nanorc \
         muttrc=/.muttrc nix=nix nim=nim,nimble tmux=/.tmux.conf,/tmux.conf wget=/.wgetrc \
         gitattributes=/.gitattributes screen=/.screenrc debcontrol=/control services=/services \
         protocols=/protocols exports=/exports debsources=/sources.list modconf=/modules \
         netrc=/.netrc spec=spec po=po,pot crystal=cr mailcap=/.mailcap,/mailcap \
         requirements=/requirements.txt logindefs=/login.defs robots=/robots.txt",
    ),
    (
        "formatoptions-=t formatoptions+=croql comments=:;,:#",
        "",
        "samba=/smb.conf sysctl=/sysctl.conf",
    ),
    (
        "comments=:;,s1:/*,mb:*,ex:*/,://",
        "",
        "asm=asm,s nasm=nasm wat=wat,wast",
    ),
    (
        "comments=:%%%,:%%,:%",
        PLAIN,
        "erlang=erl,hrl tex=tex,latex,sty,ltx postscr=ps,eps matlab=m",
    ),
    (
        "expandtab comments=sr:(*,mb:*,ex:*)",
        PLAIN,
        "ocaml=ml,mli,mll,mly fsharp=fs,fsx,fsi sml=sml",
    ),
    (
        "formatoptions-=t comments=b:rem,b:@rem,b:REM,b:@REM",
        PLAIN,
        "dosbatch=bat,cmd",
    ),
    (
        concat!(code!(), "comments=:'"),
        PLAIN,
        "vb=vb,vbs,bas",
    ),
    (
        "formatoptions-=t comments=:!,:*,:C",
        PLAIN,
        "fortran=f90,f95,f03,f,for",
    ),
    ("comments=:--", PLAIN, "ada=adb,ads,ada vhdl=vhd,vhdl elm=elm purescript=purs"),
    (
        concat!(code!(), "comments=s:<!--,e:-->"),
        PLAIN,
        "vue=vue svelte=svelte astro=astro",
    ),
    (
        concat!(code!(), "comments=s:<!--,e:-->"),
        own!("html"),
        "xhtml=xhtml",
    ),
    (
        concat!(code!(), "comments=s:<!--,e:-->"),
        own!("xml"),
        "xslt=xsl,xslt xsd=xsd",
    ),
    (
        "",
        PLAIN,
        "pascal=pas,dpr sass=sass stylus=styl solidity=sol cobol=cob,cbl gdscript=gd kdl=kdl",
    ),
    (
        "",
        "",
        "asciidoc=adoc,asciidoc bib=bib bindzone=zone cabal=cabal cfg=cfg changelog=/ChangeLog \
         cmakecache=/CMakeCache.txt coffee=coffee csv=csv cue=cue debchangelog=/changelog dot=dot,gv \
         gn=gn,gni gnuplot=gnuplot gosum=/go.sum gowork=/go.work haml=haml handlebars=hbs hlsl=hlsl \
         http=http jinja=jinja,j2 jproperties=properties jsonl=jsonl jsonnet=jsonnet,libsonnet jsp=jsp \
         ledger=ledger lhaskell=lhs luau=luau m4=m4 man=man mustache=mustache mysql=mysql \
         named=/named.conf nroff=me,mm,1,2,3,4,5,6,7,8 nu=nu org=org pamconf=/pam.conf pem=pem,crt \
         pod=pod prolog=prolog ps1=ps1,psm1,psd1 pug=pug pyrex=pyx,pxd qml=qml raku=raku ron=ron \
         sbt=sbt srt=srt texinfo=texi,texinfo tsv=tsv vala=vala,vapi wgsl=wgsl \
         xdefaults=/.Xresources,/.Xdefaults",
    ),
];
/// The types of a part of that table, each with what tells it.
fn listed(list: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let words = list.split_ascii_whitespace();
    words.filter_map(|word| word.split_once('='))
}
fn more_named(test: impl Fn(&str) -> bool) -> Option<&'static str> {
    let mut all = MORE.iter().flat_map(|(.., list)| listed(list));
    let found = all.find(|(_, marks)| marks.split(',').any(&test));
    found.map(|(kind, _)| kind)
}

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
    let exact = |mark: &str| mark.strip_prefix('/') == Some(base);
    if let Some(kind) = named(&|kind| has(kind.2, base)).or_else(|| more_named(exact)) {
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
        ("logrotate.d", _) => Some("logrotate"),
        ("pam.d", _) => Some("pamconf"),
        ("rules.d", _) => Some("udevrules"),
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
        let known = named(&|kind| has(kind.1, end) || has(kind.1, &small));
        let known = known.or_else(|| more_named(|mark| mark == end || mark == small));
        // Measured: a file of Objective-C, which has the ending of Matlab too, starts as C.
        let c = [&b"#i"[..], b"//", b"/*", b"@"]
            .iter()
            .any(|start| first.starts_with(start));
        if known.is_some() {
            return known.map(|kind| if kind == "matlab" && c { "objc" } else { kind });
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
fn options(name: &str) -> (&'static str, &'static str) {
    let has = |list| listed(list).any(|(kind, _)| kind == name);
    let more = || MORE.iter().find(|(.., list)| has(list));
    let own = kind(name).map(|kind| (kind.4, kind.5));
    own.or_else(|| more().map(|more| (more.0, more.1)))
        .unwrap_or_default()
}
/// The options that :filetype plugin gives the files of a type, as :setlocal takes them.
/// The words of a language that go together, for the plug-ins that go from one to the next: each
/// pattern of a group has a colon after it, and each group a comma.
pub(crate) fn pairs(name: &str) -> Option<&'static str> {
    Some(match name {
        "vim" => {
            r"\<fu\%[nction]\>!\=\s\+\S\+(:\<retu\%[rn]\>:\<endf\%[unction]\>,\
\<\%(wh\%[ile]\|for\)\>:\<\%(brea\%[k]\|con\%[tinue]\)\>:\<end\%(w\%[hile]\|fo\%[r]\)\>,\
\<if\>:\<el\%[seif]\>:\<en\%[dif]\>,\
\<try\>:\<\%(cat\%[ch]\|fina\%[lly]\)\>:\<endt\%[ry]\>,\
\<aug\%[roup]\s\+\%(END\>\)\@!\S:\<aug\%[roup]\s\+END\>"
        }
        "sh" | "bash" | "zsh" | "ksh" => {
            r"\<if\>:\<\%(elif\|else\)\>:\<fi\>,\
\<\%(for\|while\|until\|select\)\>:\<\%(break\|continue\)\>:\<done\>,\<case\>:\<esac\>"
        }
        "c" | "cpp" | "objc" => {
            r"^\s*#\s*if\%(n\=def\)\=\>:^\s*#\s*el\%(if\|se\)\>:^\s*#\s*endif\>"
        }
        "make" => r"\<if\%(n\=def\|n\=eq\)\>:\<else\>:\<endif\>,\<define\>:\<endef\>",
        "lua" => {
            r"\<\%(do\|function\|if\)\>:\<\%(return\|else\|elseif\)\>:\<end\>,\<repeat\>:\<until\>"
        }
        "ruby" => {
            r"\<\%(def\|class\|module\|do\|begin\|case\|if\|unless\|while\|until\)\>:\
\<\%(else\|elsif\|when\|rescue\|ensure\)\>:\<end\>"
        }
        "html" | "xhtml" | "xml" | "svg" | "vue" | "svelte" | "php" => {
            r"<\@<=\([^/!?][^ \t>]*\)\%([^>]*[^/>]\)\=\%(>\|$\):<\@<=/\1>,<!--:-->"
        }
        _ => return None,
    })
}
pub(crate) fn settings(name: &str) -> &'static str {
    options(name).0
}
/// What a comment of a type looks like, for the option commentstring: %s in what is around it.
pub(crate) fn comment(name: &str, settings: &str) -> Vec<u8> {
    match name {
        "clojure" => return b"; %s".to_vec(),
        "markdown" => return b"<!-- %s -->".to_vec(),
        _ => {}
    }
    let settings = settings.replace("\\ ", "").replace("\\\"", "\"");
    let list = settings
        .split(' ')
        .filter_map(|word| word.split_once("comments="));
    let Some((_, list)) = list.last() else {
        return Vec::new();
    };
    let parts = || list.split(',').filter_map(|part| part.split_once(':'));
    let of_line = parts().filter(|(flags, mark)| matches!(*flags, "" | "b") && !mark.is_empty());
    let of_line = of_line.map(|(_, mark)| mark).min_by_key(|mark| mark.len());
    let end = |start: char| parts().find(|(flags, _)| flags.starts_with(start));
    let around = end('s')
        .zip(end('e'))
        .map(|((_, start), (_, end))| (start, end));
    let around = parts()
        .any(|part| part.1 == "/*")
        .then_some(("/*", "*/"))
        .or(around);
    // These can have the other one, but only since later editions of the language.
    let old = matches!(name, "c" | "css" | "php");
    let comment = match (of_line, around) {
        (_, Some((start, end))) if old => format!("{start} %s {end}"),
        (Some("\""), _) => "\"%s".to_owned(),
        (Some(mark), _) => format!("{mark} %s"),
        (None, Some((start, end))) => format!("{start} %s {end}"),
        (None, None) => String::new(),
    };
    comment.into_bytes()
}
/// The options that :filetype indent gives them.
pub(crate) fn indents(name: &str) -> &'static str {
    options(name).1
}
/// The types that have a name here, for the command line.
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    let more = MORE.iter().flat_map(|(.., list)| listed(list));
    let own = KINDS.iter().map(|kind| kind.0);
    own.chain(more.map(|(kind, _)| kind))
}

#[cfg(test)]
mod tests {
    use super::type_of;

    #[test]
    fn a_name_a_folder_or_the_first_line_tells_the_type() {
        let cases: [(&str, &str, Option<&str>); 18] = [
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
            ("a.kt", "", Some("kotlin")),
            ("/home/a/.tmux.conf", "", Some("tmux")),
            ("a.m", "% a comment", Some("matlab")),
            ("a.m", "#import <a.h>", Some("objc")),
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
