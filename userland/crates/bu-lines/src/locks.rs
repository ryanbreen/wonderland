//! What scripts cannot do while something waits for the value of an expression: Vim's
//! reference manual, textlock. The commands and the functions that change something ask here.
use super::{
    compare::Compare,
    errors::Errors,
    events::Events,
    includes::Matches,
    more::{Colors, More},
    script::Word,
    spell::Spell,
    tabs::Tabs,
    tags::Tags,
    Editor, Result,
};

const TEXT: &str = "E565: Not allowed to change text or change window";
const HERE: &str = "E523: Not allowed here";
pub(crate) const SANDBOX: &str = "E48: Not allowed in sandbox";
const SANDBOX_NAMED: &str = "E48: Not allowed in sandbox:";

/// The commands that :sandbox lets run: Vim's reference manual, sandbox. Measured with each one.
const SANDBOXED: &[&str] = &[
    "", "aboveleft", "ascii", "belowright", "botright", "break", "browse", "call", "catch",
    "confirm", "const", "continue", "defcompile", "defer", "display", "echo", "echoerr", "echohl", "echomsg",
    "echon", "else", "elseif", "endfor", "endif", "endtry", "endwhile", "eval", "execute",
    "finally", "finish", "fold", "foldclose", "foldopen", "for", "function", "global", "hide",
    "highlight", "if", "keepalt", "keepjumps", "keepmarks", "keeppatterns", "leftabove",
    "legacy", "let", "lockmarks", "lockvar", "mark", "noautocmd", "nohlsearch", "normal",
    "noswapfile", "oldfiles", "packadd", "packloadall", "perl", "print", "registers", "return",
    "rightbelow", "runtime", "sandbox", "scriptnames", "set", "setglobal", "setlocal", "silent",
    "source", "tab", "throw", "topleft", "try", "unlet", "unlockvar", "unsilent", "verbose",
    "vertical", "vglobal", "while",
];
/// The functions that it does not.
const UNTRUSTED: &[&str] = &[
    "append",
    "appendbufline",
    "autocmd_add",
    "autocmd_delete",
    "bufadd",
    "bufload",
    "chdir",
    "complete",
    "complete_add",
    "delete",
    "deletebufline",
    "feedkeys",
    "filecopy",
    "ch_logfile",
    "ch_open",
    "histadd",
    "histdel",
    "job_start",
    "mapset",
    "mkdir",
    "popup_atcursor",
    "popup_beval",
    "popup_create",
    "popup_dialog",
    "popup_menu",
    "popup_notification",
    "popup_setoptions",
    "prompt_setcallback",
    "prompt_setinterrupt",
    "prompt_setprompt",
    "readblob",
    "rename",
    "setbufline",
    "setbufvar",
    "setcharpos",
    "setcmdline",
    "setcursorcharpos",
    "setenv",
    "setfperm",
    "setloclist",
    "setqflist",
    "settagstack",
    "sign_define",
    "sign_place",
    "sign_placelist",
    "sign_undefine",
    "sign_unplace",
    "sign_unplacelist",
    "win_execute",
    "win_splitmove",
    "setline",
    "setpos",
    "settabvar",
    "settabwinvar",
    "setwinvar",
    "system",
    "systemlist",
    "term_dumpdiff",
    "term_dumpload",
    "term_dumpwrite",
    "term_sendkeys",
    "term_setrestore",
    "term_start",
    "timer_start",
    "writefile",
];
/// The options that nothing changes there, because a program or a file is behind them, or the
/// text itself could be lost, or because it names a function that runs later.
const SECURE: &[&str] = &[
    "backupdir",
    "bdir",
    "bufhidden",
    "bh",
    "buftype",
    "bt",
    "cdpath",
    "cdhome",
    "cdh",
    "diffexpr",
    "dex",
    "fsync",
    "fs",
    "langmap",
    "lmap",
    "mkspellmem",
    "msm",
    "modelineexpr",
    "mle",
    "patchexpr",
    "pex",
    "printexpr",
    "pexpr",
    "shellcmdflag",
    "shcf",
    "shellpipe",
    "sp",
    "shellquote",
    "shq",
    "shellredir",
    "srr",
    "shellxescape",
    "sxe",
    "shellxquote",
    "sxq",
    "spellfile",
    "spf",
    "spellsuggest",
    "sps",
    "titleold",
    "verbosefile",
    "vfile",
    "viewdir",
    "vdir",
    "cd",
    "charconvert",
    "ccv",
    "completefunc",
    "cfu",
    "directory",
    "dir",
    "equalprg",
    "ep",
    "errorfile",
    "ef",
    "exrc",
    "ex",
    "findfunc",
    "ffu",
    "formatprg",
    "fp",
    "grepprg",
    "gp",
    "helpfile",
    "hf",
    "keywordprg",
    "kp",
    "makeef",
    "mef",
    "makeprg",
    "mp",
    "omnifunc",
    "ofu",
    "operatorfunc",
    "opfunc",
    "packpath",
    "pp",
    "path",
    "pa",
    "quickfixtextfunc",
    "qftf",
    "runtimepath",
    "rtp",
    "secure",
    "shell",
    "sh",
    "tagfunc",
    "tfu",
    "thesaurusfunc",
    "tsrfu",
    "undodir",
    "udir",
    "viminfo",
    "vi",
    "viminfofile",
    "vif",
];

/// How much is locked. Each one has what is locked by those before it too.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub enum Lock {
    #[default]
    Free,
    /// The text stays, and so do the file and the windows: \= in :s.
    Text,
    /// No keys of :normal are typed: a mapping with <expr>.
    Keys,
    /// A line of the screen is drawn. What it runs can only read: no option changes, nothing is
    /// written, and no key is read.
    Drawing,
}

/// What a command or a function can change. Each one has its entry: the functions in their own
/// table, and the commands below.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Changes {
    /// It reads, or says something.
    Nothing,
    /// Variables, registers, mappings, own commands, events, colors, and the like.
    Script,
    /// The place of the cursor, which a line that is drawn gives back.
    Cursor,
    /// It runs a program, and reads what that says. Measured: a status line can do that, and
    /// many show the branch of a file so.
    Programs,
    /// Whatever its arguments say. What they run or change asks for itself.
    Parts,
    /// The text.
    Text,
    /// Which file is here, its name, or the list of files.
    Names,
    Windows,
    /// It types keys.
    Keys,
    Options,
    Marks,
    /// It writes, renames, or removes files.
    Files,
    /// It reads keys, or starts and stops inserting.
    Keyboard,
    /// The folder, the terminal, and the whole program.
    Outside,
}

impl Editor {
    /// Run something while more is locked.
    pub(crate) fn locked<T>(&mut self, lock: Lock, run: impl FnOnce(&mut Self) -> T) -> T {
        let before = self.lock;
        if lock > before {
            self.lock = lock;
        }
        let result = run(self);
        self.lock = before;
        result
    }
    /// Fail if a command or a function cannot run now that changes such things. This is asked
    /// before it runs, and again where its arguments decide what it changes.
    pub(crate) fn may(&self, change: Changes) -> Result<()> {
        use Changes::*;
        match change {
            Nothing | Script | Cursor | Programs | Parts => Ok(()),
            Text | Names | Windows => self.unlocked(),
            Keys => self.types_keys(),
            Options | Marks | Files | Keyboard | Outside => self.not_drawing(),
        }
    }
    /// Run a command in the sandbox: nothing it does can reach outside of the text.
    pub(crate) fn sandboxed(
        &mut self,
        line: &[u8],
        run: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.sandboxes += 1;
        let whole = [b"sandbox ", line.trim_ascii_start()].concat();
        let allowed = self.lets_run(line, &whole);
        let result = allowed.and_then(|()| run(self));
        self.sandboxes -= 1;
        result
    }
    /// Fail if a command cannot run in the sandbox that is around it.
    pub(crate) fn lets_run(&mut self, line: &[u8], whole: &[u8]) -> Result<()> {
        if self.sandboxes == 0 {
            return Ok(());
        }
        let name = super::script::full_name(line);
        let letters = line
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        // Measured: none of the user's own runs there.
        let own = name.is_empty() && self.has_command(&line[..letters]) > 0;
        match !own && SANDBOXED.iter().any(|known| known.as_bytes() == name) {
            // One that nothing knows has a message of its own.
            true => Ok(()),
            false => Err(self.blame(whole, SANDBOX_NAMED)),
        }
    }
    pub(crate) fn trusted(&self) -> Result<()> {
        match self.sandboxes {
            0 => Ok(()),
            _ => Err(SANDBOX),
        }
    }
    pub(crate) fn trusts_function(&self, name: &[u8]) -> Result<()> {
        match UNTRUSTED.iter().any(|known| known.as_bytes() == name) {
            true => self.trusted(),
            false => Ok(()),
        }
    }
    pub(crate) fn trusts_option(&self, name: &[u8]) -> Result<()> {
        let change = self.sandboxes > 0 && SECURE.iter().any(|known| known.as_bytes() == name);
        if change { Err(SANDBOX_NAMED) } else { Ok(()) }
    }
    /// Fail where the text, the file, and the windows have to stay.
    pub fn unlocked(&self) -> Result<()> {
        match self.lock {
            Lock::Free => Ok(()),
            _ => Err(TEXT),
        }
    }
    /// Fail if the text is not the one that it was, whatever changed it.
    pub(crate) fn unchanged(&self, version: u64) -> Result<()> {
        match version == self.buffer.revision() {
            true => Ok(()),
            false => Err(TEXT),
        }
    }
    /// Fail where no keys can be typed.
    fn types_keys(&self) -> Result<()> {
        match self.lock {
            Lock::Free | Lock::Text => Ok(()),
            Lock::Keys => Err(HERE),
            Lock::Drawing => Err(TEXT),
        }
    }
    /// Fail while a line of the screen is drawn.
    fn not_drawing(&self) -> Result<()> {
        match self.lock {
            Lock::Drawing => Err(HERE),
            _ => Ok(()),
        }
    }
    /// Fail if the editor cannot go to another file or window now: something is locked, or the
    /// text is no file, and has its window for a while only.
    pub fn can_leave(&self) -> Result<()> {
        self.unlocked()?;
        self.not_aside()
    }
    /// Fail for a file that a function or an event is only away from for a while.
    pub(crate) fn not_home(&self, number: usize) -> Result<()> {
        match self.homes.contains(&number) {
            true => Err("E937: Attempt to delete a buffer that is in use"),
            false => Ok(()),
        }
    }
}

impl More {
    pub(crate) fn changes(self) -> Changes {
        use Changes::*;
        match self {
            More::Registers
            | More::Marks
            | More::Changes
            | More::Buffers
            | More::Sleep
            | More::Character
            | More::OldFiles
            | More::CopyName
            | More::Places { .. }
            | More::Menu
            | More::PickMenu
            | More::Encoding
            | More::Redraw
            | More::History
            | More::Directory
            | More::Nothing
            | More::Refused(_)
            | More::Newer(_)
            | More::Tab(Tabs::List)
            | More::Included(Matches::Show | Matches::List, _)
            | More::CheckPath
            | More::Tag(Tags::List) => Nothing,
            More::Map(_)
            | More::Sign
            | More::Messages
            | More::Digraphs
            | More::Colors(
                Colors::Syntax
                | Colors::Highlight
                | Colors::Scheme
                | Colors::Match
                | Colors::Brackets(_),
            )
            | More::Events(
                Events::Command
                | Events::Group
                | Events::Types
                | Events::Own
                | Events::NotOwn
                | Events::NoOwn,
            ) => Script,
            More::Help(super::help::Help::Tags) => Files,
            More::Spell(what) => match what {
                Spell::Info => Nothing,
                Spell::Say(_) | Spell::Make => Files,
                Spell::Everywhere => Text,
                Spell::Dump => Windows,
            },
            // What the script does asks for itself.
            More::Saved(super::sessions::Saved::Load) => Parts,
            More::Saved(_) => Files,
            More::Terminal => Windows,
            More::Help(_) => Windows,
            More::Before(_)
            | More::Placed(_)
            | More::Beside
            | More::Tab(Tabs::Placed)
            | More::Runtime
            | More::Package
            | More::Packages
            | More::Compiler
            | More::Redirect
            | More::Scripted
            | More::Events(Events::Do | Events::DoAll) => Parts,
            More::Fold | More::DoInFolds { .. } => Parts,
            More::TurnFolds { .. } | More::GoTo => Cursor,
            More::Normal => Keys,
            More::Compare(what) => match what {
                Compare::Get | Compare::Put => Text,
                Compare::Split | Compare::Patch => Windows,
                _ => Options,
            },
            More::Sort
            | More::Align(_)
            | More::Retab
            | More::Undo
            | More::JoinChanges
            | More::Earlier
            | More::Later
            | More::Substitute { .. } => Text,
            // Measured: :update is one of these, and :write is not.
            More::Update
            | More::WriteQuitAll
            | More::QuitAll
            | More::Fail
            | More::New
            | More::Previous
            | More::First
            | More::Last
            | More::WriteNext
            | More::WritePrevious
            | More::Buffer
            | More::Step(_)
            | More::AddBuffer
            | More::AddAlternate
            | More::DeleteBuffer(_)
            | More::Each(_)
            | More::Arguments(_)
            | More::View
            | More::CheckTime
            | More::Tag(_)
            | More::Included(Matches::Go, _)
            | More::Find { split: false } => Names,
            More::Opens(_)
            | More::SplitTag(_)
            | More::Preview(_)
            | More::Included(..)
            | More::Hide
            | More::Split { .. }
            | More::SplitNew { .. }
            | More::SplitBuffer
            | More::Close
            | More::Only
            | More::WindowKey
            | More::EachWindow
            | More::Tab(_)
            | More::Find { split: true } => Windows,
            More::Errors(what, _) => match what {
                Errors::List | Errors::History => Nothing,
                Errors::Older | Errors::Newer | Errors::Close | Errors::Bottom => Windows,
                Errors::Open | Errors::Window => Windows,
                _ => Names,
            },
            More::Set(_) | More::Events(Events::Type) => Options,
            More::DeleteMarks | More::ForgetJumps => Marks,
            // Measured: :saveas can run where the text is locked, though the text gets another
            // name.
            More::WriteAll | More::SaveAs | More::Memory { .. } => Files,
            More::Start(..) => Keyboard,
            More::Resize | More::Folder(_) => Outside,
        }
    }
}

impl Word {
    pub(crate) fn changes(self) -> Changes {
        match self {
            Word::If
            | Word::ElseIf
            | Word::Else
            | Word::EndIf
            | Word::While
            | Word::EndWhile
            | Word::For
            | Word::EndFor
            | Word::Break
            | Word::Continue
            | Word::Try
            | Word::Catch
            | Word::Finally
            | Word::EndTry
            | Word::Throw
            | Word::Finish
            | Word::Return
            | Word::Echo
            | Word::EchoOn
            | Word::EchoMessage
            | Word::EchoError
            | Word::Execute
            | Word::Evaluate
            | Word::Defer
            | Word::Call => Changes::Parts,
            Word::ScriptNames => Changes::Nothing,
            // An option asks where it gets its value.
            Word::Let | Word::Constant | Word::Unlet => Changes::Parts,
            Word::Function
            | Word::EndFunction
            | Word::DeleteFunction
            | Word::Lock
            | Word::Unlock
            | Word::EchoLook => Changes::Script,
        }
    }
}

/// What a command that POSIX has changes, by its letter, or nothing if there is no such command.
pub(crate) fn changes(command: u8, range: bool) -> Option<Changes> {
    use Changes::*;
    Some(match command {
        b'a' | b'c' | b'd' | b'i' | b'j' | b'm' | b'r' | b's' | b't' | b'u' | b'x' | b'R' => Text,
        b'&' | b'~' | b'<' | b'>' => Text,
        b'!' if range => Text,
        // Measured: alone, :args and :file fail there too, and :preserve does.
        b'e' | b'f' | b'q' | b'F' | b'L' | b'N' | b'O' | b'P' | b'T' | b'V' | b'X' | b'Z' => Names,
        b'w' | b'W' => Files,
        b'k' => Marks,
        b'S' => Options,
        b'M' => Keyboard,
        b'!' | b'H' | b'I' | b'K' => Outside,
        b'g' | b'v' | b'@' => Parts,
        b'y' => Script,
        b'l' | b'n' | b'p' | b'z' | b'J' | b'=' | b'#' => Nothing,
        _ => return None,
    })
}
