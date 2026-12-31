//! Which functions the script language has, what they take, and what they change: Vim's reference
//! manual, builtin.txt.
use super::{
    locks::Changes,
    script::{PATCH, VERSION},
    texts::about,
    value::Value,
    Result,
};
use Value::{Float, Number, Text};

/// A function: its name, how many arguments it takes at least and at most, what each one has to
/// be, and what it changes. Measured, each letter in turn for an argument of each kind:
/// - s is a text, a number, or anything else but a list and the like, and n is what has a number
/// - f is a number or a floating-point number, S only a text, N only a number, B a truth value,
///   L a list, D a dictionary, Z a blob, P a text or a list, O a text or a function, X a list or
///   a blob, M a floating-point number or a number, and I a text, a list, or a dictionary
/// - y is an n that is 0 or 1, and l and d are L and D with messages of their own
/// - . is anything, as are those without a letter: the function looks at them itself
pub(crate) type Known = (&'static str, usize, usize, &'static str, Changes);
#[rustfmt::skip]
const FUNCTIONS: &[Known] = &{
    use Changes::*;
    [
        ("abs", 1, 1, "", Nothing),
        ("acos", 1, 1, "f", Nothing),
        ("add", 2, 2, "", Script),
        ("and", 2, 2, "nn", Nothing),
        ("append", 2, 2, "n", Text),
        ("appendbufline", 3, 3, ".n.", Text),
        ("argc", 0, 1, "n", Nothing),
        ("argidx", 0, 0, "", Nothing),
        ("argv", 0, 2, "nn", Nothing),
        ("asin", 1, 1, "f", Nothing),
        ("assert_equal", 2, 3, "", Script),
        ("assert_equalfile", 2, 3, "ss", Script),
        ("assert_exception", 1, 2, "s", Script),
        ("assert_fails", 1, 5, "T", Parts),
        ("assert_false", 1, 2, "", Script),
        ("assert_inrange", 3, 4, "MMMS", Script),
        ("assert_match", 2, 3, "ss", Script),
        ("assert_notequal", 2, 3, "", Script),
        ("assert_notmatch", 2, 3, "ss", Script),
        ("assert_report", 1, 1, "s", Script),
        ("assert_true", 1, 2, "", Script),
        ("atan", 1, 1, "f", Nothing),
        ("atan2", 2, 2, "ff", Nothing),
        ("base64_decode", 1, 1, "S", Nothing),
        ("base64_encode", 1, 1, "Z", Nothing),
        ("blob2list", 1, 1, "Z", Nothing),
        ("blob2str", 1, 2, "ZD", Nothing),
        ("bufadd", 1, 1, "s", Names),
        ("bufexists", 1, 1, "", Nothing),
        ("buflisted", 1, 1, "", Nothing),
        ("bufload", 1, 1, "s", Names),
        ("bufloaded", 1, 1, "", Nothing),
        ("bufname", 0, 1, "n", Nothing),
        ("bufnr", 0, 2, "n", Parts),
        ("bufwinid", 1, 1, "n", Nothing),
        ("bufwinnr", 1, 1, "n", Nothing),
        ("byte2line", 1, 1, "n", Nothing),
        ("byteidx", 2, 3, "sny", Nothing),
        ("byteidxcomp", 2, 3, "sny", Nothing),
        ("call", 2, 3, ".LD", Parts),
        ("ceil", 1, 1, "f", Nothing),
        ("changenr", 0, 0, "", Nothing),
        ("char2nr", 1, 2, "sn", Nothing),
        ("charclass", 1, 1, "S", Nothing),
        ("charcol", 1, 2, "PN", Nothing),
        ("charidx", 2, 4, "SNBB", Nothing),
        ("chdir", 1, 1, "", Outside),
        ("cindent", 1, 1, "n", Nothing),
        ("clearmatches", 0, 1, "n", Script),
        ("col", 1, 2, "PN", Nothing),
        ("complete", 2, 2, "nL", Script),
        ("complete_add", 1, 1, ".", Script),
        ("complete_check", 0, 0, "", Nothing),
        ("complete_info", 0, 1, "L", Nothing),
        ("confirm", 1, 4, "", Keyboard),
        ("copy", 1, 1, "", Nothing),
        ("cos", 1, 1, "f", Nothing),
        ("cosh", 1, 1, "f", Nothing),
        ("count", 2, 4, "..nn", Nothing),
        ("cursor", 1, 3, "..n", Cursor),
        ("deepcopy", 1, 2, ".B", Nothing),
        ("delete", 1, 2, "ss", Files),
        ("deletebufline", 2, 3, ".nn", Text),
        ("did_filetype", 0, 0, "", Nothing),
        ("digraph_get", 1, 1, "s", Nothing),
        ("digraph_getlist", 0, 1, "B", Nothing),
        ("digraph_set", 2, 2, "ss", Script),
        ("digraph_setlist", 1, 1, "", Script),
        ("empty", 1, 1, "", Nothing),
        ("environ", 0, 0, "", Nothing),
        ("err_teapot", 0, 1, "", Nothing),
        ("escape", 2, 2, "ss", Nothing),
        ("eval", 1, 1, "s", Parts),
        ("eventhandler", 0, 0, "", Nothing),
        ("executable", 1, 1, "s", Nothing),
        ("execute", 1, 2, ".s", Parts),
        ("exepath", 1, 1, "s", Nothing),
        ("exists", 1, 1, "s", Nothing),
        ("exists_compiled", 1, 1, ".", Nothing),
        ("exp", 1, 1, "f", Nothing),
        ("expand", 1, 3, "s.n", Nothing),
        ("expandcmd", 1, 2, "s", Nothing),
        ("extend", 2, 3, "", Script),
        ("extendnew", 2, 3, "", Nothing),
        ("feedkeys", 1, 2, "", Keyboard),
        ("filecopy", 2, 2, "SS", Files),
        ("filereadable", 1, 1, "s", Nothing),
        ("filewritable", 1, 1, "s", Nothing),
        ("filter", 2, 2, "", Parts),
        ("finddir", 1, 3, "ssn", Nothing),
        ("findfile", 1, 3, "ssn", Nothing),
        ("flatten", 1, 2, "ln", Script),
        ("flattennew", 1, 2, "ln", Nothing),
        ("float2nr", 1, 1, "f", Nothing),
        ("floor", 1, 1, "f", Nothing),
        ("fmod", 2, 2, "ff", Nothing),
        ("fnameescape", 1, 1, "s", Nothing),
        ("fnamemodify", 2, 2, "ss", Nothing),
        ("foldclosed", 1, 1, "n", Nothing),
        ("foldclosedend", 1, 1, "n", Nothing),
        ("foldlevel", 1, 1, "n", Nothing),
        ("foldtext", 0, 0, "", Nothing),
        ("foldtextresult", 1, 1, "n", Nothing),
        ("foreach", 2, 2, "", Parts),
        ("fullcommand", 1, 2, "sn", Nothing),
        ("funcref", 1, 3, "..D", Nothing),
        ("function", 1, 3, "..D", Nothing),
        ("garbagecollect", 0, 1, "n", Nothing),
        ("get", 2, 3, "", Nothing),
        ("getbufinfo", 0, 1, "", Nothing),
        ("getbufline", 2, 3, "nnn", Nothing),
        ("getbufoneline", 2, 2, "nn", Nothing),
        ("getbufvar", 2, 3, "ns", Nothing),
        ("getchangelist", 0, 1, "n", Nothing),
        ("getchar", 0, 2, "", Keyboard),
        ("getcharpos", 1, 1, "s", Nothing),
        ("getcharstr", 0, 2, "", Keyboard),
        ("getcmdline", 0, 0, "", Nothing),
        ("getcmdpos", 0, 0, "", Nothing),
        ("getcmdscreenpos", 0, 0, "", Nothing),
        ("getcmdtype", 0, 0, "", Nothing),
        ("getcmdwintype", 0, 0, "", Nothing),
        ("getcompletion", 2, 3, "sSn", Nothing),
        ("getcurpos", 0, 1, "n", Nothing),
        ("getcursorcharpos", 0, 1, "n", Nothing),
        ("getcwd", 0, 2, "nn", Nothing),
        ("getenv", 1, 1, "s", Nothing),
        ("getfperm", 1, 1, "s", Nothing),
        ("getfsize", 1, 1, "s", Nothing),
        ("getftime", 1, 1, "s", Nothing),
        ("getftype", 1, 1, "s", Nothing),
        ("getjumplist", 0, 2, "nn", Nothing),
        ("getline", 1, 2, "nn", Nothing),
        ("getmarklist", 0, 1, ".", Nothing),
        ("getmatches", 0, 1, "n", Nothing),
        ("getmousepos", 0, 0, "", Nothing),
        ("getpid", 0, 0, "", Nothing),
        ("getpos", 1, 1, "", Nothing),
        ("getreg", 0, 3, "snn", Nothing),
        ("getreginfo", 0, 1, "s", Nothing),
        ("getregion", 2, 3, "LLD", Nothing),
        ("getregionpos", 2, 3, "LLD", Nothing),
        ("getregtype", 0, 1, "s", Nothing),
        ("getscriptinfo", 0, 1, "D", Nothing),
        ("gettabinfo", 0, 1, "n", Nothing),
        ("gettabvar", 2, 3, "ns", Nothing),
        ("gettabwinvar", 3, 4, "nns.", Nothing),
        ("gettext", 1, 2, "S", Nothing),
        ("getwininfo", 0, 1, "n", Nothing),
        ("getwinpos", 0, 1, "n", Nothing),
        ("getwinposx", 0, 0, "", Nothing),
        ("getwinposy", 0, 0, "", Nothing),
        ("getwinvar", 2, 3, "ns", Nothing),
        ("glob", 1, 4, "snnn", Nothing),
        ("glob2regpat", 1, 1, "s", Nothing),
        ("globpath", 2, 5, "ssnnn", Nothing),
        ("has", 1, 2, "sn", Nothing),
        ("has_key", 2, 2, "Ds", Nothing),
        ("haslocaldir", 0, 2, "nn", Nothing),
        ("hasmapto", 1, 3, "ssn", Nothing),
        ("highlightID", 1, 1, "s", Nothing),
        ("highlight_exists", 1, 1, "s", Nothing),
        ("histadd", 2, 2, "ss", Script),
        ("histdel", 1, 2, "ss", Script),
        ("histget", 1, 2, "sn", Nothing),
        ("histnr", 1, 1, "s", Nothing),
        ("hlID", 1, 1, "s", Nothing),
        ("hlexists", 1, 1, "s", Nothing),
        ("hlget", 0, 2, "SB", Nothing),
        ("hlset", 1, 1, "L", Script),
        ("hostname", 0, 0, "", Nothing),
        ("iconv", 3, 3, "sss", Nothing),
        ("id", 1, 1, "", Nothing),
        ("indent", 1, 1, "n", Nothing),
        ("index", 2, 4, "..nn", Nothing),
        ("indexof", 2, 3, "XOD", Parts),
        ("input", 1, 3, "", Keyboard),
        ("inputdialog", 1, 3, "", Keyboard),
        ("inputlist", 1, 1, "", Keyboard),
        ("inputrestore", 0, 0, "", Nothing),
        ("inputsave", 0, 0, "", Nothing),
        ("inputsecret", 1, 2, "ss", Keyboard),
        ("insert", 2, 3, "..n", Script),
        ("instanceof", 2, 20, "", Nothing),
        ("invert", 1, 1, "n", Nothing),
        ("isabsolutepath", 1, 1, "s", Nothing),
        ("isdirectory", 1, 1, "s", Nothing),
        ("isinf", 1, 1, "", Nothing),
        ("islocked", 1, 1, "s", Nothing),
        ("isnan", 1, 1, "", Nothing),
        ("items", 1, 1, "I", Nothing),
        ("join", 1, 2, "Ls", Nothing),
        ("js_decode", 1, 1, "s", Nothing),
        ("js_encode", 1, 1, "", Nothing),
        ("json_decode", 1, 1, "s", Nothing),
        ("json_encode", 1, 1, "", Nothing),
        ("keys", 1, 1, "D", Nothing),
        ("keytrans", 1, 1, "S", Nothing),
        ("len", 1, 1, "", Nothing),
        ("line", 1, 2, ".n", Nothing),
        ("line2byte", 1, 1, "n", Nothing),
        ("list2blob", 1, 1, "L", Nothing),
        ("list2str", 1, 2, "Ln", Nothing),
        ("localtime", 0, 0, "", Nothing),
        ("log", 1, 1, "f", Nothing),
        ("log10", 1, 1, "f", Nothing),
        ("map", 2, 2, "", Parts),
        ("maparg", 1, 4, "ssnn", Nothing),
        ("mapcheck", 1, 3, "ssn", Nothing),
        ("maplist", 0, 1, "n", Nothing),
        ("mapnew", 2, 2, "", Parts),
        ("mapset", 1, 3, "", Script),
        ("match", 2, 4, ".snn", Nothing),
        ("matchadd", 2, 5, "ssnnd", Script),
        ("matchaddpos", 2, 5, "slnnd", Script),
        ("matcharg", 1, 1, "n", Nothing),
        ("matchbufline", 4, 5, ".STTD", Nothing),
        ("matchdelete", 1, 2, "nn", Script),
        ("matchend", 2, 4, ".snn", Nothing),
        ("matchfuzzy", 2, 3, "lsD", Nothing),
        ("matchfuzzypos", 2, 3, "lsD", Nothing),
        ("matchlist", 2, 4, ".snn", Nothing),
        ("matchstr", 2, 4, ".snn", Nothing),
        ("matchstrlist", 2, 3, "LSD", Nothing),
        ("matchstrpos", 2, 4, ".snn", Nothing),
        ("max", 1, 1, "", Nothing),
        ("min", 1, 1, "", Nothing),
        ("mkdir", 1, 3, "ssn", Files),
        ("mode", 0, 1, "", Nothing),
        ("nextnonblank", 1, 1, "n", Nothing),
        ("ngettext", 3, 4, "SSN", Nothing),
        ("nr2char", 1, 2, "nn", Nothing),
        ("or", 2, 2, "nn", Nothing),
        ("pathshorten", 1, 2, "sn", Nothing),
        ("pow", 2, 2, "ff", Nothing),
        ("prevnonblank", 1, 1, "n", Nothing),
        ("printf", 1, 19, "s", Nothing),
        ("pum_getpos", 0, 0, "", Nothing),
        ("pumvisible", 0, 0, "", Nothing),
        ("rand", 0, 1, "", Nothing),
        ("range", 1, 3, "nnn", Nothing),
        ("readblob", 1, 3, "snn", Nothing),
        ("readdir", 1, 3, "s.D", Nothing),
        ("readdirex", 1, 3, "s.D", Nothing),
        ("readfile", 1, 3, "ssn", Nothing),
        ("reduce", 2, 3, "", Parts),
        ("reg_executing", 0, 0, "", Nothing),
        ("reg_recording", 0, 0, "", Nothing),
        ("reltime", 0, 2, "", Nothing),
        ("reltimefloat", 1, 1, "", Nothing),
        ("reltimestr", 1, 1, "", Nothing),
        ("remove", 2, 3, "", Script),
        ("rename", 2, 2, "ss", Files),
        ("repeat", 2, 2, ".n", Nothing),
        ("resolve", 1, 1, "s", Nothing),
        ("reverse", 1, 1, "", Script),
        ("round", 1, 1, "f", Nothing),
        ("screenchar", 2, 2, "nn", Nothing),
        ("screenchars", 2, 2, "nn", Nothing),
        ("screencol", 0, 0, "", Nothing),
        ("screenpos", 3, 3, "nnn", Nothing),
        ("screenrow", 0, 0, "", Nothing),
        ("screenstring", 2, 2, "nn", Nothing),
        ("search", 1, 5, "ssnn", Cursor),
        ("searchcount", 0, 1, "D", Nothing),
        ("searchdecl", 1, 3, "snn", Cursor),
        ("searchpair", 3, 7, "ssss.nn", Cursor),
        ("searchpairpos", 3, 7, "ssss.nn", Cursor),
        ("searchpos", 1, 5, "ssnn", Cursor),
        ("setbufline", 3, 3, ".n.", Text),
        ("setbufvar", 3, 3, "ns", Parts),
        ("setcharpos", 2, 2, "s.", Parts),
        ("setcmdline", 1, 2, "sn", Script),
        ("setcmdpos", 1, 1, "n", Script),
        ("setcursorcharpos", 1, 3, "..n", Cursor),
        ("setenv", 2, 2, "ss", Script),
        ("setfperm", 2, 2, "ss", Files),
        ("setline", 2, 2, "n", Text),
        ("setmatches", 1, 2, "Ln", Script),
        ("setpos", 2, 2, "s", Cursor),
        ("setreg", 2, 3, "s.s", Script),
        ("settabvar", 3, 3, "ns", Parts),
        ("settabwinvar", 4, 4, "nns.", Parts),
        ("setwinvar", 3, 3, "ns", Parts),
        ("sha256", 1, 1, "s", Nothing),
        ("shellescape", 1, 2, "s", Nothing),
        ("shiftwidth", 0, 1, "n", Nothing),
        ("simplify", 1, 1, "s", Nothing),
        ("sin", 1, 1, "f", Nothing),
        ("sinh", 1, 1, "f", Nothing),
        ("slice", 2, 3, ".nn", Nothing),
        ("sort", 1, 3, "l.D", Parts),
        ("split", 1, 3, "ssn", Nothing),
        ("sqrt", 1, 1, "f", Nothing),
        ("srand", 0, 1, "n", Nothing),
        ("state", 0, 1, "s", Nothing),
        ("str2blob", 1, 2, "LD", Nothing),
        ("str2float", 1, 2, "sn", Nothing),
        ("str2list", 1, 2, "sn", Nothing),
        ("str2nr", 1, 3, "snn", Nothing),
        ("strcharlen", 1, 1, "s", Nothing),
        ("strcharpart", 2, 4, "snny", Nothing),
        ("strchars", 1, 2, "sy", Nothing),
        ("strdisplaywidth", 1, 2, "sn", Nothing),
        ("strftime", 1, 2, "sn", Nothing),
        ("strgetchar", 2, 2, "sn", Nothing),
        ("stridx", 2, 3, "ssn", Nothing),
        ("string", 1, 1, "", Nothing),
        ("strlen", 1, 1, "s", Nothing),
        ("strpart", 2, 4, "snn", Nothing),
        ("strptime", 2, 2, "ss", Nothing),
        ("strridx", 2, 3, "ssn", Nothing),
        ("strtrans", 1, 1, "s", Nothing),
        ("strutf16len", 1, 2, "SB", Nothing),
        ("strwidth", 1, 1, "s", Nothing),
        ("submatch", 1, 2, "nn", Nothing),
        ("substitute", 4, 4, "ss.s", Parts),
        ("swapname", 1, 1, ".", Nothing),
        ("synID", 3, 3, "nnn", Nothing),
        ("synIDattr", 2, 3, "nss", Nothing),
        ("synIDtrans", 1, 1, "n", Nothing),
        ("synconcealed", 2, 2, "nn", Nothing),
        ("synstack", 2, 2, "nn", Nothing),
        ("system", 1, 2, "s", Programs),
        ("systemlist", 1, 2, "s", Programs),
        ("tabpagebuflist", 0, 1, "n", Nothing),
        ("tabpagenr", 0, 1, "s", Nothing),
        ("tabpagewinnr", 1, 2, "ns", Nothing),
        ("tagfiles", 0, 0, "", Nothing),
        ("taglist", 1, 2, "s", Nothing),
        ("tan", 1, 1, "f", Nothing),
        ("tanh", 1, 1, "f", Nothing),
        ("tempname", 0, 0, "", Files),
        ("timer_info", 0, 1, "N", Nothing),
        ("timer_pause", 2, 2, ".n", Script),
        ("timer_start", 2, 3, "n.D", Script),
        ("timer_stop", 1, 1, "N", Script),
        ("timer_stopall", 0, 0, "", Script),
        ("tolower", 1, 1, "s", Nothing),
        ("toupper", 1, 1, "s", Nothing),
        ("tr", 3, 3, "sss", Nothing),
        ("trim", 1, 3, "sSn", Nothing),
        ("trunc", 1, 1, "f", Nothing),
        ("type", 1, 1, "", Nothing),
        ("typename", 1, 1, "", Nothing),
        ("undofile", 1, 1, "s", Nothing),
        ("undotree", 0, 1, "s", Nothing),
        ("uniq", 1, 3, "l.D", Parts),
        ("utf16idx", 2, 4, "SNBB", Nothing),
        ("values", 1, 1, "D", Nothing),
        ("virtcol", 1, 3, ".nn", Nothing),
        ("virtcol2col", 3, 3, "NNN", Nothing),
        ("visualmode", 0, 1, "", Nothing),
        ("wildmenumode", 0, 0, "", Nothing),
        ("win_execute", 2, 3, "n.", Parts),
        ("win_findbuf", 1, 1, "n", Nothing),
        ("win_getid", 0, 2, "nn", Nothing),
        ("win_gettype", 0, 1, "n", Nothing),
        ("win_gotoid", 1, 1, "n", Parts),
        ("win_id2tabwin", 1, 1, "n", Nothing),
        ("win_id2win", 1, 1, "n", Nothing),
        ("win_move_separator", 2, 2, "nn", Outside),
        ("win_move_statusline", 2, 2, "nn", Outside),
        ("win_screenpos", 1, 1, "n", Nothing),
        ("win_splitmove", 2, 3, "nnD", Windows),
        ("winbufnr", 1, 1, "n", Nothing),
        ("wincol", 0, 0, "", Nothing),
        ("winheight", 1, 1, "n", Nothing),
        ("winlayout", 0, 1, "n", Nothing),
        ("winline", 0, 0, "", Nothing),
        ("winnr", 0, 1, "s", Nothing),
        ("winrestcmd", 0, 0, "", Nothing),
        ("winrestview", 1, 1, "D", Cursor),
        ("winsaveview", 0, 0, "", Nothing),
        ("winwidth", 1, 1, "n", Nothing),
        ("wordcount", 0, 0, "", Nothing),
        ("writefile", 2, 3, ".ss", Files),
        ("xor", 2, 2, "nn", Nothing),
    ]
};

/// What a function is known to take and to change.
pub(crate) fn known(name: &[u8]) -> Option<&'static Known> {
    let at = FUNCTIONS.binary_search_by(|(known, ..)| known.as_bytes().cmp(name));
    at.ok().map(|at| &FUNCTIONS[at])
}
/// The name of a function, and how many arguments it takes at least and at most.
pub(crate) fn counts(name: &[u8]) -> Option<(&'static str, usize, usize)> {
    known(name).map(|&(name, least, most, ..)| (name, least, most))
}
/// Which argument of a function the value before -> is, counted from 0: Vim's reference manual,
/// builtin.txt, where it is not the first.
pub(crate) fn place_of_base(name: &[u8]) -> usize {
    match name {
        b"append" | b"complete" | b"digraph_set" | b"globpath" | b"histadd" | b"listener_add"
        | b"printf" | b"setcharpos" | b"setenv" | b"setline" | b"setloclist" | b"setpos"
        | b"setqflist" | b"setreg" | b"settagstack" | b"win_execute" => 1,
        b"appendbufline" | b"libcall" | b"libcallnr" | b"setbufline" | b"setbufvar"
        | b"settabvar" | b"setwinvar" => 2,
        b"settabwinvar" => 3,
        _ => 0,
    }
}
/// Whether the editor has a function of its own with a name.
pub(crate) fn is_known(name: &[u8]) -> bool {
    known(name).is_some()
}
/// All functions, for a test that calls each one.
#[cfg(test)]
pub(crate) fn table() -> &'static [Known] {
    FUNCTIONS
}

/// Fail for the first argument that is not what a function takes.
pub(crate) fn check(name: &[u8], kinds: &str, given: &[Value]) -> Result<()> {
    for (at, (letter, value)) in kinds.bytes().zip(given).enumerate() {
        if let Some(error) = refused(letter, value)? {
            return Err(match letter {
                b'l' => about(
                    [name.strip_suffix(b"new").unwrap_or(name), b"()"].concat(),
                    error,
                ),
                b'd' => error,
                _ => about((at + 1).to_string(), error),
            });
        }
    }
    Ok(())
}
/// The message for an argument that is of the wrong kind, if it is.
fn refused(letter: u8, value: &Value) -> Result<Option<&'static str>> {
    use Value::{Blob, Dict, Function, List, Special};
    let (fits, error) = match letter {
        b's' => match value {
            List(_) | Dict(_) | Function(_) | Blob(_) => return value.text().map(|_| None),
            _ => return Ok(None),
        },
        b'n' | b'y' => {
            let n = match value {
                Text(_) if letter == b'n' => 0,
                value => value.number()?,
            };
            if letter == b'y' && !(0..=1).contains(&n) {
                let error = "E1023: Using a Number as a Bool:";
                return super::value::wrong(error, n.to_string().as_bytes());
            }
            return Ok(None);
        }
        b'f' => match value {
            Number(_) | Float(_) => return Ok(None),
            _ => return Err("E808: Number or Float required"),
        },
        b'S' => (
            matches!(value, Text(_)),
            "E1174: String required for argument %s",
        ),
        b'N' => (
            matches!(value, Number(_)),
            "E1210: Number required for argument %s",
        ),
        b'B' => (
            matches!(value, Number(0 | 1))
                || matches!(value, Special(special) if special.is_truth()),
            "E1212: Bool required for argument %s",
        ),
        b'L' => (
            matches!(value, List(_)),
            "E1211: List required for argument %s",
        ),
        b'D' => (
            matches!(value, Dict(_)),
            "E1206: Dictionary required for argument %s",
        ),
        b'Z' => (
            matches!(value, Blob(_)),
            "E1238: Blob required for argument %s",
        ),
        b'P' => (
            matches!(value, Text(_) | List(_)),
            "E1222: String or List required for argument %s",
        ),
        b'O' => (
            matches!(value, Text(_) | Function(_)),
            "E1256: String or function required for argument %s",
        ),
        b'X' => (
            matches!(value, List(_) | Blob(_)),
            "E1226: List or Blob required for argument %s",
        ),
        b'T' => (
            matches!(value, Text(_) | Number(_)),
            "E1220: String or Number required for argument %s",
        ),
        b'M' => (
            matches!(value, Float(_) | Number(_)),
            "E1219: Float or Number required for argument %s",
        ),
        b'I' => (
            matches!(value, Text(_) | List(_) | Dict(_)),
            "E1225: String, List or Dictionary required for argument %s",
        ),
        b'l' => (
            matches!(value, List(_)),
            "E686: Argument of %s must be a List",
        ),
        b'd' => (matches!(value, Dict(_)), super::texts::DICT),
        _ => return Ok(None),
    };
    Ok((!fits).then_some(error))
}

/// Whether the editor has a feature: Vim's reference manual, feature-list. Only what is here
/// counts.
pub(crate) fn has(feature: &[u8]) -> bool {
    let feature = feature.to_ascii_lowercase();
    if let Some(patch) = feature.strip_prefix(b"patch") {
        let parts = |text: &[u8]| -> Vec<i64> {
            let parts = text.split(|b| matches!(b, b'.' | b'-'));
            parts.map(super::value::number_of).collect()
        };
        return match parts(patch.strip_prefix(b"-").unwrap_or(patch))[..] {
            // Measured: a number alone is a patch of this version.
            [patch] => patch <= PATCH,
            [major, minor, patch] => (major * 100 + minor, patch) <= (VERSION, PATCH),
            _ => false,
        };
    }
    const KNOWN: &str = "autocmd autochdir cindent cmdline_compl cmdline_hist cmdline_info \
        comments digraphs eval ex_extra extra_search file_in_path float folding insert_expand jumplist \
        lambda linebreak listcmds localmap modify_fname multi_byte multi_byte_encoding num64 \
        path_extra persistent_undo reltime smartindent statusline syntax system termguicolors \
        textobjects timers title unix user_commands vertsplit vim9script virtualedit visual \
        visualextra vreplace wildignore wildmenu windows writebackup";
    if feature == b"linux" {
        return cfg!(target_os = "linux");
    }
    if matches!(&feature[..], b"mac" | b"macunix" | b"osx" | b"osxdarwin") {
        return cfg!(target_os = "macos");
    }
    let mut known = KNOWN.split_ascii_whitespace();
    known.any(|name| name.as_bytes() == feature)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_functions_are_in_order() {
        assert!(super::FUNCTIONS.is_sorted_by(|a, b| a.0 < b.0));
    }
}

/// The names of all functions, and how many arguments each one takes at most.
pub(crate) fn all() -> impl Iterator<Item = (&'static str, usize)> {
    FUNCTIONS.iter().map(|(name, _, most, ..)| (*name, *most))
}
