//! The ex commands that Vim has and POSIX does not: its reference manual, index.txt.
use super::{
    address::number,
    arguments::Arguments,
    buffer::{folds::Turn, Text},
    buffers::{Deletion, Each, Leaving, List, Step},
    compare::Compare,
    errors::{Errors, Origin, To},
    events::Events,
    folders::Reach,
    help::Help,
    includes::Matches,
    maps::{self, MapCommand, Side as Place, Size, WindowCommand},
    menus::{self, Menus},
    modifiers::Modifier,
    pattern::Pattern,
    picks::{Picking, Shows},
    preview::Preview,
    seen,
    sessions::Saved,
    settings::Scope,
    spell::{Say, Spell},
    tabs::Tabs,
    tags::Tags,
    windows::Opens,
    Editor, Input, RegisterShape, Result, Spot, ADDRESS, WRITE,
};
use bu_bytes::ByteSlice;
use bu_collate::Collation;
use std::{cmp::Ordering, io::Write, os::unix::ffi::OsStrExt, rc::Rc};

/// Text at a side of a line's width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Side {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum More {
    Map(MapCommand),
    Normal,
    /// Make a fold of lines, open or close those of lines, or run a command for each line that
    /// is in a closed one, or in none.
    Fold,
    TurnFolds {
        open: bool,
    },
    DoInFolds {
        closed: bool,
    },
    Sort,
    /// Leave out lines that are like the one before.
    Unique,
    Language,
    Behave,
    /// :echowindow with a number of seconds in front of it.
    EchoWindow,
    FixDelete,
    /// :loadkeymap.
    LoadKeymap,
    BindScroll,
    Introduce,
    Options,
    /// Show a folder, with this command.
    Explore(&'static str),
    Align(Side),
    Retab,
    Registers,
    Marks,
    DeleteMarks,
    Undo,
    Changes,
    Earlier,
    Later,
    WriteAll,
    WriteQuitAll,
    QuitAll,
    /// End with an exit status of its own, and without saving anything.
    Fail,
    Update,
    SaveAs,
    New,
    Previous,
    First,
    Last,
    WriteNext,
    WritePrevious,
    /// Open windows for files of the lists.
    Opens(Opens),
    SplitTag(Tags),
    /// The commands of the preview window, in preview.rs.
    Preview(Preview),
    /// Looking for something in the files that this one includes, in includes.rs. With `true` it is
    /// a definition.
    Included(Matches, bool),
    CheckPath,
    /// Go to a buffer by its number or its name, or list them.
    Buffer,
    Step(Step),
    Buffers,
    AddBuffer,
    AddAlternate,
    DeleteBuffer(Deletion),
    Hide,
    /// Run a command in each file of a list.
    Each(List),
    Arguments(Arguments),
    View,
    /// Make a window, for another file if there is an argument.
    Split {
        across: bool,
        view: bool,
    },
    /// Make a window for a new text.
    SplitNew {
        across: bool,
    },
    SplitBuffer,
    Runtime,
    /// :packadd, :packloadall, and :compiler.
    Package,
    Packages,
    Compiler,
    /// A command whose window comes at some place.
    Placed(Place),
    Beside,
    Close,
    Only,
    Resize,
    WindowKey,
    EachWindow,
    Tab(Tabs),
    Tag(Tags),
    /// Open a file that the option path leads to, in this window or in another.
    Find {
        split: bool,
    },
    Set(Scope),
    /// Look whether other programs changed the files that are open.
    CheckTime,
    /// A command with expressions, which script.rs runs.
    Scripted,
    /// The commands that run by themselves, for events and for the types of files, and those
    /// of the user's own.
    Events(Events),
    Messages,
    /// Start to insert, or stop that: the keys that do it.
    Start(u8, u8),
    /// Go to another folder in this window or this page only.
    Folder(Reach),
    Redirect,
    Sleep,
    Character,
    ForgetJumps,
    /// List the places of jumps or of changes.
    Places {
        changes: bool,
    },
    /// Go to a byte of the text.
    GoTo,
    /// Make the next change a part of the last one.
    JoinChanges,
    /// Read or write what stays from one session to the next.
    Memory {
        write: bool,
    },
    Menu(Menus),
    OldFiles,
    CopyName,
    /// Run another command in some other way.
    Before(Modifier),
    /// :substitute, with the option magic on or off.
    Substitute {
        magic: bool,
    },
    Encoding,
    Redraw,
    History,
    Directory,
    Digraphs,
    Nothing,
    /// The colors of code and of the screen, in colors.rs.
    Colors(Colors),
    Help(Help),
    /// The lists of errors, in errors.rs: the quickfix list, or a location list.
    Errors(Errors, bool),
    /// Signs beside the lines, in signs.rs.
    Sign,
    /// A program in a window, in terminal/command.rs.
    Terminal,
    Spell(Spell),
    /// Texts that are compared, in compare.rs.
    Compare(Compare),
    /// Sessions and views, in sessions.rs.
    Saved(Saved),
    /// Refused, with the reason.
    Refused(&'static str),
    /// A command of Vim9 script, with what is wrong with it outside of that.
    Newer(&'static str),
}

/// The commands of the colors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Colors {
    Syntax,
    Highlight,
    Scheme,
    Match,
    /// Whether the other one of a pair of brackets stands out.
    Brackets(bool),
}

pub(crate) const SCRIPT: &str = "This command of Vim's script language is not here";
const NEWER_COMMAND: &str = "E476: Invalid command:";
const NEWER_CLASS: &str = "E1316: Class can only be defined in Vim9 script";
/// Measured: what Vim says without the language.
pub(crate) const LANGUAGE: &str = "E319: Sorry, the command is not available in this version";

/// A command's name, how short it can be, and what it is.
pub(crate) const COMMANDS: &[(&str, usize, More)] = &[
    ("normal", 4, More::Normal),
    ("sort", 3, More::Sort),
    ("uniq", 3, More::Unique),
    ("language", 3, More::Language),
    ("behave", 2, More::Behave),
    ("fixdel", 3, More::FixDelete),
    ("loadkeymap", 5, More::LoadKeymap),
    ("syncbind", 4, More::BindScroll),
    ("intro", 3, More::Introduce),
    ("options", 3, More::Options),
    ("Explore", 2, More::Explore("edit")),
    ("Sexplore", 2, More::Explore("split")),
    ("Vexplore", 2, More::Explore("vsplit")),
    ("Texplore", 2, More::Explore("tabedit")),
    ("left", 2, More::Align(Side::Left)),
    ("center", 2, More::Align(Side::Center)),
    ("right", 2, More::Align(Side::Right)),
    ("retab", 3, More::Retab),
    ("registers", 3, More::Registers),
    ("display", 2, More::Registers),
    ("marks", 5, More::Marks),
    ("delmarks", 4, More::DeleteMarks),
    ("undo", 1, More::Undo),
    ("undolist", 5, More::Changes),
    ("earlier", 2, More::Earlier),
    ("later", 3, More::Later),
    ("wall", 2, More::WriteAll),
    ("wqall", 3, More::WriteQuitAll),
    ("xall", 2, More::WriteQuitAll),
    ("qall", 2, More::QuitAll),
    ("quitall", 5, More::QuitAll),
    ("buffer", 1, More::Buffer),
    ("bnext", 2, More::Step(Step::Next)),
    ("bprevious", 2, More::Step(Step::Previous)),
    ("bNext", 2, More::Step(Step::Previous)),
    ("bfirst", 2, More::Step(Step::First)),
    ("brewind", 2, More::Step(Step::First)),
    ("blast", 2, More::Step(Step::Last)),
    ("bmodified", 2, More::Step(Step::Modified)),
    ("buffers", 7, More::Buffers),
    ("files", 5, More::Buffers),
    ("ls", 2, More::Buffers),
    ("badd", 3, More::AddBuffer),
    ("balt", 4, More::AddAlternate),
    ("bdelete", 2, More::DeleteBuffer(Deletion::Delete)),
    ("bwipeout", 2, More::DeleteBuffer(Deletion::Wipe)),
    ("bunload", 3, More::DeleteBuffer(Deletion::Unload)),
    ("hide", 3, More::Hide),
    ("bufdo", 5, More::Each(List::Buffers)),
    ("argdo", 5, More::Each(List::Arguments)),
    ("cquit", 2, More::Fail),
    ("argument", 4, More::Arguments(Arguments::Go)),
    ("argadd", 4, More::Arguments(Arguments::Add)),
    ("argedit", 4, More::Arguments(Arguments::Edit)),
    ("argdelete", 4, More::Arguments(Arguments::Delete)),
    ("argdedupe", 6, More::Arguments(Arguments::Unique)),
    ("arglocal", 4, More::Arguments(Arguments::Own)),
    ("argglobal", 4, More::Arguments(Arguments::Shared)),
    ("view", 3, More::View),
    ("setlocal", 4, More::Set(Scope::Local)),
    ("setglobal", 4, More::Set(Scope::Global)),
    ("checktime", 6, More::CheckTime),
    ("update", 2, More::Update),
    ("saveas", 3, More::SaveAs),
    ("enew", 3, More::New),
    ("previous", 4, More::Previous),
    ("Next", 1, More::Previous),
    ("first", 3, More::First),
    ("last", 2, More::Last),
    ("wnext", 2, More::WriteNext),
    ("wNext", 2, More::WritePrevious),
    ("wprevious", 2, More::WritePrevious),
    ("sargument", 2, More::Opens(Opens::Argument)),
    ("snext", 2, More::Opens(Opens::Next)),
    ("sprevious", 3, More::Opens(Opens::Previous)),
    ("sNext", 2, More::Opens(Opens::Previous)),
    ("sfirst", 4, More::Opens(Opens::First)),
    ("srewind", 3, More::Opens(Opens::First)),
    ("slast", 3, More::Opens(Opens::Last)),
    ("sbnext", 3, More::Opens(Opens::Buffer(Step::Next))),
    ("sbprevious", 3, More::Opens(Opens::Buffer(Step::Previous))),
    ("sbNext", 3, More::Opens(Opens::Buffer(Step::Previous))),
    ("sbfirst", 3, More::Opens(Opens::Buffer(Step::First))),
    ("sbrewind", 3, More::Opens(Opens::Buffer(Step::First))),
    ("sblast", 3, More::Opens(Opens::Buffer(Step::Last))),
    ("sbmodified", 3, More::Opens(Opens::Buffer(Step::Modified))),
    ("all", 2, More::Opens(Opens::Arguments)),
    ("sall", 3, More::Opens(Opens::Arguments)),
    ("ball", 2, More::Opens(Opens::Buffers { loaded: false })),
    ("sball", 3, More::Opens(Opens::Buffers { loaded: false })),
    ("unhide", 3, More::Opens(Opens::Buffers { loaded: true })),
    ("sunhide", 3, More::Opens(Opens::Buffers { loaded: true })),
    ("drop", 2, More::Opens(Opens::Drop)),
    ("let", 3, More::Scripted),
    ("messages", 3, More::Messages),
    ("silent", 3, More::Before(Modifier::Silent)),
    ("unsilent", 3, More::Before(Modifier::Unsilent)),
    ("confirm", 4, More::Before(Modifier::Confirm)),
    ("browse", 3, More::Before(Modifier::Browse)),
    ("noautocmd", 3, More::Before(Modifier::NoEvents)),
    ("legacy", 3, More::Before(Modifier::Plain("legacy"))),
    ("keepmarks", 3, More::Before(Modifier::Plain("keepmarks"))),
    ("horizontal", 3, More::Before(Modifier::Plain("horizontal"))),
    ("keepalt", 5, More::Before(Modifier::KeepAlternate)),
    ("keepjumps", 5, More::Before(Modifier::KeepJumps)),
    ("keeppatterns", 5, More::Before(Modifier::KeepPatterns)),
    ("lockmarks", 3, More::Before(Modifier::LockMarks)),
    ("noswapfile", 3, More::Before(Modifier::NoCopy)),
    ("verbose", 4, More::Before(Modifier::Verbose)),
    ("filter", 4, More::Before(Modifier::Filter)),
    ("smagic", 2, More::Substitute { magic: true }),
    ("snomagic", 3, More::Substitute { magic: false }),
    ("startinsert", 4, More::Start(0, b'i')),
    ("startreplace", 6, More::Start(0, b'R')),
    ("startgreplace", 6, More::Start(b'g', b'R')),
    ("stopinsert", 5, More::Start(0, 27)),
    ("lcd", 2, More::Folder(Reach::Window)),
    ("lchdir", 3, More::Folder(Reach::Window)),
    ("tcd", 2, More::Folder(Reach::Page)),
    ("tchdir", 3, More::Folder(Reach::Page)),
    ("redir", 4, More::Redirect),
    ("sleep", 2, More::Sleep),
    ("ascii", 2, More::Character),
    ("clearjumps", 3, More::ForgetJumps),
    ("oldfiles", 2, More::OldFiles),
    ("swapname", 2, More::CopyName),
    ("mode", 3, More::Redraw),
    ("redraw", 4, More::Redraw),
    ("redrawstatus", 7, More::Nothing),
    ("redrawtabline", 7, More::Nothing),
    ("history", 3, More::History),
    ("pwd", 2, More::Directory),
    ("digraphs", 3, More::Digraphs),
    ("nohlsearch", 3, More::Nothing),
    ("syntax", 2, More::Colors(Colors::Syntax)),
    ("highlight", 2, More::Colors(Colors::Highlight)),
    ("colorscheme", 4, More::Colors(Colors::Scheme)),
    ("match", 3, More::Colors(Colors::Match)),
    ("DoMatchParen", 12, More::Colors(Colors::Brackets(true))),
    ("NoMatchParen", 12, More::Colors(Colors::Brackets(false))),
    ("filetype", 5, More::Events(Events::Types)),
    ("runtime", 2, More::Runtime),
    ("packadd", 2, More::Package),
    ("packloadall", 5, More::Packages),
    ("compiler", 4, More::Compiler),
    ("autocmd", 2, More::Events(Events::Command)),
    ("augroup", 3, More::Events(Events::Group)),
    ("command", 3, More::Events(Events::Own)),
    ("comclear", 4, More::Events(Events::NoOwn)),
    ("execute", 3, More::Scripted),
    ("echo", 2, More::Scripted),
    ("echomsg", 5, More::Scripted),
    ("call", 3, More::Scripted),
    ("echon", 5, More::Scripted),
    ("echoerr", 5, More::Scripted),
    ("echowindow", 5, More::EchoWindow),
    ("echohl", 5, More::Scripted),
    ("const", 4, More::Scripted),
    ("unlet", 3, More::Scripted),
    ("lockvar", 5, More::Scripted),
    ("unlockvar", 4, More::Scripted),
    ("eval", 2, More::Scripted),
    ("function", 2, More::Scripted),
    ("endfunction", 4, More::Scripted),
    ("delfunction", 4, More::Scripted),
    ("return", 4, More::Scripted),
    ("break", 4, More::Scripted),
    ("continue", 3, More::Scripted),
    ("throw", 2, More::Scripted),
    ("finish", 4, More::Scripted),
    ("if", 2, More::Scripted),
    ("elseif", 5, More::Scripted),
    ("else", 2, More::Scripted),
    ("endif", 2, More::Scripted),
    ("for", 3, More::Scripted),
    ("endfor", 5, More::Scripted),
    ("while", 2, More::Scripted),
    ("endwhile", 4, More::Scripted),
    ("try", 3, More::Scripted),
    ("catch", 3, More::Scripted),
    ("finally", 4, More::Scripted),
    ("endtry", 4, More::Scripted),
    ("scriptencoding", 7, More::Encoding),
    ("python3", 3, More::Refused(LANGUAGE)),
    ("perl", 2, More::Refused(LANGUAGE)),
    ("lua", 3, More::Refused(LANGUAGE)),
    ("tearoff", 2, More::Refused(LANGUAGE)),
    ("help", 1, More::Help(Help::Show)),
    ("helptags", 5, More::Help(Help::Tags)),
    ("exusage", 3, More::Help(Help::About("ex-cmd-index"))),
    ("viusage", 3, More::Help(Help::About("normal-index"))),
    ("helpclose", 5, More::Help(Help::Close)),
    ("doautocmd", 2, More::Events(Events::Do)),
    ("doautoall", 7, More::Events(Events::DoAll)),
    ("goto", 2, More::GoTo),
    ("jumps", 2, More::Places { changes: false }),
    ("changes", 7, More::Places { changes: true }),
    ("undojoin", 5, More::JoinChanges),
    ("rviminfo", 2, More::Memory { write: false }),
    ("wviminfo", 2, More::Memory { write: true }),
    ("emenu", 2, More::Menu(Menus::Pick)),
    ("popup", 4, More::Menu(Menus::Pop)),
    ("menu", 2, More::Menu(menus::PLAIN_MENU)),
    ("noremenu", 6, More::Menu(menus::PLAIN_NOREMENU)),
    ("nmenu", 3, More::Menu(menus::make(menus::NORMAL, true))),
    (
        "nnoremenu",
        7,
        More::Menu(menus::make(menus::NORMAL, false)),
    ),
    ("amenu", 2, More::Menu(menus::EVERY_MENU)),
    ("anoremenu", 2, More::Menu(menus::EVERY_NOREMENU)),
    ("aunmenu", 3, More::Menu(menus::EVERY_UNMENU)),
    ("cmenu", 3, More::Menu(menus::make(menus::COMMAND, true))),
    (
        "cnoremenu",
        7,
        More::Menu(menus::make(menus::COMMAND, false)),
    ),
    (
        "cunmenu",
        5,
        More::Menu(Menus::Remove {
            modes: menus::COMMAND,
        }),
    ),
    ("imenu", 3, More::Menu(menus::make(menus::INSERT, true))),
    (
        "inoremenu",
        7,
        More::Menu(menus::make(menus::INSERT, false)),
    ),
    (
        "iunmenu",
        5,
        More::Menu(Menus::Remove {
            modes: menus::INSERT,
        }),
    ),
    (
        "nunmenu",
        5,
        More::Menu(Menus::Remove {
            modes: menus::NORMAL,
        }),
    ),
    ("omenu", 3, More::Menu(menus::make(menus::OPERATOR, true))),
    (
        "onoremenu",
        7,
        More::Menu(menus::make(menus::OPERATOR, false)),
    ),
    (
        "ounmenu",
        5,
        More::Menu(Menus::Remove {
            modes: menus::OPERATOR,
        }),
    ),
    ("smenu", 3, More::Menu(menus::make(menus::SELECT, true))),
    (
        "snoremenu",
        7,
        More::Menu(menus::make(menus::SELECT, false)),
    ),
    (
        "sunmenu",
        5,
        More::Menu(Menus::Remove {
            modes: menus::SELECT,
        }),
    ),
    ("tlmenu", 3, More::Menu(menus::make(menus::PROGRAM, true))),
    (
        "tlnoremenu",
        3,
        More::Menu(menus::make(menus::PROGRAM, false)),
    ),
    (
        "tlunmenu",
        3,
        More::Menu(Menus::Remove {
            modes: menus::PROGRAM,
        }),
    ),
    ("tmenu", 2, More::Menu(menus::make(menus::TIPS, true))),
    (
        "tunmenu",
        2,
        More::Menu(Menus::Remove { modes: menus::TIPS }),
    ),
    ("unmenu", 4, More::Menu(menus::PLAIN_UNMENU)),
    ("vmenu", 3, More::Menu(menus::make(menus::VISUALS, true))),
    (
        "vnoremenu",
        7,
        More::Menu(menus::make(menus::VISUALS, false)),
    ),
    (
        "vunmenu",
        5,
        More::Menu(Menus::Remove {
            modes: menus::VISUALS,
        }),
    ),
    ("xmenu", 3, More::Menu(menus::make(menus::VISUAL, true))),
    (
        "xnoremenu",
        7,
        More::Menu(menus::make(menus::VISUAL, false)),
    ),
    (
        "xunmenu",
        5,
        More::Menu(Menus::Remove {
            modes: menus::VISUAL,
        }),
    ),
    ("menutranslate", 5, More::Menu(Menus::Translate)),
    ("delcommand", 4, More::Events(Events::NotOwn)),
    ("sandbox", 3, More::Before(Modifier::Sandbox)),
    ("scriptversion", 7, More::Nothing),
    ("scriptnames", 3, More::Scripted),
    ("sign", 3, More::Sign),
    ("terminal", 3, More::Terminal),
    ("spellgood", 3, More::Spell(Spell::Say(Say::Good))),
    ("spellwrong", 6, More::Spell(Spell::Say(Say::Wrong))),
    ("spellrare", 6, More::Spell(Spell::Say(Say::Rare))),
    ("spellundo", 6, More::Spell(Spell::Say(Say::Nothing))),
    ("spellrepall", 6, More::Spell(Spell::Everywhere)),
    ("spelldump", 6, More::Spell(Spell::Dump)),
    ("spellinfo", 6, More::Spell(Spell::Info)),
    ("mkspell", 4, More::Spell(Spell::Make)),
    ("diffthis", 5, More::Compare(Compare::This)),
    ("diffoff", 5, More::Compare(Compare::Off)),
    ("diffsplit", 5, More::Compare(Compare::Split)),
    ("diffpatch", 5, More::Compare(Compare::Patch)),
    ("diffupdate", 3, More::Compare(Compare::Update)),
    ("diffget", 5, More::Compare(Compare::Get)),
    ("diffput", 6, More::Compare(Compare::Put)),
    ("mksession", 3, More::Saved(Saved::Session)),
    ("mkview", 5, More::Saved(Saved::View)),
    ("mkexrc", 2, More::Saved(Saved::Settings { vimrc: false })),
    ("mkvimrc", 3, More::Saved(Saved::Settings { vimrc: true })),
    ("loadview", 2, More::Saved(Saved::Load)),
    ("defer", 4, More::Scripted),
    ("def", 3, More::Newer(NEWER_COMMAND)),
    (
        "enddef",
        6,
        More::Newer("E193: :enddef not inside a function"),
    ),
    ("defcompile", 4, More::Newer(NEWER_COMMAND)),
    ("disassemble", 4, More::Newer(NEWER_COMMAND)),
    ("vim9cmd", 4, More::Newer(NEWER_COMMAND)),
    ("vim9script", 5, More::Newer(NEWER_COMMAND)),
    ("import", 3, More::Newer(NEWER_COMMAND)),
    (
        "export",
        3,
        More::Newer("E1042: Export can only be used in vim9script"),
    ),
    ("class", 5, More::Newer(NEWER_CLASS)),
    ("abstract", 3, More::Newer(NEWER_CLASS)),
    (
        "interface",
        4,
        More::Newer("E1342: Interface can only be defined in Vim9 script"),
    ),
    (
        "enum",
        4,
        More::Newer("E1414: Enum can only be defined in Vim9 script"),
    ),
    (
        "type",
        2,
        More::Newer("E1393: Type can only be defined in Vim9 script"),
    ),
    (
        "var",
        3,
        More::Newer("E1124: \":var\" cannot be used in legacy Vim script"),
    ),
    ("public", 3, More::Newer(NEWER_COMMAND)),
    ("static", 4, More::Newer(NEWER_COMMAND)),
    ("this", 4, More::Newer(NEWER_COMMAND)),
    ("endclass", 8, More::Newer(NEWER_COMMAND)),
    ("endenum", 7, More::Newer(NEWER_COMMAND)),
    ("endinterface", 12, More::Newer(NEWER_COMMAND)),
    ("setfiletype", 4, More::Events(Events::Type)),
    (
        "split",
        2,
        More::Split {
            across: false,
            view: false,
        },
    ),
    (
        "vsplit",
        2,
        More::Split {
            across: true,
            view: false,
        },
    ),
    (
        "sview",
        2,
        More::Split {
            across: false,
            view: true,
        },
    ),
    ("new", 3, More::SplitNew { across: false }),
    ("vnew", 3, More::SplitNew { across: true }),
    ("sbuffer", 2, More::SplitBuffer),
    ("vertical", 4, More::Beside),
    ("aboveleft", 3, More::Placed(Place::Before)),
    ("leftabove", 5, More::Placed(Place::Before)),
    ("belowright", 3, More::Placed(Place::After)),
    ("rightbelow", 6, More::Placed(Place::After)),
    ("topleft", 2, More::Placed(Place::First)),
    ("botright", 2, More::Placed(Place::Last)),
    ("close", 3, More::Close),
    ("only", 2, More::Only),
    ("resize", 3, More::Resize),
    ("wincmd", 4, More::WindowKey),
    ("windo", 5, More::EachWindow),
    ("tab", 3, More::Tab(Tabs::Placed)),
    ("tabnew", 6, More::Tab(Tabs::New)),
    ("tabedit", 4, More::Tab(Tabs::New)),
    ("tabfind", 4, More::Tab(Tabs::Find)),
    ("tabnext", 4, More::Tab(Tabs::Next)),
    ("tabprevious", 4, More::Tab(Tabs::Previous)),
    ("tabNext", 4, More::Tab(Tabs::Previous)),
    ("tabfirst", 6, More::Tab(Tabs::First)),
    ("tabrewind", 4, More::Tab(Tabs::First)),
    ("tablast", 4, More::Tab(Tabs::Last)),
    ("tabclose", 4, More::Tab(Tabs::Close)),
    ("tabonly", 4, More::Tab(Tabs::Only)),
    ("tabmove", 4, More::Tab(Tabs::Move)),
    ("tabdo", 4, More::Tab(Tabs::Each)),
    ("tabs", 4, More::Tab(Tabs::List)),
    ("tag", 2, More::Tag(Tags::Go)),
    ("tags", 4, More::Tag(Tags::List)),
    ("tnext", 2, More::Tag(Tags::Next)),
    ("tprevious", 2, More::Tag(Tags::Previous)),
    ("tNext", 2, More::Tag(Tags::Previous)),
    ("tfirst", 2, More::Tag(Tags::First)),
    ("trewind", 2, More::Tag(Tags::First)),
    ("tlast", 2, More::Tag(Tags::Last)),
    ("pop", 2, More::Tag(Tags::Back)),
    ("stag", 3, More::SplitTag(Tags::Go)),
    ("tselect", 2, More::Tag(Tags::Select)),
    ("tjump", 2, More::Tag(Tags::Jump)),
    ("stselect", 3, More::SplitTag(Tags::Select)),
    ("stjump", 3, More::SplitTag(Tags::Jump)),
    ("ptag", 2, More::Preview(Preview::Tag(Tags::Go))),
    ("ppop", 2, More::Preview(Preview::Tag(Tags::Back))),
    ("ptnext", 3, More::Preview(Preview::Tag(Tags::Next))),
    ("ptprevious", 3, More::Preview(Preview::Tag(Tags::Previous))),
    ("ptNext", 3, More::Preview(Preview::Tag(Tags::Previous))),
    ("ptfirst", 3, More::Preview(Preview::Tag(Tags::First))),
    ("ptrewind", 3, More::Preview(Preview::Tag(Tags::First))),
    ("ptlast", 3, More::Preview(Preview::Tag(Tags::Last))),
    ("ptselect", 3, More::Preview(Preview::Tag(Tags::Select))),
    ("ptjump", 3, More::Preview(Preview::Tag(Tags::Jump))),
    ("pedit", 3, More::Preview(Preview::Edit)),
    ("pbuffer", 2, More::Preview(Preview::Buffer)),
    ("pclose", 2, More::Preview(Preview::Close)),
    ("psearch", 2, More::Included(Matches::Preview, false)),
    ("isearch", 2, More::Included(Matches::Show, false)),
    ("ilist", 2, More::Included(Matches::List, false)),
    ("ijump", 2, More::Included(Matches::Go, false)),
    ("isplit", 3, More::Included(Matches::Split, false)),
    ("dsearch", 2, More::Included(Matches::Show, true)),
    ("dlist", 3, More::Included(Matches::List, true)),
    ("djump", 2, More::Included(Matches::Go, true)),
    ("dsplit", 3, More::Included(Matches::Split, true)),
    ("checkpath", 3, More::CheckPath),
    ("fold", 2, More::Fold),
    ("foldclose", 5, More::TurnFolds { open: false }),
    ("folddoopen", 5, More::DoInFolds { closed: false }),
    ("folddoclosed", 7, More::DoInFolds { closed: true }),
    ("foldopen", 5, More::TurnFolds { open: true }),
    ("find", 3, More::Find { split: false }),
    ("sfind", 2, More::Find { split: true }),
    ("cc", 2, More::Errors(Errors::Go, false)),
    ("ll", 2, More::Errors(Errors::Go, true)),
    ("cnext", 2, More::Errors(Errors::Next, false)),
    ("lnext", 3, More::Errors(Errors::Next, true)),
    ("cprevious", 2, More::Errors(Errors::Previous, false)),
    ("lprevious", 2, More::Errors(Errors::Previous, true)),
    ("cNext", 2, More::Errors(Errors::Previous, false)),
    ("lNext", 2, More::Errors(Errors::Previous, true)),
    ("cfirst", 4, More::Errors(Errors::First, false)),
    ("lfirst", 4, More::Errors(Errors::First, true)),
    ("crewind", 2, More::Errors(Errors::First, false)),
    ("lrewind", 2, More::Errors(Errors::First, true)),
    ("clast", 3, More::Errors(Errors::Last, false)),
    ("llast", 3, More::Errors(Errors::Last, true)),
    ("cnfile", 3, More::Errors(Errors::NextFile, false)),
    ("lnfile", 3, More::Errors(Errors::NextFile, true)),
    ("cpfile", 3, More::Errors(Errors::PreviousFile, false)),
    ("lpfile", 3, More::Errors(Errors::PreviousFile, true)),
    ("cNfile", 3, More::Errors(Errors::PreviousFile, false)),
    ("lNfile", 3, More::Errors(Errors::PreviousFile, true)),
    (
        "cabove",
        4,
        More::Errors(
            Errors::Near {
                before: true,
                columns: false,
            },
            false,
        ),
    ),
    (
        "labove",
        3,
        More::Errors(
            Errors::Near {
                before: true,
                columns: false,
            },
            true,
        ),
    ),
    (
        "cbelow",
        4,
        More::Errors(
            Errors::Near {
                before: false,
                columns: false,
            },
            false,
        ),
    ),
    (
        "lbelow",
        4,
        More::Errors(
            Errors::Near {
                before: false,
                columns: false,
            },
            true,
        ),
    ),
    (
        "cbefore",
        3,
        More::Errors(
            Errors::Near {
                before: true,
                columns: true,
            },
            false,
        ),
    ),
    (
        "lbefore",
        3,
        More::Errors(
            Errors::Near {
                before: true,
                columns: true,
            },
            true,
        ),
    ),
    (
        "cafter",
        3,
        More::Errors(
            Errors::Near {
                before: false,
                columns: true,
            },
            false,
        ),
    ),
    (
        "lafter",
        3,
        More::Errors(
            Errors::Near {
                before: false,
                columns: true,
            },
            true,
        ),
    ),
    ("clist", 2, More::Errors(Errors::List, false)),
    ("llist", 3, More::Errors(Errors::List, true)),
    ("colder", 3, More::Errors(Errors::Older, false)),
    ("lolder", 3, More::Errors(Errors::Older, true)),
    ("cnewer", 4, More::Errors(Errors::Newer, false)),
    ("lnewer", 4, More::Errors(Errors::Newer, true)),
    ("chistory", 3, More::Errors(Errors::History, false)),
    ("lhistory", 3, More::Errors(Errors::History, true)),
    (
        "cfile",
        2,
        More::Errors(Errors::Read(Origin::File, To::Jump), false),
    ),
    (
        "lfile",
        2,
        More::Errors(Errors::Read(Origin::File, To::Jump), true),
    ),
    (
        "cgetfile",
        2,
        More::Errors(Errors::Read(Origin::File, To::Get), false),
    ),
    (
        "lgetfile",
        2,
        More::Errors(Errors::Read(Origin::File, To::Get), true),
    ),
    (
        "caddfile",
        5,
        More::Errors(Errors::Read(Origin::File, To::Add), false),
    ),
    (
        "laddfile",
        5,
        More::Errors(Errors::Read(Origin::File, To::Add), true),
    ),
    (
        "cexpr",
        3,
        More::Errors(Errors::Read(Origin::Value, To::Jump), false),
    ),
    (
        "lexpr",
        3,
        More::Errors(Errors::Read(Origin::Value, To::Jump), true),
    ),
    (
        "cgetexpr",
        5,
        More::Errors(Errors::Read(Origin::Value, To::Get), false),
    ),
    (
        "lgetexpr",
        5,
        More::Errors(Errors::Read(Origin::Value, To::Get), true),
    ),
    (
        "caddexpr",
        5,
        More::Errors(Errors::Read(Origin::Value, To::Add), false),
    ),
    (
        "laddexpr",
        3,
        More::Errors(Errors::Read(Origin::Value, To::Add), true),
    ),
    (
        "cbuffer",
        2,
        More::Errors(Errors::Read(Origin::Buffer, To::Jump), false),
    ),
    (
        "lbuffer",
        2,
        More::Errors(Errors::Read(Origin::Buffer, To::Jump), true),
    ),
    (
        "cgetbuffer",
        5,
        More::Errors(Errors::Read(Origin::Buffer, To::Get), false),
    ),
    (
        "lgetbuffer",
        5,
        More::Errors(Errors::Read(Origin::Buffer, To::Get), true),
    ),
    (
        "caddbuffer",
        3,
        More::Errors(Errors::Read(Origin::Buffer, To::Add), false),
    ),
    (
        "laddbuffer",
        5,
        More::Errors(Errors::Read(Origin::Buffer, To::Add), true),
    ),
    ("make", 3, More::Errors(Errors::Make, false)),
    ("lmake", 4, More::Errors(Errors::Make, true)),
    ("grep", 2, More::Errors(Errors::Grep { add: false }, false)),
    ("lgrep", 3, More::Errors(Errors::Grep { add: false }, true)),
    (
        "grepadd",
        5,
        More::Errors(Errors::Grep { add: true }, false),
    ),
    (
        "lgrepadd",
        6,
        More::Errors(Errors::Grep { add: true }, true),
    ),
    (
        "vimgrep",
        3,
        More::Errors(Errors::Search { add: false }, false),
    ),
    (
        "lvimgrep",
        2,
        More::Errors(Errors::Search { add: false }, true),
    ),
    (
        "vimgrepadd",
        8,
        More::Errors(Errors::Search { add: true }, false),
    ),
    (
        "lvimgrepadd",
        9,
        More::Errors(Errors::Search { add: true }, true),
    ),
    ("helpgrep", 5, More::Errors(Errors::SearchHelp, false)),
    ("lhelpgrep", 2, More::Errors(Errors::SearchHelp, true)),
    ("copen", 4, More::Errors(Errors::Open, false)),
    ("lopen", 3, More::Errors(Errors::Open, true)),
    ("cclose", 3, More::Errors(Errors::Close, false)),
    ("lclose", 3, More::Errors(Errors::Close, true)),
    ("cwindow", 2, More::Errors(Errors::Window, false)),
    ("lwindow", 2, More::Errors(Errors::Window, true)),
    ("cbottom", 3, More::Errors(Errors::Bottom, false)),
    ("lbottom", 3, More::Errors(Errors::Bottom, true)),
    ("cdo", 3, More::Errors(Errors::Each { files: false }, false)),
    ("ldo", 2, More::Errors(Errors::Each { files: false }, true)),
    ("cfdo", 4, More::Errors(Errors::Each { files: true }, false)),
    ("lfdo", 4, More::Errors(Errors::Each { files: true }, true)),
    ("ltag", 2, More::Errors(Errors::Tag, true)),
];

#[cfg(test)]
pub(crate) fn table() -> impl Iterator<Item = (&'static str, More)> {
    COMMANDS.iter().map(|&(name, _, more)| (name, more))
}
/// The names of those that do something here.
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    let here = COMMANDS
        .iter()
        .filter(|(.., more)| !matches!(more, More::Refused(_)));
    here.map(|(name, ..)| *name)
}

/// The whole name of one of these commands.
pub(crate) fn name_of(name: &[u8]) -> Option<&'static str> {
    let mut all = COMMANDS.iter();
    let known =
        all.find(|(full, least, _)| name.len() >= *least && full.as_bytes().starts_with(name));
    known.map(|(full, ..)| *full)
}

const NONE: usize = COMMANDS.len();
/// The first command with each first letter, and after each command the next one with the
/// same: a command of :g is read again for each line.
const CHAINS: ([usize; 256], [usize; NONE]) = {
    let (mut firsts, mut nexts) = ([NONE; 256], [NONE; NONE]);
    let mut at = NONE;
    while at > 0 {
        at -= 1;
        let first = COMMANDS[at].0.as_bytes()[0] as usize;
        nexts[at] = firsts[first];
        firsts[first] = at;
    }
    (firsts, nexts)
};

/// The arguments of a mapping or a menu, where a bar in the keys has a backslash before it.
fn barred(args: &[u8]) -> Vec<u8> {
    let mut args = args.to_vec();
    while let Some(at) = args.windows(2).position(|w| w == b"\\|") {
        args[at..at + 2].copy_from_slice(&[22, b'|']);
    }
    args
}

/// Read the name of one of these commands, and the ! after it.
pub(crate) fn is_whole(name: &[u8]) -> bool {
    let mut names = COMMANDS.iter().map(|(full, ..)| *full).chain(maps::NAMES);
    names.any(|full| full.as_bytes() == name)
}
/// The lines of a range, for the commands that take line 0 for line 1.
fn from_one((low, high): (usize, usize)) -> (usize, usize) {
    (low.max(1), high.max(1))
}
/// Whether the command that a text starts with has a use for each line, also in a closed fold:
/// Vim's reference manual, fold-behavior.
pub(crate) fn goes_by_line(mut s: &[u8]) -> bool {
    s = s.trim_ascii_start();
    s.starts_with(b"fold") && matches!(command(&mut s), Some((More::DoInFolds { .. }, _)))
}
/// Whether its range can end one line after the last one.
pub(crate) fn passes_end(mut s: &[u8]) -> bool {
    s = s.trim_ascii_start();
    let found = s.starts_with(b"diff").then(|| command(&mut s)).flatten();
    matches!(found, Some((More::Compare(Compare::Get), _)))
}
pub(crate) fn command(s: &mut &[u8]) -> Option<(More, bool)> {
    let n = s.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    // python3 has a digit, and k takes the name of a mark without a blank.
    let n = if s.starts_with(b"py") || s.starts_with(b"vim9") {
        let n = n + s[n..].iter().take_while(|b| b.is_ascii_digit()).count();
        n + s[n..]
            .iter()
            .take_while(|b| b.is_ascii_alphabetic())
            .count()
    } else {
        n
    };
    let (name, rest) = s.split_at(n);
    let bang = rest.starts_with(b"!");
    let fits = |at: usize| {
        let (full, least, _) = COMMANDS.get(at)?;
        Some(name.len() >= *least && full.as_bytes().starts_with(name))
    };
    let mut at = name.first().map_or(NONE, |&b| CHAINS.0[usize::from(b)]);
    while fits(at) == Some(false) {
        at = CHAINS.1[at];
    }
    let known = COMMANDS.get(at);
    if matches!(known, Some((.., More::Undo)))
        && !rest
            .trim_ascii_start()
            .first()
            .is_some_and(u8::is_ascii_digit)
    {
        return None;
    }
    let found = match known {
        Some((.., more)) => *more,
        None => More::Map(maps::command(name, bang)?),
    };
    *s = &rest[usize::from(bang)..];
    Some((found, bang))
}

/// What the numbers in front of a command are, if they are not those of lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Unit {
    Count,
    Buffer,
    /// A file that has its text here.
    Loaded,
    /// An entry of the quickfix list or of a location list, or for a command that runs at each,
    /// one that names a place, or the first one of each file.
    Error(bool, Option<bool>),
    Argument,
    Window,
    Page,
}

/// One end of a range that is not one of lines: a number, . or $, with + and - after it, or
/// nothing.
#[derive(Clone, Copy)]
struct End {
    base: Option<Base>,
    offset: isize,
}

#[derive(Clone, Copy, PartialEq)]
enum Base {
    Number(usize),
    Here,
    Last,
}

impl End {
    fn read(s: &mut &[u8]) -> Result<Self> {
        let base = match s.first() {
            Some(b'.') => Some(Base::Here),
            Some(b'$') => Some(Base::Last),
            _ => None,
        };
        *s = &s[usize::from(base.is_some())..];
        let mut end = End { base, offset: 0 };
        if base.is_none() {
            end.base = number(s)?.map(Base::Number);
        }
        *s = s.trim_ascii_start();
        while let Some(sign @ (b'+' | b'-')) = s.first() {
            let sign = if *sign == b'+' { 1 } else { -1 };
            *s = &s[1..];
            let by = number(s)?.unwrap_or(1);
            let by = isize::try_from(by).map_err(|_| ADDRESS)?;
            end.offset = end.offset.saturating_add(sign * by);
            end.base.get_or_insert(Base::Here);
            *s = s.trim_ascii_start();
        }
        Ok(end)
    }
    fn number(self, here: usize, last: usize) -> usize {
        let base = match self.base {
            Some(Base::Number(number)) => number,
            Some(Base::Last) => last,
            _ => here,
        };
        base.saturating_add_signed(self.offset)
    }
}

impl Editor {
    /// The first one of what a command counts, this one, and the last one.
    pub(crate) fn units(&self, unit: Unit) -> (usize, usize, usize) {
        match unit {
            Unit::Count => (0, 0, 0),
            Unit::Buffer => {
                let others = || self.others.iter().map(|other| other.number);
                let first = others().fold(self.number, usize::min);
                (first, self.number, others().fold(self.number, usize::max))
            }
            Unit::Loaded => {
                let numbers = self.loaded();
                let first = numbers.iter().copied().fold(self.number, usize::min);
                let last = numbers.iter().copied().fold(self.number, usize::max);
                (first, self.number, last)
            }
            Unit::Argument => {
                let count = self.arguments.len();
                (count.min(1), (self.index + 1).min(count), count)
            }
            Unit::Window => (1, self.window.max(1), self.windows.max(1)),
            Unit::Page => (1, self.tab.max(1), self.tabs.max(1)),
            Unit::Error(location, files) => self.entry_units(location, files),
        }
    }
    /// Read the numbers in front of a command that counts something else than lines, and leave
    /// the command. Vim's reference manual, :argdo, :bufdo, :windo, and :buffer.
    pub(crate) fn counted(&self, s: &mut &[u8]) -> Result<Option<(usize, usize)>> {
        let mut rest = *s;
        let (mut low, mut high, mut any) = (None, None, false);
        if let Some(tail) = rest.strip_prefix(b"%") {
            (rest, any) = (tail, true);
        } else {
            let Ok(first) = End::read(&mut rest) else {
                return Ok(None);
            };
            (low, high) = (Some(first), Some(first));
            if let Some(tail) = rest.strip_prefix(b",") {
                rest = tail.trim_ascii_start();
                let Ok(second) = End::read(&mut rest) else {
                    return Ok(None);
                };
                (high, any) = (Some(second), true);
            }
            any |= first.base.is_some();
        }
        rest = rest.trim_ascii_start();
        let letters = rest
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        let own = self.own_unit(&rest[..letters]);
        let is_own = own.is_some();
        let unit = own.or_else(|| match &rest[..letters] {
            b"q" | b"qu" | b"qui" | b"quit" => Some(Unit::Window),
            _ => command(&mut &rest[..]).and_then(|(what, _)| what.unit()),
        });
        let Some(unit) = unit.filter(|_| any) else {
            return Ok(None);
        };
        let (first, here, last) = match unit {
            Unit::Count => {
                let plain = |end: Option<End>| {
                    end.is_some_and(|end| matches!(end.base, Some(Base::Number(_))))
                };
                if !plain(low) || !plain(high) {
                    return Ok(None);
                }
                (0, 0, 0)
            }
            _ => self.units(unit),
        };
        let first = if is_own { first } else { 1 };
        // Measured: % can stand for nothing, if there is nothing.
        let first = match (&low, &high) {
            (None, None) => first.min(last),
            _ => first,
        };
        let low = low.map_or(first, |end| end.number(here, last));
        let high = high.map_or(last, |end| end.number(here, last));
        if low > high && unit != Unit::Count {
            return Err(ADDRESS);
        }
        *s = rest;
        Ok(Some((low.min(high), low.max(high))))
    }
}

/// The numbers from 1 up to the last one that a range names.
fn within(range: Option<(usize, usize)>, last: usize) -> Result<(usize, usize)> {
    match range {
        None => Ok((1, last)),
        Some((_, high)) if high > last => Err(ADDRESS),
        // Measured: 0 is the first one.
        Some((low, high)) => Ok((low.max(1), high.max(1))),
    }
}

/// Which histories the first argument of :history names: that of command lines, and that of
/// searches. Vim's reference manual, :history.
fn history_kinds(args: &mut &[u8]) -> Option<(bool, bool)> {
    let end = args.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    let (name, rest) = args.split_at(end);
    let is = |whole: &[u8]| !name.is_empty() && whole.starts_with(name);
    let kinds = match args.first() {
        Some(b':') => (true, false),
        Some(b'/' | b'?') => (false, true),
        Some(b) if !b.is_ascii_alphabetic() => return Some((true, false)),
        None => return Some((true, false)),
        _ if is(b"cmd") => (true, false),
        _ if is(b"search") => (false, true),
        _ if is(b"all") => (true, true),
        _ => return None,
    };
    *args = if end == 0 { &args[1..] } else { rest };
    *args = args.trim_ascii_start();
    Some(kinds)
}

/// The first and the last entry that :history shows. A number below 0 counts from the end.
fn history_range(args: &[u8]) -> Option<(isize, isize)> {
    let mut ends = args.splitn(2, |&b| b == b',').map(|end| {
        let end = std::str::from_utf8(end).ok()?.trim_ascii();
        match end {
            "" => Some(None),
            _ => end.parse().ok().map(Some),
        }
    });
    let first = ends.next()??;
    match ends.next() {
        None => Some((first.unwrap_or(1), first.unwrap_or(-1))),
        Some(last) => Some((first.unwrap_or(1), last?.unwrap_or(-1))),
    }
}

const NOT_FOUND: &str = "Cannot find the file in path";
const NO_MORE: &str = "No more such files in path";
pub(crate) const NO_RANGE: &str = "No range allowed";

impl More {
    /// What it is if it changes how another command runs, which is what comes after it.
    pub(crate) fn modifier(self, rest: &[u8]) -> Option<Modifier> {
        match self {
            More::Before(modifier) => Some(modifier),
            More::Placed(place) => Some(Modifier::Placed(place)),
            More::Beside => Some(Modifier::Beside),
            More::Tab(Tabs::Placed) => Some(Modifier::Paged),
            More::Hide => {
                let first = rest.trim_ascii_start().first();
                first.is_some_and(|b| *b != b'|').then_some(Modifier::Hide)
            }
            _ => None,
        }
    }

    /// What the numbers in front of the command are, if they are not those of lines.
    fn unit(self) -> Option<Unit> {
        match self {
            More::Buffer | More::DeleteBuffer(_) | More::SplitBuffer | More::CheckTime => {
                Some(Unit::Buffer)
            }
            More::Preview(Preview::Buffer) => Some(Unit::Buffer),
            More::Each(List::Buffers) => Some(Unit::Buffer),
            More::Each(List::Arguments) | More::Arguments(_) => Some(Unit::Argument),
            More::EachWindow | More::Close | More::Hide | More::Only | More::Resize => {
                Some(Unit::Window)
            }
            More::Tab(Tabs::First | Tabs::Last | Tabs::List) => None,
            More::Tab(_) => Some(Unit::Page),
            More::Errors(Errors::Go, location) => Some(Unit::Error(location, None)),
            More::Errors(Errors::Each { files }, location) => {
                Some(Unit::Error(location, Some(files)))
            }
            More::Errors(what, _) => what.takes_count().then_some(Unit::Count),
            More::Step(_)
            | More::EchoWindow
            | More::Tag(_)
            | More::SplitTag(_)
            | More::Preview(Preview::Tag(_))
            | More::Find { .. }
            | More::Split { .. }
            | More::SplitNew { .. }
            | More::Placed(_)
            | More::Beside
            | More::Fail
            | More::Opens(_)
            | More::Before(Modifier::Verbose)
            | More::Sleep
            | More::Colors(Colors::Match)
            | More::GoTo
            | More::Menu(Menus::Make { .. })
            | More::Spell(Spell::Say(_))
            | More::WindowKey => Some(Unit::Count),
            _ => None,
        }
    }

    /// Fail if the command does not take a range in front of it. Measured in Vim. `counted`
    /// tells that it is not one of lines.
    pub(crate) fn allow_range(self, counted: bool) -> Result<()> {
        match self {
            More::Before(Modifier::Verbose) if counted => Ok(()),
            More::Errors(what, _) if !what.takes_range() => Err(NO_RANGE),
            More::Errors(what, _) if !counted && what.takes_count() => Err(ADDRESS),
            More::Map(_)
            | More::Language
            | More::Behave
            | More::FixDelete
            | More::LoadKeymap
            | More::BindScroll
            | More::Introduce
            | More::Options
            | More::Explore(_)
            | More::Registers
            | More::Marks
            | More::DeleteMarks
            | More::Changes
            | More::Earlier
            | More::Later
            | More::WriteAll
            | More::WriteQuitAll
            | More::QuitAll
            | More::SaveAs
            | More::New
            | More::View
            | More::Buffers
            | More::AddBuffer
            | More::AddAlternate
            | More::Saved(_)
            | More::Set(_)
            | More::First
            | More::Last
            | More::Opens(Opens::Drop)
            | More::Tag(Tags::Select | Tags::Jump)
            | More::SplitTag(Tags::Select | Tags::Jump)
            | More::Preview(Preview::Tag(Tags::Select | Tags::Jump))
            | More::Preview(Preview::Edit | Preview::Close)
            | More::CheckPath
            | More::Scripted
            | More::Events(_)
            | More::Messages
            | More::Before(_)
            | More::Encoding
            | More::Redraw
            | More::History
            | More::Directory
            | More::Digraphs
            | More::Start(..)
            | More::Folder(_)
            | More::Redirect
            | More::Character
            | More::ForgetJumps
            | More::Places { .. }
            | More::JoinChanges
            | More::Memory { .. }
            | More::OldFiles
            | More::CopyName
            | More::Tab(Tabs::First | Tabs::Last | Tabs::List)
            | More::Tag(Tags::List)
            | More::Arguments(Arguments::Unique | Arguments::Own | Arguments::Shared)
            | More::Help(_)
            | More::Nothing => Err(NO_RANGE),
            More::Compare(what) if !matches!(what, Compare::Get | Compare::Put) => Err(NO_RANGE),
            More::Spell(what) if !matches!(what, Spell::Say(_)) => Err(NO_RANGE),
            // A mark or a pattern names a line.
            _ if !counted && !matches!(self.unit(), None | Some(Unit::Count)) => Err(ADDRESS),
            _ => Ok(()),
        }
    }

    /// Whether arguments with ++ can come before the name of its file.
    fn takes_file_options(self) -> bool {
        matches!(
            self,
            More::Update
                | More::SaveAs
                | More::Previous
                | More::First
                | More::Last
                | More::WriteNext
                | More::WritePrevious
                | More::Opens(_)
                | More::View
                | More::Split { .. }
                | More::SplitNew { .. }
                | More::Preview(Preview::Edit)
        )
    }

    /// Whether a line in a closed fold stands for all of its lines.
    pub(crate) fn takes_folds(self) -> bool {
        self.is_of_line() || matches!(self, More::Sort | More::Unique | More::Retab)
    }
    /// Whether the command works on the current line if none is named.
    pub(crate) fn is_of_line(self) -> bool {
        use More::*;
        matches!(self, Align(_) | Fold | TurnFolds { .. } | Substitute { .. })
    }
    /// Whether what the command writes is only for a person who looks. Measured: Vim's ex -s
    /// says nothing for these.
    pub(crate) fn only_tells(self) -> bool {
        matches!(
            self,
            More::Errors(Errors::List | Errors::History, _)
                | More::Map(_)
                | More::Menu(_)
                | More::Registers
                | More::Marks
                | More::Buffers
                | More::Messages
                | More::OldFiles
                | More::History
                | More::Directory
                | More::Digraphs
                | More::Places { .. }
                | More::Changes
                | More::Spell(Spell::Info)
                | More::Tag(Tags::List | Tags::Select | Tags::Jump)
                | More::SplitTag(Tags::Select | Tags::Jump)
                | More::Preview(Preview::Tag(Tags::Select | Tags::Jump))
                | More::Included(Matches::List, _)
                | More::CheckPath
        )
    }

    /// Whether a command after a + can come before the name of its file.
    pub(crate) fn opens_files(self) -> bool {
        matches!(
            self,
            More::Previous
                | More::First
                | More::Last
                | More::Opens(_)
                | More::View
                | More::Split { .. }
                | More::SplitNew { .. }
                | More::Buffer
                | More::SplitBuffer
                | More::Find { .. }
                | More::Preview(Preview::Edit | Preview::Buffer)
                | More::Arguments(Arguments::Edit)
                | More::Tab(Tabs::New | Tabs::Find)
        )
    }
}

pub(crate) const BAD_SORT: &str = "Invalid argument for sort";
pub(crate) const OPEN_SORT: &str = "Missing delimiter after a pattern for sort";

/// A line's part that :sort compares.
enum Key {
    Text,
    /// Lines without a number come first.
    Integer(Option<i128>),
    Float(f64),
}

/// The number that a text starts with, as strtod(3) reads it.
fn float(text: &[u8]) -> Option<f64> {
    let (negative, digits) = match text {
        [sign @ (b'+' | b'-'), rest @ ..] => (*sign == b'-', rest),
        _ => (false, text),
    };
    let starts = |word: &[u8]| {
        let start = digits.get(..word.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(word))
    };
    let value = if starts(b"inf") {
        f64::INFINITY
    } else if starts(b"nan") {
        f64::NAN
    } else if let Some(value) = hexadecimal(digits) {
        value
    } else {
        let is_part = |b: &u8| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'-' | b'+');
        let length = digits.iter().take_while(|b| is_part(b)).count();
        let whole = std::str::from_utf8(&digits[..length]).ok()?;
        if whole.starts_with(['+', '-']) {
            return None;
        }
        (1..=length).rev().find_map(|n| whole[..n].parse().ok())?
    };
    Some(if negative { -value } else { value })
}

/// A hexadecimal floating constant, such as 0x1.8p3.
fn hexadecimal(text: &[u8]) -> Option<f64> {
    let digit = |b: u8| char::from(b).to_digit(16);
    let [b'0', b'x' | b'X', rest @ ..] = text else {
        return None;
    };
    if !matches!(rest, [d, ..] | [b'.', d, ..] if d.is_ascii_hexdigit()) {
        return None;
    }
    let (mut value, mut power, mut fraction, mut at) = (0f64, 0i32, false, 0);
    while let Some(&b) = rest.get(at) {
        match digit(b) {
            Some(d) => {
                value = value * 16.0 + f64::from(d);
                power -= if fraction { 4 } else { 0 };
            }
            None if b == b'.' && !fraction => fraction = true,
            None => break,
        }
        at += 1;
    }
    if let [b'p' | b'P', tail @ ..] = &rest[at..] {
        let sign = usize::from(matches!(tail, [b'+' | b'-', ..]));
        let digits = tail[sign..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let text = std::str::from_utf8(&tail[..sign + digits]).ok()?;
        power = power.saturating_add(text.parse().unwrap_or(0));
    }
    Some(value * 2f64.powi(power))
}

/// The number in a text, as an option of :sort has it. A float is at the start, and other
/// text is 0.
fn key(text: &[u8], kind: u8) -> Key {
    let digit = |radix| move |b: &u8| char::from(*b).is_digit(radix);
    let radix = match kind {
        0 => return Key::Text,
        b'x' => 16,
        b'o' => 8,
        b'b' => 2,
        b'f' => {
            // Measured: a plus sign and blanks can come before the number.
            let text = text.trim_ascii_start();
            let text = text.strip_prefix(b"+").unwrap_or(text).trim_ascii_start();
            // Measured: only the infinite one is less than no number.
            return Key::Float(match text {
                b"" => f64::MIN,
                _ => float(text).unwrap_or(0.0),
            });
        }
        _ => 10,
    };
    let Some(mut at) = text.iter().position(digit(radix)) else {
        return Key::Integer(None);
    };
    let negative = at > 0 && text[at - 1] == b'-';
    if radix == 16 && matches!(&text[at..], [b'0', b'x' | b'X', d, ..] if d.is_ascii_hexdigit()) {
        at += 2;
    }
    let mut value = 0i128;
    for b in text[at..].iter().take_while(|b| digit(radix)(b)) {
        let digit = char::from(*b).to_digit(radix).unwrap_or(0);
        value = value
            .saturating_mul(radix.into())
            .saturating_add(digit.into());
    }
    Key::Integer(Some(if negative { -value } else { value }))
}

/// A line, the part of it that counts, and the number in that part.
type Sorted = (Text, Vec<u8>, Key);

/// What the arguments of :sort and :uniq say.
#[derive(Default)]
struct Rules {
    /// The letter of a kind of numbers, or 0 for texts.
    kind: u8,
    icase: bool,
    unique: bool,
    /// What the pattern finds counts, and not what comes after it.
    on_match: bool,
    collation: Option<Collation>,
    pattern: Option<Rc<Pattern>>,
}

impl Rules {
    /// The part of a line that counts, if the pattern is in the line.
    fn part(&self, text: &[u8], row: usize) -> Result<Option<Vec<u8>>> {
        let part = match &self.pattern {
            None => 0..text.len(),
            Some(pattern) => match pattern.find_in(text, row)? {
                Some(hit) if self.on_match => hit,
                Some(hit) => hit.end..text.len(),
                None => return Ok(None),
            },
        };
        let mut part = text[part].to_vec();
        // Measured: a locale orders letters by itself.
        if self.icase && self.collation.is_none() {
            // Measured: only the case of ASCII letters.
            part.make_ascii_lowercase();
        }
        Ok(Some(part))
    }
}

/// Put lines in order. With `text` the parts count, and otherwise the numbers in them.
fn order(lines: &mut [Sorted], text: bool, collation: Option<&Collation>, reverse: bool) {
    lines.sort_by(|a, b| {
        if let Some(collation) = collation {
            collation.compare(&a.1, &b.1)
        } else if text {
            a.1.cmp(&b.1)
        } else {
            a.2.compare(&b.2)
        }
    });
    if reverse {
        lines.reverse();
    }
}

impl Key {
    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Key::Integer(a), Key::Integer(b)) => a.cmp(b),
            (Key::Float(a), Key::Float(b)) => {
                // What is no number comes last.
                a.partial_cmp(b).unwrap_or(a.is_nan().cmp(&b.is_nan()))
            }
            _ => Ordering::Equal,
        }
    }
}

impl Editor {
    /// Go to the tag of a name, in this window or in a new one.
    pub fn find_tag(
        &mut self,
        name: &[u8],
        what: Tags,
        which: usize,
        shows: Shows,
        out: &mut dyn Write,
    ) -> Result<()> {
        let what = match shows {
            Shows::Window => More::SplitTag(what),
            Shows::Here => More::Tag(what),
            Shows::Preview => More::Preview(Preview::Tag(what)),
        };
        let mut nothing = std::io::empty();
        let mut input = Input::typed(&mut nothing);
        self.more(what, false, Some((which, which)), name, &mut input, out)
    }

    /// The name of a file that the option path leads to, as a command takes it.
    pub(crate) fn name_in_path(&mut self, args: &[u8], count: usize) -> Result<Vec<u8>> {
        if args.is_empty() {
            return Err("Argument required");
        }
        let name = self.filename(args)?;
        let mut found = self.found_with_endings(&name)?;
        if found.len() < count {
            let why = if found.is_empty() { NOT_FOUND } else { NO_MORE };
            return Err(self.blame(&name, why));
        }
        Ok(Self::escaped(&found.swap_remove(count - 1)))
    }

    /// Run one of these commands. Returns a print suffix, as the others do.
    pub(crate) fn more(
        &mut self,
        what: More,
        bang: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut args = match what {
            More::Normal => args,
            // The blanks and the newlines at the end belong to a mapping.
            More::Map(_) | More::Menu(_) => {
                let args = args.strip_suffix(b"\n").unwrap_or(args);
                args.trim_ascii_start()
            }
            _ => super::commands::trimmed(args),
        };
        if what.takes_file_options() {
            self.file_options(&mut args)?;
        }
        let steps = matches!(what, More::Undo | More::Earlier | More::Later);
        if steps
            || matches!(
                what,
                More::Sort | More::Unique | More::Align(_) | More::Retab
            )
        {
            self.modifiable()?;
        }
        let all = (1, self.buffer.len().max(1));
        let here = (self.buffer.dot.max(1), self.buffer.dot.max(1));
        // With ! text that is not saved stays, and nothing is lost.
        let buffer = Leaving {
            write: true,
            hide: bang && self.buffer.modified(),
            anyway: bang,
            ..Default::default()
        };
        match what {
            More::Map(how) => {
                return self.map_command(how, &barred(args), out);
            }
            More::Normal => return self.normal(range, args, bang, out),
            More::Sort | More::Unique => {
                let range = range.unwrap_or(all);
                let result = match what {
                    More::Sort => self.sort(range, args, bang),
                    _ => self.unique(range, args, bang),
                };
                // Measured: its pattern is the last one, but not one of the search history.
                self.sought = None;
                return result;
            }
            More::Align(side) => {
                let row = self.buffer.dot;
                self.align(range.unwrap_or(here), side, args)?;
                self.fruitless = !self.ask;
                if !self.ask {
                    // Measured: without a screen the current line stays.
                    self.went = None;
                    self.buffer.focus(row);
                }
                return Ok(());
            }
            More::Language
            | More::FixDelete
            | More::LoadKeymap
            | More::BindScroll
            | More::Introduce
            | More::Options
                if bang =>
            {
                return Err(super::own::NO_BANG);
            }
            More::Language => self.language_command(args, out)?,
            // Its arguments are read where the line is.
            More::EchoWindow => {}
            More::Behave => return self.behave(args),
            More::FixDelete
            | More::LoadKeymap
            | More::BindScroll
            | More::Introduce
            | More::Options
                if !args.is_empty() =>
            {
                return Err(self.blame(args, "Trailing characters"));
            }
            More::FixDelete => return self.fix_delete(),
            More::LoadKeymap => return self.read_keymap(input, out),
            More::BindScroll => {
                return self
                    .window_command(super::WindowCommand::Bind, out)
                    .map(drop)
            }
            More::Introduce => return self.introduce(out),
            More::Options => return self.option_window(input, out),
            More::Explore(how) => return self.explore(how, args, input, out),
            More::Retab => return self.retab(range.unwrap_or(all), args, bang),
            More::Digraphs => return self.digraphs(args, bang, out),
            More::Registers => return self.show_registers(args, out),
            More::Marks => return self.show_marks(args, out),
            More::DeleteMarks => return self.delete_marks(args, bang),
            More::Changes if !args.is_empty() => {
                return Err(self.blame(args, "Trailing characters"));
            }
            More::Changes => return self.list_changes(out),
            More::Undo | More::Earlier | More::Later => {
                match self.undo_by(what, args) {
                    Ok(None) => {}
                    Ok(Some(to)) => self.went = Some(to),
                    // Measured: that there is nothing to undo is no failure.
                    Err(e @ (super::buffer::OLDEST | super::buffer::NEWEST)) => {
                        self.note = String::from_utf8_lossy(&self.explain(e)).into();
                    }
                    Err(e) => return Err(e),
                }
                return Ok(());
            }
            More::WriteAll => return self.write_all(bang, out),
            More::WriteQuitAll => {
                self.before_leaving(true, out)?;
                self.save_to_leave(true, out, |editor, out| editor.write_all(bang, out))?;
                self.quit = true;
            }
            More::QuitAll => {
                self.before_leaving(true, out)?;
                if !bang && self.flag("autowriteall") {
                    self.save_to_leave(true, out, |editor, out| editor.write_all(false, out))?;
                } else if !bang {
                    self.settle_all(Vec::new(), out)?;
                }
                self.quit = true;
            }
            More::Fail => {
                let mut rest = args;
                let given = number(&mut rest)?.or(range.map(|r| r.1));
                if !rest.trim_ascii().is_empty() {
                    return Err(self.blame(rest, "Trailing characters"));
                }
                // The system keeps the lowest byte of a status.
                self.exit = Some(given.unwrap_or(1) as u8);
                self.quit = true;
            }
            More::Update => {
                if self.buffer.modified() {
                    self.file_command(b'X', range, args, bang, out)?;
                }
            }
            More::SaveAs => {
                if args.is_empty() {
                    return Err("Argument required");
                }
                let name = self.filename(args)?;
                self.not_loaded(&name)?;
                self.file_command(b'S', None, args, bang, out)?;
                if self.phase().is_some() {
                    // Measured: it has the name, and no file.
                    return Err(super::terminal::NO_FILE);
                }
            }
            More::New => {
                let how = Leaving {
                    force: bang,
                    ..Default::default()
                };
                return self.new_buffer(how, true, out);
            }
            More::Buffer => {
                // The argument can have a command in front of it.
                let mut args = args;
                let first = super::commands::first_command(&mut args)?;
                let number = self.wanted_buffer(range.map(|r| r.1), args)?;
                self.go_to_buffer(number, buffer, out)?;
                return self.run_first(first, input, out);
            }
            More::Step(step) => {
                let count = number(&mut &args[..])?.or(range.map(|r| r.1)).unwrap_or(1);
                let number = self.step_to(step, count)?;
                return self.go_to_buffer(number, buffer, out);
            }
            More::Buffers => return self.list_buffers(bang, args, out),
            More::AddBuffer => return self.add_buffer(args),
            More::AddAlternate => return self.add_alternate(args),
            More::Saved(what) => return self.save_session(what, bang, args, input, out),
            More::DeleteBuffer(what) => return self.delete_buffers(what, bang, range, args, out),
            More::Each(list) => {
                let last = match list {
                    List::Buffers => self.last_number,
                    _ => self.arguments.len(),
                };
                // Measured: with ! the text of a buffer stays, and that of an argument is lost.
                let buffers = list == List::Buffers;
                let each = Each {
                    list: Some(list),
                    begun: false,
                    pages: false,
                    range: within(range, last)?,
                    how: Leaving {
                        force: bang && !buffers,
                        hide: bang && buffers || self.flag("hidden"),
                        anyway: bang,
                        ..Default::default()
                    },
                    command: args.to_vec(),
                };
                return self.in_each(each, input, out);
            }
            More::Arguments(what) => {
                // The files can have a command in front of them.
                let mut args = args;
                let first = match what {
                    Arguments::Edit => super::commands::first_command(&mut args)?,
                    _ => None,
                };
                self.change_arguments(what, range, args, bang, out)?;
                return self.run_first(first, input, out);
            }
            More::Hide => {
                // Closing the window hides its text. Before a command it is a word for that one.
                self.trusted()?;
                return self.close_numbered(range, false, true, out);
            }
            More::Close => {
                return self.close_numbered(range, bang, false, out);
            }
            More::Only => {
                if let Some((_, at)) = range {
                    let known = at.max(1) == self.window.max(1);
                    if !known && !self.window_command(WindowCommand::Go(at.max(1)), out)? {
                        return Err(ADDRESS);
                    }
                }
                self.window_command(WindowCommand::Only { force: bang }, out)?;
            }
            More::Split { across, view } => {
                let from = self.number;
                let by_number = args.starts_with(b"#");
                let (first, args) = self.make_window(across, range, args, out)?;
                let made = self.split;
                self.by_number = by_number;
                let own =
                    !args.is_empty() && self.number_of(&self.filename(&args)?) == Some(self.number);
                let result = match &args[..] {
                    b"" => Ok(()),
                    _ if own => {
                        // Measured: a window that asks for its own file starts at the top.
                        self.arrive_at((1, 0));
                        self.note = self.describe();
                        Ok(())
                    }
                    _ => self.file_command(b'e', None, &args, false, out),
                };
                self.by_number = false;
                if view && result.is_ok() {
                    let same = args.is_empty() || own;
                    let shown = if same { from } else { self.opened };
                    self.there_do(shown, |editor| editor.set_flag("readonly", true));
                }
                let named = !args.is_empty();
                return self.settle_named((from, made, named), result, first, input, out);
            }
            More::SplitNew { across } => {
                let from = self.number;
                let by_number = args.starts_with(b"#");
                let (first, args) = self.make_window(across, range, args, out)?;
                let made = self.split;
                let how = Leaving {
                    hide: true,
                    ..Default::default()
                };
                let own =
                    !args.is_empty() && self.number_of(&self.filename(&args)?) == Some(self.number);
                let result = match own {
                    true => Ok(()),
                    false => (self.foretell(&args))
                        .and_then(|()| self.new_buffer(how, args.is_empty(), out)),
                };
                let result = result.and_then(|()| match &args[..] {
                    b"" => Ok(()),
                    _ if own => {
                        // The file is there already, and nothing leaves it.
                        self.arrive_at((1, 0));
                        self.note = self.describe();
                        self.entered(out)
                    }
                    _ => {
                        self.by_number = by_number;
                        let new = self.number;
                        self.file_command(b'e', None, &args, false, out)?;
                        self.forget_new(new, from);
                        Ok(())
                    }
                });
                self.by_number = false;
                let named = !args.is_empty();
                return self.settle_named((from, made, named), result, first, input, out);
            }
            More::Tag(what @ (Tags::Select | Tags::Jump)) => {
                return self.choose_tag(what, Shows::Here, args, bang, input, out)
            }
            More::SplitTag(what @ (Tags::Select | Tags::Jump)) => {
                return self.choose_tag(what, Shows::Window, args, bang, input, out)
            }
            More::Preview(what) => return self.preview(what, bang, range, args, input, out),
            More::Included(what, defined) => {
                return self.search_included((what, defined), bang, range, args, out)
            }
            More::CheckPath if !args.is_empty() => {
                return Err(self.blame(args, "Trailing characters"));
            }
            More::CheckPath => return self.check_path(bang, out),
            More::Tag(what) => return self.tags(what, args, range.map(|r| r.1), bang, out),
            More::SplitTag(_) => {
                let from = self.number;
                self.make_window(false, None, b"", out)?;
                let made = self.split;
                let result = self.tags(Tags::Go, args, range.map(|r| r.1), bang, out);
                return self.settle_window(from, made, result, None, input, out);
            }
            More::Find { split } => {
                let name = self.name_in_path(args, range.map_or(1, |r| r.1.max(1)))?;
                if split {
                    let across = false;
                    let split = More::Split {
                        across,
                        view: false,
                    };
                    return self.more(split, false, None, &name, input, out);
                }
                self.file_command(b'e', None, &name, bang, out)?;
            }
            More::SplitBuffer => {
                let mut args = args;
                let first = super::commands::first_command(&mut args)?;
                let number = self.wanted_buffer(range.map(|r| r.1), args)?;
                if self.finds_window(number, out)? {
                    return self.run_first(first, input, out);
                }
                let from = self.number;
                self.make_window(false, None, b"", out)?;
                let made = self.split;
                let result = self.go_to_buffer(number, buffer, out);
                return self.settle_window(from, made, result, first, input, out);
            }
            More::Beside | More::Placed(_) => {
                if args.is_empty() {
                    return Err("Argument required");
                }
                let before = self.shape;
                match what {
                    More::Placed(place) => self.shape.0 = place,
                    _ => self.shape.1 = true,
                }
                let mut line = args.to_vec();
                if let Some((_, count)) = range {
                    line.splice(0..0, count.to_string().bytes());
                }
                let named = what.modifier(b"").and_then(|how| how.named(false, None));
                let result = self.with_modifier(named, |editor| {
                    editor.keeps_mods = true;
                    editor.execute(&line, input, out)
                });
                self.shape = before;
                return result;
            }
            More::Tab(what) => return self.tab_command(what, range, bang, args, input, out),
            More::Resize => {
                let mut size = args;
                let sign = match size.first() {
                    Some(b'+') => 1,
                    Some(b'-') => -1,
                    _ => 0,
                };
                size = &size[usize::from(sign != 0)..];
                if !size.iter().all(u8::is_ascii_digit) {
                    return Err("Invalid argument");
                }
                // A window that is too large gets what there is.
                let given = super::value::number_of(size) as usize;
                let size = match Some(given).filter(|_| !size.is_empty()) {
                    None if sign == 0 => Size::Most,
                    Some(size) if sign == 0 => Size::Exactly(size),
                    size => {
                        Size::More(sign * isize::try_from(size.unwrap_or(1)).unwrap_or(isize::MAX))
                    }
                };
                let (across, window) = (self.shape.1, range.map(|r| r.1));
                let command = WindowCommand::Resize {
                    across,
                    size,
                    window,
                };
                self.window_command(command, out)?;
            }
            More::WindowKey => {
                let [key] = args else {
                    return Err("Invalid argument");
                };
                let count = range.map(|r| r.1);
                self.window_command(WindowCommand::Key { key: *key, count }, out)?;
            }
            More::EachWindow => {
                let range = match range {
                    // As many as there are when it gets there.
                    None => (1, usize::MAX),
                    range => within(range, self.windows.max(1))?,
                };
                let each = Each {
                    list: None,
                    begun: false,
                    pages: false,
                    range,
                    how: Leaving::default(),
                    command: args.to_vec(),
                };
                return self.in_each(each, input, out);
            }
            // Vim's help, range: line 0 is line 1 for these.
            More::Fold if bang => return Err(super::own::NO_BANG),
            More::Fold | More::TurnFolds { .. } if !args.is_empty() => {
                return Err(self.blame(args, "Trailing characters"));
            }
            More::DoInFolds { .. } if args.is_empty() => return Err("Argument required"),
            More::Fold => return self.make_fold(from_one(range.unwrap_or(here))),
            More::TurnFolds { open } => {
                let turn = if open { Turn::Open } else { Turn::Close };
                return self.turn_folds(from_one(range.unwrap_or(here)), turn, bang, 1);
            }
            More::DoInFolds { closed } => {
                let range = from_one(range.unwrap_or((1, self.buffer.rows())));
                return self.do_in_folds(range, closed, args, input, out);
            }
            More::View => {
                let mut args = args;
                let first = super::commands::first_command(&mut args)?;
                let own = self.filename(args).is_ok_and(|name| name == self.name);
                let before = std::mem::replace(&mut self.settings.only_read, !own);
                let result = self.file_command(b'e', None, args, bang, out);
                self.settings.only_read = before;
                result?;
                self.there_do(self.opened, |editor| editor.set_flag("readonly", true));
                return self.run_first(first, input, out);
            }
            More::Set(scope) => return self.set_options(scope, args, out),
            More::CheckTime => {
                let only = match (range, args) {
                    (None, b"") => None,
                    _ => Some(self.wanted_buffer(range.map(|r| r.1), args)?),
                };
                return self.look_at_files(only, out);
            }
            More::Previous => {
                let back = number(&mut &args[..])?.or(range.map(|r| r.1)).unwrap_or(1);
                let to = self.argument_before(back)?;
                return self.go_to_argument(to, bang, out);
            }
            More::First => return self.go_to_argument(0, bang, out),
            More::Last => {
                return self.go_to_argument(self.arguments.len().saturating_sub(1), bang, out)
            }
            More::WriteNext => {
                self.save_to_leave(false, out, |editor, out| {
                    editor.file_command(b'X', None, args, bang, out)
                })?;
                let count = range.map_or(1, |r| r.1);
                return self.go_to_argument(self.index.saturating_add(count), bang, out);
            }
            More::WritePrevious => {
                self.save_to_leave(false, out, |editor, out| {
                    editor.file_command(b'X', None, args, bang, out)
                })?;
                let to = self.argument_before(range.map_or(1, |r| r.1))?;
                return self.go_to_argument(to, bang, out);
            }
            More::Opens(what) => {
                return self.open_for(what, bang, range.map(|r| r.1), args, input, out);
            }
            More::Scripted => return Err(SCRIPT),
            More::Events(what) => match what {
                Events::Command => return self.autocmd(args, bang, out),
                Events::Group => return self.augroup(args, bang, out),
                Events::Do => return self.do_event(args, out),
                Events::DoAll => return self.do_event_everywhere(args, out),
                Events::Types => return self.filetype(args, out),
                Events::Type => return self.set_new_type(args, out),
                Events::Own => return self.define(args, bang, out),
                Events::NotOwn if args.is_empty() => {
                    return Err(self.blame(b"delcommand", super::functions::ARGUMENT_REQUIRED));
                }
                Events::NotOwn => return self.undefine(Some(args)),
                Events::NoOwn if !args.is_empty() => {
                    return Err(self.blame(args, "Trailing characters"));
                }
                Events::NoOwn => return self.undefine(None),
            },
            More::Messages if args == b"clear" => self.messages.clear(),
            More::Messages if !args.is_empty() => return Err("Invalid argument"),
            More::Messages => {
                for line in self.messages.iter().filter(|line| self.sifts(line)) {
                    out.write_all(&seen(line))
                        .and_then(|()| out.write_all(b"\n"))
                        .map_err(|_| WRITE)?;
                }
                if self.mode_ended == Some(self.messages.len()) && !self.messages.is_empty() {
                    // Measured: the name of a mode that went away is an empty message.
                    out.write_all(b"\n").map_err(|_| WRITE)?;
                }
            }
            More::Encoding if matches!(args, b"" | b"utf-8" | b"utf8") => {}
            More::Encoding => return Err(super::settings::ONE_VALUE),
            More::Redraw => {
                (self.redrawn, self.answered) = (true, None);
                self.say_pending(out)?;
                self.fit_all_terminals(out)?;
                if self.ask && self.typist.is_some() && self.aside.is_none() {
                    self.window_command(super::WindowCommand::Redraw, out)?;
                }
                if self.ask && self.redirect.is_none() {
                    out.write_all(super::REDRAWN).map_err(|_| WRITE)?;
                }
            }
            More::History => {
                let given = args;
                let kinds = history_kinds(&mut args);
                let range = kinds.and_then(|_| history_range(args));
                let (Some((lines, terms)), Some((first, last))) = (kinds, range) else {
                    return Err(self.blame(given, "Trailing characters"));
                };
                for (searches, shows) in [(false, lines), (true, terms)] {
                    if shows {
                        let command = WindowCommand::History {
                            searches,
                            first,
                            last,
                        };
                        self.window_command(command, out)?;
                    }
                }
            }
            More::Start(prefix, key) => self.starts = Some(((prefix, key), bang)),
            More::Folder(reach) => return self.go_to_folder(reach, args, bang, out),
            More::Redirect => return self.redirect_to(args, bang),
            More::Sleep => {
                let mut rest = args;
                let given = number(&mut rest)?.or(range.map(|r| r.1)).unwrap_or(1) as u64;
                if given == 0 {
                    let args = String::from_utf8_lossy(args);
                    self.detail = format!("E939: Positive count required: sleep {args}").into();
                    return Err(crate::functions::WHOLE);
                }
                let time = match rest.trim_ascii() {
                    b"" => given.saturating_mul(1000),
                    b"m" => given,
                    _ => return Err(self.blame(rest, "Not an argument")),
                };
                if let Some(asker) = self.asker.as_ref().filter(|_| self.has_echoed && self.ask) {
                    asker.tell(&self.echoed.0);
                }
                self.sleep_for(std::time::Duration::from_millis(time), out);
            }
            More::Character => self.note = self.character(here.0, self.cursor),
            More::ForgetJumps => self.jumps.clear(),
            More::Places { .. } | More::JoinChanges if !args.is_empty() => {
                return Err(self.blame(args, "Trailing characters"));
            }
            More::Places { changes } if self.ask => {
                self.window_command(WindowCommand::ListPlaces { changes }, out)?;
            }
            More::Places { changes } => {
                let title: &[u8] = match changes {
                    true => b"change line  col text\n>\n",
                    false => b" jump line  col file/text\n>\n",
                };
                out.write_all(title).map_err(|_| WRITE)?;
            }
            More::JoinChanges => {
                self.modifiable()?;
                self.buffer.join_changes()?;
            }
            More::GoTo => {
                let mut rest = args;
                let given = number(&mut rest)?;
                if !rest.is_empty() {
                    return Err(self.blame(rest, "Trailing characters"));
                }
                match given.or(range.map(|range| range.1)).unwrap_or(1) {
                    0 => return Err("E939: Positive count required"),
                    count => self.go_to_byte(count),
                }
            }
            More::Memory { write } => return self.use_session_file(write, bang, args),
            More::Menu(what) => return self.menu_command(what, bang, range, &barred(args), out),
            More::OldFiles => {
                let mut list = Vec::new();
                for (at, name) in self.old_files().enumerate() {
                    if self.sifts(name) {
                        list.extend(format!("{}: ", at + 1).bytes());
                        list.extend_from_slice(&seen(name));
                        list.push(b'\n');
                    }
                }
                if list.is_empty() {
                    self.note = "No old files".into();
                }
                let most = self.old_files().count();
                out.write_all(&list).map_err(|_| WRITE)?;
                if self.browsing && !list.is_empty() {
                    let force = bang;
                    return self.ask_to_pick(Picking::File { most, force }, input, out);
                }
            }
            More::CopyName => {
                let name = self.copy_name();
                self.note = name.unwrap_or_else(|| "No swap file".to_owned());
            }
            More::Directory => {
                let here = std::env::current_dir().map_err(|_| "Unknown")?;
                out.write_all(&seen(here.as_os_str().as_bytes()))
                    .and_then(|()| out.write_all(b"\n"))
                    .map_err(|_| WRITE)?;
            }
            More::Substitute { magic } => {
                let before = self.flag("magic");
                self.set_flag("magic", magic);
                let (lo, hi) = range.unwrap_or(here);
                let line = [format!("{lo},{hi}s").as_bytes(), args].concat();
                let result = self.execute(&line, input, out);
                self.set_flag("magic", before);
                return result;
            }
            More::Runtime => {
                return self.runtime(args, bang, input, out);
            }
            More::Package => self.add_packages(args, bang, out)?,
            More::Packages => self.load_all_packages(args, bang, out)?,
            More::Compiler => self.compiler(args, bang, out)?,
            More::Colors(what) => match what {
                Colors::Syntax => self.syntax(args, out)?,
                Colors::Highlight => self.highlight(args, bang, out)?,
                Colors::Scheme => self.colorscheme(args, out)?,
                Colors::Match => self.match_command(range.map_or(1, |r| r.1), args)?,
                Colors::Brackets(on) => self.colors.brackets = on,
            },
            More::Help(what) => self.help(what, args, bang, out)?,
            More::Sign => self.sign(args, out)?,
            More::Terminal => self.terminal_command(range, args, out)?,
            More::Spell(what) => {
                let count = range.map(|range| range.1);
                return self.spell_commands(what, bang, count, args, input, out);
            }
            More::Compare(what) => {
                return self.compare_command(what, bang, range, args, input, out)
            }
            More::Errors(what, location) => {
                return self.errors((what, location), bang, range, args, input, out)
            }
            // These run what comes after them, and never come here.
            More::Before(_) => {}
            More::Nothing => {}
            More::Refused(why) => return Err(why),
            More::Newer(why) => {
                if why == NEWER_COMMAND {
                    self.detail = args.to_vec();
                }
                return Err(why);
            }
        }
        Ok(())
    }

    /// Type keys as in normal mode, on each line of a range or where the cursor is.
    fn normal(
        &mut self,
        range: Option<(usize, usize)>,
        args: &[u8],
        plain: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let keys = args.strip_prefix(b" ").unwrap_or(args);
        if keys.is_empty() {
            return Err("Argument required");
        }
        if let Some((lo, hi)) = range.filter(|_| !self.buffer.is_empty()) {
            self.buffer.check(lo, hi)?;
        }
        if self.typist.is_none() {
            return Err("Recursive use of :normal");
        }
        if let Some((row, col)) = self.went.take() {
            // The command before this one has moved the cursor.
            self.buffer.focus(row);
            self.cursor = col.unwrap_or_else(|| self.first_text());
        }
        if let Some(rows) = range {
            return self.type_in_lines(keys, !plain, rows, out);
        }
        let held = self.buffer.hold(true);
        self.type_keys(keys, self.in_global, !plain, out);
        self.buffer.hold(held);
        self.typed = true;
        self.checkpoint()?;
        self.thrown_by_keys()
    }
    /// Type keys as a person would. These are commands of their own, and what they do to an
    /// empty text is for the screen editor to say, as it is for the keys of a person.
    pub(crate) fn type_keys(
        &mut self,
        keys: &[u8],
        whole: bool,
        mapped: bool,
        out: &mut dyn Write,
    ) {
        let Some(mut typist) = self.typist.take() else {
            return;
        };
        self.buffer.end_loan();
        let running = std::mem::replace(&mut self.running, false);
        typist.type_keys(self, keys, whole, mapped, out);
        self.running = running;
        self.typist = Some(typist);
    }
    /// Type all the keys of feedkeys() at once.
    pub(crate) fn type_now(&mut self, out: &mut dyn Write) -> Result<()> {
        let mut left = 1000;
        while !self.keys_to_type.is_empty() && left > 0 && self.typist.is_some() {
            left -= 1;
            let super::Feed {
                mut keys,
                mapped,
                typed,
                ..
            } = self.keys_to_type.remove(0);
            while self
                .keys_to_type
                .first()
                .is_some_and(|next| (next.mapped, next.typed) == (mapped, typed))
            {
                keys.extend(self.keys_to_type.remove(0).keys);
            }
            let held = self.buffer.hold(true);
            self.feeding = true;
            self.fed_as_typed = typed;
            self.type_keys(&keys, false, mapped, out);
            self.feeding = false;
            self.buffer.hold(held);
            self.typed = true;
            self.checkpoint()?;
            self.thrown_by_keys()?;
        }
        Ok(())
    }
    /// A command that keys typed has failed. Says whether some commands try them.
    pub fn throw(&mut self, error: &'static str) -> bool {
        if self.trying > 0 {
            return self.caught_error(error, b"normal") == super::script::THROWN;
        }
        (self.gave_up, self.failed) = (true, true);
        false
    }
    /// Keep an exception for the command that led here, if some commands try that one.
    pub fn keep_thrown(&mut self, error: &'static str) -> Result<()> {
        match error == super::script::THROWN && self.thrown_by_keys().is_err() {
            true => Ok(()),
            false => Err(error),
        }
    }
    /// What keys threw, for the command that typed them.
    pub(crate) fn thrown_by_keys(&mut self) -> Result<()> {
        match self.thrown {
            Some(_) if self.trying > 0 => Err(super::script::THROWN),
            _ => Ok(()),
        }
    }
    /// What keys said, that :normal or a function typed.
    pub fn note_keys(&mut self, note: String) {
        (self.note, self.noted_by_keys) = (note, true);
    }
    /// Type keys at the start of each of some lines. Measured: Vim counts them, wherever the
    /// keys leave the lines that they had at first.
    pub(crate) fn type_in_lines(
        &mut self,
        keys: &[u8],
        mapped: bool,
        (from, to): (usize, usize),
        out: &mut dyn Write,
    ) -> Result<()> {
        let held = self.buffer.hold(true);
        let mut result = Ok(());
        for row in from..=to {
            self.buffer.focus(row.min(self.buffer.len()));
            self.type_keys(keys, true, mapped, out);
            if self.quit || self.aborted || crate::interrupted() {
                break;
            }
            result = self.thrown_by_keys();
            if result.is_err() {
                break;
            }
            if self.waits() {
                let rest = super::commands::Later::Normal(keys.to_vec(), mapped, (row + 1, to));
                self.wait(rest);
                break;
            }
        }
        self.buffer.hold(held);
        self.typed = true;
        // The keys said what there is to say about each line.
        self.quiet = !self.in_global;
        self.checkpoint()?;
        result
    }

    fn sort(&mut self, (lo, hi): (usize, usize), args: &[u8], reverse: bool) -> Result<()> {
        let rules = self.sort_rules(args, true)?;
        if self.buffer.is_empty() {
            return Ok(());
        }
        self.buffer.check(lo, hi)?;
        let mut lines = Vec::with_capacity(hi + 1 - lo);
        for row in lo..=hi {
            self.checkpoint()?;
            let text = self.buffer.lines[row - 1].text.clone();
            // Lines without the pattern come first, in the order that they have.
            let part = rules.part(&text, row)?.unwrap_or_default();
            let key = key(&part, rules.kind);
            lines.push((text, part, key));
        }
        order(
            &mut lines,
            rules.kind == 0,
            rules.collation.as_ref(),
            reverse,
        );
        if rules.unique {
            lines.dedup_by(|b, a| {
                if rules.icase {
                    a.0.eq_ignore_ascii_case(&b.0)
                } else {
                    a.0 == b.0
                }
            });
        }
        // Measured: lines that were in order already are a step for undo all the same.
        let lines = lines.into_iter().map(|line| line.0).collect();
        self.rework(lo, hi, lines);
        self.buffer.focus(lo);
        Ok(())
    }

    /// :uniq, as Vim's reference manual describes it: of lines in a row that are alike, the first
    /// one stays, or with `u` only those that are like none, and with a `!` only those of which
    /// there are several.
    fn unique(&mut self, (lo, hi): (usize, usize), args: &[u8], repeated: bool) -> Result<()> {
        let rules = self.sort_rules(args, false)?;
        if self.buffer.is_empty() {
            return Ok(());
        }
        self.buffer.check(lo, hi)?;
        let alone = rules.unique && !repeated;
        let mut lines = Vec::new();
        // The first of the lines that are alike, what counts of it, and how many there are.
        let mut last: Option<(Text, (bool, Vec<u8>), usize)> = None;
        let mut keep = |group: Option<(Text, (bool, Vec<u8>), usize)>| {
            let wanted = |count: usize| {
                if repeated {
                    count > 1
                } else {
                    !alone || count == 1
                }
            };
            lines.extend(group.filter(|group| wanted(group.2)).map(|group| group.0));
        };
        for row in lo..=hi {
            self.checkpoint()?;
            let text = self.buffer.lines[row - 1].text.clone();
            // A line without the pattern is only like another one that has none.
            let part = match rules.part(&text, row)? {
                Some(part) => (true, part),
                None => (false, text.to_vec()),
            };
            let alike = |other: &(bool, Vec<u8>)| match &rules.collation {
                Some(collation) if other.0 && part.0 => {
                    collation.compare(&other.1, &part.1).is_eq()
                }
                _ => *other == part,
            };
            match &mut last {
                Some(group) if alike(&group.1) => group.2 += 1,
                _ => keep(last.replace((text, part, 1))),
            }
        }
        keep(last);
        if lines.len() <= hi - lo {
            self.rework(lo, hi, lines);
        }
        self.buffer.focus(lo.min(self.buffer.rows()));
        Ok(())
    }

    /// Read these arguments. Only :sort knows numbers.
    fn sort_rules(&mut self, args: &[u8], numbers: bool) -> Result<Rules> {
        let mut s = args;
        let mut rules = Rules::default();
        while let Some((&b, rest)) = s.split_first() {
            let from = std::mem::replace(&mut s, rest);
            match b {
                b' ' | b'\t' => {}
                b'i' => rules.icase = true,
                b'u' => rules.unique = true,
                b'r' => rules.on_match = true,
                b'n' | b'f' | b'x' | b'o' | b'b' if rules.kind == 0 && numbers => rules.kind = b,
                b'l' => rules.collation = Some(self.collation()),
                b'"' => break,
                b if !b.is_ascii_alphabetic() && rules.pattern.is_none() => {
                    let (text, closed) = self.pattern_field(&mut s, b)?;
                    if !closed {
                        return Err(self.blame(&text, OPEN_SORT));
                    }
                    rules.pattern = Some(self.pattern(&text, None)?);
                }
                // Two kinds of numbers.
                b'n' | b'f' | b'x' | b'o' | b'b' if numbers => return Err("Invalid argument"),
                _ => return Err(self.blame(from, BAD_SORT)),
            }
        }
        Ok(rules)
    }

    fn align(&mut self, (lo, hi): (usize, usize), side: Side, args: &[u8]) -> Result<()> {
        self.buffer.check(lo, hi)?;
        let mut s = args;
        let given = number(&mut s)?;
        if !s.trim_ascii().is_empty() {
            return Err(self.blame(s, "Trailing characters"));
        }
        let width = match (given, self.num("textwidth")) {
            (Some(n), _) if n > 0 => n,
            (_, 0) => 80,
            (_, width) => width,
        };
        if width.max(given.unwrap_or(0)) > usize::from(u16::MAX) {
            return Err("Column size too large");
        }
        let dot = self.buffer.dot;
        for row in lo..=hi {
            self.checkpoint()?;
            let line = self.buffer.line(row).unwrap_or_default();
            let text = line.trim_ascii_start();
            let columns = super::Columns {
                tabstop: self.stops(),
                list: false,
            };
            if text.is_empty() && side != Side::Left {
                continue;
            }
            // Blanks at the end do not count.
            let cells = columns.width(text.trim_ascii_end());
            let indent = match side {
                Side::Left => given.unwrap_or(0),
                Side::Center => width.saturating_sub(cells) / 2,
                Side::Right => width.saturating_sub(cells),
            };
            let new = [&self.gap(0, indent)[..], text].concat();
            if new == line {
                // Measured: this is a step for undo all the same.
                self.buffer.touch(row);
            } else {
                self.buffer.edit(row - 1, 1, vec![new.into()])?;
            }
        }
        self.buffer.focus(dot);
        Ok(())
    }

    fn retab(&mut self, (lo, hi): (usize, usize), args: &[u8], spaces: bool) -> Result<()> {
        let given = args.trim_ascii();
        if !given.is_empty() && given != b"0" {
            // What is wrong with the numbers, and with what is after them.
            let end = given
                .iter()
                .take_while(|b| b.is_ascii_digit() || **b == b',');
            let end = end.count();
            match &given[end..] {
                [] if given.starts_with(b",") || given.ends_with(b",") => {
                    return Err(self.blame(given, super::functions::WRONG_ARGUMENT));
                }
                [] => self.check_stops(given)?,
                rest if rest[0] == b' ' => {
                    return Err(self.blame(given, super::functions::WRONG_ARGUMENT));
                }
                rest => {
                    let rest = rest.to_vec();
                    return Err(self.blame(&rest, super::functions::WRONG_ARGUMENT));
                }
            }
        }
        if self.buffer.is_empty() {
            return Ok(());
        }
        self.buffer.check(lo, hi)?;
        let old = super::Columns {
            tabstop: self.stops(),
            list: false,
        };
        if !matches!(given, b"" | b"0") {
            // Measured: a number alone is for vartabstop if that has a value.
            let mut rest = given;
            match number(&mut rest)? {
                Some(n) if rest.is_empty() && self.value("vartabstop").is_empty() => {
                    self.set_number("tabstop", n)?;
                }
                _ => self.set_text_here("vartabstop", given.to_vec()),
            }
        }
        let dot = self.buffer.dot;
        for row in lo..=hi {
            self.checkpoint()?;
            let line = self.buffer.line(row).unwrap_or_default();
            if !line.contains(&b'\t') && !(spaces && line.windows(2).any(|w| w == b"  ")) {
                continue;
            }
            let mut out = Vec::with_capacity(line.len());
            let (mut start, mut column) = (0, 0);
            while start < line.len() {
                let blank = |b: &u8| matches!(b, b' ' | b'\t');
                let run = line[start..].iter().take_while(|b| blank(b)).count();
                let end = start + run;
                let next = end + line[end..].iter().take_while(|b| !blank(b)).count();
                let after = old.width_from(&line[start..end], column);
                let part = &line[start..end];
                if part.contains(&b'\t') || spaces && run > 1 {
                    out.extend(self.gap(column, after - column));
                } else {
                    out.extend_from_slice(part);
                }
                out.extend_from_slice(&line[end..next]);
                column = old.width_from(&line[end..next], after);
                start = next;
            }
            // Measured: a line whose blanks stay as they are is a change too.
            if spaces || out != line {
                self.buffer.edit(row - 1, 1, vec![out.into()])?;
            }
        }
        self.buffer.focus(dot);
        (self.typed, self.refitted) = (true, true);
        Ok(())
    }

    fn show_registers(&self, names: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut text = b"Type Name Content\n".to_vec();
        let order = b"\"0123456789abcdefghijklmnopqrstuvwxyz-";
        for &name in order {
            let Some((lines, shape)) = self.buffer.register(name) else {
                continue;
            };
            if !names.is_empty() && !names.contains(&name) {
                continue;
            }
            let mut content = lines.join(&b"^J"[..]);
            if !self.sifts(&content) {
                continue;
            }
            let kind = match shape {
                RegisterShape::Chars => b'c',
                RegisterShape::Lines => {
                    content.extend(b"^J");
                    b'l'
                }
                RegisterShape::Block(_) => b'b',
            };
            text.extend([b"  ", &[kind][..], b"  \"", &[name], b"   "].concat());
            // Long text is cut at the edge of the screen, where the last column stays free.
            let room = self.screen_columns().saturating_sub(12);
            let shown = super::without_controls(&content);
            let end = shown.unit_indices().map(|(at, _)| at).nth(room);
            text.extend_from_slice(&shown[..end.unwrap_or(shown.len())]);
            text.push(b'\n');
        }
        let alternate = self.alternate_name().to_vec();
        let others = [
            (b'.', &self.last_insertion),
            (b':', &self.last_command),
            (b'%', &self.name),
            (b'#', &alternate),
            (b'/', &self.last_pattern),
        ];
        for (name, value) in others {
            let wanted = names.is_empty() || names.contains(&name);
            if !value.is_empty() && wanted && self.sifts(value) {
                text.extend([b"  c  \"", &[name][..], b"   "].concat());
                text.extend(super::without_controls(value));
                text.push(b'\n');
            }
        }
        out.write_all(&text).map_err(|_| WRITE)
    }

    fn show_marks(&mut self, names: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut list = vec![];
        // The last column stays free.
        let room = self.screen_columns().saturating_sub(16);
        let order = (b"'".iter().copied())
            .chain(b'a'..=b'z')
            .chain(b'A'..=b'Z')
            .chain(b'0'..=b'9')
            .chain(*b"\"[]^.<>");
        for name in order {
            if !names.is_empty() && !names.contains(&name) {
                continue;
            }
            let far = self.far_mark(name);
            let ((row, col), line) = match (self.buffer.marked(name), &far) {
                (Ok(place), _) => {
                    let line = self.buffer.line(place.0).unwrap_or_default();
                    (place, line.trim_ascii_start())
                }
                (_, Some((file, place))) => {
                    let name = self.name_of(*file).unwrap_or_default();
                    let own = self.number_of(name) == Some(self.number);
                    let line = self.buffer.line(place.0).filter(|_| own);
                    (*place, line.map_or(name, <[u8]>::trim_ascii_start))
                }
                _ => continue,
            };
            if !self.sifts(line) {
                continue;
            }
            let shown = super::without_controls(line);
            let end = shown.unit_indices().map(|(at, _)| at).nth(room);
            let mut text = format!(" {} {row:6} {col:4} ", char::from(name)).into_bytes();
            text.extend_from_slice(&shown[..end.unwrap_or(shown.len())]);
            text.push(b'\n');
            list.extend(text);
        }
        if list.is_empty() && !names.is_empty() {
            self.detail = names.to_vec();
            return Err("No such mark");
        }
        let list = [b"mark line  col file/text\n", &list[..]].concat();
        out.write_all(&list).map_err(|_| WRITE)
    }

    fn delete_marks(&mut self, args: &[u8], all: bool) -> Result<()> {
        if all {
            if !args.is_empty() {
                return Err("Invalid argument");
            }
            self.buffer.forget_marks(|name| name.is_ascii_lowercase());
            return Ok(());
        }
        if args.is_empty() {
            return Err("Argument required");
        }
        let mut s = args;
        while let Some((&from, rest)) = s.split_first() {
            let to = match rest {
                [b'-', to, ..] => *to,
                [b'-'] => return Err("Invalid argument"),
                _ => from,
            };
            let kind = |b: u8| {
                (
                    b.is_ascii_lowercase(),
                    b.is_ascii_uppercase(),
                    b.is_ascii_digit(),
                )
            };
            let single = b" \"^.[]<>".contains(&from) && to == from;
            if to < from
                || !single && (kind(from) == (false, false, false) || kind(from) != kind(to))
            {
                return Err("Invalid argument");
            }
            self.buffer.forget_marks(|name| (from..=to).contains(&name));
            self.forget_far_marks(|name| (from..=to).contains(&name));
            s = if to == from && rest.first() != Some(&b'-') {
                rest
            } else {
                &rest[2..]
            };
        }
        Ok(())
    }

    /// :undo N, :earlier, and :later. Returns where the last of the changes was, if there
    /// was one to undo or to redo.
    fn undo_by(&mut self, what: More, args: &[u8]) -> Result<Option<Spot>> {
        let mut s = args;
        let count = number(&mut s)?;
        self.buffer.settle();
        if matches!(what, More::Undo) {
            let Some(to) = count.filter(|_| s.is_empty()) else {
                return Err(self.blame(s, "Trailing characters"));
            };
            if to > 0 && !self.buffer.has_change(to) {
                return Err(self.blame(args, "Undo number not found"));
            }
            return self.go_to_change(to);
        }
        let back = matches!(what, More::Earlier);
        let n = count.unwrap_or(1);
        let seconds = match s {
            b"" if n == 0 => return self.go_to_state(self.buffer.state()),
            b"" => return self.go_by_states(back, n),
            b"f" => {
                let to = self.buffer.state_by_writes(back, n);
                return self.go_from_here(back, to);
            }
            b"s" => 1,
            b"m" => 60,
            b"h" => 3600,
            b"d" => 86400,
            _ => return Err(self.blame(args, "Invalid time")),
        };
        let time = (n as u64).saturating_mul(seconds);
        let to = self.buffer.state_by_time(back, time);
        let went = self.go_from_here(back, to.map(|(state, _)| state))?;
        if let Some((_, change)) = to.filter(|_| back && went.is_some()) {
            // Measured: the message is about the change at that time.
            self.name_change(change);
        }
        Ok(went)
    }
    /// Go to a state, or say that there is none in that direction.
    fn go_from_here(&mut self, back: bool, to: Option<usize>) -> Result<Option<Spot>> {
        match to {
            Some(to) if back || to != self.buffer.state() => self.go_to_state(to),
            _ if back => Err(super::buffer::OLDEST),
            _ => Err(super::buffer::NEWEST),
        }
    }

    pub(crate) fn go_to_argument(
        &mut self,
        index: usize,
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let file = match self.arguments.get(index) {
            Some(file) => file,
            None if self.arguments.len() < 2 => return Err("Only one file"),
            None => return Err("Cannot go beyond last file"),
        };
        let file = file.clone();
        self.go_to_file(index, &file, force, out)?;
        self.go_on_from(index);
        Ok(())
    }
}
