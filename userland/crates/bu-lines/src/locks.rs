//! What scripts cannot do while something waits for the value of an expression: Vim's
//! reference manual, textlock. The commands and the functions that change something ask here.
use super::{arguments::Arguments, more::More, tabs::Tabs, tags::Tags, Editor, Result};

const TEXT: &str = "E565: Not allowed to change text or change window";
const HERE: &str = "E523: Not allowed here";

/// How much is locked. Each one has what is locked by those before it too.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub enum Lock {
    #[default]
    Free,
    /// The text stays, and so do the file and the windows: \= in :s.
    Text,
    /// No keys of :normal are typed: a mapping with <expr>.
    Keys,
    /// A line of the screen is drawn. No option changes, nothing is written, and no key is
    /// read.
    Drawing,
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
    pub(crate) fn types_keys(&self) -> Result<()> {
        match self.lock {
            Lock::Free | Lock::Text => Ok(()),
            Lock::Keys => Err(HERE),
            Lock::Drawing => Err(TEXT),
        }
    }
    /// Fail while a line of the screen is drawn.
    pub(crate) fn not_drawing(&self) -> Result<()> {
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
    /// Whether the command changes the text, or goes to another file or window.
    pub(crate) fn moves(self) -> bool {
        match self {
            More::Tab(Tabs::List | Tabs::Placed) | More::Tag(Tags::List) => false,
            More::Tab(_) | More::Tag(_) => true,
            More::Arguments(what) => matches!(what, Arguments::Go | Arguments::Edit),
            _ => matches!(
                self,
                More::Sort
                    | More::Align(_)
                    | More::Retab
                    | More::Undo
                    | More::Earlier
                    | More::Later
                    | More::WriteQuitAll
                    | More::QuitAll
                    | More::Fail
                    | More::New
                    | More::Previous
                    | More::First
                    | More::Last
                    | More::WriteNext
                    | More::WritePrevious
                    | More::Opens(_)
                    | More::SplitTag(_)
                    | More::Buffer
                    | More::Step(_)
                    | More::DeleteBuffer(_)
                    | More::Hide
                    | More::Each(_)
                    | More::EachWindow
                    | More::View
                    | More::CheckTime
                    | More::Split { .. }
                    | More::SplitNew { .. }
                    | More::SplitBuffer
                    | More::Close
                    | More::Only
                    | More::WindowKey
                    | More::Find { .. }
            ),
        }
    }
    /// Whether the command leaves the text, and changes something else that a person can
    /// notice.
    pub(crate) fn acts(self) -> bool {
        matches!(
            self,
            More::Update
                | More::SaveAs
                | More::WriteAll
                | More::AddBuffer
                | More::Arguments(_)
                | More::DeleteMarks
                | More::ForgetJumps
                | More::Resize
                | More::Start(..)
                | More::Folder(_)
        )
    }
}

impl Editor {
    /// Ask the same about a command that POSIX has, by its letter.
    pub(crate) fn allows(&self, command: u8, range: bool, args: &[u8]) -> Result<()> {
        let moves = match command {
            // Alone it says what the arguments are.
            b'F' => !args.trim_ascii().is_empty(),
            // With 0 the file loses its name.
            b'f' => range || !args.trim_ascii().is_empty(),
            b'!' => range,
            _ => b"aicdxjmtrs&~<>uReVONLTqX".contains(&command),
        };
        if moves {
            self.unlocked()?;
        }
        match b"wWkI!HKPM".contains(&command) {
            true => self.not_drawing(),
            false => Ok(()),
        }
    }
}
