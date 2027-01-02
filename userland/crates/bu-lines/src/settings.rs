//! POSIX.1-2024 ex, Set and Edit Options in ex, and the options of Vim's reference
//! manual (options.txt) that people set most.
use super::{
    address::number,
    encoding::{encodings, Encoding},
    files::expanded,
    format::{formats, Form, Format, NO_ENCODING},
    locks::Changes,
    maps, seen,
    value::Value,
    Editor, Result, WRITE,
};
use crate::Stops;
use bu_bytes::ByteSlice;
use std::{collections::BTreeMap, io::Write, os::unix::ffi::OsStringExt};

#[derive(Clone, Copy)]
enum DefaultValue {
    Flag(bool),
    Number(usize),
    Text(&'static [u8]),
}
use DefaultValue::{Flag, Number, Text};
type Entry = (&'static str, &'static str, DefaultValue);

// Names, abbreviations, and defaults from Edit Options and from Vim. The unspecified
// tags path is the local tags file. Use 0 for automatic sizing.
const OPTIONS: &[Entry] = &[
    ("aleph", "al", Number(224)),
    ("allowrevins", "ari", Flag(false)),
    ("arabic", "arab", Flag(false)),
    ("arabicshape", "arshape", Flag(true)),
    ("autochdir", "acd", Flag(false)),
    ("autoindent", "ai", Flag(false)),
    ("autoprint", "ap", Flag(true)),
    ("autoread", "ar", Flag(false)),
    ("autowrite", "aw", Flag(false)),
    ("autowriteall", "awa", Flag(false)),
    ("background", "bg", Text(b"light")),
    ("backup", "bk", Flag(false)),
    ("backupcopy", "bkc", Text(b"auto")),
    ("backupdir", "bdir", Text(b".,~/tmp,~/")),
    ("backupext", "bex", Text(b"~")),
    ("backupskip", "bsk", Text(b"/tmp/*")),
    ("balloondelay", "bdlay", Number(600)),
    ("balloonevalterm", "bevalterm", Flag(false)),
    ("balloonexpr", "bexpr", Text(b"")),
    ("beautify", "bf", Flag(false)),
    ("belloff", "bo", Text(b"")),
    ("binary", "bin", Flag(false)),
    ("bomb", "", Flag(false)),
    ("breakat", "brk", Text(b" \t!@*-+;:,./?")),
    ("breakindent", "bri", Flag(false)),
    ("breakindentopt", "briopt", Text(b"")),
    ("bufhidden", "bh", Text(b"")),
    ("buflisted", "bl", Flag(true)),
    ("buftype", "bt", Text(b"")),
    ("casemap", "cmp", Text(b"internal,keepascii")),
    ("cdhome", "cdh", Flag(false)),
    ("cdpath", "cd", Text(b",,")),
    ("cedit", "", Text(b"\x06")),
    ("charconvert", "ccv", Text(b"")),
    ("cindent", "cin", Flag(false)),
    ("cinkeys", "cink", Text(b"0{,0},0),0],:,0#,!^F,o,O,e")),
    ("cinoptions", "cino", Text(b"")),
    ("cinscopedecls", "cinsd", Text(b"public,protected,private")),
    ("cinwords", "cinw", Text(b"if,else,while,do,for,switch")),
    ("cmdheight", "ch", Number(1)),
    ("cmdwinheight", "cwh", Number(7)),
    ("colorcolumn", "cc", Text(b"")),
    (
        "comments",
        "com",
        Text(b"s1:/*,mb:*,ex:*/,://,b:#,:%,:XCOMM,n:>,fb:-"),
    ),
    ("commentstring", "cms", Text(b"/* %s */")),
    ("complete", "cpt", Text(b".,w,b,u,t,i")),
    ("completefunc", "cfu", Text(b"")),
    ("completefuzzycollect", "cfc", Text(b"")),
    ("completeitemalign", "cia", Text(b"abbr,kind,menu")),
    ("completeopt", "cot", Text(b"menu,preview")),
    ("completepopup", "cpp", Text(b"")),
    ("concealcursor", "cocu", Text(b"")),
    ("conceallevel", "cole", Number(0)),
    ("confirm", "cf", Flag(false)),
    ("copyindent", "ci", Flag(false)),
    ("cryptmethod", "cm", Text(b"blowfish2")),
    ("cursorbind", "crb", Flag(false)),
    ("cursorcolumn", "cuc", Flag(false)),
    ("cursorline", "cul", Flag(false)),
    ("cursorlineopt", "culopt", Text(b"number,line")),
    ("debug", "", Text(b"")),
    ("define", "def", Text(b"^\\s*#\\s*define")),
    ("delcombine", "deco", Flag(false)),
    ("dictionary", "dict", Text(b"")),
    ("diff", "", Flag(false)),
    ("diffexpr", "dex", Text(b"")),
    ("diffopt", "dip", Text(b"internal,filler,closeoff")),
    ("digraph", "dg", Flag(false)),
    ("directory", "dir", Text(b"")),
    ("display", "dy", Text(b"")),
    ("eadirection", "ead", Text(b"both")),
    ("edcompatible", "ed", Flag(false)),
    ("endoffile", "eof", Flag(false)),
    ("endofline", "eol", Flag(true)),
    ("equalalways", "ea", Flag(true)),
    ("equalprg", "ep", Text(b"")),
    ("errorbells", "eb", Flag(false)),
    ("errorfile", "ef", Text(b"errors.err")),
    (
        "errorformat",
        "efm",
        Text(super::errorformat::USUAL.as_bytes()),
    ),
    ("eventignore", "ei", Text(b"")),
    ("eventignorewin", "eiw", Text(b"")),
    ("expandtab", "et", Flag(false)),
    ("exrc", "", Flag(false)),
    ("fileencoding", "fenc", Text(b"")),
    (
        "fileencodings",
        "fencs",
        Text(b"ucs-bom,utf-8,default,latin1"),
    ),
    ("fileformat", "ff", Text(b"unix")),
    ("fileformats", "ffs", Text(b"unix,dos")),
    ("filetype", "ft", Text(b"")),
    ("fillchars", "fcs", Text(b"vert:|,fold:-,eob:~,lastline:@")),
    ("findfunc", "ffu", Text(b"")),
    ("fixendofline", "fixeol", Flag(true)),
    ("foldclose", "fcl", Text(b"")),
    ("foldcolumn", "fdc", Number(0)),
    ("foldenable", "fen", Flag(true)),
    ("foldexpr", "fde", Text(b"0")),
    ("foldignore", "fdi", Text(b"#")),
    ("foldlevel", "fdl", Number(0)),
    ("foldlevelstart", "fdls", Number(usize::MAX)),
    ("foldmarker", "fmr", Text(b"{{{,}}}")),
    ("foldmethod", "fdm", Text(b"manual")),
    ("foldminlines", "fml", Number(1)),
    ("foldnestmax", "fdn", Number(20)),
    (
        "foldopen",
        "fdo",
        Text(b"block,hor,mark,percent,quickfix,search,tag,undo"),
    ),
    ("foldtext", "fdt", Text(b"foldtext()")),
    ("formatexpr", "fex", Text(b"")),
    (
        "formatlistpat",
        "flp",
        Text(b"^\\s*\\d\\+[\\]:.)}\\t ]\\s*"),
    ),
    ("formatoptions", "fo", Text(b"tcq")),
    ("formatprg", "fp", Text(b"")),
    ("fsync", "fs", Flag(true)),
    ("gdefault", "gd", Flag(false)),
    ("grepformat", "gfm", Text(b"%f:%l:%m,%f:%l%m,%f  %l%m")),
    ("grepprg", "gp", Text(b"grep -n $* /dev/null")),
    ("guicursor", "gcr", Text(b"")),
    ("helpfile", "hf", Text(b"")),
    ("helpheight", "hh", Number(20)),
    ("helplang", "hlg", Text(b"")),
    ("hidden", "hid", Flag(false)),
    ("highlight", "hl", Text(b"")),
    ("history", "hi", Number(50)),
    ("hlsearch", "hls", Flag(false)),
    ("icon", "", Flag(false)),
    ("iconstring", "", Text(b"")),
    ("ignorecase", "ic", Flag(false)),
    ("imcmdline", "imc", Flag(false)),
    ("imdisable", "imd", Flag(false)),
    ("iminsert", "imi", Number(0)),
    ("imsearch", "ims", Number(usize::MAX)),
    ("include", "inc", Text(b"^\\s*#\\s*include")),
    ("includeexpr", "inex", Text(b"")),
    ("incsearch", "is", Flag(false)),
    ("indentexpr", "inde", Text(b"")),
    ("indentkeys", "indk", Text(b"0{,0},0),0],:,0#,!^F,o,O,e")),
    ("infercase", "inf", Flag(false)),
    ("insertmode", "im", Flag(false)),
    ("isfname", "isf", Text(b"@,48-57,/,.,-,_,+,,,#,$,%,~,=")),
    ("isident", "isi", Text(b"@,48-57,_,192-255")),
    ("iskeyword", "isk", Text(b"@,48-57,_,192-255")),
    ("isprint", "isp", Text(b"@,161-255")),
    ("joinspaces", "js", Flag(true)),
    ("jumpoptions", "jop", Text(b"")),
    ("keymap", "kmp", Text(b"")),
    ("keymodel", "km", Text(b"")),
    ("keywordprg", "kp", Text(b"man")),
    ("langmap", "lmap", Text(b"")),
    ("langmenu", "lm", Text(b"")),
    ("langnoremap", "lnr", Flag(true)),
    ("langremap", "lrm", Flag(false)),
    ("laststatus", "ls", Number(1)),
    ("lazyredraw", "lz", Flag(false)),
    ("linebreak", "lbr", Flag(false)),
    ("lisp", "", Flag(false)),
    ("lispoptions", "lop", Text(b"")),
    ("lispwords", "lw", Text(super::lisp::WORDS)),
    ("list", "", Flag(false)),
    ("listchars", "lcs", Text(b"eol:$")),
    ("loadplugins", "lpl", Flag(true)),
    ("magic", "", Flag(true)),
    ("makeef", "mef", Text(b"")),
    ("makeencoding", "menc", Text(b"")),
    ("makeprg", "mp", Text(b"make")),
    ("matchpairs", "mps", Text(b"(:),{:},[:]")),
    ("matchtime", "mat", Number(5)),
    ("maxfuncdepth", "mfd", Number(100)),
    ("maxmapdepth", "mmd", Number(1000)),
    ("maxmempattern", "mmp", Number(1000)),
    ("menuitems", "mis", Number(25)),
    ("mesg", "", Flag(true)),
    ("messagesopt", "mopt", Text(b"hit-enter,history:500")),
    ("mkspellmem", "msm", Text(b"460000,2000,500")),
    ("modeline", "ml", Flag(false)),
    ("modelineexpr", "mle", Flag(false)),
    ("modelines", "mls", Number(5)),
    ("modifiable", "ma", Flag(true)),
    ("modified", "mod", Flag(false)),
    ("more", "", Flag(true)),
    ("mouse", "", Text(b"")),
    ("mousemodel", "mousem", Text(b"extend")),
    ("mousetime", "mouset", Number(500)),
    ("nrformats", "nf", Text(b"bin,octal,hex")),
    ("number", "nu", Flag(false)),
    ("numberwidth", "nuw", Number(4)),
    ("omnifunc", "ofu", Text(b"")),
    ("operatorfunc", "opfunc", Text(b"")),
    ("packpath", "pp", Text(b"~/.vim,~/.vim/after")),
    (
        "paragraphs",
        "para",
        Text(b"IPLPPPQPP TPHPLIPpLpItpplpipbp"),
    ),
    ("paste", "", Flag(false)),
    ("pastetoggle", "pt", Text(b"")),
    ("patchexpr", "pex", Text(b"")),
    ("patchmode", "pm", Text(b"")),
    ("path", "pa", Text(b".,/usr/include,,")),
    ("preserveindent", "pi", Flag(false)),
    ("previewheight", "pvh", Number(12)),
    ("previewpopup", "pvp", Text(b"")),
    ("previewwindow", "pvw", Flag(false)),
    ("printdevice", "pdev", Text(b"")),
    ("printencoding", "penc", Text(b"")),
    ("printfont", "pfn", Text(b"courier")),
    ("printheader", "pheader", Text(b"%<%f%h%m%=Page %N")),
    ("printoptions", "popt", Text(b"")),
    ("prompt", "", Flag(true)),
    ("pumheight", "ph", Number(0)),
    ("pumwidth", "pw", Number(15)),
    ("quickfixtextfunc", "qftf", Text(b"")),
    ("quoteescape", "qe", Text(b"\\")),
    ("readonly", "ro", Flag(false)),
    ("redraw", "", Flag(false)),
    ("redrawtime", "rdt", Number(2000)),
    ("relativenumber", "rnu", Flag(false)),
    ("remap", "", Flag(true)),
    ("report", "", Number(2)),
    ("revins", "ri", Flag(false)),
    ("rightleft", "rl", Flag(false)),
    ("rightleftcmd", "rlc", Text(b"search")),
    ("ruler", "ru", Flag(true)),
    ("rulerformat", "ruf", Text(b"")),
    ("runtimepath", "rtp", Text(b"~/.vim,~/.vim/after")),
    ("scroll", "scr", Number(0)),
    ("scrollbind", "scb", Flag(false)),
    ("scrolljump", "sj", Number(1)),
    ("scrolloff", "so", Number(0)),
    ("scrollopt", "sbo", Text(b"ver,jump")),
    ("sections", "sect", Text(b"SHNHH HUnhsh")),
    ("secure", "", Flag(false)),
    ("selection", "sel", Text(b"inclusive")),
    ("selectmode", "slm", Text(b"")),
    (
        "sessionoptions",
        "ssop",
        Text(b"blank,buffers,curdir,folds,help,options,tabpages,winsize,terminal"),
    ),
    ("shell", "sh", Text(b"sh")),
    ("shellcmdflag", "shcf", Text(b"-c")),
    ("shellpipe", "sp", Text(b"2>&1| tee")),
    ("shellquote", "shq", Text(b"")),
    ("shellredir", "srr", Text(b">%s 2>&1")),
    ("shelltemp", "stmp", Flag(true)),
    ("shellxescape", "sxe", Text(b"")),
    ("shellxquote", "sxq", Text(b"")),
    ("shiftround", "sr", Flag(false)),
    ("shiftwidth", "sw", Number(8)),
    ("shortmess", "shm", Text(b"filnxtToOS")),
    ("shortname", "sn", Flag(false)),
    ("showbreak", "sbr", Text(b"")),
    ("showcmd", "sc", Flag(false)),
    ("showcmdloc", "sloc", Text(b"last")),
    ("showfulltag", "sft", Flag(false)),
    ("showmatch", "sm", Flag(false)),
    ("showmode", "smd", Flag(true)),
    ("showtabline", "stal", Number(1)),
    ("sidescroll", "ss", Number(0)),
    ("sidescrolloff", "siso", Number(0)),
    ("signcolumn", "scl", Text(b"auto")),
    ("slowopen", "slow", Flag(false)),
    ("smartcase", "scs", Flag(false)),
    ("smartindent", "si", Flag(false)),
    ("smarttab", "sta", Flag(false)),
    ("smoothscroll", "sms", Flag(false)),
    ("softtabstop", "sts", Number(0)),
    ("spell", "", Flag(false)),
    ("spellcapcheck", "spc", Text(b"[.?!]\\_[\\])'\"\t ]\\+")),
    ("spellfile", "spf", Text(b"")),
    ("spelllang", "spl", Text(b"en")),
    ("spelloptions", "spo", Text(b"")),
    ("spellsuggest", "sps", Text(b"best")),
    ("splitbelow", "sb", Flag(false)),
    ("splitright", "spr", Flag(false)),
    ("startofline", "sol", Flag(true)),
    ("statusline", "stl", Text(b"")),
    (
        "suffixes",
        "su",
        Text(
            b".bak,~,.swp,.o,.info,.aux,.log,.dvi,.bbl,.blg,.brf,.cb,.ind,.idx,.ilg,.inx,.out,.toc",
        ),
    ),
    ("suffixesadd", "sua", Text(b"")),
    ("swapfile", "swf", Flag(true)),
    ("swapsync", "sws", Text(b"fsync")),
    ("switchbuf", "swb", Text(b"")),
    ("synmaxcol", "smc", Number(3000)),
    ("syntax", "syn", Text(b"")),
    ("t_8b", "", Text(b"\x1b[48;2;%lu;%lu;%lum")),
    ("t_8f", "", Text(b"\x1b[38;2;%lu;%lu;%lum")),
    ("t_Co", "", Text(b"")),
    ("t_EI", "", Text(b"")),
    ("t_SI", "", Text(b"")),
    ("t_SR", "", Text(b"")),
    ("t_kD", "", Text(b"\x1b[3~")),
    ("t_kb", "", Text(b"\x7f")),
    ("t_ut", "", Text(b"y")),
    ("t_vb", "", Text(b"\x1b[?5h\x1b[?5l")),
    ("tabclose", "tcl", Text(b"")),
    ("tabline", "tal", Text(b"")),
    ("tabpagemax", "tpm", Number(10)),
    ("tabstop", "ts", Number(8)),
    ("tagcase", "tc", Text(b"followic")),
    ("tagfunc", "tfu", Text(b"")),
    ("taglength", "tl", Number(0)),
    ("tags", "tag", Text(b"./tags,./TAGS,tags,TAGS")),
    ("term", "", Text(b"")),
    ("termbidi", "tbidi", Flag(false)),
    ("termguicolors", "tgc", Flag(false)),
    ("termwinkey", "twk", Text(b"")),
    ("termwinscroll", "twsl", Number(10000)),
    ("termwinsize", "tws", Text(b"")),
    ("terse", "", Flag(false)),
    ("textwidth", "tw", Number(0)),
    ("thesaurus", "tsr", Text(b"")),
    ("thesaurusfunc", "tsrfu", Text(b"")),
    ("tildeop", "top", Flag(false)),
    ("timeout", "to", Flag(true)),
    ("timeoutlen", "tm", Number(1000)),
    ("title", "", Flag(false)),
    ("titlelen", "", Number(85)),
    ("titleold", "", Text(b"")),
    ("titlestring", "", Text(b"")),
    ("ttimeout", "", Flag(true)),
    ("ttimeoutlen", "ttm", Number(100)),
    ("ttyfast", "tf", Flag(true)),
    ("ttymouse", "ttym", Text(b"")),
    ("undodir", "udir", Text(b".")),
    ("undofile", "udf", Flag(false)),
    ("undolevels", "ul", Number(1000)),
    ("undoreload", "ur", Number(10_000)),
    ("updatecount", "uc", Number(200)),
    ("updatetime", "ut", Number(4000)),
    ("varsofttabstop", "vsts", Text(b"")),
    ("vartabstop", "vts", Text(b"")),
    ("verbose", "vbs", Number(0)),
    ("verbosefile", "vfile", Text(b"")),
    ("viewdir", "vdir", Text(b"~/.vim/view")),
    ("viewoptions", "vop", Text(b"folds,options,cursor,curdir")),
    ("viminfo", "vi", Text(b"'100,<50,s10,h")),
    ("viminfofile", "vif", Text(b"")),
    ("virtualedit", "ve", Text(b"")),
    ("visualbell", "vb", Flag(false)),
    ("warn", "", Flag(true)),
    ("whichwrap", "ww", Text(b"b,s")),
    ("wildchar", "wc", Number(9)),
    ("wildcharm", "wcm", Number(0)),
    ("wildignore", "wig", Text(b"")),
    ("wildignorecase", "wic", Flag(false)),
    ("wildmenu", "wmnu", Flag(false)),
    ("wildmode", "wim", Text(b"full")),
    ("wincolor", "wcr", Text(b"")),
    ("window", "", Number(0)),
    ("winfixbuf", "wfb", Flag(false)),
    ("winfixheight", "wfh", Flag(false)),
    ("winfixwidth", "wfw", Flag(false)),
    ("winheight", "wh", Number(1)),
    ("winwidth", "wiw", Number(20)),
    ("wrap", "", Flag(true)),
    ("wrapmargin", "wm", Number(0)),
    ("wrapscan", "ws", Flag(true)),
    ("write", "", Flag(true)),
    ("writeany", "wa", Flag(false)),
    ("writebackup", "wb", Flag(true)),
    ("writedelay", "wd", Number(0)),
];

/// Options of Vim that have one value here. Another one is taken without an error, and changes
/// nothing: Vim's reference manual, hidden-options. A value starts with "=", and "no" and "" are
/// a flag's.
const FIXED: &[(&str, &str, &[&str])] = &[
    ("ambiwidth", "ambw", &["=single"]),
    ("backspace", "bs", &["=indent,eol,start", "=2", "=3"]),
    ("compatible", "cp", &["no"]),
    ("cpoptions", "cpo", &["=aABceFs"]),
    ("emoji", "emo", &[""]),
    ("encoding", "enc", &["=utf-8", "=utf8"]),
    ("esckeys", "ek", &[""]),
    ("fileignorecase", "fic", &["no"]),
    ("regexpengine", "re", &["=0", "=1", "=2"]),
    ("splitkeep", "spk", &["=cursor"]),
    ("tagbsearch", "tbs", &[""]),
    ("tagrelative", "tr", &[""]),
    ("tagstack", "tgst", &[""]),
    ("termencoding", "tenc", &["=", "=utf-8", "=utf8"]),
    ("wildoptions", "wop", &["="]),
    ("winminheight", "wmh", &["=1"]),
    ("winminwidth", "wmw", &["=1"]),
];

/// The other options of Vim, most of them for windows of its own, other systems, or other
/// languages of scripts. They are taken without an error and are not here.
const HIDDEN: &[(&str, DefaultValue)] = &[
    (
        "\
    ballooneval beval mousefocus mousef mousehide mh mousemoveevent mousemev scrollfocus scf \
    altkeymap akm antialias anti autoshelldir asd bioskey biosk conskey consk cscoperelative \
    csre cscopetag cst cscopeverbose csverb fkmap fk guipty hkmap hk hkmapp hkp macatsui \
    opendevice odev restorescreen rs shellslash ssl textauto ta textmode tx ttybuiltin tbi \
    weirdinvert wiv xtermcodes",
        Flag(false),
    ),
    (
        "\
    linespace lsp \
    columns co cscopepathcomp cspc cscopetagorder csto guiheadroom ghr imstyle imst lines \
    maxcombine mco maxmem mm maxmemtot mmt mzquantum mzq pyxversion pyx shelltype st ttyscroll \
    tsl",
        Number(0),
    ),
    (
        "\
    browsedir bsdir clipboard cb guifont gfn guifontwide gfw guioptions go toolbar tb toolbariconsize tbis winaltkeys wak \
    completeslash csl cscopeprg csprg cscopequickfix csqf guifontset gfs guiligatures gli \
    guitablabel gtl guitabtooltip gtt imactivatefunc imaf imactivatekey imak imstatusfunc imsf \
    keyprotocol kpc luadll mouseshape mouses mzschemedll mzschemegcdll osfiletype oft perldll \
    printexpr pexpr printmbcharset pmbcs printmbfont pmbfn pythondll pythonhome pythonthreedll \
    pythonthreehome renderoptions rop rubydll tcldll termwintype twt ttytype tty winptydll",
        Text(b""),
    ),
];

/// Options that a script can set and read, and that change nothing else here. A modeline does not
/// reach those that all files share.
const KEPT: &[&str] = &[
    "aleph",
    "allowrevins",
    "arabic",
    "arabicshape",
    "balloondelay",
    "balloonevalterm",
    "balloonexpr",
    "casemap",
    "cdhome",
    "cdpath",
    "cedit",
    "charconvert",
    "completefunc",
    "completefuzzycollect",
    "completeitemalign",
    "cryptmethod",
    "debug",
    "delcombine",
    "eadirection",
    "endoffile",
    "errorfile",
    "errorformat",
    "eventignore",
    "eventignorewin",
    "findfunc",
    "formatexpr",
    "formatlistpat",
    "fsync",
    "grepformat",
    "grepprg",
    "guicursor",
    "helpfile",
    "helpheight",
    "helplang",
    "highlight",
    "icon",
    "iconstring",
    "imcmdline",
    "imdisable",
    "indentkeys",
    "insertmode",
    "isfname",
    "isident",
    "isprint",
    "jumpoptions",
    "keymodel",
    "langmenu",
    "makeef",
    "makeencoding",
    "makeprg",
    "maxmapdepth",
    "menuitems",
    "messagesopt",
    "mkspellmem",
    "modelineexpr",
    "omnifunc",
    "operatorfunc",
    "patchexpr",
    "patchmode",
    "printdevice",
    "printencoding",
    "printfont",
    "printheader",
    "printoptions",
    "quickfixtextfunc",
    "quoteescape",
    "redrawtime",
    "revins",
    "rightleft",
    "rightleftcmd",
    "selectmode",
    "shellcmdflag",
    "shellpipe",
    "shellquote",
    "shellredir",
    "shelltemp",
    "shellxescape",
    "shellxquote",
    "shortname",
    "showcmdloc",
    "smoothscroll",
    "tabclose",
    "tagfunc",
    "termbidi",
    "termwinkey",
    "termwinscroll",
    "termwinsize",
    "titlelen",
    "titleold",
    "varsofttabstop",
    "vartabstop",
    "verbosefile",
    "wincolor",
    "winfixbuf",
    "winfixheight",
    "winfixwidth",
    "writedelay",
];

/// The options whose names start with a word, or whose short names do if there are none of
/// those. With `flags` only those that are on or off.
pub(crate) fn names(start: &[u8], flags: bool) -> Vec<&'static str> {
    let ours = OPTIONS
        .iter()
        .filter(|(.., kind)| !flags || matches!(kind, Flag(_)))
        .map(|(name, short, _)| (*name, *short));
    let fixed = FIXED
        .iter()
        .filter(|(.., values)| !flags || matches!(values, ["" | "no"]))
        .map(|(name, short, _)| (*name, *short));
    let mut all: Vec<_> = ours.chain(fixed).collect();
    all.sort_unstable();
    let starts = |name: &str| name.as_bytes().starts_with(start);
    let whole: Vec<_> = all.iter().filter(|(name, _)| starts(name)).collect();
    let found = match whole.is_empty() {
        true => all.iter().filter(|(_, short)| starts(short)).collect(),
        false => whole,
    };
    found.into_iter().map(|(name, _)| *name).collect()
}

/// Numbers that can be below 0. The others are never read as such, so these are kept as they
/// are in two's complement.
const SIGNED: &[&str] = &[
    "imsearch",
    "softtabstop",
    "foldlevelstart",
    "mousetime",
    "scrolljump",
    "scrolloff",
    "sidescrolloff",
    "ttimeoutlen",
    "undolevels",
    "undoreload",
];

/// Options that no script keeps, because they are those of a terminal or of a file.
const UNSAVED: &[&str] = &[
    "term",
    "ttymouse",
    "ttyfast",
    "scroll",
    "modified",
    "fileformat",
    "fileencoding",
    "endofline",
    "bomb",
    "key",
    "secure",
    "previewwindow",
];

/// Options whose value is a key.
const KEYS: &[&str] = &["wildchar", "wildcharm"];

/// The number of a key for these: that of its byte, or its two bytes in `maps::SPECIAL`
/// after a 1.
fn key_of(name: &[u8]) -> Option<usize> {
    let keys = match name {
        [b'^', b] => return Some(usize::from(b & 0x1f)),
        [b'<', name @ .., b'>'] => maps::named(std::str::from_utf8(name).ok()?)?,
        _ => name.to_vec(),
    };
    match keys[..] {
        [0x80, a, b] => Some(usize::from_be_bytes([0, 0, 0, 0, 0, 1, a, b])),
        [b] => Some(b.into()),
        _ => None,
    }
}
/// Whether an option like wildchar names a key, which is here as mappings have it.
pub fn is_key(option: usize, key: &[u8]) -> bool {
    match option.to_be_bytes()[5..] {
        [1, a, b] => key == [0x80, a, b],
        [0, 0, 0] => false,
        [.., b] => key == [b],
        _ => false,
    }
}
fn shown_key(key: usize) -> Vec<u8> {
    match key.to_be_bytes()[5..] {
        [1, a, b] => maps::shown(&[0x80, a, b]),
        [0, 0, 9] => b"<Tab>".to_vec(),
        [.., b @ 0..32] => vec![b'^', b | 0x40],
        [.., b] => vec![b],
        _ => Vec::new(),
    }
}

/// What paste turns off while it is on, so that typed text stays as it is.
const PASTED: &[&str] = &[
    "autoindent",
    "cindent",
    "expandtab",
    "ruler",
    "showmatch",
    "smartindent",
    "smarttab",
    "softtabstop",
    "textwidth",
    "wrapmargin",
];

/// The place of a name in SLOTS, where the search for it starts.
const fn slot(name: &[u8]) -> usize {
    let (mut sum, mut at) = (0, 0);
    while at < name.len() {
        sum = (sum ^ name[at] as u32).wrapping_mul(0x0100_0193);
        at += 1;
    }
    (sum >> 22) as usize
}
/// Where each of OPTIONS is, by its name: each key asks for many of them.
static SLOTS: [u16; 1024] = {
    let mut slots = [u16::MAX; 1024];
    let mut option = 0;
    while option < OPTIONS.len() {
        let mut at = slot(OPTIONS[option].0.as_bytes());
        while slots[at] != u16::MAX {
            at = (at + 1) % slots.len();
        }
        slots[at] = option as u16;
        option += 1;
    }
    slots
};

/// Those whose value is code, or has some in it.
const CODE: &[&str] = &[
    "balloonexpr",
    "charconvert",
    "completefunc",
    "diffexpr",
    "findfunc",
    "foldexpr",
    "foldtext",
    "formatexpr",
    "includeexpr",
    "indentexpr",
    "omnifunc",
    "operatorfunc",
    "patchexpr",
    "quickfixtextfunc",
    "rulerformat",
    "statusline",
    "tabline",
    "tagfunc",
    "thesaurusfunc",
    "titlestring",
];
/// Those whose value is the name of a function, or a Funcref.
const CALLS: &[&str] = &[
    "completefunc",
    "findfunc",
    "omnifunc",
    "operatorfunc",
    "quickfixtextfunc",
    "tagfunc",
    "thesaurusfunc",
];
/// Whether an option takes a function.
pub(crate) fn takes_function(name: &[u8]) -> bool {
    lookup(name).is_some_and(|(name, ..)| CALLS.contains(&name))
}
/// So many pieces of code the sandbox can give them.
const MOST_BOXED: usize = 10_000;

/// Whether an option is one that is on or off.
pub(crate) fn is_flag(name: &str) -> bool {
    matches!(lookup(name.as_bytes()), Some((_, _, Flag(_))))
}
/// The whole name of an option.
pub(crate) fn full_name_of(key: &[u8]) -> Option<&'static str> {
    lookup(key).map(|(name, ..)| name)
}
/// Its short name, if it has one.
pub(crate) fn short_name_of(key: &str) -> Option<&'static str> {
    let (_, short, _) = lookup(key.as_bytes())?;
    (!short.is_empty()).then_some(short)
}
fn lookup(key: &[u8]) -> Option<Entry> {
    let slots = SLOTS[slot(key)..].iter().chain(&SLOTS);
    let mut named = slots.map_while(|&at| OPTIONS.get(usize::from(at)).copied());
    named.find(|(name, ..)| name.as_bytes() == key).or_else(|| {
        let mut all = OPTIONS.iter().copied();
        all.find(|(_, alias, _)| !key.is_empty() && alias.as_bytes() == key)
    })
}

/// Options that each file has values of its own for, or each window that shows one. The
/// form is not here, because a text has its own wherever it is.
const LOCAL: &[&str] = &[
    "arabic",
    "bufhidden",
    "buftype",
    "completefunc",
    "concealcursor",
    "conceallevel",
    "diff",
    "endoffile",
    "eventignorewin",
    "formatexpr",
    "formatlistpat",
    "iminsert",
    "imsearch",
    "includeexpr",
    "indentkeys",
    "infercase",
    "keymap",
    "lisp",
    "lispoptions",
    "omnifunc",
    "previewwindow",
    "quoteescape",
    "rightleft",
    "rightleftcmd",
    "shortname",
    "smoothscroll",
    "spell",
    "spellcapcheck",
    "spellfile",
    "spelllang",
    "spelloptions",
    "tagfunc",
    "termwinkey",
    "termwinscroll",
    "termwinsize",
    "varsofttabstop",
    "vartabstop",
    "wincolor",
    "winfixbuf",
    "winfixheight",
    "winfixwidth",
    "autoindent",
    "colorcolumn",
    "cursorcolumn",
    "cursorline",
    "matchpairs",
    "signcolumn",
    "binary",
    "breakindent",
    "cindent",
    "cinkeys",
    "cinoptions",
    "cinscopedecls",
    "cinwords",
    "comments",
    "commentstring",
    "copyindent",
    "expandtab",
    "filetype",
    "fixendofline",
    "foldcolumn",
    "foldenable",
    "foldexpr",
    "foldignore",
    "foldlevel",
    "foldmarker",
    "foldmethod",
    "foldminlines",
    "foldnestmax",
    "foldtext",
    "formatoptions",
    "indentexpr",
    "iskeyword",
    "linebreak",
    "list",
    "modifiable",
    "nrformats",
    "number",
    "numberwidth",
    "preserveindent",
    "readonly",
    "relativenumber",
    "shiftwidth",
    "smartindent",
    "softtabstop",
    "suffixesadd",
    "swapfile",
    "synmaxcol",
    "syntax",
    "tabstop",
    "textwidth",
    "undofile",
    "undolevels",
    "wrap",
    "wrapmargin",
    "cursorbind",
    "cursorlineopt",
    "scrollbind",
];
/// The option that a setting is of.
fn option_of(setting: &[u8]) -> Option<Entry> {
    let word = |b: &&u8| b.is_ascii_alphabetic() || **b == b'_';
    let name = &setting[..setting.iter().take_while(word).count()];
    lookup(name).or_else(|| {
        let bare = name.strip_prefix(b"no");
        bare.or_else(|| name.strip_prefix(b"inv")).and_then(lookup)
    })
}
/// Whether a setting is of the option with this name.
pub(crate) fn is_option(setting: &[u8], name: &str) -> bool {
    option_of(setting).is_some_and(|entry| entry.0 == name)
}
/// Whether that is one that each window has a value of its own for.
pub(crate) fn is_of_window(setting: &[u8]) -> bool {
    option_of(setting).is_some_and(|(name, ..)| OF_WINDOW.contains(&name))
}
/// All that a file can set in a modeline: how its own text is shown and typed. A file can come
/// from anywhere, so nothing is here that runs something, names another file, keeps events from
/// their commands, or lets text or its copy go. An option that is new is refused until somebody
/// adds it. Vim's reference manual allows each of these in a modeline, and some more.
const HARMLESS: &[&str] = &[
    "arabic",
    "autoindent",
    "binary",
    "bomb",
    "breakindent",
    "cindent",
    "cinkeys",
    "cinoptions",
    "cinscopedecls",
    "cinwords",
    "colorcolumn",
    "comments",
    "commentstring",
    "concealcursor",
    "conceallevel",
    "copyindent",
    "cursorcolumn",
    "cursorline",
    "cursorlineopt",
    "endoffile",
    "expandtab",
    "fileformat",
    "filetype",
    "fixendofline",
    "foldcolumn",
    "foldenable",
    "foldignore",
    "foldlevel",
    "foldmarker",
    "foldmethod",
    "foldminlines",
    "foldnestmax",
    "formatlistpat",
    "formatoptions",
    "iminsert",
    "imsearch",
    "indentkeys",
    "infercase",
    "iskeyword",
    "linebreak",
    "lisp",
    "lispoptions",
    "list",
    "matchpairs",
    "modifiable",
    "nrformats",
    "number",
    "numberwidth",
    "preserveindent",
    "quoteescape",
    "readonly",
    "relativenumber",
    "rightleft",
    "rightleftcmd",
    "shiftwidth",
    "shortname",
    "signcolumn",
    "smartindent",
    "smoothscroll",
    "softtabstop",
    "spell",
    "spellcapcheck",
    "spelllang",
    "spelloptions",
    "suffixesadd",
    "synmaxcol",
    "syntax",
    "tabstop",
    "textwidth",
    "varsofttabstop",
    "vartabstop",
    "wincolor",
    "wrap",
    "wrapmargin",
];
/// Why a file cannot set an option in a modeline.
pub(crate) fn refused_here(setting: &[u8]) -> Option<&'static str> {
    match option_of(setting) {
        // A list of words that lies in the folder where the editor started is not for a text to choose.
        Some(("spelllang", ..))
            if setting.ends_with(b".spl") || setting.windows(5).any(|part| part == b".spl,") =>
        {
            Some(super::modelines::NOT_HERE)
        }
        Some((name, ..)) if HARMLESS.contains(&name) => None,
        Some((name, ..)) if CODE.contains(&name) => Some(super::modelines::NOT_RUN),
        Some(_) => Some(super::modelines::NOT_HERE),
        // The name of no option, or of one that has a single value here.
        None => {
            let word = |b: &&u8| b.is_ascii_alphanumeric() || **b == b'_';
            let (name, rest) = setting.split_at(setting.iter().take_while(word).count());
            Some(
                fixed(name, rest)
                    .err()
                    .unwrap_or(super::modelines::NOT_HERE),
            )
        }
    }
}
/// Whether a modeline names an option that changes nothing, and that all files share.
pub(crate) fn passes_by(setting: &[u8]) -> bool {
    let is_kept = |name| KEPT.contains(&name) && !LOCAL.contains(&name) && !CODE.contains(&name);
    option_of(setting).is_some_and(|(name, ..)| is_kept(name))
}
/// Options that have names of files. Here ~ stays in them until they are used, where Vim takes
/// it for the home folder when they are set, so that a script gets the whole names of both.
const OF_FILES: &[&str] = &[
    "dictionary",
    "thesaurus",
    "backupdir",
    "directory",
    "equalprg",
    "keywordprg",
    "packpath",
    "path",
    "runtimepath",
    "shell",
    "tags",
    "undodir",
    "viminfofile",
    "formatprg",
];
/// Options that each window has values of its own for.
const OF_WINDOW: &[&str] = &[
    "arabic",
    "concealcursor",
    "conceallevel",
    "diff",
    "eventignorewin",
    "previewwindow",
    "rightleft",
    "rightleftcmd",
    "smoothscroll",
    "spell",
    "termwinkey",
    "termwinsize",
    "wincolor",
    "winfixbuf",
    "winfixheight",
    "winfixwidth",
    "colorcolumn",
    "cursorcolumn",
    "cursorline",
    "breakindent",
    "foldcolumn",
    "foldenable",
    "foldexpr",
    "foldignore",
    "foldlevel",
    "foldmarker",
    "foldmethod",
    "foldminlines",
    "foldnestmax",
    "foldtext",
    "signcolumn",
    "linebreak",
    "list",
    "number",
    "numberwidth",
    "relativenumber",
    "scroll",
    "wrap",
    "cursorbind",
    "cursorlineopt",
    "scrollbind",
];

/// Options with one value for all, in the place of which a file can have its own: Vim's
/// reference manual, global-local.
const OF_FILE_TOO: &[&str] = &[
    "balloonexpr",
    "define",
    "dictionary",
    "errorformat",
    "findfunc",
    "grepprg",
    "include",
    "lispwords",
    "makeencoding",
    "makeprg",
    "thesaurus",
    "thesaurusfunc",
    "autoread",
    "backupcopy",
    "completeopt",
    "equalprg",
    "formatprg",
    "keywordprg",
    "path",
    "tagcase",
    "tags",
];
/// The same for a window.
const OF_WINDOW_ALONE: [&str; 4] = ["previewwindow", "winfixbuf", "winfixheight", "winfixwidth"];
const OF_WINDOW_TOO: &[&str] = &[
    "fillchars",
    "listchars",
    "scrolloff",
    "showbreak",
    "sidescrolloff",
    "statusline",
    "virtualedit",
];
fn is_both(name: &str) -> bool {
    OF_FILE_TOO.contains(&name) || OF_WINDOW_TOO.contains(&name)
}

/// The text that an option has in one place, such as a window, and whether it is code that came
/// from the sandbox. A copy of it for another place takes both along.
#[derive(Clone, Default)]
struct Held {
    text: Vec<u8>,
    boxed: bool,
}
impl Held {
    fn plain(text: &[u8]) -> Self {
        let text = text.to_vec();
        Self { text, boxed: false }
    }
}

/// The values that a file and a window have in the place of those for all.
#[derive(Clone, Default)]
struct Own {
    flags: BTreeMap<&'static str, bool>,
    numbers: BTreeMap<&'static str, usize>,
    strings: BTreeMap<&'static str, Held>,
}
impl Own {
    /// Take the values that some options have in another one.
    fn take(&mut self, other: &Self, is_one: impl Fn(&str) -> bool) {
        self.flags.retain(|name, _| !is_one(name));
        self.numbers.retain(|name, _| !is_one(name));
        self.strings.retain(|name, _| !is_one(name));
        let named = |name: &&str| is_one(name);
        self.flags
            .extend(other.flags.iter().filter(|(name, _)| named(name)));
        self.numbers
            .extend(other.numbers.iter().filter(|(name, _)| named(name)));
        let strings = other.strings.iter().filter(|(name, _)| named(name));
        self.strings
            .extend(strings.map(|(name, value)| (*name, value.clone())));
    }
}

/// The values that a file or a window has of its options. One that is not there has its
/// default.
#[derive(Clone, Default)]
pub struct Local {
    own: Own,
    pub(crate) flags: BTreeMap<&'static str, bool>,
    numbers: BTreeMap<&'static str, usize>,
    strings: BTreeMap<&'static str, Held>,
}

impl Local {
    /// What a pop-up window has at first: all options are as they are without any settings.
    /// Measured: only signs are off.
    pub fn of_popup() -> Self {
        let mut local = Self::default();
        local.strings.insert("signcolumn", Held::plain(b"no"));
        local.own.numbers.insert("scrolloff", 0);
        local
    }
    /// Take the values that another one has too.
    pub(crate) fn take(&mut self, from: &Self) {
        self.own = from.own.clone();
        self.flags.extend(&from.flags);
        self.numbers.extend(&from.numbers);
        self.strings.extend(
            from.strings
                .iter()
                .map(|(name, text)| (*name, text.clone())),
        );
    }
    pub(crate) fn drop_text(&mut self, name: &str) {
        self.strings.remove(name);
    }
    pub(crate) fn text(&self, name: &str) -> &[u8] {
        self.strings.get(name).map_or(b"", |held| &held.text)
    }
    pub(crate) fn is_readonly(&self) -> bool {
        self.flag("readonly").unwrap_or(false)
    }
    pub fn flag(&self, name: &str) -> Option<bool> {
        self.flags.get(name).copied()
    }
}

/// Which values a command sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Scope {
    Both,
    /// Only those of the file and the window.
    Local,
    /// Only those that a new file starts with.
    Global,
}

pub(crate) struct Settings {
    /// The local options of a file that is new, and whether each file is read-only at first.
    fresh: Local,
    pub(crate) only_read: bool,
    /// What this file and this window have in the place of the values for all.
    own: Own,
    /// Which values the command at hand sets and shows.
    scope: Scope,
    /// What the last command set.
    touched: Vec<&'static str>,
    /// Where an option has its value from, such as the line of a file.
    origins: BTreeMap<&'static str, Vec<u8>>,
    flags: BTreeMap<&'static str, bool>,
    numbers: BTreeMap<&'static str, usize>,
    strings: BTreeMap<&'static str, Held>,
    /// How often a value was set.
    pub(crate) version: u64,
    shell: Vec<u8>,
    term: Vec<u8>,
    lines: Option<usize>,
}

impl Default for Settings {
    fn default() -> Self {
        let env = |key| std::env::var_os(key).unwrap_or_default().into_vec();
        Self {
            fresh: Local::default(),
            only_read: false,
            own: Own::default(),
            scope: Scope::Both,
            touched: Vec::new(),
            origins: BTreeMap::new(),
            flags: BTreeMap::new(),
            numbers: BTreeMap::new(),
            strings: BTreeMap::new(),
            version: 0,
            shell: env("SHELL"),
            term: env("TERM"),
            lines: std::env::var("LINES")
                .ok()
                .and_then(|n| n.parse().ok())
                .filter(|&n| n > 0),
        }
    }
}

impl Settings {
    fn flags_mut(&mut self) -> &mut BTreeMap<&'static str, bool> {
        self.version += 1;
        &mut self.flags
    }
    fn numbers_mut(&mut self) -> &mut BTreeMap<&'static str, usize> {
        self.version += 1;
        &mut self.numbers
    }
    fn strings_mut(&mut self) -> &mut BTreeMap<&'static str, Held> {
        self.version += 1;
        &mut self.strings
    }
    /// The options of a file that is new.
    pub(crate) fn fresh_form(&self) -> Form {
        let text = |name| Some(&self.fresh.strings.get(name)?.text[..]);
        let ends = text("fileformat").and_then(|name| Format::from_name(name));
        let encoding = text("fileencoding").and_then(|name| Encoding::from_name(name));
        Form {
            ends: ends.unwrap_or_default(),
            open: false,
            mark: self.fresh.flag("bomb").unwrap_or(false),
            encoding: encoding.unwrap_or_default(),
        }
    }
    pub(crate) fn fresh(&self) -> Local {
        let mut fresh = self.fresh.clone();
        fresh.flags.insert("readonly", self.only_read);
        // The kind of a text is found out for each one.
        for name in ["bufhidden", "buftype", "filetype", "syntax"] {
            fresh.strings.remove(name);
        }
        fresh
    }
}

pub(crate) const UNMODIFIABLE: &str = "The option modifiable is off";

fn blanks(mut s: &[u8]) -> &[u8] {
    while matches!(s.first(), Some(b' ' | b'\t')) {
        s = &s[1..];
    }
    s
}

fn string(s: &mut &[u8]) -> Vec<u8> {
    let mut value = Vec::new();
    while let Some((&b, rest)) = s.split_first() {
        if matches!(b, b' ' | b'\t') {
            break;
        }
        *s = rest;
        if matches!(b, b'\\' | 22) && !rest.is_empty() {
            // Measured: they go away in front of any character.
            value.push(rest[0]);
            *s = &rest[1..];
        } else {
            value.push(b);
        }
    }
    value
}

impl Editor {
    /// An option's value as the editor uses it now.
    pub fn flag(&self, name: &str) -> bool {
        self.stored_flag(name) && !(PASTED.contains(&name) && self.stored_flag("paste"))
    }

    /// The values of the options that belong to the file and the window.
    pub(crate) fn local(&self) -> Local {
        let mut local = self.some_of(LOCAL);
        local.own = self.settings.own.clone();
        local
    }
    /// A new window does not have the options that are for the one it comes from: Vim's
    /// reference manual, local-noglobal.
    pub fn loosen_window(&mut self) {
        for name in OF_WINDOW_ALONE {
            self.settings.fresh.flags.remove(name);
            if self.flag(name) {
                self.settings.flags.insert(name, false);
                self.settings.version += 1;
            }
        }
    }
    /// The options that a file had in a window. Measured: when that compared texts, and is not in
    /// this tab page any more, the file has those of a new window instead.
    pub(crate) fn without_comparison(&self, mut local: Local, window: usize) -> Local {
        let compared = local.flag("diff") == Some(true) && self.ask && !self.visiting;
        if compared && !self.windows_here.contains(&window) {
            let fresh = &self.settings.fresh;
            for name in OF_WINDOW {
                local.flags.remove(name);
                local.numbers.remove(name);
                local.strings.remove(name);
                local
                    .flags
                    .extend(fresh.flags.get_key_value(name).map(|(k, v)| (*k, *v)));
                local
                    .numbers
                    .extend(fresh.numbers.get_key_value(name).map(|(k, v)| (*k, *v)));
                local.strings.extend(
                    fresh
                        .strings
                        .get_key_value(name)
                        .map(|(k, v)| (*k, v.clone())),
                );
            }
        }
        local
    }
    /// Use the options of another file, but keep those that belong to the window alone.
    pub(crate) fn set_local_of_file(&mut self, mut local: Local) {
        for name in OF_WINDOW_ALONE {
            local.flags.insert(name, self.stored_flag(name));
        }
        self.set_local(local);
    }
    /// The values of the options that belong to the window.
    pub fn window_options(&self) -> Local {
        let mut local = self.some_of(OF_WINDOW);
        local.own = self.settings.own.clone();
        local
    }
    fn some_of(&self, names: &[&'static str]) -> Local {
        let mut local = Local::default();
        for &name in names {
            match lookup(name.as_bytes()) {
                Some((_, _, Flag(_))) => {
                    local.flags.insert(name, self.stored_flag(name));
                }
                Some((_, _, Number(_))) => {
                    local.numbers.insert(name, self.stored_number(name));
                }
                Some((_, _, Text(_))) => {
                    local.strings.insert(name, self.text_held(name));
                }
                None => {}
            }
        }
        local
    }
    pub(crate) fn set_local(&mut self, local: Local) {
        self.take_options(&local, LOCAL);
        self.settings.version += 1;
        self.settings.own = local.own;
    }
    /// Vim's reference manual, 'scroll': half of the window's rows after they change.
    pub fn window_changed(&mut self, rows: usize) {
        self.settings
            .numbers_mut()
            .insert("scroll", (rows / 2).max(1));
    }
    /// Use the options of another window.
    pub fn set_window_options(&mut self, local: &Local) {
        self.take_options(local, OF_WINDOW);
        self.settings.version += 1;
        self.settings
            .own
            .take(&local.own, |name| OF_WINDOW_TOO.contains(&name));
    }
    fn take_options(&mut self, local: &Local, names: &[&'static str]) {
        for &name in names {
            match lookup(name.as_bytes()) {
                Some((_, _, Flag(default))) => {
                    self.set_flag(name, local.flags.get(name).copied().unwrap_or(default));
                }
                Some((_, _, Number(default))) => {
                    let value = local.numbers.get(name).copied().unwrap_or(default);
                    self.put_number(name, value);
                }
                Some((_, _, Text(default))) => {
                    let held = local.strings.get(name).cloned();
                    self.set_held(name, held.unwrap_or_else(|| Held::plain(default)));
                }
                None => {}
            }
        }
    }

    /// :set, :setlocal, and :setglobal.
    pub(crate) fn set_options(
        &mut self,
        scope: Scope,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        self.may(Changes::Options)?;
        let before = (self.local(), self.buffer.form);
        let own = (self.unlisted, self.buffer.before_binary);
        let saved = self.buffer.what_is_saved();
        if scope == Scope::Global {
            // The values of a new file take the place of this one's for a moment.
            let fresh = self.settings.fresh.clone();
            self.set_local(fresh);
            self.buffer.form = self.settings.fresh_form();
            self.buffer.waive();
        }
        self.settings.touched.clear();
        self.settings.scope = scope;
        let result = self.set(args, out);
        self.settings.scope = Scope::Both;
        let level = self.settings.touched.contains(&"foldlevel");
        if scope != Scope::Local {
            let mut new = self.local();
            for name in ["fileformat", "fileencoding"] {
                new.strings.insert(name, self.text_held(name));
            }
            new.flags.insert("bomb", self.buffer.form.mark);
            for name in std::mem::take(&mut self.settings.touched) {
                let fresh = &mut self.settings.fresh;
                if let Some(value) = new.flags.get(name) {
                    fresh.flags.insert(name, *value);
                }
                if let Some(value) = new.numbers.get(name) {
                    fresh.numbers.insert(name, *value);
                }
                if let Some(value) = new.strings.get(name) {
                    fresh.strings.insert(name, value.clone());
                }
            }
        }
        let kind = std::mem::take(&mut self.kind_set);
        let syntax = std::mem::take(&mut self.syntax_set);
        let keymap = std::mem::take(&mut self.keymap_set);
        if scope == Scope::Global {
            self.set_local(before.0);
            self.buffer.form = before.1;
            (self.unlisted, self.buffer.before_binary) = own;
            self.buffer.save_as(saved);
            return result;
        }
        if level {
            self.set_fold_level(self.num("foldlevel"));
        }
        if syntax {
            self.load_syntax(out)?;
        }
        if keymap {
            return result.and(self.load_keymap(out));
        }
        if kind {
            return result.and(self.type_changed(out));
        }
        result
    }

    fn stored_flag(&self, name: &str) -> bool {
        let Some((key, _, Flag(default))) = lookup(name.as_bytes()) else {
            return false;
        };
        match key {
            "number" => self.numbered,
            "ignorecase" => self.ignore_case,
            "readonly" => self.options.readonly,
            "endofline" => !self.buffer.form.open,
            "bomb" => self.buffer.form.mark,
            "buflisted" => !self.unlisted,
            "modified" => self.buffer.modified(),
            _ => {
                let own = self.settings.own.flags.get(key);
                let own = own.filter(|_| self.settings.scope != Scope::Global);
                let flag = own.or_else(|| self.settings.flags.get(key));
                flag.copied().unwrap_or(default)
            }
        }
    }
    /// Whether a setting is for all, and not for what this file or this window has in its place.
    fn is_for_all(&mut self, key: &str) -> bool {
        self.settings.version += 1;
        self.settings.scope != Scope::Local || !is_both(key)
    }

    pub(crate) fn window_limit(&self) -> usize {
        // bu-screen Terminal::window uses btest's 24-row PTY as fallback.
        let rows = self.terminal.as_ref().map(|tty| tty.window().0);
        rows.or(self.rows).unwrap_or(24).saturating_sub(1)
    }

    /// How many columns the terminal has.
    pub(crate) fn screen_columns(&self) -> usize {
        let columns = || Some(self.terminal.as_ref()?.window().1);
        self.cols.or_else(columns).unwrap_or(80)
    }

    /// Say how many rows the terminal has, for the options that depend on them.
    /// How many rows the messages have, as far as the windows leave them.
    pub fn set_message_rows(&mut self, rows: usize) {
        if self.num("cmdheight") != rows {
            self.store_number("cmdheight", rows);
        }
    }
    pub fn set_screen(&mut self, rows: usize) {
        self.rows = Some(rows);
    }

    fn default_number(&self, key: &str, default: usize) -> usize {
        match key {
            "window" => self
                .settings
                .lines
                .unwrap_or(usize::MAX)
                .min(self.window_limit()),
            "scroll" => self.window_limit() / 2,
            _ => default,
        }
    }

    pub fn num(&self, name: &str) -> usize {
        if PASTED.contains(&name) && self.stored_flag("paste") {
            return 0;
        }
        match name {
            "scrolloff" | "sidescrolloff" => self.signed(name).max(0) as usize,
            // Vim's reference manual: below 0 it is what shiftwidth is.
            "softtabstop" if self.signed(name) < 0 => self.shift_width(),
            _ => self.stored_number(name),
        }
    }

    /// How often an option was set: what was made from them can stay as long as it is the same.
    pub fn options_version(&self) -> u64 {
        self.settings.version
    }

    /// The places that a tab goes to.
    pub fn stops(&self) -> Stops {
        let named = self.value("vartabstop");
        let named = (!named.is_empty()).then(|| Stops::named(named)).flatten();
        named.unwrap_or_else(|| Stops::Every(self.num("tabstop").max(1)))
    }

    /// Those that the Tab key goes to, if they are others.
    pub fn soft_stops(&self) -> Option<Stops> {
        let named = self.value("varsofttabstop");
        if !named.is_empty() && !self.stored_flag("paste") {
            if let Some(stops) = Stops::named(named) {
                return Some(stops);
            }
        }
        Some(self.num("softtabstop"))
            .filter(|&step| step > 0)
            .map(Stops::Every)
    }

    /// The indents that commands for the indent go to.
    pub fn shift_stops(&self) -> Stops {
        match self.num("shiftwidth") {
            0 => self.stops(),
            width => Stops::Every(width),
        }
    }

    /// The columns of the first step of indent.
    pub fn shift_width(&self) -> usize {
        self.shift_stops().apart(0)
    }

    /// The blanks that cover some columns from a column on, as expandtab has them.
    pub fn gap(&self, from: usize, cells: usize) -> Vec<u8> {
        if self.flag("expandtab") {
            return vec![b' '; cells];
        }
        let stops = self.stops();
        let end = from + cells;
        let (mut at, mut tabs) = (from, 0);
        if let Stops::Every(step) = stops {
            tabs = end / step - from / step;
            at = if tabs > 0 { end - end % step } else { from };
        }
        while stops.after(at) <= end {
            at = stops.after(at);
            tabs += 1;
        }
        let mut blanks = vec![b'\t'; tabs];
        blanks.resize(tabs + end - at, b' ');
        blanks
    }

    /// A number that can be below 0.
    pub(crate) fn signed(&self, name: &str) -> isize {
        self.stored_number(name) as isize
    }

    pub(crate) fn store_number(&mut self, key: &'static str, n: usize) {
        if key == "undolevels" {
            // Vim's reference manual, undo-close-block: also with the value that it has.
            self.buffer.settle();
        }
        self.put_number(key, n);
    }
    /// The same, and files that are new have it too.
    pub(crate) fn set_for_new(&mut self, key: &'static str, n: usize) {
        self.store_number(key, n);
        self.settings.fresh.numbers.insert(key, n);
    }
    /// The option keymap has a new value: whether its mappings are used.
    fn follow_keymap(&mut self) {
        let on = !self.value("keymap").is_empty();
        self.store_number("iminsert", usize::from(on));
        if !on {
            self.store_number("imsearch", usize::MAX);
        } else if self.stored_number("imsearch") != usize::MAX {
            self.store_number("imsearch", 1);
        }
        self.settings.touched.extend(["iminsert", "imsearch"]);
    }
    fn put_number(&mut self, key: &'static str, n: usize) {
        let all = self.is_for_all(key);
        let own = &mut self.settings.own.numbers;
        match own.get_mut(key) {
            // Below 0 there is none of its own.
            _ if !all && n as isize == -1 => drop(own.remove(key)),
            _ if !all => drop(own.insert(key, n)),
            // Measured: the own number changes too, and does not go away.
            Some(own) if self.settings.scope == Scope::Both => *own = n,
            _ => {}
        }
        if !all {
            return;
        }
        self.settings.numbers_mut().insert(key, n);
        if key == "undolevels" {
            self.buffer.levels = Some(n as isize);
        }
    }

    fn stored_number(&self, name: &str) -> usize {
        let Some((key, _, Number(default))) = lookup(name.as_bytes()) else {
            return 0;
        };
        if key == "window" {
            if let Some(n) = self.options.window {
                let limit = self.window_limit();
                return if n == 0 { limit } else { n.min(limit) };
            }
        }
        let own = self.settings.own.numbers.get(key);
        own.filter(|_| self.settings.scope != Scope::Global)
            .or_else(|| self.settings.numbers.get(key))
            .copied()
            .unwrap_or_else(|| self.default_number(key, default))
    }

    fn default_text(&self, key: &str, default: &'static [u8]) -> &[u8] {
        match key {
            "shell" if !self.settings.shell.is_empty() => &self.settings.shell,
            "term" => &self.settings.term,
            "t_Co" => self.own_colors(),
            "ttymouse" => self.own_mouse(),
            "fileformats" if self.compatible => b"",
            _ => default,
        }
    }

    pub(crate) fn set_text(&mut self, key: &'static str, value: Vec<u8>) {
        self.set_held(
            key,
            Held {
                text: value,
                boxed: false,
            },
        );
    }
    /// The same for this file or window only.
    pub(crate) fn set_text_here(&mut self, key: &'static str, value: Vec<u8>) {
        let scope = std::mem::replace(&mut self.settings.scope, Scope::Local);
        self.set_text(key, value);
        self.settings.scope = scope;
    }
    fn set_held(&mut self, key: &'static str, held: Held) {
        if !self.is_for_all(key) {
            // An empty one stands for the one for all.
            self.settings.own.strings.insert(key, held);
            self.settings
                .own
                .strings
                .retain(|_, held| !held.text.is_empty());
            return;
        }
        if self.settings.scope == Scope::Both {
            self.settings.own.strings.remove(key);
        }
        // These belong to the text.
        let form = &mut self.buffer.form;
        match key {
            "fileformat" => form.ends = Format::from_name(&held.text).unwrap_or_default(),
            "fileencoding" => form.encoding = Encoding::from_name(&held.text).unwrap_or_default(),
            "buftype" => {
                self.buffer.passing = super::buffers::is_passing(&held.text);
                self.settings.strings_mut().insert(key, held);
            }
            "isfname" => {
                super::classes::set_files(&held.text);
                self.settings.strings_mut().insert(key, held);
            }
            "langmap" => {
                self.letters = super::keymap::letters(&held.text).unwrap_or_default();
                self.settings.strings_mut().insert(key, held);
            }
            "background" => {
                self.settings.strings_mut().insert(key, held);
                self.background_changed();
            }
            "iskeyword" => {
                super::classes::set_words(&held.text);
                self.settings.strings_mut().insert(key, held);
            }
            _ => drop(self.settings.strings_mut().insert(key, held)),
        }
    }

    /// Whether something gave an option a text.
    pub(crate) fn has_text(&self, key: &str) -> bool {
        self.settings.strings.contains_key(key)
    }
    pub fn value(&self, name: &str) -> &[u8] {
        let Some((key, _, Text(default))) = lookup(name.as_bytes()) else {
            return b"";
        };
        match key {
            "fileformat" => return self.buffer.form.ends.name().as_bytes(),
            "fileencoding" => return self.buffer.form.encoding.name().as_bytes(),
            _ => {}
        }
        match self.stored_text(key) {
            Some(held) => &held.text,
            None => self.default_text(key, default),
        }
    }
    /// What this file or this window has of an option, or the one for all, if something set it.
    fn stored_text(&self, key: &str) -> Option<&Held> {
        let own = self.settings.own.strings.get(key);
        let own = own.filter(|_| self.settings.scope != Scope::Global);
        own.or_else(|| self.settings.strings.get(key))
    }
    /// Whether the value that an option has here now is code of the sandbox.
    pub(crate) fn has_boxed(&self, key: &str) -> bool {
        self.stored_text(key).is_some_and(|held| held.boxed)
    }
    fn text_held(&self, key: &str) -> Held {
        let text = self.value(key).to_vec();
        Held {
            text,
            boxed: self.has_boxed(key),
        }
    }

    /// What an option can be set to: its names for a file's format, and what it is now for
    /// the others.
    pub(crate) fn values_of(&self, name: &[u8]) -> Vec<Vec<u8>> {
        match lookup(name) {
            Some(("fileformat", ..)) => vec![b"unix".to_vec(), b"dos".to_vec()],
            Some((name, _, Number(_))) => vec![self.num(name).to_string().into_bytes()],
            Some(("keymap", ..)) => self.names_of_kind(b"keymap", b"").unwrap_or_default(),
            Some((name, _, Text(_))) => vec![self.value(name).to_vec()],
            _ => Vec::new(),
        }
    }

    /// Whether this file or this window has a value of its own in the place of the one for all.
    fn has_own(&self, key: &str) -> bool {
        let own = &self.settings.own;
        let is_value = own.flags.contains_key(key) || own.numbers.contains_key(key);
        is_value || own.strings.contains_key(key)
    }
    fn show_option(
        &self,
        (key, _, kind): Entry,
        changed_only: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        if !self.sifts(key.as_bytes()) {
            return Ok(());
        }
        if self.settings.scope == Scope::Local && is_both(key) && !self.has_own(key) {
            return match kind {
                Flag(_) => writeln!(out, "--{key}"),
                Number(_) => writeln!(out, "  {key}=-1"),
                Text(_) => writeln!(out, "  {key}="),
            }
            .map_err(|_| WRITE);
        }
        match kind {
            Flag(default) => {
                let on = self.stored_flag(key);
                if changed_only && on == default {
                    return Ok(());
                }
                writeln!(out, "{}{key}", if on { "  " } else { "no" })
            }
            Number(default) => {
                let n = self.stored_number(key);
                if changed_only && n == self.default_number(key, default) {
                    return Ok(());
                }
                match n {
                    _ if SIGNED.contains(&key) => writeln!(out, "  {key}={}", n as isize),
                    1.. if KEYS.contains(&key) => {
                        write!(out, "  {key}=").map_err(|_| WRITE)?;
                        out.write_all(&shown_key(n)).map_err(|_| WRITE)?;
                        writeln!(out)
                    }
                    _ => writeln!(out, "  {key}={n}"),
                }
            }
            Text(default) => {
                let value = self.value(key);
                let of_terminal = ["t_8b", "t_8f", "t_Co", "t_ut"].contains(&key);
                let usual = || of_terminal || value == self.default_text(key, default);
                if changed_only && key != "term" && usual() {
                    return Ok(());
                }
                write!(out, "  {key}=").map_err(|_| WRITE)?;
                out.write_all(&seen(value)).map_err(|_| WRITE)?;
                writeln!(out)
            }
        }
        .map_err(|_| WRITE)?;
        match self.settings.origins.get(key).filter(|_| self.tells_more) {
            Some(origin) => {
                let line = [b"\tLast set from ", &seen(origin)[..], b"\n"].concat();
                out.write_all(&line).map_err(|_| WRITE)
            }
            None => Ok(()),
        }
    }

    pub(crate) fn set_flag(&mut self, key: &'static str, on: bool) {
        match key {
            "number" => self.numbered = on,
            "ignorecase" => self.ignore_case = on,
            "lisp" => super::classes::set_dash(on),
            "readonly" => self.options.readonly = on,
            "endofline" => return self.buffer.form.open = !on,
            "bomb" => return self.buffer.form.mark = on,
            "buflisted" => return self.unlisted = !on,
            "modified" if !on => return self.buffer.waive(),
            "modified" if self.buffer.modified() => return,
            "modified" => return self.buffer.unsaved(),
            "prompt" => {
                self.prompt = on && !self.options.script;
                if self.prompt {
                    self.options.prompt = Some(b":".to_vec());
                }
            }
            _ => {}
        }
        let all = self.is_for_all(key);
        if !all || self.settings.scope == Scope::Both && self.has_own(key) {
            self.settings.own.flags.insert(key, on);
        }
        if all {
            self.settings.flags_mut().insert(key, on);
        }
        if key == "autochdir" {
            self.follow_folder();
        }
        if matches!(key, "binary" | "fixendofline") {
            self.buffer.keeps_end = self.flag("binary") || !self.flag("fixendofline");
        }
    }
    /// Turn paste on or off, for the key of pastetoggle.
    pub fn turn_paste(&mut self) {
        self.set_flag("paste", !self.stored_flag("paste"));
    }
    /// Fail if the option modifiable keeps the text as it is.
    pub fn modifiable(&self) -> Result<()> {
        self.unlocked()?;
        self.trusted()?;
        match self.flag("modifiable") {
            true => Ok(()),
            false => Err(UNMODIFIABLE),
        }
    }
    /// Vim's reference manual, binary: the options that could change what is written go with
    /// it, and come back after it.
    pub(crate) fn set_binary(&mut self, on: bool) {
        let was = self.flag("binary");
        self.set_flag("binary", on);
        let new = match on {
            true if was => return,
            true => {
                let number = |name| self.stored_number(name);
                let old = (number("textwidth"), number("wrapmargin"));
                self.buffer.before_binary = Some((old.0, old.1, self.stored_flag("expandtab")));
                (0, 0, false)
            }
            false => match self.buffer.before_binary.take() {
                Some(old) => old,
                None => return,
            },
        };
        self.store_number("textwidth", new.0);
        self.store_number("wrapmargin", new.1);
        self.set_flag("expandtab", new.2);
        let names = ["textwidth", "wrapmargin", "expandtab"];
        self.settings.touched.extend(names);
    }

    pub(crate) fn set(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        if !self.silent() || blanks(args).is_empty() {
            return self.set_each(args, out);
        }
        // Measured: with -s the values that one command shows are on one line.
        let mut shown = Vec::new();
        let result = self.set_each(args, &mut shown);
        if !shown.is_empty() {
            shown.push(b'\n');
            out.write_all(&shown).map_err(|_| WRITE)?;
        }
        result
    }

    fn set_each(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut s = blanks(args);
        if s.is_empty() {
            self.table = true;
            for &entry in OPTIONS {
                self.show_option(entry, true, out)?;
            }
        }
        while !s.is_empty() && s[0] != b'"' {
            if self.speaks_new() && matches!(s[0], b'!' | b'&' | b'<') {
                return Err(self.stands_apart(s));
            }
            let end = s.iter().take_while(|b| !blank(b)).count();
            let start = s;
            let result = if self.silent() {
                let mut shown = Vec::new();
                let result = self.set_one(&mut s, &mut shown);
                shown.pop_if(|b| *b == b'\n');
                out.write_all(&shown).map_err(|_| WRITE)?;
                result
            } else {
                self.set_one(&mut s, out)
            };
            if result.is_err() && !matches!(result, Err(NO_ENCODING | crate::functions::WHOLE)) {
                self.detail = start[..end].to_vec();
            }
            result?;
            if !s.is_empty() && blanks(s) == s {
                self.detail = start[..end].to_vec();
                return Err(INVALID);
            }
            s = blanks(s);
        }
        Ok(())
    }

    /// The error of a blank between an option and its sign, which Vim9 script does not take.
    fn stands_apart(&mut self, sign: &[u8]) -> &'static str {
        let sign = String::from_utf8_lossy(sign);
        let text = format!("E1205: No white space allowed between option and: {sign}");
        self.detail = text.into_bytes();
        crate::functions::WHOLE
    }
    /// Set or show one option. Vim's reference manual, set-option.
    fn set_one(&mut self, s: &mut &[u8], out: &mut dyn Write) -> Result<()> {
        let word = |b: &&u8| b.is_ascii_alphabetic() || **b == b'_';
        // Two more characters are the name of what a terminal gets, as in t_8f.
        let n = match s.starts_with(b"t_") {
            true => s.len().min(4),
            false => s.iter().take_while(word).count(),
        };
        let (name, rest) = s.split_at(n);
        let whole = *s;
        *s = rest;
        if self.speaks_new() && rest.first().is_some_and(blank) {
            let next = blanks(rest);
            if matches!(next, [b'=' | b':', ..] | [b'+' | b'-' | b'^', b'=', ..]) {
                return Err(self.stands_apart(next));
            }
        }
        if let Some(tail) = blanks(rest).strip_prefix(b"?") {
            *s = tail;
            // Measured: it shows the option with "no" in front of it too.
            let flag = || name.strip_prefix(b"no").and_then(lookup);
            return match lookup(name).or_else(|| flag().filter(|e| matches!(e.2, Flag(_)))) {
                Some(entry) => self.show_option(entry, false, out),
                None => show_fixed(name, out),
            };
        }
        if rest.first().is_some_and(|b| !blank(b)) || name == b"exrc" || name == b"secure" {
            self.trusts_option(name)?;
        }
        if name == b"all" && rest.starts_with(b"&") {
            *s = &rest[1..];
            return self.set_all_back();
        }
        if name == b"all" && rest.first().is_none_or(blank) {
            self.table = true;
            for &entry in OPTIONS {
                self.show_option(entry, false, out)?;
            }
            return Ok(());
        }
        // Vim's reference manual, :set-default: all but those of the terminal.
        let end = rest.iter().position(blank).unwrap_or(rest.len());
        if name == b"all" && matches!(&rest[..end], b"&" | b"&vim" | b"&vi") {
            *s = &rest[end..];
            for &entry @ (key, ..) in OPTIONS {
                if !key.starts_with("t_") && !["term", "ttymouse", "encoding"].contains(&key) {
                    self.set_default(entry)?;
                    self.settings.touched.push(key);
                }
            }
            self.tell_syntax();
            self.settings.version += 1;
            return Ok(());
        }
        let (entry, turn) = match (name.strip_prefix(b"no"), name.strip_prefix(b"inv")) {
            _ if lookup(name).is_some() => (lookup(name), Turn::On),
            (Some(name), _) if lookup(name).is_some() => (lookup(name), Turn::Off),
            (_, Some(name)) => (lookup(name), Turn::Over),
            _ => (None, Turn::On),
        };
        let Some(entry @ (key, _, kind)) = entry else {
            let name = &whole[..whole.len() - rest.len()];
            let is_flag = |values: &[&str]| matches!(values[0], "" | "no");
            let shown = match fixed_named(name) {
                Some((_, _, values)) => !is_flag(values),
                None => hidden(name).is_some_and(|kind| !matches!(kind, Flag(_))),
            };
            if shown && rest.first().is_none_or(blank) {
                return show_fixed(name, out);
            }
            let mut tail = rest;
            // The value can have blanks with a backslash.
            string(&mut tail);
            *s = tail;
            fixed(name, rest)?;
            if matches!(name, b"nocompatible" | b"nocp") {
                self.compatible = false;
                // Measured: it takes this to what it was before Debian's settings.
                self.set_flag("showcmd", false);
            }
            return Ok(());
        };
        if matches!((kind, turn), (Number(_) | Text(_), Turn::On)) && rest.first().is_none_or(blank)
        {
            return self.show_option(entry, false, out);
        }
        let before = self.before_option(key);
        self.change_one(entry, turn, rest, s)?;
        if key == "syntax" {
            self.syntax_set = true;
            self.tell_syntax();
        }
        if key == "diffopt" {
            self.tell_comparison();
        }
        let of_words = ["spelllang", "spellfile", "spelloptions", "spellcapcheck"];
        if key == "spell" || of_words.contains(&key) && self.flag("spell") {
            self.spelling_changed(key, out)?;
        }
        if let Some(before) = before {
            self.tell_option(key, self.settings.scope, before);
        }
        self.kind_set |= key == "filetype";
        if key == "keymap" {
            self.keymap_set = true;
            self.follow_keymap();
        }
        self.settings.touched.push(key);
        let origin = match self.sources.last() {
            Some(source) if matches!(&source.name[..], b"VIMINIT" | b"EXINIT") => {
                b"environment variable".to_vec()
            }
            Some(source) => [&source.name[..], format!(" line {}", source.row).as_bytes()].concat(),
            None if self.caller.is_some() => b"-c argument".to_vec(),
            None => Vec::new(),
        };
        // The settings of a user who has none come from no file.
        match origin.first().filter(|b| **b != b' ') {
            Some(_) => drop(self.settings.origins.insert(key, origin)),
            None => drop(self.settings.origins.remove(key)),
        }
        Ok(())
    }

    /// Give an option the value that comes after its name.
    fn change_one<'a>(
        &mut self,
        entry: Entry,
        turn: Turn,
        rest: &'a [u8],
        s: &mut &'a [u8],
    ) -> Result<()> {
        let (key, _, kind) = entry;
        if let Some(tail) = rest.strip_prefix(b"&") {
            *s = tail.strip_prefix(b"vim").unwrap_or(tail);
            return self.set_default(entry);
        }
        if let Some(tail) = rest.strip_prefix(b"<") {
            *s = tail;
            self.take_global(entry);
            return Ok(());
        }
        if let Flag(_) = kind {
            let on = match turn {
                Turn::On if rest.starts_with(b"!") => {
                    *s = &rest[1..];
                    !self.stored_flag(key)
                }
                Turn::On => true,
                Turn::Off => false,
                Turn::Over => !self.stored_flag(key),
            };
            if s.first().is_some_and(|b| !blank(b)) {
                return Err(INVALID);
            }
            if key == "previewwindow" && on {
                let window = self.preview_window(&mut std::io::sink())?;
                if window.is_some_and(|shape| shape.id != self.window_id) {
                    return Err(super::preview::TWICE);
                }
            }
            match key {
                "binary" => self.set_binary(on),
                "modifiable" if on && self.runs_in(self.number) => {
                    return Err(super::terminal::NOT_MODIFIABLE);
                }
                _ => self.set_flag(key, on),
            }
            return Ok(());
        }
        if !matches!(turn, Turn::On) {
            return Err(INVALID);
        }
        let (change, tail) = match rest {
            [b'=' | b':', tail @ ..] => (b'=', tail),
            [change @ (b'+' | b'-' | b'^'), b'=', tail @ ..] => (*change, tail),
            _ => return Err(INVALID),
        };
        *s = tail;
        if KEYS.contains(&key) && change == b'=' && !s.first().is_some_and(u8::is_ascii_digit) {
            let end = s.iter().take_while(|b| !blank(b)).count();
            let (name, tail) = s.split_at(end);
            *s = tail;
            self.store_number(key, key_of(name).ok_or(INVALID)?);
            return Ok(());
        }
        if let Number(_) = kind {
            let below = SIGNED.contains(&key) && s.first() == Some(&b'-');
            if below {
                *s = &s[1..];
            }
            if key == "iminsert" && s.starts_with(b"-") {
                self.set_for_new(key, 0);
                return Err(INVALID);
            }
            if !below && matches!(**s, [b'-', b'0'..=b'9', ..]) {
                return Err("Expected positive number");
            }
            let n = number(s)
                .map_err(|_| "Expected a number")?
                .ok_or("Expected a number")?;
            if s.first().is_some_and(|b| !blank(b)) {
                return Err("Expected a number");
            }
            let old = self.stored_number(key);
            if SIGNED.contains(&key) {
                let (old, n) = (old as isize, n.min(isize::MAX as usize) as isize);
                let n = if below { -n } else { n };
                let n = match change {
                    b'+' => old.saturating_add(n),
                    b'-' => old.saturating_sub(n),
                    b'^' => old.saturating_mul(n),
                    _ => n,
                };
                let n = n.clamp(-(MOST as isize), MOST as isize);
                let least = -isize::from(self.settings.scope == Scope::Local);
                if matches!(key, "scrolloff" | "sidescrolloff") && n < least {
                    return Err("Expected positive number");
                }
                if key == "softtabstop" && n > u16::MAX as isize {
                    return Err("Column size too large");
                }
                if key == "imsearch" && !(-1..=2).contains(&n) {
                    self.set_for_new(key, 0);
                    return Err(INVALID);
                }
                if key == "scrolljump" && n < -100 {
                    return Err("E49: Invalid scroll size");
                }
                self.store_number(key, n as usize);
                return Ok(());
            }
            let n = match change {
                b'+' => old.saturating_add(n),
                b'-' => old.saturating_sub(n),
                b'^' => old.saturating_mul(n),
                _ => n,
            };
            return self.set_number(key, n);
        }
        let new = string(s);
        // Measured: a new value for all is made from the one for all.
        let scope = self.settings.scope;
        if scope == Scope::Both {
            self.settings.scope = Scope::Global;
        }
        let kind = match key {
            _ if !LISTS.contains(&key) => Parts::One,
            "isfname" | "isident" | "iskeyword" | "isprint" => Parts::Characters,
            _ => Parts::Words,
        };
        let mut value = changed(self.value(key), &new, change, kind);
        let had = change != b'=' && self.has_boxed(key);
        self.settings.scope = scope;
        if let Some(kept) = without_lacking(key, &value) {
            if kept.is_empty() && !is_valid(key, b"") {
                // It stays what it was.
                return Ok(());
            }
            value = kept;
        }
        if LETTERS.contains(&key) && change != b'=' {
            // The last one of the same letters stays.
            let mut at = 0;
            let all = value.clone();
            value.retain(|b| {
                at += 1;
                !all[at..].contains(b)
            });
        }
        let end = value.iter().position(|b| *b == b'(').unwrap_or(value.len());
        let of_script = value.starts_with(b"s:")
            || value.starts_with(b"<SID>")
            || self.own_function(&value[..end]).is_some();
        if CODE.contains(&key) && of_script {
            // Vim's reference manual, formatexpr: that is the script that sets it.
            let whole = [&self.function_name(&value[..end])[..], &value[end..]].concat();
            match CALLS.contains(&key) {
                // Measured: the name of a function stays as it was typed.
                true => self.hold_as(key, &value, Value::Text(whole)),
                false => value = whole,
            }
        }
        let made = [&b"function("[..], b"funcref("];
        if CALLS.contains(&key) && made.iter().any(|start| value.starts_with(start)) {
            // One that is only there for the script is found now.
            if let Ok(callee) = self.whole_value(&value, &mut std::io::sink()) {
                self.hold_as(key, &value, callee);
            }
        }
        let missing = match key {
            "fileencodings" => encodings(&value).err(),
            "fileencoding" => Some(&value[..]).filter(|name| Encoding::from_name(name).is_none()),
            _ => None,
        };
        if let Some(name) = missing {
            return Err(self.blame(name, NO_ENCODING));
        }
        if key == "complete" {
            for part in super::sources::parts(&value) {
                let illegal = match &part[..] {
                    [b'k' | b's', ..] => None,
                    [b'.' | b'w' | b'b' | b'u' | b'U' | b'i' | b'd' | b']' | b't'] | [] => None,
                    [known, _, ..] if b".wbuUid]t".contains(known) => {
                        let known = char::from(*known);
                        Some(format!("E535: Illegal character after <{known}>"))
                    }
                    _ => {
                        let first = String::from_utf8_lossy(&part).chars().next();
                        let first = first.unwrap_or_default();
                        Some(format!("E539: Illegal character <{first}>"))
                    }
                };
                if let Some(what) = illegal {
                    self.detail = [what.as_bytes(), b": cpt=", &value].concat();
                    return Err(crate::functions::WHOLE);
                }
            }
        }
        if key == "langmap" {
            if let Err(what) = super::keymap::letters(&value) {
                self.detail = [&what[..], b": langmap=", &value].concat();
                return Err(crate::functions::WHOLE);
            }
        }
        if matches!(key, "statusline" | "rulerformat" | "tabline") {
            Self::check_format(&value)?;
        }
        let letters: &[u8] = match key {
            "shortmess" => b"rmfixlnwaWtToOsAIcCqFSu",
            "whichwrap" => b"bshl<>~[],",
            "mouse" => b"anvichr",
            "formatoptions" => b"tcro/q2vlmMBn1]jpaw,b",
            _ => b"",
        };
        if let Some(&letter) = value
            .iter()
            .find(|b| !letters.is_empty() && !letters.contains(b))
        {
            return Err(self.blame_letter(letter));
        }
        if key == "formatoptions" {
            value.retain(|b| FORMATS.contains(b));
        }
        if key == "comments" {
            if let Err((error, letter)) = super::comments::Comments::parse(&value) {
                self.letter = letter;
                return Err(error);
            }
        }
        if matches!(key, "vartabstop" | "varsofttabstop") {
            self.check_stops(&value)?;
        }
        if key == "virtualedit" {
            let known: [&[u8]; 5] = [b"", b"block", b"onemore", b"none", b"NONE"];
            if value
                .split(|&b| b == b',')
                .any(|part| !known.contains(&part))
            {
                return Err(INVALID);
            }
        }
        if key == "viminfo" {
            super::session::check(&value).map_err(|(error, letter)| {
                self.letter = Some(letter).filter(|_| error == super::status::ILLEGAL);
                error
            })?;
        }
        // A session that Vim wrote has the folder of its own files here, which are for Vim. Vim's
        // reference manual, SessionLoad-variable.
        if matches!(key, "runtimepath" | "packpath")
            && self
                .scope_of(b'g', 0)
                .items
                .borrow()
                .contains_key(&b"SessionLoad"[..])
        {
            let parts = value.split(|&b| b == b',').filter(|part| {
                let last = part.rsplit(|&b| b == b'/').next().unwrap_or_default();
                let digits = last.strip_prefix(b"vim").unwrap_or_default();
                digits.is_empty() || !digits.iter().all(u8::is_ascii_digit)
            });
            value = parts.collect::<Vec<_>>().join(&b',');
        }
        // Vim's reference manual, global-local: empty, a value for one place gives way to the one
        // for all.
        let gives_way = value.is_empty() && self.settings.scope == Scope::Local && is_both(key);
        if !gives_way && !is_valid(key, &value) {
            // What vi sends to a terminal stays the same.
            let sent = ["t_8b", "t_8f", "t_ut", "t_vb"].contains(&key);
            return if sent { Ok(()) } else { Err(INVALID) };
        }
        if matches!(key, "paragraphs" | "sections") && !value.units().count().is_multiple_of(2) {
            return Err("Expected character pairs");
        }
        if key == "keymap" && !value.is_empty() && self.settings.scope != Scope::Global {
            self.keymap_file(&value)?;
        }
        let boxed = self.boxes(key, &value, had)?;
        self.set_held(key, Held { text: value, boxed });
        Ok(())
    }
    /// Vim's reference manual, vartabstop: numbers with commas between them.
    pub(crate) fn check_stops(&mut self, value: &[u8]) -> Result<()> {
        if matches!(value, b"" | b"0") {
            return Ok(());
        }
        if value.iter().any(|b| !b.is_ascii_digit() && *b != b',') || value.starts_with(b",") {
            return Err(INVALID);
        }
        let parts: Vec<&[u8]> = value.split(|&b| b == b',').collect();
        for (i, part) in parts.iter().enumerate() {
            let number = std::str::from_utf8(part).ok().and_then(|n| n.parse().ok());
            match number.unwrap_or(usize::MAX) {
                _ if part.is_empty() && i + 1 < parts.len() => return Err(INVALID),
                // The value ends with a comma.
                _ if part.is_empty() => {
                    self.detail = [b"E475: Invalid argument: ", parts[i - 1], b","].concat();
                    return Err(super::functions::WHOLE);
                }
                0 => {
                    self.detail = b"E487: Argument must be positive".to_vec();
                    return Err(super::functions::WHOLE);
                }
                1..=9999 => (),
                _ => {
                    self.detail = [b"E475: Invalid argument: ", *part].concat();
                    return Err(super::functions::WHOLE);
                }
            }
        }
        Ok(())
    }

    /// Whether a text that a script has is one that the sandbox gave to an option. A script can
    /// keep the value of an option and give it back, and a text of its own has no mark.
    pub(crate) fn is_code_of_sandbox(&self, name: &[u8], value: &Value) -> bool {
        match (lookup(name), value) {
            (Some((key, ..)), Value::Text(code)) => {
                let mut known = self.boxed_options.iter();
                known.any(|(name, known)| *name == key && known == code)
            }
            _ => false,
        }
    }
    /// Whether the code that an option gets needs the mark of the sandbox: it comes from there,
    /// or it has a part that was there before and had the mark.
    fn boxes(&mut self, key: &'static str, code: &[u8], had: bool) -> Result<bool> {
        if !CODE.contains(&key) || self.sandboxes == 0 && !had {
            return Ok(false);
        }
        if self.boxed_options.len() >= MOST_BOXED {
            return Err(super::locks::SANDBOX);
        }
        self.boxed_options.insert((key, code.to_vec()));
        Ok(true)
    }

    /// The value of an option in a script, with the letter of a scope before its name: for
    /// `g:` that of all windows and of files that are new.
    /// An option as :set takes it, such as `tabstop=8` and `nonumber`.
    pub(crate) fn shown_setting(&self, name: &str) -> Option<Vec<u8>> {
        let (key, _, kind) = lookup(name.as_bytes())?;
        Some(match kind {
            Flag(_) if self.flag(key) => key.into(),
            Flag(_) => [b"no", key.as_bytes()].concat(),
            Number(_) => match self.option_for(key.as_bytes())? {
                Value::Number(n) => format!("{key}={n}").into(),
                _ => return None,
            },
            Text(_) => {
                let mut line = [key.as_bytes(), b"="].concat();
                for b in self.value(key) {
                    if b" \t\\|\"\n".contains(b) {
                        line.push(b'\\');
                    }
                    line.push(*b);
                }
                line
            }
        })
    }
    /// The options whose value for all is not the one from the start. Vim's reference manual,
    /// save-settings: some belong to the terminal or to a file.
    pub(crate) fn changed_options(&self) -> Vec<(&'static str, Value)> {
        let all = OPTIONS.iter().filter(|(key, ..)| !UNSAVED.contains(key));
        let changed = all.filter(|(key, ..)| !key.starts_with("t_"));
        let changed = changed.filter_map(|&(key, _, kind)| {
            let value = self.option_in(b"g:", key.as_bytes())?;
            let usual = match kind {
                Flag(on) => on.into(),
                Number(n) => Value::Number(self.default_number(key, n) as isize as i64),
                Text(text) => self.text_value(key, self.default_text(key, text)),
            };
            let differs = match (&value, &usual) {
                (Value::Number(one), Value::Number(other)) => one != other,
                (Value::Text(one), Value::Text(other)) => one != other,
                _ => true,
            };
            differs.then_some((key, value))
        });
        changed.collect()
    }
    /// The options of this window and of its text, with None where the value for all counts.
    pub(crate) fn options_here(&self) -> Vec<(&'static str, Option<Value>)> {
        let ours = |key: &str| (LOCAL.contains(&key) || is_both(key)) && !UNSAVED.contains(&key);
        let of_type = |key: &str| ["filetype", "syntax"].contains(&key);
        let mut keys: Vec<_> = OPTIONS.iter().map(|(key, ..)| *key).collect();
        keys.retain(|key| ours(key));
        // Those of the type set others.
        keys.sort_by_key(|key| (!of_type(key), *key == "modifiable"));
        let value = |key: &'static str| match is_both(key) && !self.has_own(key) {
            true => (key, None),
            false => (key, self.option_in(b"l:", key.as_bytes())),
        };
        keys.into_iter().map(value).collect()
    }
    pub(crate) fn option_in(&self, scope: &[u8], name: &[u8]) -> Option<Value> {
        let known = lookup(name);
        if let Some((key, _, kind)) = known.filter(|(key, ..)| is_both(key)) {
            let (own, settings) = (self.has_own(key), &self.settings);
            return match (scope, kind) {
                (b"l:", Flag(_) | Number(_)) if !own => Some(Value::Number(-1)),
                (b"l:", Text(_)) if !own => Some(Value::Text(Vec::new())),
                (b"g:", Flag(usual)) => {
                    let on = settings.flags.get(key).copied().unwrap_or(usual);
                    Some(on.into())
                }
                (b"g:", Number(usual)) => {
                    let n = settings.numbers.get(key).copied().unwrap_or(usual);
                    Some(Value::Number(n as isize as i64))
                }
                (b"g:", Text(usual)) => {
                    let text = settings.strings.get(key).map_or(usual, |held| &held.text);
                    Some(self.text_value(key, text))
                }
                _ => self.option_for(name),
            };
        }
        let Some((name, _, kind)) = known.filter(|_| scope == b"g:") else {
            return self.option_for(name);
        };
        let (fresh, own) = (&self.settings.fresh, self.local());
        Some(match kind {
            Flag(usual) if own.flags.contains_key(name) => {
                fresh.flags.get(name).copied().unwrap_or(usual).into()
            }
            Number(usual) if own.numbers.contains_key(name) => {
                let n = fresh.numbers.get(name).copied().unwrap_or(usual);
                Value::Number(n as i64)
            }
            Text(usual) if own.strings.contains_key(name) => {
                let text = fresh.strings.get(name).map_or(usual, |held| &held.text);
                Value::Text(text.to_vec())
            }
            _ => return self.option_for(name.as_bytes()),
        })
    }
    /// The value of an option in a script, or None if there is none of this name.
    pub(crate) fn option_for(&self, name: &[u8]) -> Option<Value> {
        if let Some((name, _, kind)) = lookup(name) {
            return Some(match kind {
                Flag(_) => self.flag(name).into(),
                Number(_) if SIGNED.contains(&name) => Value::Number(self.signed(name) as i64),
                Number(_) => Value::Number(self.num(name) as i64),
                Text(_) => self.text_value(name, self.value(name)),
            });
        }
        let (_, _, values) = fixed_named(name)?;
        Some(match values[0] {
            "no" => Value::Number(0),
            "" => Value::Number(1),
            value => {
                let text = &value[1..];
                let number = text.parse().ok().map(Value::Number);
                number.unwrap_or_else(|| Value::Text(text.as_bytes().to_vec()))
            }
        })
    }
    /// The value that a script reads from an option, also from one that is not here: that of a
    /// hidden one of Vim.
    pub(crate) fn read_option(&self, scope: &[u8], name: &[u8]) -> Option<Value> {
        self.option_in(scope, name).or_else(|| {
            Some(match (name, hidden(name)?) {
                (b"lines", _) => Value::Number(self.window_limit() as i64 + 1),
                (b"columns" | b"co", _) => Value::Number(self.screen_columns() as i64),
                (_, Text(value)) => Value::Text(value.to_vec()),
                _ => Value::Number(0),
            })
        })
    }
    /// The text of an option as a script gets it.
    fn text_value(&self, name: &str, text: &[u8]) -> Value {
        if !OF_FILES.contains(&name) {
            return Value::Text(text.to_vec());
        }
        let blank = |b: &u8| matches!(b, b',' | b' ');
        Value::Text(text.split_inclusive(blank).flat_map(expanded).collect())
    }
    /// How many colors the terminal has.
    pub(crate) fn colors(&self) -> i64 {
        let count = std::str::from_utf8(self.value("t_Co")).ok();
        count.and_then(|count| count.parse().ok()).unwrap_or(0)
    }
    /// How the terminal reports the mouse, by its name. Measured: one with the name of screen
    /// tells only of clicks.
    fn own_mouse(&self) -> &'static [u8] {
        let term = self.value("term");
        let has = |part: &str| term.windows(part.len()).any(|word| word == part.as_bytes());
        let known = [
            "xterm",
            "tmux",
            "rxvt",
            "kitty",
            "alacritty",
            "foot",
            "ghostty",
            "wezterm",
            "konsole",
            "iterm",
            "mintty",
        ];
        match () {
            () if has("screen") => b"xterm",
            () if known.iter().any(|name| has(name)) || term.starts_with(b"st-") => b"sgr",
            () => b"",
        }
    }
    /// And how many of them it has by its name.
    fn own_colors(&self) -> &'static [u8] {
        let term = self.value("term");
        let has = |part: &[u8]| term.windows(part.len()).any(|word| word == part);
        match () {
            () if term.is_empty() || term == b"dumb" || term.starts_with(b"vt") => b"0",
            () if has(b"256color") || has(b"direct") => b"256",
            () => b"8",
        }
    }
    /// Give an option a value of a script, as :let does. The name can have the letter of a
    /// scope.
    pub(crate) fn set_value(&mut self, name: &[u8], value: &Value) -> Result<()> {
        self.may(Changes::Options)?;
        let (scope, name) = match name {
            [b'g', b':', name @ ..] => (Scope::Global, name),
            [b'l', b':', name @ ..] => (Scope::Local, name),
            _ => (Scope::Both, name),
        };
        let flag = match (lookup(name), fixed_named(name)) {
            (Some((_, _, kind)), _) => matches!(kind, Flag(_)),
            (_, Some((_, _, values))) => matches!(values[0], "" | "no"),
            _ => matches!(hidden(name), Some(Flag(_))),
        };
        let call = lookup(name).filter(|(name, ..)| CALLS.contains(name));
        let kept = match (call, value) {
            (Some((key, ..)), Value::Function(_)) => Some(Value::Text(self.hold_call(key, value)?)),
            _ => None,
        };
        let line = match kept.as_ref().unwrap_or(value) {
            value if flag => {
                let on = value.number()? != 0;
                [if on { &b""[..] } else { b"no" }, name].concat()
            }
            value => {
                let mut line = [name, b"="].concat();
                for b in value.text()? {
                    if matches!(b, b' ' | b'\t' | b'\\') {
                        line.push(b'\\');
                    }
                    line.push(b);
                }
                line
            }
        };
        // Code that came from the sandbox stays there, also when a script puts it back.
        let boxed = self.is_code_of_sandbox(name, value);
        self.run_stored(boxed, |editor| {
            editor.set_options(scope, &line, &mut std::io::sink())
        })
    }

    pub(crate) fn set_number(&mut self, key: &'static str, n: usize) -> Result<()> {
        let n = n.min(MOST);
        let sizes = [
            "cmdheight",
            "cmdwinheight",
            "winheight",
            "winwidth",
            "scroll",
        ];
        if n == 0
            && (sizes.contains(&key) || matches!(key, "tabstop" | "numberwidth" | "termwinscroll"))
        {
            return Err("Expected positive number");
        }
        // Local resource limit for indentation and display expansion.
        if matches!(key, "shiftwidth" | "tabstop" | "softtabstop") && n > u16::MAX as usize {
            return Err("Column size too large");
        }
        if key == "foldcolumn" && n > 12
            || key == "numberwidth" && n > 20
            || key == "history" && n > 10_000
        {
            return Err(INVALID);
        }
        if matches!(key, "iminsert" | "imsearch") && n > 2 {
            // Measured: it is 0 then.
            self.set_for_new(key, 0);
            return Err(INVALID);
        }
        if key == "window" {
            let limit = self.window_limit();
            self.options.window = Some(if n == 0 { limit } else { n.min(limit) });
        } else {
            self.store_number(key, n);
        }
        Ok(())
    }

    /// The value for all takes the place of the one of this file or this window: Vim's reference
    /// manual, set-inherit.
    fn take_global(&mut self, (key, _, kind): Entry) {
        let before = std::mem::replace(&mut self.settings.scope, Scope::Global);
        let (flag, number) = (self.stored_flag(key), self.stored_number(key));
        let held = self.text_held(key);
        self.settings.scope = before;
        let own = &mut self.settings.own;
        if is_both(key) {
            self.settings.version += 1;
            let local = before == Scope::Local;
            match kind {
                // Measured: here :setlocal has none of its own then, and :set a copy.
                Flag(_) if local => drop(own.flags.remove(key)),
                Flag(_) => drop(own.flags.insert(key, flag)),
                Number(_) if local => drop(own.numbers.remove(key)),
                Number(_) => drop(own.numbers.insert(key, number)),
                // And here it is the other way around.
                Text(_) if local && !held.text.is_empty() => drop(own.strings.insert(key, held)),
                Text(_) => drop(own.strings.remove(key)),
            }
        } else if LOCAL.contains(&key) {
            let fresh = &self.settings.fresh;
            match kind {
                Flag(usual) => {
                    let on = fresh.flag(key).unwrap_or(usual);
                    self.set_flag(key, on);
                }
                Number(usual) => {
                    let n = fresh.numbers.get(key).copied().unwrap_or(usual);
                    self.store_number(key, n);
                }
                Text(usual) => {
                    let held = fresh.strings.get(key).cloned();
                    self.set_held(key, held.unwrap_or_else(|| Held::plain(usual)));
                }
            }
        }
    }

    /// :set all&: each option gets the value it has without any setting, but for those of the
    /// terminal and of the text's encryption, as Vim's reference manual says.
    fn set_all_back(&mut self) -> Result<()> {
        for &entry in OPTIONS {
            let key = entry.0;
            if matches!(key, "cryptmethod" | "term" | "ttymouse") {
                continue;
            }
            self.set_default(entry)?;
            self.settings.touched.push(key);
            self.settings.origins.remove(key);
        }
        self.tell_syntax();
        Ok(())
    }
    fn set_default(&mut self, (key, _, kind): Entry) -> Result<()> {
        match kind {
            Flag(on) if key == "binary" => self.set_binary(on),
            Flag(on) => self.set_flag(key, on),
            Number(n) if key == "undolevels" => self.store_number(key, n),
            Number(_) if key == "history" => self.store_number(key, 200),
            Number(n) if is_both(key) => self.store_number(key, n),
            Number(_) => {
                self.settings.numbers_mut().remove(key);
            }
            Text(value) if matches!(key, "fileformat" | "fileencoding") => {
                self.set_text(key, value.to_vec());
            }
            Text(value) => {
                self.set_text(key, value.to_vec());
                if self.is_for_all(key) {
                    self.settings.strings_mut().remove(key);
                }
            }
        }
        Ok(())
    }
}

/// The largest number of an option, so that two of them can be added wherever they are used.
const MOST: usize = 1 << 40;
/// Options whose value is letters, each of them for something.
const LETTERS: &[&str] = &["concealcursor", "formatoptions", "mouse", "shortmess"];
/// The letters of formatoptions that do something here.
const FORMATS: &[u8] = b"tcro/q2vlMBn1jpw,";

/// The parts of a list, where a comma after a backslash is one of a part.
pub(crate) fn items(value: &[u8]) -> Vec<Vec<u8>> {
    let mut all = vec![Vec::new()];
    let mut rest = value;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        match (b, all.last_mut()) {
            (b'\\', Some(last)) if tail.first() == Some(&b',') => {
                last.push(b',');
                rest = &tail[1..];
            }
            (b',', _) => all.push(Vec::new()),
            (_, Some(last)) => last.push(b),
            _ => {}
        }
    }
    all
}

/// What the value of an option is made of.
#[derive(Clone, Copy, PartialEq)]
enum Parts {
    /// One text.
    One,
    /// Parts with commas between them.
    Words,
    /// Characters, one of which can be a comma.
    Characters,
}

/// Options whose value has parts between commas.
const LISTS: &[&str] = &[
    "casemap",
    "cdpath",
    "completeitemalign",
    "completepopup",
    "dictionary",
    "diffopt",
    "errorformat",
    "eventignore",
    "eventignorewin",
    "grepformat",
    "guicursor",
    "indentkeys",
    "isfname",
    "isident",
    "isprint",
    "jumpoptions",
    "keymodel",
    "langmap",
    "lispoptions",
    "lispwords",
    "messagesopt",
    "previewpopup",
    "printoptions",
    "selectmode",
    "sessionoptions",
    "spellfile",
    "spelllang",
    "spelloptions",
    "spellsuggest",
    "thesaurus",
    "varsofttabstop",
    "vartabstop",
    "viewoptions",
    "backupcopy",
    "backupdir",
    "backupskip",
    "belloff",
    "cinkeys",
    "cinoptions",
    "cinscopedecls",
    "cinwords",
    "comments",
    "complete",
    "completeopt",
    "cursorlineopt",
    "directory",
    "display",
    "fileencodings",
    "fileformats",
    "fillchars",
    "foldclose",
    "foldopen",
    "iskeyword",
    "listchars",
    "matchpairs",
    "nrformats",
    "packpath",
    "path",
    "runtimepath",
    "scrollopt",
    "suffixes",
    "suffixesadd",
    "tags",
    "undodir",
    "viminfo",
    "whichwrap",
    "wildignore",
    "wildmode",
];

/// A text option's value after "+=", "-=", "^=", or "=" and some text.
fn changed(old: &[u8], new: &[u8], change: u8, kind: Parts) -> Vec<u8> {
    if change == b'=' {
        return new.to_vec();
    }
    let parts = |text: &[u8]| -> Vec<Vec<u8>> {
        let mut all: Vec<Vec<u8>> = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            // A comma can be one of the characters itself.
            let own = match rest {
                [b'^', b',', ..] if kind == Parts::Characters => 2,
                [b','] | [b',', b',', ..] if kind == Parts::Characters => 1,
                _ => 0,
            };
            let end = rest[own..].iter().position(|&b| b == b',');
            let (part, tail) = rest.split_at(end.map_or(rest.len(), |end| own + end));
            if !part.is_empty() {
                all.push(part.to_vec());
            }
            rest = tail.get(1..).unwrap_or_default();
        }
        all
    };
    if kind != Parts::One {
        let mut all = parts(old);
        all.retain(|part| !parts(new).contains(part));
        match change {
            b'+' => all.extend(parts(new)),
            b'^' => all.splice(0..0, parts(new)).for_each(drop),
            _ => {}
        }
        return all.join(&b',');
    }
    match change {
        b'+' => [old, new].concat(),
        b'^' => [new, old].concat(),
        _ => match old.windows(new.len().max(1)).position(|part| part == new) {
            Some(at) => [&old[..at], &old[at + new.len()..]].concat(),
            None => old.to_vec(),
        },
    }
}

/// Whether an option can have a value. A part that has no meaning here is refused.
/// The value of an option without the parts that Vim knows and that are not here, if it has any.
fn without_lacking(key: &str, value: &[u8]) -> Option<Vec<u8>> {
    let starts = |part: &[u8], all: &[&str]| all.iter().any(|a| part.starts_with(a.as_bytes()));
    let among = |part: &[u8], all: &[&str]| all.iter().any(|a| part == a.as_bytes());
    let lacking = |part: &[u8]| match key {
        // Columns without text.
        "virtualedit" => among(part, &["insert", "all"]),
        "completeopt" => among(part, &["fuzzy", "nosort", "preinsert"]),
        "display" => part == b"uhex",
        "breakindentopt" => part.starts_with(b"list:"),
        // One row of a line that has many.
        "cursorlineopt" => part == b"screenline",
        "fillchars" => starts(part, &["stl:", "stlnc:"]),
        // Folders above one, as in tags.
        "path" => part.contains(&b';'),
        // Either every bell is off, or none is.
        "belloff" => among(
            part,
            &[
                "backspace",
                "cursor",
                "complete",
                "copy",
                "ctrlg",
                "error",
                "esc",
                "ex",
                "hangul",
                "insertmode",
                "lang",
                "mess",
                "showmatch",
                "operator",
                "register",
                "shell",
                "spell",
                "term",
                "wildmode",
            ],
        ),
        // The order of the last use of each file.
        "wildmode" => part == b"lastused",
        _ => false,
    };
    let kept = |part: &[u8]| {
        let mut words: Vec<_> = part.split(|&b| b == b':' && key == "wildmode").collect();
        words.retain(|word| !lacking(word));
        (!words.is_empty()).then(|| words.join(&b':'))
    };
    let parts = value.split(|&b| b == b',');
    let new = parts.filter_map(kept).collect::<Vec<_>>().join(&b',');
    (new != value).then_some(new)
}

/// Whether this is a size of a terminal: rows, x or *, and columns. Measured.
fn is_size(value: &[u8]) -> bool {
    let rows = value.iter().take_while(|b| b.is_ascii_digit()).count();
    let (rows, rest) = value.split_at(rows);
    let cols = matches!(rest, [b'x' | b'*', cols @ ..] if cols.iter().all(u8::is_ascii_digit));
    value.is_empty() || !rows.is_empty() && cols
}
fn is_valid(key: &str, value: &[u8]) -> bool {
    let among = |known: &[&str]| {
        let mut parts = value.split(|&b| b == b',');
        parts.all(|part| part.is_empty() || known.iter().any(|name| name.as_bytes() == part))
    };
    match key {
        "fileformat" => Format::from_name(value).is_some(),
        "fileformats" => formats(value).is_some(),
        "bufhidden" => [&b""[..], b"hide", b"unload", b"delete", b"wipe"].contains(&value),
        "buftype" => {
            let own: [&[u8]; 4] = [b"", b"acwrite", b"help", b"quickfix"];
            super::buffers::is_passing(value) || value == b"prompt" || own.contains(&value)
        }
        // A name, which commands of events and other scripts put into a command.
        "filetype" | "syntax" => value
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(b)),
        "termwinsize" => is_size(value),
        "lispoptions" => [&b""[..], b"expr:0", b"expr:1"].contains(&value),
        "keymap" => super::keymap::is_name(value),
        "wincolor" => value
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(b)),
        "spelllang" => items(value).iter().all(|part| {
            let fits = |b: &u8| b.is_ascii_alphanumeric() || b"-_.@".contains(b);
            part.iter().all(fits)
        }),
        "spellfile" => value.is_empty() || items(value).iter().all(|part| part.ends_with(b".add")),
        "spelloptions" => matches!(value, b"" | b"camel"),
        "spellcapcheck" => value.is_empty() || super::spell::is_end(value),
        "spellsuggest" => super::spell::is_method(value),
        "selection" => [&b"inclusive"[..], b"exclusive", b"old"].contains(&value),
        "mousemodel" => [&b"extend"[..], b"popup", b"popup_setpos"].contains(&value),
        // The others are of terminals that are long gone.
        "ttymouse" => [&b""[..], b"xterm", b"xterm2", b"sgr", b"urxvt"].contains(&value),
        "nrformats" => value.split(|&b| b == b',').all(|part| {
            [
                &b""[..],
                b"alpha",
                b"bin",
                b"blank",
                b"hex",
                b"octal",
                b"unsigned",
            ]
            .contains(&part)
        }),
        // One row of a line that has many is not here.
        "cursorlineopt" => {
            !value.is_empty()
                && value
                    .split(|&b| b == b',')
                    .all(|part| [&b"both"[..], b"line", b"number"].contains(&part))
        }
        "scrollopt" => value
            .split(|&b| b == b',')
            .all(|part| [&b""[..], b"hor", b"jump", b"ver"].contains(&part)),
        "cinoptions" => lengths(value).is_some(),
        // Folders above one, as in tags, are not here.
        "path" => !value.contains(&b';'),
        "matchpairs" => pairs(value).is_some(),
        "isfname" | "iskeyword" => super::classes::words(value).is_some(),
        "keymodel" => among(&["startsel", "stopsel"]),
        "selectmode" => among(&["cmd", "key", "mouse"]),
        "sessionoptions" | "viewoptions" => among(&[
            "blank",
            "buffers",
            "curdir",
            "cursor",
            "folds",
            "globals",
            "help",
            "localoptions",
            "options",
            "resize",
            "sesdir",
            "skiprtp",
            "slash",
            "tabpages",
            "terminal",
            "unix",
            "winpos",
            "winsize",
        ]),
        "fillchars" => FillChars::parse(value).is_some(),
        "foldmethod" => [
            &b"manual"[..],
            b"indent",
            b"expr",
            b"marker",
            b"syntax",
            b"diff",
        ]
        .contains(&value),
        "diffopt" => super::compare::How::parse(value).is_some(),
        "foldmarker" => super::folds::markers(value).is_some(),
        "foldclose" => value.is_empty() || value == b"all",
        "foldopen" => value.split(|&b| b == b',').all(|part| {
            let known: [&[u8]; 12] = [
                b"",
                b"all",
                b"block",
                b"hor",
                b"insert",
                b"jump",
                b"mark",
                b"percent",
                b"quickfix",
                b"search",
                b"tag",
                b"undo",
            ];
            known.contains(&part)
        }),
        "commentstring" => value.is_empty() || value.windows(2).any(|part| part == b"%s"),
        "signcolumn" => [&b"auto"[..], b"no", b"number", b"yes"].contains(&value),
        "t_vb" => value.is_empty(),
        "t_Co" => !value.is_empty() && value.iter().all(u8::is_ascii_digit),
        // What vi sends, and all that is painted here has its own background.
        "t_8b" => value == b"\x1b[48;2;%lu;%lu;%lum",
        "t_8f" => value == b"\x1b[38;2;%lu;%lu;%lum",
        "t_ut" => [&b""[..], b"y"].contains(&value),
        "breakindentopt" => value.split(|&b| b == b',').all(|part| {
            let number = |start: &[u8]| {
                let number = part.strip_prefix(start)?;
                let digits = number.strip_prefix(b"-").filter(|_| start == b"shift:");
                Some(digits.unwrap_or(number))
            };
            let number = number(b"shift:")
                .or_else(|| number(b"min:"))
                .or_else(|| number(b"column:"));
            matches!(part, b"" | b"sbr")
                || number
                    .is_some_and(|n| (1..5).contains(&n.len()) && n.iter().all(u8::is_ascii_digit))
        }),
        "tagcase" => {
            let known: [&[u8]; 5] = [b"followic", b"followscs", b"ignore", b"match", b"smart"];
            known.contains(&value)
        }
        "switchbuf" => value.split(|&b| b == b',').all(|part| {
            let known: [&[u8]; 7] = [
                b"", b"useopen", b"usetab", b"split", b"vsplit", b"newtab", b"uselast",
            ];
            known.contains(&part)
        }),
        // One of these three has to be there, and only one.
        "backupcopy" => {
            let has = |word: &str| {
                value
                    .split(|&b| b == b',')
                    .any(|part| part == word.as_bytes())
            };
            let known = ["", "yes", "no", "auto", "breaksymlink", "breakhardlink"];
            let whole = ["yes", "no", "auto"].iter().filter(|word| has(word));
            let mut parts = value.split(|&b| b == b',');
            whole.count() == 1 && parts.all(|part| known.iter().any(|word| word.as_bytes() == part))
        }
        "backupext" => !value.is_empty() && !value.contains(&b'/'),
        // Either every bell is off, or none is.
        "belloff" => value.is_empty() || value == b"all",
        "dictionary" | "thesaurus" => !value.iter().any(|b| b"*?[|;&<>\r\n".contains(b)),
        "completepopup" | "previewpopup" => super::infos::Frame::parse(value).is_some(),
        "completeopt" => value.split(|&b| b == b',').all(|part| {
            let known: [&[u8]; 9] = [
                b"",
                b"menu",
                b"menuone",
                b"longest",
                b"noinsert",
                b"noselect",
                b"popup",
                b"popuphidden",
                b"preview",
            ];
            known.contains(&part)
        }),
        "background" => [&b"dark"[..], b"light"].contains(&value),
        "eventignore" | "eventignorewin" => {
            super::events::can_ignore(value, key == "eventignorewin")
        }
        "colorcolumn" => value.is_empty() || super::colors::columns(value, 0).is_some(),
        "listchars" => ListChars::parse(value).is_some(),
        "display" => value
            .split(|&b| b == b',')
            .all(|part| [&b""[..], b"lastline", b"truncate"].contains(&part)),
        // The order of the last use of each file is not here, nor are names in braces.
        "wildmode" => {
            let known = [&b""[..], b"full", b"longest", b"list", b"noselect"];
            let mut parts = value.split(|&b| b == b',');
            parts.clone().count() <= 4
                && parts.all(|part| part.split(|&b| b == b':').all(|word| known.contains(&word)))
        }
        "wildignore" | "backupskip" => !value.contains(&b'{'),
        "showbreak" => value
            .units()
            .all(|unit| unit.scalar().is_some_and(|c| super::width_of(c) == 1)),
        _ => true,
    }
}

/// The characters that pair, as matchpairs has them. None if a part is not two characters
/// with a colon between them.
pub fn pairs(value: &[u8]) -> Option<Vec<(&[u8], &[u8])>> {
    let parts = value.split(|&b| b == b',').filter(|part| !part.is_empty());
    let pair = |part| {
        let mut units = <[u8]>::unit_indices(part);
        let open = units.next()?.1.width();
        let close = open + units.next().filter(|(at, _)| part[*at] == b':')?.1.width();
        (units.next().is_some() && units.next().is_none()).then(|| (&part[..open], &part[close..]))
    };
    parts.map(pair).collect()
}

/// The lengths in cinoptions: a letter, ten times the number, and whether that counts
/// shiftwidths. Vim's reference manual, cinoptions-values. None where a part has another
/// letter, or one whose meaning is not here.
pub fn lengths(value: &[u8]) -> Option<Vec<(u8, isize, bool)>> {
    let read = |part: &[u8]| {
        let (&key, rest) = part.split_first()?;
        if !b">enf{}^L:=lbghpt+cC/(uUwWkmMj)".contains(&key) {
            return None;
        }
        let (sign, rest) = match rest {
            [b'-', rest @ ..] => (-1, rest),
            _ => (1, rest),
        };
        let digits = rest.strip_suffix(b"s");
        let number = std::str::from_utf8(digits.unwrap_or(rest)).ok()?;
        if number.is_empty() {
            let one = if digits.is_some() { 10 } else { 0 };
            return Some((key, sign * one, digits.is_some()));
        }
        let (whole, part) = number.split_once('.').unwrap_or((number, "0"));
        let digit = |text: &str| match text {
            "" => Some(0),
            _ if !text.bytes().all(|b| b.is_ascii_digit()) => None,
            _ => text.parse::<i16>().ok().map(isize::from),
        };
        let tenths = digit(whole)? * 10 + digit(part.get(..1).unwrap_or(""))?;
        Some((key, sign * tenths, digits.is_some()))
    };
    let parts = value.split(|&b| b == b',').filter(|part| !part.is_empty());
    parts.map(read).collect()
}

/// The characters that show what list shows: Vim's reference manual, options.txt.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct ListChars {
    pub eol: Option<char>,
    /// The first cell of a tab, those between, and its last.
    pub tab: Option<(char, char, Option<char>)>,
    pub space: Option<char>,
    pub lead: Option<char>,
    pub trail: Option<char>,
    pub nbsp: Option<char>,
    pub extends: Option<char>,
    pub precedes: Option<char>,
    /// What stands for concealed text that has no character of its own.
    pub conceal: Option<char>,
}

impl ListChars {
    pub fn parse(value: &[u8]) -> Option<Self> {
        let mut all = Self::default();
        let mut rest = std::str::from_utf8(value).ok()?;
        while !rest.is_empty() {
            let (name, tail) = rest.split_once(':')?;
            // A comma can be one of the characters itself.
            let mut chars = tail.chars();
            let first = chars.next().filter(|&c| super::width_of(c) == 1)?;
            let place = match name {
                "eol" => &mut all.eol,
                "space" => &mut all.space,
                "lead" => &mut all.lead,
                "trail" => &mut all.trail,
                "nbsp" => &mut all.nbsp,
                "extends" => &mut all.extends,
                "precedes" => &mut all.precedes,
                "conceal" => &mut all.conceal,
                "tab" => {
                    let second = chars.next().filter(|&c| super::width_of(c) == 1)?;
                    let mut third = None;
                    if !chars.as_str().is_empty() && !chars.as_str().starts_with(',') {
                        third = chars.next();
                    }
                    all.tab = Some((first, second, third));
                    rest = after_comma(chars.as_str())?;
                    continue;
                }
                _ => return None,
            };
            *place = Some(first);
            rest = after_comma(chars.as_str())?;
        }
        Some(all)
    }
}

/// The characters that fill what has no text: Vim's reference manual, fillchars.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FillChars {
    /// Between two windows side by side.
    pub vert: char,
    /// The rows after the end of the text.
    pub eob: char,
    /// The rows of a last line that does not fit.
    pub lastline: char,
    /// What is after the text of a closed fold, and the fold column: the start of an open one,
    /// a closed one, and the other lines of an open one.
    pub fold: char,
    pub foldopen: char,
    pub foldclose: char,
    pub foldsep: char,
    /// The rows for lines that only another text has.
    pub diff: char,
}

impl Default for FillChars {
    fn default() -> Self {
        Self {
            vert: '|',
            eob: '~',
            lastline: '@',
            fold: '-',
            foldopen: '-',
            foldclose: '+',
            foldsep: '|',
            diff: '-',
        }
    }
}

impl FillChars {
    pub fn parse(value: &[u8]) -> Option<Self> {
        let mut all = Self::default();
        let mut rest = std::str::from_utf8(value).ok()?;
        while !rest.is_empty() {
            let (name, tail) = rest.split_once(':')?;
            let mut chars = tail.chars();
            let c = chars.next().filter(|&c| super::width_of(c) == 1)?;
            match name {
                "vert" => all.vert = c,
                "eob" => all.eob = c,
                "lastline" => all.lastline = c,
                "fold" => all.fold = c,
                "foldopen" => all.foldopen = c,
                "foldclose" => all.foldclose = c,
                "foldsep" => all.foldsep = c,
                "diff" => all.diff = c,
                _ => return None,
            }
            rest = after_comma(chars.as_str())?;
        }
        Some(all)
    }
}

fn after_comma(rest: &str) -> Option<&str> {
    match rest.strip_prefix(',') {
        Some(rest) => Some(rest),
        None => rest.is_empty().then_some(""),
    }
}

pub(crate) const INVALID: &str = "Invalid option";
pub(crate) const UNKNOWN_OPTION: &str = "Unknown option";
pub(crate) const UNSUPPORTED: &str = "Option not supported";
pub(crate) const ONE_VALUE: &str = "This option has one value here, and it cannot change";

fn blank(b: &u8) -> bool {
    matches!(b, b' ' | b'\t')
}

/// What a flag's name asks for: itself, or with "no" or "inv" before it.
#[derive(Clone, Copy)]
enum Turn {
    On,
    Off,
    Over,
}

/// An option that has one value here, by its name or its short one.
fn fixed_named(
    wanted: &[u8],
) -> Option<&'static (&'static str, &'static str, &'static [&'static str])> {
    FIXED.iter().find(|(name, alias, _)| {
        !wanted.is_empty() && (name.as_bytes() == wanted || alias.as_bytes() == wanted)
    })
}

/// What kind of option of Vim that is not here has a name.
fn hidden(name: &[u8]) -> Option<DefaultValue> {
    if name.starts_with(b"t_") && name.len() == 4 {
        return Some(Text(b""));
    }
    let among = |words: &str| {
        let mut words = words.split_ascii_whitespace();
        words.any(|word| word.as_bytes() == name)
    };
    let known = HIDDEN.iter().find(|(words, _)| among(words));
    known.map(|(_, kind)| *kind)
}

/// Check a setting of an option that has one value here, or that is not here.
fn fixed(name: &[u8], rest: &[u8]) -> Result<()> {
    let find = |name: &[u8]| match fixed_named(name) {
        Some((_, _, values)) => Some((matches!(values[0], "" | "no"), *values)),
        None => hidden(name).map(|kind| (matches!(kind, Flag(_)), &[][..])),
    };
    let end = rest.iter().take_while(|b| !blank(b)).count();
    let asked = &rest[..end];
    if name == b"key" {
        // Without it a text would be saved for all to read.
        return if asked == b"=" {
            Ok(())
        } else {
            Err(UNSUPPORTED)
        };
    }
    let bare = name.strip_prefix(b"no").or(name.strip_prefix(b"inv"));
    let (turned, (flag, values)) = match find(name) {
        Some(found) => (false, found),
        None => (true, bare.and_then(find).ok_or(UNKNOWN_OPTION)?),
    };
    match asked {
        b"&" | b"&vim" | b"<" => return Ok(()),
        b"" | b"!" if flag => {}
        [b'=' | b':', ..] | [b'+' | b'-' | b'^', b'=', ..] if !flag && !turned => {}
        _ => return Err(INVALID),
    }
    // These two would change what a text means.
    let asked = if turned {
        &name[..name.len() - bare.map_or(0, <[u8]>::len)]
    } else {
        asked
    };
    let strict = matches!(name, b"compatible" | b"cp" | b"encoding" | b"enc");
    match strict && values.iter().all(|value| value.as_bytes() != asked) {
        true => Err(ONE_VALUE),
        false => Ok(()),
    }
}

/// Show an option that has one value here.
fn show_fixed(name: &[u8], out: &mut dyn Write) -> Result<()> {
    let known = name == b"key" || hidden(name).is_some();
    let why = if known { UNSUPPORTED } else { UNKNOWN_OPTION };
    let (name, _, values) = fixed_named(name).ok_or(why)?;
    match values[0] {
        "no" => writeln!(out, "no{name}"),
        value => writeln!(out, "  {name}{value}"),
    }
    .map_err(|_| WRITE)
}

#[cfg(test)]
#[test]
fn options_are_in_order() {
    // lookup searches for the names by halves.
    assert!(OPTIONS.is_sorted_by_key(|(name, ..)| name));
}
