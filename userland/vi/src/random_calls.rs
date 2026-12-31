//! Random calls with random arguments of the functions for lists, signs, properties, pop-ups,
//! programs that end at once, spelling, and diff(), between random edits and in tiny windows. The
//! texts have bytes that are no characters, letters whose folded form is longer or shorter, and
//! wide characters. Nothing of that may end the editor, and no row may be wider than the screen.
//!
//! It takes the same variables as random.rs. No shell runs, and only files below a folder of its
//! own are written.
use super::{
    random::{ended, said, took_turn, watch, Random},
    tests::{cells, edit},
    *,
};
use std::{path::PathBuf, time::Instant};

const ROUNDS: u64 = 60;
const STEPS: usize = 60;

/// What texts are made of.
const PIECES: &[&[u8]] = &[
    b"a",
    b"b ",
    b" ",
    b"x\ty",
    b"one",
    b"One ",
    b"fuor",
    b"two two",
    b"seven's ",
    b"doc:3:9: ",
    b"\x01",
    b"\x7f",
    b"\n",
    b"\0",
    b"\xe9",
    b"\xff\xfe",
    // Two bytes of three.
    b"\xe6\x97",
    b"\xf0\x9f",
    "é".as_bytes(),
    "日本".as_bytes(),
    "日".as_bytes(),
    "👩\u{200d}👩".as_bytes(),
    "e\u{301}\u{302}".as_bytes(),
    "\u{301}".as_bytes(),
    // These fold to longer or shorter ones.
    "ẞ".as_bytes(),
    "İ".as_bytes(),
    "\u{212a}".as_bytes(),
    "\u{212b}".as_bytes(),
    "ŉ".as_bytes(),
    "ﬃ".as_bytes(),
    "Ⱥ".as_bytes(),
];

/// The calls. After a $ stands what is put in: t for a text, l for a list of texts, n for a
/// number, s for a small one, b for a buffer, w for a window, q for entries of a list, a for how
/// a list takes them, i for 0 or 1, g for a group, d for a name, p for a pop-up, e for an event,
/// and c for another one of these, as a function.
const CALLS: &[&str] = &[
    "call setqflist($q, '$a')",
    "call setqflist($q)",
    "call setqflist([], '$a', {'items': $q, 'idx': $n, 'title': $t, 'context': $t})",
    "call setqflist([], '$a', {'nr': $n, 'id': $s, 'lines': $l, 'efm': '%f:%l:%c:%m'})",
    "call setqflist([], 'a', {'quickfixtextfunc': {d -> $l}})",
    "call setloclist($w, $q, '$a')",
    "call setloclist($w, [], '$a', {'items': $q, 'idx': $n})",
    "let g:a = getqflist({'all': 1, 'nr': $n})",
    "let g:a = getloclist($w, {'items': 1, 'idx': $n, 'lines': $l})",
    "cc $s",
    "$scnext",
    "$scprevious",
    "cnfile",
    "cpfile",
    "clast",
    "$scbelow",
    "$scabove",
    "cbefore",
    "cafter",
    "cbottom",
    "copen $s",
    "cwindow",
    "lopen $s",
    "lwindow",
    "cclose",
    "lnext",
    "lprevious",
    "ll $s",
    "colder",
    "cnewer",
    "cexpr $l",
    "caddexpr $t",
    "lgetexpr $l",
    "cgetbuffer",
    "cdo call setline('.', $t)",
    "cfdo $c",
    "ldo $c",
    "exe \"normal! G\\<CR>\"",
    "set errorformat=%A%f:%l:\\ %m,%C%.%#,%Z%m",
    "set errorformat=%+G%.%#",
    "set errorformat&",
    "vimgrep /o/jg %",
    "lvimgrep /$/ %",
    "call sign_define('$d', {'text': $t, 'texthl': 'Search', 'linehl': 'Visual', 'numhl': 'Error'})",
    "call sign_define([{'name': 'a', 'text': '日'}, {'name': 'b', 'text': 'é'}, {'name': 'c', 'linehl': 'Visual'}])",
    "call sign_place($s, '$g', '$d', $b, {'lnum': $n, 'priority': $n})",
    "call sign_placelist([{'id': $s, 'group': '$g', 'name': '$d', 'buffer': $b, 'lnum': $s}])",
    "call sign_unplace('$g', {'buffer': $b, 'id': $s})",
    "call sign_unplace('*')",
    "let g:a = sign_getplaced($b, {'lnum': $n, 'group': '$g'})",
    "call sign_jump($s, '$g', $b)",
    "call sign_undefine('$d')",
    "call prop_type_add('$d', {'highlight': 'Search', 'priority': $n, 'combine': $i, 'start_incl': $i, 'end_incl': $i, 'override': $i})",
    "call prop_type_add('$d', {'bufnr': $b, 'highlight': 'Error'})",
    "call prop_type_change('$d', {'highlight': 'Visual', 'priority': $s})",
    "call prop_type_delete('$d')",
    "call prop_add($s, $s, {'type': '$d', 'length': $n, 'id': $s})",
    "call prop_add($s, $s, {'type': '$d', 'end_lnum': $s, 'end_col': $n, 'bufnr': $b})",
    "call prop_add($s, $s, {'type': '$d', 'text': $t})",
    "call prop_add($s, $s, {'type': '$d', 'text': $t, 'text_wrap': 'wrap'})",
    "call prop_add($s, 0, {'type': '$d', 'text': $t, 'text_align': 'above', 'text_padding_left': $n})",
    "call prop_add($s, 0, {'type': '$d', 'text': $t, 'text_align': 'below', 'text_wrap': 'wrap'})",
    "call prop_add($s, 0, {'type': '$d', 'text': $t, 'text_align': 'right'})",
    "call prop_add($s, 0, {'type': '$d', 'text': $t, 'text_padding_left': $s})",
    "call prop_add_list({'type': '$d', 'id': $s}, [[$s, $s, $s, $s], [$s, $s, $s, $n]])",
    "call prop_remove({'type': '$d', 'all': $i}, $s, $n)",
    "call prop_remove({'id': $s, 'all': $i})",
    "call prop_clear($s, $n)",
    "let g:a = prop_find({'type': '$d', 'lnum': $s, 'col': $n, 'skipstart': $i}, 'b')",
    "let g:a = prop_list($s, {'end_lnum': $n})",
    "let g:p = popup_create($l, {'line': $n, 'col': $n, 'minwidth': $n, 'maxheight': $s, 'border': [$i, $i, $i, $i], 'padding': [$s, $s, $s, $s], 'title': $t})",
    "let g:p = popup_create($t, {'line': 'cursor+1', 'col': 'cursor-3', 'pos': 'botright', 'wrap': $i, 'maxwidth': $s, 'borderchars': ['日', $t], 'border': []})",
    "let g:p = popup_create($l, {'firstline': $n, 'scrollbar': $i, 'close': 'button', 'resize': $i, 'drag': 1, 'zindex': $n, 'mask': [[$n, $s, $s, $n]]})",
    "let g:p = popup_create($b, {'callback': {-> $c}, 'moved': [$s, $s, $s], 'time': 1})",
    "let g:p = popup_create($t, {'textprop': '$d', 'textpropid': $s, 'pos': 'topleft'})",
    "let g:p = popup_menu($l, {'callback': {-> $c}, 'filter': {id, key -> popup_close(id, key)}})",
    "let g:p = popup_notification($l, {'time': 1})",
    "let g:p = popup_atcursor($t, {'moved': 'any'})",
    "call popup_move($p, {'line': $n, 'col': $n, 'maxwidth': $n})",
    "call popup_setoptions($p, {'firstline': $n, 'cursorline': 1, 'title': $t, 'minheight': $s})",
    "call popup_settext($p, $l)",
    "call popup_setbuf($p, $b)",
    "call popup_hide($p)",
    "call popup_show($p)",
    "call popup_close($p, $t)",
    "call popup_clear($i)",
    "call win_execute($p, 'normal! G$dd')",
    "let g:a = [popup_getpos($p), popup_getoptions($p), popup_locate($s, $s), popup_list()]",
    "let g:j = job_start($j, $o)",
    "let g:j = job_start($j, $o)",
    "let g:j = job_start($j, $o)",
    "let g:a = [ch_status(g:j), job_status(g:j), ch_info(job_getchannel(g:j)), job_info(g:j)]",
    "let g:a = ch_read(g:j, {'timeout': 3})",
    "let g:a = ch_readraw(g:j, {'timeout': 3, 'part': 'err'})",
    "let g:a = ch_readblob(g:j, {'timeout': 0})",
    "let g:a = ch_evalraw(g:j, $t, {'timeout': 3})",
    "let g:a = ch_evalexpr(g:j, $l, {'timeout': 3})",
    "call ch_sendexpr(g:j, $l, {'callback': {-> $c}})",
    "call ch_sendraw(g:j, $t)",
    "call ch_setoptions(g:j, {'callback': {-> $c}, 'mode': '$m'})",
    "call ch_close_in(g:j)",
    "call ch_close(g:j)",
    "call job_stop(g:j, '$k')",
    "sleep 2m",
    "set spell",
    "set spell spelloptions=camel spellcapcheck=[.?!]\\\\_[\\\\])'\\\"\\\\t\\ ]\\\\+",
    "set spelllang=xx,yy",
    "set spelllang=yy",
    "set nospell",
    "let g:a = spellbadword($t)",
    "let g:a = spellsuggest($t, $s)",
    "let g:a = spellsuggest($t, $s, $i)",
    "let g:a = soundfold($t)",
    "exe 'spellgood!' split($t . ' x')[0]",
    "exe 'spellwrong!' split($t . ' x')[0]",
    "exe 'spellrare!' split($t . ' x')[0]",
    "exe 'spellundo!' split($t . ' x')[0]",
    "spelldump",
    "spellrepall",
    "normal! $sz=",
    "normal! 1z=",
    "normal! $s]s",
    "normal! [s1z=",
    "normal! zg",
    "normal! zw",
    "call writefile($l + ['one', '/rare/?'], '@/new') | mkspell! @/spell/yy @/new",
    "let g:a = diff($l, $l, {'context': $s})",
    "let g:a = diff($l, $l, {'iblank': 1, 'context': $n})",
    "let g:a = diff($l, $l, {'iblank': $i, 'icase': $i, 'iwhite': $i, 'iwhiteall': $i, 'iwhiteeol': $i, 'output': 'indices', 'algorithm': 'patience'})",
    "let g:a = diff($l, $l, {'algorithm': 'histogram', 'linematch': $n, 'indent-heuristic': $i})",
    "diffthis",
    "windo diffthis",
    "diffoff!",
    "diffupdate",
    "silent! $s,$sdiffget",
    "silent! $s,$sdiffput",
    "normal! do",
    "normal! dp",
    "normal! $s]c",
    "set diffopt=filler,iblank,linematch:9",
    "set diffopt=icase,iwhite,context:0",
    "set diffopt=internal,filler,algorithm:histogram",
    "set diffopt=internal,filler,indent-heuristic,closeoff",
    "let g:a = [diff_hlID($s, $s), diff_filler($n)]",
];
/// What changes texts and windows in between.
const EDITS: &[&str] = &[
    "call setline($s, $t)",
    "call setline($s, $l)",
    "call append($s, $l)",
    "call setbufline($b, $s, $l)",
    "call appendbufline($b, '$', $l)",
    "call deletebufline($b, $s, $n)",
    "silent! $s,$sdelete",
    "%s/./&&/e",
    "%s/o//ge",
    "silent! $s,$sjoin",
    "$s>",
    "undo",
    "undo 0",
    "redo",
    "earlier $s",
    "later $s",
    "normal! x",
    "normal! dd",
    "normal! p",
    "normal! J",
    "normal! gUU",
    "normal! ggguG",
    "normal! ~",
    "normal! D",
    "normal! G$",
    "normal! gg0",
    "call cursor($s, $n)",
    "exe \"normal! \\<C-E>\"",
    "exe \"normal! $s\\<C-Y>\"",
    "normal! zt",
    "normal! $szl",
    "split",
    "vsplit",
    "new",
    "split @/other",
    "vsplit @/doc",
    "tab split",
    "close!",
    "only!",
    "tabonly!",
    "tabclose!",
    "wincmd w",
    "wincmd J",
    "wincmd L",
    "wincmd x",
    "wincmd T",
    "wincmd =",
    "resize $s",
    "vertical resize $s",
    "bwipeout! $b",
    "bunload! $b",
    "buffer! $b",
    "edit!",
    "silent! write",
    "set nowrap",
    "set wrap",
    "set list listchars=tab:>-,extends:>,precedes:<,eol:$",
    "set listchars=extends:日",
    "set nolist",
    "set number relativenumber",
    "set nonumber norelativenumber",
    "set signcolumn=number",
    "set signcolumn=yes",
    "set signcolumn=auto",
    "set foldcolumn=3",
    "set foldcolumn=0",
    "set showbreak=>>>",
    "set showbreak=",
    "set linebreak breakindent",
    "set nolinebreak nobreakindent",
    "set cursorline cursorcolumn colorcolumn=3,9",
    "set rightleft",
    "set norightleft",
    "set conceallevel=2 concealcursor=nvic",
    "syntax match Hid /o/ conceal cchar=日",
    "syntax match Hid /[a-e]\\+/ conceal",
    "set foldmethod=indent",
    "set foldmethod=manual",
    "set foldmethod=diff",
    "set winminheight=0 winminwidth=0",
    "set display=uhex",
    "set display=lastline",
    "set virtualedit=all",
    "set virtualedit=",
    "set smoothscroll",
    "set nosmoothscroll",
    "set tabstop=$s",
    "autocmd!",
    "autocmd $e * $c",
    "autocmd $e * ++once $c",
    "call timer_start(0, {-> $c})",
];
const EVENTS: &[&str] = &[
    "BufEnter",
    "BufLeave",
    "BufWinLeave",
    "BufWritePost",
    "BufReadPost",
    "CursorMoved",
    "DiffUpdated",
    "OptionSet",
    "QuickFixCmdPost",
    "TextChanged",
    "WinClosed",
    "WinEnter",
    "WinLeave",
    "WinNew",
];

struct Round {
    vi: Visual,
    random: Random,
    folder: PathBuf,
}

impl Round {
    fn start(seed: u64, folder: PathBuf) -> Self {
        let mut round = Self {
            vi: edit(b"", b""),
            random: Random(seed),
            folder,
        };
        round.run(
            b"set noswapfile directory= viminfo= undodir= updatetime=0 shell=false winaltkeys=no",
        );
        round.run(b"set runtimepath=@/ spelllang=xx spellfile=@/spell/zz.utf-8.add laststatus=2");
        // Something to begin with, which the random calls would meet only sometimes.
        for line in [
            &b"call sign_define([{'name': 'a', 'text': '>>'}, {'name': 'b', 'text': '\xe6\x97\xa5'}])"[..],
            b"highlight Search ctermfg=1 | highlight Error ctermbg=2 | highlight Visual cterm=bold",
            b"call prop_type_add('a', {'highlight': 'Search'})",
            b"call prop_type_add('b', {'highlight': 'Error', 'start_incl': 1, 'end_incl': 1})",
            b"edit! @/doc",
            b"split @/other",
            b"set hidden",
            b"let g:p = 0",
            b"set spell",
            b"let g:j = job_start(['cat'], {'mode': 'raw'})",
            b"call setqflist([{'bufnr': 1, 'lnum': 1, 'text': 'a'}, {'bufnr': 2, 'lnum': 2, 'col': 9}])",
            b"call setloclist(0, [{'bufnr': 1, 'lnum': 2}, {'bufnr': 2, 'lnum': 1, 'text': 'b'}])",
        ] {
            round.run(line);
        }
        for _ in 0..6 {
            let line = round.made("call append(0, $l)", 0);
            round.run(&line);
        }
        round
    }
    fn run(&mut self, line: &[u8]) {
        let folder = format!("{}/", self.folder.display()).into_bytes();
        let mut whole = Vec::new();
        for (at, part) in line.split(|b| *b == b'@').enumerate() {
            match part.strip_prefix(b"/").filter(|_| at > 0) {
                Some(rest) => whole.extend([&folder[..], rest].concat()),
                None if at > 0 => whole.extend([b"@", part].concat()),
                None => whole.extend(part),
            }
        }
        said(format!(":{}", whole.escape_ascii()));
        let _ = self.vi.run_quietly(&whole, &mut Vec::new());
    }
    fn number(&mut self) -> String {
        let far = [
            "-1",
            "99",
            "1000",
            "-9999",
            "65536",
            "2147483647",
            "-2147483648",
            "4294967296",
            "9223372036854775807",
            "-9223372036854775807",
        ];
        match self.random.below(3) {
            0 => self.random.one(&far).to_string(),
            _ => self.random.below(12).to_string(),
        }
    }
    /// A text between double quotes.
    fn text(&mut self) -> Vec<u8> {
        let mut made = vec![b'"'];
        for _ in 0..self.random.below(7) {
            let times = self.random.one(&[1, 1, 1, 1, 2, 9, 60]);
            let piece = self.random.one(PIECES);
            for b in piece.repeat(times) {
                match b {
                    b'\n' => made.extend(b"\\n"),
                    0 => made.extend(b"\\x00"),
                    b => made.push(b),
                }
            }
        }
        made.push(b'"');
        made
    }
    fn list(&mut self) -> Vec<u8> {
        let count = self.random.below(7);
        let mut all: Vec<Vec<u8>> = (0..count).map(|_| self.text()).collect();
        // Lines that are the same, and empty ones, as a comparison has them.
        for _ in 0..self.random.below(4) {
            all.push(
                self.random
                    .one(&[&b"''"[..], b"''", b"'one'", b"'two'", b"' one'"])
                    .to_vec(),
            );
        }
        [b"[", &all.join(&b", "[..])[..], b"]"].concat()
    }
    fn entries(&mut self) -> Vec<u8> {
        let mut all = Vec::new();
        for _ in 0..self.random.below(6) {
            let what = self.random.one(&[
                "{'bufnr': $b, 'lnum': $s, 'col': $n, 'text': $t}",
                "{'filename': '@/doc', 'lnum': $n, 'end_lnum': $n, 'end_col': $n, 'type': 'e'}",
                "{'filename': '@/other', 'pattern': $t, 'nr': $n}",
                "{'bufnr': $b, 'lnum': $s, 'vcol': 1, 'col': $s, 'valid': $i, 'text': $t}",
                "{'text': $t, 'valid': $i}",
                "{'filename': $t, 'lnum': 1}",
            ]);
            all.push(self.made(what, 9));
        }
        [b"[", &all.join(&b", "[..])[..], b"]"].concat()
    }
    /// What a program is connected with.
    fn options(&mut self, depth: usize) -> Vec<u8> {
        let mut all: Vec<Vec<u8>> = Vec::new();
        for part in ["in", "out", "err"] {
            let how = self.random.one(&["", "", "null", "file", "buffer", "pipe"]);
            all.push(match how {
                "" => continue,
                "file" if part == "in" => b"'in_io': 'file', 'in_name': '@/doc'".to_vec(),
                "file" => format!("'{part}_io': 'file', '{part}_name': '@/{part}'").into_bytes(),
                "buffer" => {
                    let text = format!("'{part}_io': 'buffer', '{part}_buf': $b");
                    self.made(&text, depth)
                }
                how => format!("'{part}_io': '{how}'").into_bytes(),
            });
        }
        for option in [
            "'pty': $i",
            "'mode': '$m'",
            "'callback': {-> $c}",
            "'out_cb': {-> $c}",
            "'close_cb': {-> $c}",
            "'exit_cb': {-> $c}",
            "'drop': 'never'",
            "'in_top': $n",
            "'in_bot': $n",
            "'out_modifiable': 0",
        ] {
            if self.random.below(4) == 0 {
                let option = self.made(option, depth + 1);
                all.push(option);
            }
        }
        [b"{", &all.join(&b", "[..])[..], b"}"].concat()
    }
    /// A call with something in all of its places.
    fn made(&mut self, call: &str, depth: usize) -> Vec<u8> {
        let mut made = Vec::new();
        let mut rest = call.bytes().peekable();
        while let Some(b) = rest.next() {
            let known = rest.next_if(|next| b == b'$' && b"tlnsbwqaigdpecjomk".contains(next));
            let Some(place) = known else {
                made.push(b);
                continue;
            };
            let one = |random: &mut Random, of: &[&str]| random.one(of).as_bytes().to_vec();
            let random = &mut self.random;
            made.extend(match place {
                b't' => self.text(),
                b'l' => self.list(),
                b'n' => self.number().into_bytes(),
                b's' => random.below(9).to_string().into_bytes(),
                b'b' => (1 + random.below(5)).to_string().into_bytes(),
                b'w' => one(random, &["0", "1", "2", "win_getid(1)"]),
                b'q' => self.entries(),
                b'a' => one(random, &[" ", "a", "r", "u", "f"]),
                b'i' => one(random, &["0", "1"]),
                b'g' => one(random, &["", "g", "*"]),
                b'd' => one(random, &["a", "a", "b", "c"]),
                b'p' => b"g:p".to_vec(),
                b'e' => one(random, EVENTS),
                b'm' => one(random, &["nl", "raw", "json", "js", "lsp"]),
                b'k' => one(random, &["", "kill", "int"]),
                b'j' => one(
                    random,
                    &[
                        "'true'",
                        "['false']",
                        "['cat']",
                        "['echo', '[1, \"two\"]']",
                        "['printf', 'one\\ntwo\\r\\n\\351\\0x']",
                        "['cat', '@/doc']",
                        "['no-such-program']",
                    ],
                ),
                b'o' => self.options(depth),
                // Not in each other without an end.
                _ if depth > 1 => b"execute('redraw')".to_vec(),
                _ => {
                    let all = if self.random.below(3) == 0 {
                        EDITS
                    } else {
                        CALLS
                    };
                    let inner = self.random.one(all);
                    let inner = self.made(inner, depth + 1);
                    let mut quoted = b"execute(\"silent! ".to_vec();
                    for b in inner {
                        quoted.extend(b"\"\\".contains(&b).then_some(b'\\'));
                        quoted.push(b);
                    }
                    let start = b"execute(\"silent! ".len();
                    // A command of an event is a command.
                    match call.starts_with("autocmd") || call.contains("do $c") {
                        true => [b"silent! exe \"", &quoted[start..], b"\""].concat(),
                        false => [&quoted[..], b"\")"].concat(),
                    }
                }
            });
        }
        made
    }
    fn draw(&mut self) {
        let rows = self.random.one(&[24, 24, 10, 6, 4, 3, 2, 1]);
        let cols = self.random.one(&[80, 80, 40, 20, 11, 6, 3, 2, 1]);
        said(format!("frame {rows} {cols}"));
        let (lines, ..) = self.vi.frame(rows, cols);
        assert!(lines.len() <= rows.max(2), "{} rows", lines.len());
        for line in &lines {
            let count = cells(line);
            assert!(
                count <= cols,
                "{count} cells: {:?}",
                line.escape_ascii().to_string()
            );
        }
    }
    fn step(&mut self) {
        let out = &mut Vec::new();
        match self.random.below(16) {
            0..=6 => {
                let call = self.random.one(CALLS);
                let line = self.made(call, 0);
                self.run(&line);
            }
            7..=10 => {
                let call = self.random.one(EDITS);
                let line = self.made(call, 0);
                self.run(&line);
            }
            11 => {
                said("jobs".into());
                self.vi.pass_jobs(out);
            }
            12 => {
                said("time".into());
                self.vi.pass_time(out);
            }
            _ => self.draw(),
        }
        self.vi.pager = None;
    }
}

#[test]
fn no_argument_and_no_text_ends_the_editor() {
    let _turn = took_turn();
    let rounds = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(rounds);
    assert!(rounds.is_ok_and(|rounds| rounds.join().is_ok()));
}

fn rounds() {
    let given = |name| std::env::var(name).ok()?.parse::<u64>().ok();
    let (seconds, first) = (given("RANDOM_SECONDS"), given("RANDOM_SEED"));
    watch(seconds.is_some());
    let folder = std::env::temp_dir().join(format!("vi-calls-{}", std::process::id()));
    let start = Instant::now();
    for round in 0.. {
        match seconds {
            Some(seconds) if start.elapsed().as_secs() >= seconds => break,
            None if round >= ROUNDS => break,
            _ => {}
        }
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("spell")).unwrap();
        let files: [(&str, &[u8]); 4] = [
            ("doc", b"one two\nfuor\n\nsix\xe9 \xe6\x97\xa5\n"),
            ("other", b"one two\n\n\nfour\nlast\n"),
            (
                "spell/xx.aff",
                "SET UTF-8\nSFX A Y 1\nSFX A 0 s .\nREP 1\nREP fuor four\nCOMPOUNDFLAG c\nCOMPOUNDMIN 1\nFOL aåßkiẞ\nLOW aåßkiß\nUPP AÅẞKIẞ\n".as_bytes(),
            ),
            (
                "spell/xx.dic",
                "7\none/Ac\ntwo/c\nfour/A\nlast\nsix o\ngroß/c\nkilo/c\n".as_bytes(),
            ),
        ];
        for (name, text) in files {
            std::fs::write(folder.join(name), text).unwrap();
        }
        ended();
        let seed = first.unwrap_or(1) + round;
        said(format!("RANDOM_SEED={seed}"));
        let mut round = Round::start(seed, folder.clone());
        for _ in 0..STEPS {
            if round.vi.editor.done() {
                break;
            }
            round.step();
        }
        // Each program that was started ends, and is waited for.
        for line in [
            "autocmd!",
            "call timer_stopall()",
            // What a call for the end of one starts ends in the next turn.
            "while len(filter(job_info(), {i, job -> job_status(job) == 'run' && job_stop(job, 'kill')})) | sleep 1m | endwhile",
        ] {
            round.run(line.as_bytes());
        }
        round.vi.editor.end_jobs();
    }
    let _ = std::fs::remove_dir_all(&folder);
    ended();
}
