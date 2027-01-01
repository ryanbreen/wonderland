//! Random keys, timers, and events in several windows and tab pages, whose commands close those,
//! take buffers away, and change the text. Nothing of that may end the editor. A window, a line,
//! or a choice that was looked up before a command ran is another one after it, or none.
//! In every third round no command changes a text, and those of the user have to stay as they are.
//!
//! RANDOM_SECONDS=60 runs it for so long, and RANDOM_SEED starts it with one of its rounds.
//! RANDOM_TRACE says each step before it is done, for an end that no hook sees.
use super::{tests::edit, *};
use bu_lines::{Answer, Asks, Opener, Press};
use bu_screen::Key;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Mutex, MutexGuard, Once},
    time::{Duration, Instant},
};

/// What the short form does, in rounds.
const ROUNDS: u64 = 60;
const STEPS: usize = 60;

/// What a round did up to now, to say it if the round ends in a panic or does not end.
static STORY: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Only one test tells its story at a time.
pub(super) fn took_turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|failed| failed.into_inner())
}
pub(super) fn said(text: String) {
    if std::env::var_os("RANDOM_TRACE").is_some() {
        bu_sys::eprintln!("{text}");
    }
    if let Ok(mut story) = STORY.lock() {
        story.push(text);
    }
}
/// A round is over, and so is its story.
pub(super) fn ended() {
    if let Ok(mut story) = STORY.lock() {
        story.clear();
    }
}

/// The numbers of Knuth's generator, whose upper bits are the better ones.
pub(super) struct Random(pub(super) u64);

impl Random {
    pub(super) fn below(&mut self, end: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % end
    }
    pub(super) fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
}

/// The events of what the keys below do.
const EVENTS: &[&str] = &[
    "BufAdd",
    "BufDelete",
    "BufEnter",
    "BufHidden",
    "BufLeave",
    "BufNew",
    "BufNewFile",
    "BufUnload",
    "BufWinEnter",
    "BufWinLeave",
    "BufWipeout",
    "CmdlineChanged",
    "CmdlineEnter",
    "CmdlineLeave",
    "CmdwinEnter",
    "CmdwinLeave",
    "CompleteChanged",
    "CompleteDone",
    "CompleteDonePre",
    "CursorHold",
    "CursorHoldI",
    "CursorMoved",
    "CursorMovedC",
    "CursorMovedI",
    "FileType",
    "InsertChange",
    "InsertCharPre",
    "InsertEnter",
    "InsertLeave",
    "InsertLeavePre",
    "MenuPopup",
    "ModeChanged",
    "OptionSet",
    "QuitPre",
    "SafeState",
    "TabClosed",
    "TabClosedPre",
    "TabEnter",
    "TabLeave",
    "TabNew",
    "TerminalOpen",
    "TerminalWinOpen",
    "TextChanged",
    "TextChangedI",
    "TextChangedP",
    "TextYankPost",
    "User",
    "VimResized",
    "WinClosed",
    "WinEnter",
    "WinLeave",
    "WinNew",
    "WinNewPre",
    "WinResized",
    "WinScrolled",
];

/// What an event, a timer, a mapping, or a function does.
const COMMANDS: &[&str] = &[
    "terminal ++rows=3 cat",
    "terminal ++curwin ++cols=9 cat",
    "terminal ++close true",
    "terminal ++hidden ++open true",
    "call term_start(['seq', '40'], {'term_finish': 'close'})",
    "call term_start(['sh', '-c', 'seq 9; read a; seq 9'], {'term_rows': 4})",
    "call term_sendkeys('%', \"x\\r\")",
    "silent! call term_setsize('%', 2, 5)",
    "silent! call term_wait('%', 1)",
    "call feedkeys(\"\\<C-W>N\", 'xt')",
    "setlocal modifiable | silent! normal! dd",
    "bdelete!",
    "bnext!",
    "bprevious!",
    "buffer! 1",
    "bunload!",
    "bwipeout!",
    "bwipeout! 1",
    "bwipeout! 2",
    "call append(0, ['new', 'lines'])",
    "call complete(1, ['one', 'two'])",
    "call cursor(1, 1)",
    "call cursor(99, 99)",
    "call deletebufline(1, 1, '$')",
    "call deletebufline('%', 1, '$')",
    // At each change of a command line this would never end.
    "if mode() isnot 'c' | call feedkeys('ab') | endif",
    "call feedkeys(\"\\<Esc>\")",
    "call feedkeys(\":\\<Up>\\<Tab>\")",
    "call histdel(':')",
    "call screenpos(0, line('.'), col('.'))",
    "call screenpos(win_getid(1), 1, 1)",
    "call setbufline('%', 1, '')",
    "call setcmdline('')",
    "call setcmdline('se')",
    "call setcmdpos(1)",
    "call setline(1, '')",
    "call setline('.', '')",
    "call setwinvar(1, '&list', 1)",
    "call win_execute(win_getid(1), 'close!')",
    "call win_execute(win_getid(1), 'normal! Gx')",
    "call win_execute(win_getid(2), 'normal! ggdd')",
    "call win_execute(win_getid(1, 1), 'tabclose!')",
    "call win_execute(win_getid(2), 'startinsert')",
    "call win_gotoid(win_getid(2))",
    "call win_gotoid(win_getid(1, 1))",
    "call winrestview({'lnum': 9, 'col': 9, 'topline': 9})",
    "close!",
    "copy 0",
    "delete",
    "ene!",
    "exe 'normal! gvd'",
    "exe \"normal! \\<C-V>jd\"",
    "exe \"normal! i\\<Tab>x\"",
    "call histdel(':')",
    "call histadd(':', 'b two')",
    "call setcmdline('b ')",
    "call setcmdline('e o', 1)",
    "call cursor(1, 9)",
    "call win_gotoid(win_getid(1))",
    "set foldmethod=expr",
    "set foldmethod=manual",
    "let g:a = screenstring(1, 1) . string(screenpos(0, 2, 1))",
    "let g:a = getwinvar(1, '&statusline') . bufname(2)",
    "fold",
    "hide",
    "let g:a = col('.', win_getid(1)) + getwinvar(2, '&tabstop')",
    "new",
    "normal! dG",
    "normal! gg",
    "normal! Gx",
    "normal! i",
    "normal! ggVG",
    "normal! u",
    "normal! v",
    "only!",
    "%delete",
    "quit!",
    "redraw",
    "set bufhidden=wipe",
    "set buftype=nofile",
    "set hidden",
    "set history=1",
    "set list!",
    "set wrap!",
    "split",
    "split two",
    "startinsert",
    "stopinsert",
    "tabclose!",
    "tabfirst",
    "tabmove 0",
    "tabmove",
    "tabnew",
    "tabnew three",
    "tabnext",
    "tabonly!",
    "undo",
    "vnew",
    "wincmd c",
    "wincmd J",
    "wincmd o",
    "wincmd p",
    "wincmd r",
    "wincmd T",
    "wincmd w",
    "wincmd x",
    "windo normal! x",
    "syn match GA /a\\|n/ conceal cchar=*",
    "syn region GB start=/o/ end=/w/ fold keepend",
    "syn region GC start=/^/ end=/$/ contains=ALL concealends",
    "syn clear",
    "syn on",
    "set conceallevel=2 concealcursor=nvic",
    "silent! call prop_type_add('p', {'highlight': 'Search'})",
    "silent! call prop_type_add('q', {'highlight': 'Error', 'start_incl': 1, 'end_incl': 1, 'override': 1})",
    "silent! call prop_type_delete('q')",
    "silent! call prop_type_change('p', {'combine': 0, 'priority': 9})",
    "silent! call prop_add(line('.'), col('.'), {'type': 'p', 'text': 'inside a line that is longer'})",
    "silent! call prop_add(line('.'), 0, {'type': 'p', 'text': 'above', 'text_align': 'above', 'text_padding_left': 3})",
    "silent! call prop_add(1, 0, {'type': 'p', 'text': repeat('below é日', 30), 'text_align': 'below', 'text_wrap': 'wrap'})",
    "silent! call prop_add(line('$'), 0, {'type': 'p', 'text': repeat('after日', 30), 'text_wrap': 'wrap', 'text_padding_left': 90})",
    "silent! call prop_add(1, 0, {'type': 'p', 'text': 'right', 'text_align': 'right'})",
    "silent! call prop_add(1, 1, {'type': 'q', 'end_lnum': line('$'), 'end_col': 1})",
    "silent! call prop_add(line('.'), col('.'), {'type': 'q', 'length': 2, 'id': 3})",
    "silent! call prop_remove({'type': 'q'})",
    "silent! call prop_remove({'type': 'p', 'all': 1}, 1, 3)",
    "silent! call prop_clear(1, line('$'))",
    "let g:a = string(prop_find({'type': 'q'}, 'b')) . string(prop_list(1, {'end_lnum': -1}))",
    "%s/a/b\\rc/e",
    "s/\\n//e",
    "resize 5",
    "set signcolumn=number number",
    "set signcolumn=yes",
    "sign define a text=>> texthl=Search linehl=Visual numhl=Error culhl=Todo",
    "sign define b text=é",
    "sign jump 2 buffer=1",
    "sign place 1 line=1 name=a buffer=1",
    "sign place 2 line=3 name=b buffer=2",
    "sign place 2 line=99 name=b priority=20 buffer=1",
    "sign undefine a",
    "sign unplace *",
    "sign unplace 1",
    "set foldmethod=syntax",
    "call matchadd('Conceal', 'e', 10, -1, {'conceal': '-'})",
    "call clearmatches()",
    "call setqflist([{'bufnr': 1, 'lnum': 1}, {'bufnr': 2, 'lnum': 9}])",
    "call setqflist([], 'r')",
    "call setloclist(0, [{'bufnr': 1, 'lnum': 1}])",
    "copen",
    "lopen",
    "cclose",
    "cnext",
    "lnext",
    "cdo delete",
    "colder",
    "vimgrep /a/ %",
    "diffthis",
    "windo diffthis",
    "diffoff!",
    "diffsplit two",
    "set diff",
    "set diffopt=filler,linematch:20,closeoff",
    "set diffopt=context:0,hiddenoff",
    "%diffget",
    "diffget 2",
    "1,2diffput",
    "diffupdate!",
    "let g:a = diff_hlID(1, 1) + diff_filler(2)",
    "tabdo close!",
    "set spell",
    "set nospell",
    "windo set spell",
    "spellgood! seven",
    "spellwrong! one",
    "spellrare! five",
    "spellundo! one",
    "spelldump",
    "spellrepall",
    "set spelloptions=camel",
    "let g:a = spellbadword()",
    "let g:a = spellsuggest('fuor', 3)",
    "let g:j = job_start(['cat'], {'out_io': 'buffer', 'out_name': 'three', 'callback': {-> execute('bwipe!')}})",
    "let g:j = job_start(['cat'], {'out_io': 'buffer', 'out_buf': 1, 'close_cb': {-> execute('new')}})",
    "let g:j = job_start(['cat'], {'in_io': 'buffer', 'in_buf': 1, 'callback': {-> execute('1delete')}})",
    "let g:j = job_start(['true'], {'exit_cb': {-> execute('only!')}})",
    "call ch_sendraw(g:j, \"one\\ntwo\\n\")",
    "call ch_close_in(g:j)",
    "call ch_close(g:j)",
    "call job_stop(g:j)",
    "let g:a = ch_evalraw(g:j, \"x\\n\", {'timeout': 5})",
    "unlet g:j",
    "sleep 5m",
    "set buftype=prompt",
    "set buftype=prompt",
    "startinsert",
    "call prompt_setprompt('', 'é% ')",
    "call prompt_setcallback('', {-> execute('new')})",
    "call prompt_setcallback('', {t -> append(0, t)})",
    "call prompt_setinterrupt('', {-> execute('bwipe!')})",
    "normal! ]s1z=",
    "normal! 1z=",
    "let g:p = popup_create(['one', 'two é日', repeat('three ', 40)], {})",
    "let g:p = popup_create('x', {'line': 'cursor+1', 'col': 'cursor-2', 'border': [], 'title': 'T'})",
    "let g:p = popup_create(range(50)->map('string(v:val)'), {'pos': 'botright', 'line': 99, 'col': 3, 'maxheight': 4, 'resize': 1, 'close': 'button', 'padding': []})",
    "let g:p = popup_create(repeat(['é日'], 9), {'mask': [[1, -1, 1, 1], [2, 1, -3, -1]], 'minwidth': 999, 'minheight': 999, 'wrap': 0})",
    "let g:p = popup_create('', {'padding': [99, 99, 99, 99], 'border': [], 'tabpage': -1})",
    "let g:p = popup_create(1, {'line': 2, 'firstline': 3, 'zindex': 9})",
    "silent! let g:p = popup_create('at', {'textprop': 'q', 'pos': 'botleft', 'line': -1})",
    "let g:p = popup_menu(['a', 'b'], {'callback': {-> execute('new')}})",
    "let g:p = popup_dialog('?', {'filter': 'popup_filter_yesno', 'callback': {-> execute('bwipe!')}})",
    "let g:p = popup_atcursor('here', {'callback': {-> popup_clear()}})",
    "let g:p = popup_notification(['a', 'b'], {'time': 3})",
    "let g:p = popup_create('f', {'filter': {id, key -> popup_close(id)}, 'mapping': 0})",
    "let g:p = popup_create('f', {'filter': {id, key -> win_execute(id, 'normal! ' . key)}})",
    "silent! call popup_close(g:p)",
    "silent! call popup_hide(g:p) | call popup_show(g:p)",
    "silent! call popup_move(g:p, {'line': 9223372036854775807, 'col': -5, 'pos': 'center'})",
    "silent! call popup_setoptions(g:p, {'firstline': 99, 'cursorline': 1, 'scrollbar': 0})",
    "silent! call popup_settext(g:p, range(9)->map('string(v:val)'))",
    "silent! call popup_setbuf(g:p, 1)",
    "silent! call win_execute(g:p, 'normal! Gox')",
    "silent! call win_execute(g:p, 'close!')",
    "silent! call win_execute(g:p, 'new')",
    "silent! exe 'bwipe!' winbufnr(g:p)",
    "call popup_clear()",
    "call listener_add({b, s, e, a, all -> setline(1, string(all))})",
    "call listener_add({b, s, e, a, all -> execute('silent! new')}, bufnr('$'))",
    "silent! call listener_remove(1) | call listener_flush()",
    "call autocmd_add([#{event: ['TextChanged', 'CursorMoved'], pattern: '*', cmd: 'silent! call autocmd_delete([{}, #{event: \"*\"}])', group: 'r', replace: v:true}])",
    "call settagstack(win_getid(), #{items: [#{tagname: 'main', from: [9, 99, 99, 9], matchnr: 99}, #{tagname: '', from: [0, 0, 0, 0]}], curidx: 1})",
    "call settagstack(1, gettagstack()) | silent! tnext | silent! pop",
    "silent! call setcellwidths([[0x80, 0x10ffff, 2]])",
    "call setcellwidths([])",
    "silent! call assert_nobeep('normal! hhhh')",
    "call setcharsearch(#{char: 'é', forward: 0, until: 0}) | silent! normal! ;",
    "pedit two",
    "silent! pedit +99 %",
    "pclose!",
    "pbuffer 1",
    "silent! psearch /o/",
    "silent! ptag one",
    "silent! wincmd }",
    "silent! wincmd P",
    "wincmd z",
    "set previewwindow",
    "set previewheight=1",
    "set previewpopup=height:3,width:9",
    "set previewpopup=",
    "set completeopt=menuone,popup",
    "set completeopt=menuone,popuphidden,noselect",
    "set completeopt=menu,preview,longest",
    "set completepopup=height:1,width:3,border:off,align:item",
    "silent! call popup_settext(popup_findinfo(), ['a', 'b', 'c'])",
    "silent! call popup_close(popup_findinfo())",
    "silent! call popup_close(popup_findpreview())",
    "silent! call complete(1, [{'word': 'one', 'info': \"first\\nsecond\"}, {'word': 'two', 'info': 'x'}])",
    "echowindow 'one' | echowindow 'two'",
    "menu A.B.C :new<CR>",
    "amenu <silent> A.&D<Tab>key :bwipe!<CR>",
    "imenu A.E <Esc>dd",
    "amenu WinBar.One :close!<CR>",
    "amenu WinBar.Two :new<CR>",
    "nmenu 1.10 PopUp.New :new<CR>",
    "anoremenu PopUp.Sub.Wipe :bwipe!<CR>",
    "menu disable PopUp.New",
    "silent! aunmenu PopUp",
    "silent! aunmenu *",
    "silent! nunmenu WinBar.One",
    "silent! aunmenu WinBar",
    "silent! emenu A.B.C",
    "silent! emenu n A.D",
    "silent! popup PopUp",
    "silent! popup! A",
    "silent! popup PopUp | call append(0, 'after')",
    "set cmdheight=1",
    "set cmdheight=2",
    "set cmdheight=9",
    "silent! vertical copen",
    "silent! tab help",
    "silent! exe 'diffpatch' &runtimepath . '/patch'",
    "silent! call term_dumpload(&runtimepath . '/patch')",
    "let g:a = string(menu_info('A', 'a')) . string(menu_info(''))",
    "set mousemodel=popup_setpos",
    "silent! tmenu A.D tip",
    "set selection=exclusive",
    "set selection=old",
    "set selection=inclusive",
    "set iminsert=1",
    "set iminsert=0 imsearch=-1",
    "lmap o ö",
    "lmap <buffer> e <C-O>x",
    "set langmap=oj,ek",
    "set langmap=",
    "set lisp",
    "silent! ilist /o/",
    "silent! isplit /o/",
    "silent! djump /o/",
    "silent! checkpath!",
    "set include=^o define=^f",
    "%iput",
    "silent! uniq",
    "silent! uniq! /o/",
    "silent! options",
    "silent! intro",
    "syncbind",
    "set complete=.,w,b,u,t,i,kspell,ktwo,sone,d",
    "set ignorecase infercase",
    "let g:a = string(popup_list()) . popup_locate(3, 3) . screenattr(2, 2) . string(getwininfo())",
];

/// Those that open, leave, and close windows, and change no text that was there before.
const QUIET: &[&str] = &[
    "silent! options",
    "silent! vertical options",
    "silent! spelldump",
    "silent! copen",
    "silent! vertical copen",
    "silent! lopen",
    "cclose",
    "silent! lclose",
    "silent! cwindow",
    "silent! help",
    "silent! tab help",
    "helpclose",
    "silent! pedit two",
    "pclose",
    "silent! psearch /o/",
    "silent! exe 'diffpatch' &runtimepath . '/patch'",
    "silent! call term_dumpload(&runtimepath . '/patch')",
    "silent! diffsplit two",
    "silent! diffoff!",
    "silent! intro",
    "new",
    "vnew",
    "tabnew",
    "enew",
    "split",
    "vsplit",
    "split two",
    "sview",
    "silent! sbuffer 1",
    "silent! buffer 1",
    "silent! buffer 2",
    "silent! bnext",
    "exe bufnr('%') > 2 ? 'silent! bwipeout!' : ''",
    "silent! close",
    "silent! only",
    "silent! tabonly",
    "silent! tabclose",
    "silent! tabnext",
    "silent! wincmd J",
    "silent! wincmd P",
    "silent! wincmd T",
    "silent! wincmd p",
    "silent! wincmd w",
    "silent! wincmd x",
    "silent! wincmd z",
    "silent! call win_gotoid(win_getid(1))",
    "silent! call win_execute(win_getid(1), 'close')",
    "silent! call win_execute(win_getid(2), 'new')",
    "silent! call setloclist(0, [{'bufnr': 1, 'lnum': 1}])",
    "call setqflist([{'bufnr': 1, 'lnum': 1}, {'bufnr': 2, 'lnum': 9}])",
    "call setqflist([], 'r')",
    "silent! popup PopUp",
    "silent! popup PopUp | silent! wincmd w",
    "redraw",
    "set cmdheight=1",
    "set cmdheight=2",
    "set cmdheight=9",
    "set previewpopup=height:3,width:9",
    "set previewpopup=",
];
/// What is typed then. A click can come after each key, and a letter after that stands alone.
const QUIET_KEYS: &[&str] = &[
    "<e<e:wincmd p<c",
    "<e<e:wincmd w<c",
    "<e<e:wincmd s<c",
    "<e<e:wincmd v<c",
    "<e<e:wincmd c<c",
    "<e<e:wincmd o<c",
    "<e<e:wincmd T<c",
    "<e<e:wincmd x<c",
    "<e<e:wincmd z<c",
    "gt",
    "j",
    "k",
    "G",
    "gg",
    "<f",
    "<e",
    "<e<e",
    "v",
    "V",
    "Z",
    "Q",
    "<e<eq:<wc",
    "<e<e:popup PopUp<c",
    "<e<e:popup PopUp<cjk",
    "<e<e:popup PopUp<cj<e",
    "<e<e:options<c",
    "<e<e:copen<c",
    "<e<e:help<c",
    "<e<e:spelldump<c",
];

/// What someone types. A letter after < names a special key.
const KEYS: &[&str] = &[
    "<wz",
    "<w}",
    "<wg}",
    "<wP",
    "<wi",
    "<wd",
    "]i",
    "]<i",
    "[<d",
    "[D",
    ":emenu <t<t<c",
    ":emenu A.<t",
    ":popup PopUp<c",
    ":popup PopUp<cj<c",
    ":popup PopUp<ckk<e",
    ":popup PopUp<cn",
    "i<^a<^",
    "/<^o<c",
    "ve",
    "vhd",
    "v$y",
    "gvc<e",
    "<vj$d",
    "i<x<K",
    "i<x<T<n",
    "io<x<i<n<n",
    "io<x<i<x<i",
    "if<x<d<x<d",
    "i<x<]",
    "io<n<n<e",
    "o(a (b<cc<e",
    "<wN",
    "<w.",
    "<w\"a",
    "<w\"=1+1<c",
    "<\\<n",
    "<w:q!<c",
    "<w<c",
    "<w<w",
    "0",
    "$",
    "G",
    "gg",
    "j",
    "k",
    "w",
    "b",
    "x",
    "dd",
    "p",
    "P",
    "u",
    "<r",
    ".",
    "J",
    "~",
    "3j",
    "2dd",
    "yy",
    "ma",
    "'a",
    "`a",
    "D",
    "cwab<e",
    "ia b<e",
    "A<ta<e",
    "ofoo<e",
    "Obar<e",
    "Rxy<b<b<e",
    "iab",
    "A(",
    "o",
    "R",
    "i<n",
    "i<n<n<y",
    "i<x<l",
    "i<x<n<p",
    "i<x<u<n<e",
    "i<o<e",
    "i<ox",
    "i<oj",
    "i<r=",
    "i<r=1<c",
    "i<w<u<e",
    "<e",
    "<e",
    "<c",
    "ifoo<c",
    "i<wk",
    "ix<c<w<wdd",
    "<x<c",
    "v",
    "V",
    "<v",
    "vj",
    "Vjd",
    "<vjlA-<e",
    "vG$",
    "gv",
    "vy",
    "vu",
    "v:",
    "o",
    "gh",
    "gHx",
    "<g",
    "<f",
    "<b",
    "<d",
    "z<c",
    "zz",
    "zt",
    "zfj",
    "z=",
    "z=2<c",
    "z=1<c",
    "2z=",
    "zG",
    "zW",
    "viwzW",
    "zuG",
    "zuW",
    "]s",
    "[s",
    "3]S",
    "d]s",
    "A<xs",
    "A<xs<n<e",
    "afuor<x<s<p<y",
    "do",
    "dp",
    "2do",
    "]c",
    "[c",
    "<e]c",
    "9[c",
    "zo",
    "zE",
    "zR",
    "zM",
    "n",
    "*",
    "/a<c",
    "?b<c",
    "/o<c",
    "d/o<c",
    "qaxq",
    "@a",
    "@@",
    "<ws",
    "<wv",
    "<ww",
    "<wW",
    "<wc",
    "<wo",
    "<wT",
    "<wj",
    "<wk",
    "<w=",
    "<w_",
    "<wx",
    "<wr",
    "<wH",
    "<wn",
    "<wp",
    "<w|",
    "2<w+",
    "gt",
    "gT",
    "g<t",
    "2gt",
    "<o",
    "<i",
    "g;",
    "g,",
    ":",
    ":<c",
    ":<k",
    ":<k<k<c",
    ":<k<j",
    ":s<t",
    ":se<t<t",
    ":e t<t<n<p",
    ":<t<t<b<c",
    ":b <t<t<c",
    ":<r=1<c",
    ":<f",
    "q:",
    "q:k<c",
    "q:dd<c",
    "q:<wc",
    "q/",
    "/<k<c",
    "/<k<k<k",
    ":new<c",
    ":tabnew<c",
    ":sp two<c",
    ":vs<c",
    ":e! one<c",
    ":bn!<c",
    ":bp!<c",
    ":bd!<c",
    ":close!<c",
    ":tabc!<c",
    ":tabo!<c",
    ":on!<c",
    ":q!<c",
    ":undo<c",
    ":%d<c",
    ":s/a/b/gc<c",
    "y",
    "n",
    "a",
    "q",
    ":%s/o/&&/gc<c",
    ":startinsert<c",
    ":set nowrap list<c",
    ":set wrap nolist<c",
    ":norm Qx<c",
    ":windo norm! x<c",
    ":tabdo norm! x<c",
    ":bufdo norm! x<c",
    ":g/o/d<c",
    "Q",
    "iQQ",
    ":Q",
    "Z",
    "iZ",
    "gQ",
    "&",
    "g&",
    "<a",
    "!",
    "=",
    "=j",
    "gqj",
    "gUU",
    "g??",
    ">>",
    "3>j",
    "=G",
    "gqG",
    ":Q <t<t<c",
    "cc",
    "S",
    "C",
    "ci(",
    "daw",
    "vip",
    "viw",
    "%",
    "f(",
    ";",
    ",",
    "tao",
    "H",
    "M",
    "L",
    "<y",
    "<x",
    "<e<e",
];

/// The keys of such a text.
fn typed(text: &str) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        let special = if b == b'<' { bytes.next() } else { None };
        keys.push(match special {
            None => Key::Byte(b),
            Some(b'e') => Key::Escape,
            Some(b'c') => Key::Enter,
            Some(b't') => Key::Byte(b'\t'),
            Some(b'k') => Key::Up,
            Some(b'j') => Key::Down,
            Some(b'b') => Key::Backspace,
            Some(letter) => Key::Byte(letter & 0x1f),
        });
    }
    keys
}

/// What the terminal says of the mouse: a button goes down, moves, or up, or the wheel turns, also
/// where the screen was before it became smaller.
fn report(random: &mut Random, buttons: &[u8]) -> Vec<u8> {
    let button = random.one(buttons);
    let up = random.one(&[b'M', b'm']);
    let (rows, cols) = random.one(&[(24, 40), (24, 80), (99, 999), (3, 9)]);
    let (row, col) = (random.below(rows) + 1, random.below(cols) + 1);
    said(format!("mouse {button} {row} {col} {}", char::from(up)));
    format!("\x1b[<{button};{col};{row}{}", char::from(up)).into_bytes()
}
const BUTTONS: &[u8] = &[0, 0, 0, 2, 2, 2, 32, 34, 34, 64, 65, 1];
/// Without the button that puts a text in.
const QUIET_BUTTONS: &[u8] = &[0, 0, 2, 2, 2, 32, 34, 34, 64, 65];

/// Who answers what a command asks, and does something with the menus of functions.
struct Person {
    random: RefCell<Random>,
    size: Cell<(usize, usize)>,
    gone: Cell<bool>,
}

impl Person {
    fn one<T: Copy>(&self, of: &[T]) -> T {
        self.random.borrow_mut().one(of)
    }
}
impl Asks for Person {
    fn ask(&self, _: &[u8], _: &Opener) -> Answer {
        self.one(&[Answer::Edit, Answer::OnlyRead, Answer::Quit, Answer::Abort])
    }
    fn choose(&self, question: &[u8], _: &str, letters: &[u8]) -> Option<u8> {
        let at = self.random.borrow_mut().below(letters.len() + 1);
        let answer = letters.get(at).copied();
        let question = String::from_utf8_lossy(question);
        said(format!(
            "asked {question:?}, answered {:?}",
            answer.map(char::from)
        ));
        answer
    }
    fn agree(&self, _: &[u8], _: &str) -> (bool, String) {
        (self.one(&[false, true]), String::new())
    }
    fn warn(&self, text: &[u8], keys: &str, letters: &[u8]) -> (Option<u8>, bool) {
        (self.choose(text, keys, letters), false)
    }
    fn key(&self, wait: bool) -> Vec<u8> {
        let key = self.one(&[&b"x"[..], b"\x1b", b"\r", b"j"]);
        if wait { key } else { b"" }.to_vec()
    }
    fn size(&self) -> (usize, usize) {
        self.size.get()
    }
    fn press(&self, _: Option<Duration>) -> Press {
        let what = self.random.borrow_mut().below(12);
        let press = match what {
            0..=3 => Press::Mouse(report(&mut self.random.borrow_mut(), QUIET_BUTTONS)),
            4..=7 => Press::Key(
                self.one(&[&b"j"[..], b"j", b"k", b"x", b"\r", b"\x1b"])
                    .to_vec(),
            ),
            8 | 9 => {
                let (rows, cols) = self.one(&[(24, 80), (10, 30), (3, 80), (2, 5), (1, 1)]);
                self.size.set((rows, cols));
                Press::Screen(rows, cols)
            }
            10 => Press::Nothing,
            _ => {
                self.gone.set(self.one(&[false, true]));
                Press::Gone
            }
        };
        said(format!("menu {press:?}"));
        press
    }
    fn stopped(&self) -> bool {
        self.gone.take()
    }
}

struct Round {
    vi: Visual,
    random: Random,
    /// The texts that nobody edits, in the rounds of which that is true.
    texts: Option<String>,
    /// The keys that are still to come.
    keys: std::collections::VecDeque<Key>,
}

impl Round {
    /// A command line from the outside, as a startup file has it.
    fn run(&mut self, line: &str) {
        said(format!(":{line}"));
        let _ = self.vi.run_quietly(line.as_bytes(), &mut Vec::new());
    }
    fn start(seed: u64) -> Self {
        let mut round = Self {
            vi: edit(
                b"one two (three)\n\tfour\nfive\n\n  six\nseven o\nlast",
                b"",
            ),
            random: Random(seed),
            texts: None,
            keys: Default::default(),
        };
        let quiet = seed % 3 == 0;
        round.vi.editor.asker = Some(Rc::new(Person {
            random: RefCell::new(Random(seed + 1)),
            size: Cell::new((24, 80)),
            gone: Cell::new(false),
        }));
        // Nothing of this may reach a file of the user who runs it.
        round.run("set noswapfile directory= viminfo= undodir= updatetime=0 shell=false");
        // And so is it with the files that an answer to a question would save.
        round.run("set nowrite");
        round.run("set laststatus=2 title ruler mouse=a");
        let words = std::env::temp_dir().join(format!("vi-words-{}", std::process::id()));
        let _ = std::fs::create_dir_all(words.join("spell"));
        let _ = std::fs::write(
            words.join("spell/xx.aff"),
            "SFX A Y 1\nSFX A 0 s .\nREP 1\nREP fuor four\n",
        );
        let _ = std::fs::write(
            words.join("spell/xx.dic"),
            "5\none/A\ntwo\nfour/A\nlast\nsix o\n",
        );
        let _ = std::fs::write(
            words.join("patch"),
            "--- a\n+++ b\n@@ -3,1 +3,1 @@\n-five\n+5\n",
        );
        round.run(&format!("set runtimepath={} spelllang=xx", words.display()));
        if round.random.below(2) == 0 {
            round.run("set spell");
        }
        let menus = quiet || round.random.below(2) == 0;
        if menus {
            round.run("set mousemodel=popup_setpos");
            round.run("nmenu 1.10 PopUp.New :new<CR>");
            round.run("vmenu PopUp.New <Esc>:silent! close<CR>");
            round.run("amenu PopUp.Sub.Go :silent! wincmd p<CR>");
        }
        if quiet {
            round.run("noremap Q <Nop>");
            round.run("noremap Z <Nop>");
            round.run("set hidden modified");
            round.run("split two");
            round.run("call setline(1, ['a text', 'of two lines'])");
            round.run("call setqflist([{'bufnr': 1, 'lnum': 1}])");
            round.texts = Some(round.texts_now());
        }
        if menus {
            let event = round.random.one(EVENTS);
            round.run(&format!("autocmd {event} * ++once silent! popup PopUp"));
            round.run("function! Ask(...)\nsilent! popup PopUp\nredraw\nendfunction");
            let wait = round.random.below(9);
            round.run(&format!("call timer_start({wait}, 'Ask', {{'repeat': 3}})"));
        }
        for line in ["split two", "vsplit", "tabnew three", "split", "tabfirst"] {
            if round.random.below(3) > 0 {
                round.run(line);
            }
        }
        for _ in 0..1 + round.random.below(8) {
            round.set_trap();
        }
        round
    }
    fn command(&mut self) -> &'static str {
        let commands = self.texts.as_ref().map_or(COMMANDS, |_| QUIET);
        self.random.one(commands)
    }
    /// What the first two files hold.
    fn texts_now(&mut self) -> String {
        const SAY: &[u8] = b"echo string(map([1, 2], '[getbufline(v:val, 1, \"$\"), \
            getbufvar(v:val, \"&modified\"), undotree(v:val).seq_last]'))";
        let mut said = Vec::new();
        // As when a key was typed after the one that ended everything.
        self.vi.editor.aborted = false;
        let ran = self.vi.run_quietly(SAY, &mut said);
        format!("{ran:?} {}", String::from_utf8_lossy(&said))
    }
    /// Let an event, a timer, a mapping, or an option run one of the commands.
    fn set_trap(&mut self) {
        let command = self.command();
        let quoted = command.replace('\'', "''");
        let nested = self.random.one(&["", "++nested ", "++once "]);
        let line = match self.random.below(18) {
            // What the command says would be typed.
            1..=3 if self.texts.is_some() => format!("nnoremap Q <Cmd>{command}<CR>"),
            16 => {
                format!("let g:j = job_start(['true'], {{'exit_cb': {{-> execute('{quoted}')}}}})")
            }
            17 => format!("call prompt_setcallback('', {{-> execute('{quoted}')}})"),
            12 => {
                let option =
                    self.random
                        .one(&["statusline", "tabline", "rulerformat", "titlestring"]);
                format!(
                    "let &{option} = '%{{execute(''{}'')}}%l'",
                    quoted.replace('\'', "''")
                )
            }
            13 => {
                let option = self.random.one(&["foldexpr", "indentexpr", "formatexpr"]);
                format!(
                    "let &{option} = 'execute(''{}'')'",
                    quoted.replace('\'', "''")
                )
            }
            14 => format!("let &completefunc = {{-> [execute('{quoted}'), 'one']}}"),
            15 => format!("command! -nargs=* -complete=custom,Give Q {command}"),
            0 => format!("call timer_start(0, {{-> execute('{quoted}')}})"),
            1 => format!("nnoremap <expr> Q execute('{quoted}')[9:]"),
            2 => format!("inoremap <expr> Q execute('{quoted}')[9:]"),
            3 => format!("cnoremap <expr> Q execute('{quoted}')[9:]"),
            4 => format!("noremap Z <Cmd>{command}<CR>"),
            5 => format!("inoremap Z <Cmd>{command}<CR>"),
            6 => format!("noremap! Q <Cmd>{command}<CR>"),
            7 => format!(
                "set operatorfunc={{->execute('{}')}}",
                quoted.replace(' ', "\\ ")
            ),
            _ => {
                let event = self.random.one(EVENTS);
                format!("autocmd {event} * {nested}{command}")
            }
        };
        self.run(&line);
    }
    fn draw(&mut self) {
        let rows = self.random.one(&[24, 24, 24, 10, 5, 3, 2, 1]);
        let cols = self.random.one(&[80, 80, 80, 30, 12, 5, 1]);
        said(format!("frame {rows} {cols}"));
        self.vi.frame(rows, cols);
        if self.random.below(4) == 0 {
            self.vi.fire("VimResized", &mut Vec::new());
            self.vi.frame(rows, cols);
        }
    }
    /// One turn of the loop that the screen has.
    fn step(&mut self) {
        let out = &mut Vec::new();
        match self.random.below(26) {
            24 | 25 => {
                let buttons = self.texts.as_ref().map_or(BUTTONS, |_| QUIET_BUTTONS);
                let report = report(&mut self.random, buttons);
                if let Some(key) = self.vi.mouse_key(&report) {
                    self.vi.touched();
                    self.vi.key(key, out);
                    self.vi.look_around(out);
                }
            }
            0 => self.set_trap(),
            1 => {
                let command = self.command();
                self.run(command);
            }
            2 if self.random.below(4) == 0 => self.run("autocmd!"),
            2 => {
                said("jobs".into());
                self.vi.pass_jobs(out);
            }
            3 | 4 => self.draw(),
            5 => {
                said("rest".into());
                self.vi.watch_rest(out);
            }
            6..=8 => {
                said("time".into());
                self.vi.pass_time(out);
            }
            _ => {
                if self.keys.is_empty() {
                    let keys = self.texts.as_ref().map_or(KEYS, |_| QUIET_KEYS);
                    let keys = self.random.one(keys);
                    self.keys.extend(typed(keys));
                }
                while let Some(key) = self.keys.pop_front() {
                    said(format!("key {key:?}"));
                    self.vi.touched();
                    self.vi.key(key, out);
                    self.vi.look_around(out);
                    self.vi.editor.keep_copy(1);
                    // Half of a command, and then a click, can be another one, which edits.
                    if self.texts.is_none() {
                        break;
                    }
                }
            }
        }
        if let Some(pager) = &self.vi.pager {
            let _ = self.vi.paged(pager, 24, 80);
            self.vi.pager = None;
        }
        if self.texts.is_some() && !self.vi.editor.done() {
            let now = self.texts_now();
            assert_eq!(
                Some(now),
                self.texts,
                "a text that nobody edited is another one"
            );
        }
    }
}

fn tell_story() {
    if let Ok(story) = STORY.try_lock() {
        bu_sys::eprintln!("{}", story.join("\n"));
    }
}
/// Say the seed and the steps of a round that ends in a panic, or whose last step takes long.
pub(super) fn watch(long: bool) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            usual(info);
            tell_story();
        }));
    });
    let steps = || STORY.lock().map(|story| story.clone()).unwrap_or_default();
    if long {
        std::thread::spawn(move || loop {
            let before = steps();
            std::thread::sleep(std::time::Duration::from_secs(20));
            if !before.is_empty() && steps() == before {
                bu_sys::eprintln!("This step does not end:");
                tell_story();
                std::process::exit(3);
            }
        });
    }
}

#[test]
fn nothing_that_a_command_takes_away_ends_the_editor() {
    let _turn = took_turn();
    // Events in events go ten deep, for which the stack of a test's thread is too small. This
    // much the first thread of a program has.
    let rounds = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(rounds);
    assert!(rounds.is_ok_and(|rounds| rounds.join().is_ok()));
}

fn rounds() {
    let given = |name| std::env::var(name).ok()?.parse::<u64>().ok();
    let (seconds, first) = (given("RANDOM_SECONDS"), given("RANDOM_SEED"));
    watch(seconds.is_some());
    let start = Instant::now();
    for round in 0.. {
        match seconds {
            Some(seconds) if start.elapsed().as_secs() >= seconds => break,
            None if round >= ROUNDS => break,
            _ => {}
        }
        let seed = first.unwrap_or(1) + round;
        ended();
        said(format!("RANDOM_SEED={seed}"));
        let mut round = Round::start(seed);
        for _ in 0..STEPS {
            if round.vi.editor.done() {
                break;
            }
            round.step();
        }
    }
    let _ = std::fs::remove_dir_all(
        std::env::temp_dir().join(format!("vi-words-{}", std::process::id())),
    );
    ended();
}
