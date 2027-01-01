//! Commands of events that go elsewhere while a command opens a window for its own text. What it
//! writes never goes into a text of the user's.
use super::odd_tests::{holds, with_file};
use std::fs;

/// Do(command) runs a command while the first or the second event of a kind does
/// something else with the windows, and looks at the user's text after each.
const SCRIPT: &str = "set hidden nomore report=99 rtp=@/ viminfo= noswapfile\n\
    call writefile(['a', 'b'], '@/other')\n\
    call writefile(['help of one *one*', 'x'], '@/doc/one.txt')\n\
    call writefile(['--- a', '+++ b', '@@ -1 +1 @@', '-two', '+2'], '@/patch')\n\
    call writefile(['word'], '@/words')\n\
    silent mkspell! @/spell/xx @/words\n\
    silent helptags @/doc\n\
    set spelllang=xx\n\
    let [g:user, g:last] = [bufnr('%'), 1]\n\
    function! Window()\n\
    let names = ['&wrap', '&spell', '&previewwindow', '&winfixheight', '&foldmethod', '&number']\n\
    return map(names, 'getwinvar(win_id2win(g:home), v:val)')\n\
    endfunction\n\
    function! State()\n\
    let names = ['&modified', '&buftype', '&bufhidden', '&filetype', '&modifiable', '&readonly',\n\
    \\ '&buflisted', '&textwidth', '&swapfile', '&undolevels', '&spelllang']\n\
    let tree = undotree(g:user)\n\
    return [bufname(g:user), getbufline(g:user, 1, '$'), tree.seq_cur, tree.seq_last,\n\
    \\ map(copy(names), 'getbufvar(g:user, v:val)')]\n\
    endfunction\n\
    function! Act(what)\n\
    let g:left -= 1\n\
    if g:left == 0\n\
    if a:what == 'wipe'\n\
    if bufnr('%') != g:user\n\
    silent! execute 'bwipe!' bufnr('%')\n\
    endif\n\
    else\n\
    silent! execute a:what\n\
    endif\n\
    endif\n\
    endfunction\n\
    function! Clean()\n\
    autocmd! Test\n\
    silent! tabonly!\n\
    silent! pclose!\n\
    execute 'buffer!' g:user\n\
    silent! only!\n\
    for b in range(g:last, bufnr('$'))\n\
    if b != g:user && bufexists(b)\n\
    silent! execute 'bwipe!' b\n\
    endif\n\
    endfor\n\
    let g:last = bufnr('$')\n\
    setlocal wrap& spell& previewwindow& winfixheight& diff& foldmethod& scrollbind& cursorbind&\n\
    setlocal foldcolumn& foldlevel& foldenable&\n\
    endfunction\n\
    augroup Test\n\
    augroup END\n\
    function! Do(command)\n\
    let before = State()\n\
    for event in ['BufWinEnter', 'BufEnter', 'WinEnter', 'WinNew']\n\
    for act in ['wincmd p', 'close', 'wipe', 'only!', 'buffer ' . g:user]\n\
    for left in [1, 2]\n\
    for many in [0, 1]\n\
    if many\n\
    split @/other\n\
    wincmd p\n\
    endif\n\
    let [g:left, g:home] = [left, win_getid()]\n\
    execute 'autocmd Test' event '* call Act(\"' . act . '\")'\n\
    let g:what = join([a:command, event, act, left, many], ', ')\n\
    silent! execute a:command\n\
    call Is([g:what, State()], [g:what, before])\n\
    if a:command !~ 'diff'\n\
    if winbufnr(win_id2win(g:home)) == g:user\n\
    call Is([g:what, Window()], [g:what, [1, 0, 0, 0, 'manual', 0]])\n\
    endif\n\
    endif\n\
    let g:count += 1\n\
    call Clean()\n\
    endfor\n\
    endfor\n\
    endfor\n\
    endfor\n\
    endfunction\n\
    function! All()\n\
    call setqflist([{'filename': '@/other', 'lnum': 1, 'text': 'x'}])\n\
    let g:count = 0\n\
    let commands = COMMANDS\n\
    for command in commands\n\
    call Do(command)\n\
    endfor\n\
    call Is(g:count, 80 * len(commands))\n\
    endfunction\n";

fn stays(name: &str, text: &[u8], start: &str, commands: &str) {
    with_file(name, text, |e, dir| {
        fs::create_dir(dir.join("spell")).unwrap();
        fs::create_dir(dir.join("doc")).unwrap();
        e.frame(24, 80);
        let script = [&SCRIPT.replace("COMMANDS", commands), start, "call All()\n"].concat();
        holds(e, dir, &script);
    });
}

const LISTS: &str =
    "['copen', 'vertical copen', 'cwindow', 'call setloclist(0, getqflist()) | lopen', \
    'copen | cclose | copen']";
const TEXTS: &str = "['options', 'spelldump', 'diffpatch @/patch', \
    'call term_dumpload(\"@/other\")', 'intro', 'new', 'vnew', 'tabnew', 'sview @/other', \
    'diffsplit @/other']";
const SHOWN: &str = "['help one', 'help one | wincmd p | help one', 'pedit @/other', \
    'pedit +2 @/other | pedit @/words', 'tab help one', 'view @/other', 'split @/other']";
/// A text that is changed, and one that has nothing but its undo.
const CHANGED: &str = "call setline(1, ['two', 'three'])\n";
const EMPTY: &str = "call setline(1, 'two')\nsilent undo\nset nomodified\n";

#[test]
fn a_list_of_errors_leaves_the_text_of_the_user() {
    stays("lists-changed", b"one\n", CHANGED, LISTS);
    stays("lists-empty", b"", EMPTY, LISTS);
}
#[test]
fn a_text_that_a_command_makes_leaves_that_of_the_user() {
    stays("texts-changed", b"one\n", CHANGED, TEXTS);
}
#[test]
fn help_and_the_preview_leave_the_text_of_the_user() {
    stays("shown-changed", b"one\n", CHANGED, SHOWN);
}
#[test]
fn the_options_leave_an_empty_text_of_the_user() {
    stays("texts-empty", b"", EMPTY, "['options', 'spelldump']");
}
