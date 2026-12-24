//! Which command each sequence of keys runs.
use crate::{
    functions::Function::{self, *},
    keys::{DELETE, ESCAPE},
};
use std::{collections::BTreeMap, ops::Bound};

/// What a sequence does.
#[derive(Clone, Debug, PartialEq)]
pub enum Binding {
    Run(Function),
    /// Keys in place of these.
    Macro(Vec<u8>),
    /// A command of the shell.
    Command(Vec<u8>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Emacs,
    Insert,
    Command,
}

/// The bindings of one mode, by the bytes of their keys.
#[derive(Clone, Default)]
pub struct Keymap(BTreeMap<Vec<u8>, Binding>);

type Default = (&'static str, Function);

/// The keys that a terminal sends for the same movement in each mode.
const EVERYWHERE: &[Default] = &[
    ("\n", AcceptLine),
    ("\r", AcceptLine),
    ("\x1bOD", BackwardChar),
    ("\x1b[D", BackwardChar),
    ("\x1b[1;3D", BackwardWord),
    ("\x1b[1;5D", BackwardWord),
    ("\x1bOH", BeginningOfLine),
    ("\x1b[H", BeginningOfLine),
    ("\x1b[3~", DeleteChar),
    ("\x1bOF", EndOfLine),
    ("\x1b[F", EndOfLine),
    ("\x1bOC", ForwardChar),
    ("\x1b[C", ForwardChar),
    ("\x13", ForwardSearchHistory),
    ("\x1b[1;3C", ForwardWord),
    ("\x1b[1;5C", ForwardWord),
    ("\x1b[5~", HistorySearchBackward),
    ("\x1b[6~", HistorySearchForward),
    ("\x1b[3;5~", KillWord),
    ("\x1bOB", NextHistory),
    ("\x1b[B", NextHistory),
    ("\x1b[2~", OverwriteMode),
    ("\x1bOA", PreviousHistory),
    ("\x1b[A", PreviousHistory),
    ("\x16", QuotedInsert),
    ("\x12", ReverseSearchHistory),
    ("\x14", TransposeChars),
    ("\x15", UnixLineDiscard),
    ("\x19", Yank),
];

const EMACS: &[Default] = &[
    ("\x07", Abort),
    ("\x18\x07", Abort),
    ("\x1b\x07", Abort),
    ("\x02", BackwardChar),
    ("\x08", BackwardDeleteChar),
    ("\x7f", BackwardDeleteChar),
    ("\x18\x7f", BackwardKillLine),
    ("\x1b\x08", BackwardKillWord),
    ("\x1b\x7f", BackwardKillWord),
    ("\x1bb", BackwardWord),
    ("\x1b<", BeginningOfHistory),
    ("\x01", BeginningOfLine),
    ("\x1b[200~", BracketedPasteBegin),
    ("\x18e", CallLastKbdMacro),
    ("\x1bc", CapitalizeWord),
    ("\x1d", CharacterSearch),
    ("\x1b\x1d", CharacterSearchBackward),
    ("\x1b\x0c", ClearDisplay),
    ("\x0c", ClearScreen),
    ("\t", Complete),
    ("\x1b\x1b", Complete),
    ("\x1b!", CompleteCommand),
    ("\x1b/", CompleteFilename),
    ("\x1b@", CompleteHostname),
    ("\x1b{", CompleteIntoBraces),
    ("\x1b~", CompleteUsername),
    ("\x1b$", CompleteVariable),
    ("\x04", DeleteChar),
    ("\x1b\\", DeleteHorizontalSpace),
    ("\x18\x16", DisplayShellVersion),
    ("\x1bl", DowncaseWord),
    ("\x1b\t", DynamicCompleteHistory),
    ("\x18\x05", EditAndExecuteCommand),
    ("\x18)", EndKbdMacro),
    ("\x1b>", EndOfHistory),
    ("\x05", EndOfLine),
    ("\x18\x18", ExchangePointAndMark),
    ("\x06", ForwardChar),
    ("\x1bf", ForwardWord),
    ("\x1bg", GlobCompleteWord),
    ("\x18*", GlobExpandWord),
    ("\x18g", GlobListExpansions),
    ("\x1b^", HistoryExpandLine),
    ("\x1b#", InsertComment),
    ("\x1b*", InsertCompletions),
    ("\x1b.", InsertLastArgument),
    ("\x1b_", InsertLastArgument),
    ("\x0b", KillLine),
    ("\x1bd", KillWord),
    ("\x0e", NextHistory),
    ("\x1bn", NonIncrementalForwardSearchHistory),
    ("\x1bp", NonIncrementalReverseSearchHistory),
    ("\x0f", OperateAndGetNext),
    ("\x18!", PossibleCommandCompletions),
    ("\x1b=", PossibleCompletions),
    ("\x1b?", PossibleCompletions),
    ("\x18/", PossibleFilenameCompletions),
    ("\x18@", PossibleHostnameCompletions),
    ("\x18~", PossibleUsernameCompletions),
    ("\x18$", PossibleVariableCompletions),
    ("\x10", PreviousHistory),
    ("\x11", QuotedInsert),
    ("\x18\x12", ReReadInitFile),
    ("\x1b\x12", RevertLine),
    ("\x1br", RevertLine),
    ("\x00", SetMark),
    ("\x1b ", SetMark),
    ("\x1b\x02", ShellBackwardWord),
    ("\x1b\x05", ShellExpandLine),
    ("\x1b\x06", ShellForwardWord),
    ("\x1b\x04", ShellKillWord),
    ("\x1b\x14", ShellTransposeWords),
    ("\x18s", SpellCorrectWord),
    ("\x18(", StartKbdMacro),
    ("\x1b&", TildeExpand),
    ("\x1bt", TransposeWords),
    ("\x18\x15", Undo),
    ("\x1f", Undo),
    ("\x17", UnixWordRubout),
    ("\x1bu", UpcaseWord),
    ("\x1b\x19", YankNthArg),
    ("\x1by", YankPop),
    ("\x1b-", DigitArgument),
];

const INSERT: &[Default] = &[
    ("\x08", BackwardDeleteChar),
    ("\x7f", BackwardDeleteChar),
    ("\x1b[200~", BracketedPasteBegin),
    ("\t", Complete),
    ("\x0e", MenuComplete),
    ("\x10", MenuCompleteBackward),
    ("\x04", ViEofMaybe),
    ("\x1b", ViMovementMode),
    ("\x1f", ViUndo),
    ("\x17", ViUnixWordRubout),
];

const COMMAND: &[Default] = &[
    ("\x1b[200~", BracketedPasteBegin),
    ("\x07", Abort),
    ("\x08", BackwardChar),
    ("h", BackwardChar),
    ("0", BeginningOfLine),
    ("\x0c", ClearScreen),
    ("$", EndOfLine),
    (" ", ForwardChar),
    ("l", ForwardChar),
    ("#", InsertComment),
    ("\x0b", KillLine),
    ("\x0e", NextHistory),
    ("+", NextHistory),
    ("j", NextHistory),
    ("\x10", PreviousHistory),
    ("-", PreviousHistory),
    ("k", PreviousHistory),
    ("\x11", QuotedInsert),
    ("U", RevertLine),
    ("A", ViAppendEol),
    ("a", ViAppendMode),
    ("~", ViChangeCase),
    ("r", ViChangeChar),
    ("C", ViChangeTo),
    ("c", ViChangeTo),
    (",", ViCharSearch),
    (";", ViCharSearch),
    ("F", ViCharSearch),
    ("T", ViCharSearch),
    ("f", ViCharSearch),
    ("t", ViCharSearch),
    ("|", ViColumn),
    ("=", ViComplete),
    ("*", ViComplete),
    ("\\", ViComplete),
    ("x", ViDelete),
    ("D", ViDeleteTo),
    ("d", ViDeleteTo),
    ("v", ViEditAndExecuteCommand),
    ("E", ViEndWord),
    ("e", ViEndWord),
    ("\x04", ViEofMaybe),
    ("G", ViFetchHistory),
    ("^", ViFirstPrint),
    ("`", ViGotoMark),
    ("I", ViInsertBeg),
    ("i", ViInsertionMode),
    ("%", ViMatch),
    ("W", ViNextWord),
    ("w", ViNextWord),
    ("B", ViPrevWord),
    ("b", ViPrevWord),
    ("P", ViPut),
    ("p", ViPut),
    (".", ViRedo),
    ("R", ViReplace),
    ("X", ViRubout),
    ("/", ViSearch),
    ("?", ViSearch),
    ("N", ViSearchAgain),
    ("n", ViSearchAgain),
    ("m", ViSetMark),
    ("S", ViSubst),
    ("s", ViSubst),
    ("&", ViTildeExpand),
    ("\x1f", ViUndo),
    ("u", ViUndo),
    ("\x17", ViUnixWordRubout),
    ("_", ViYankArg),
    ("Y", ViYankTo),
    ("y", ViYankTo),
];

/// The bytes that insert themselves unless something else is bound to them.
fn is_text(key: u8) -> bool {
    key >= b' ' && key != DELETE
}

impl Keymap {
    /// The bindings that a mode starts with.
    pub fn new(mode: Mode) -> Self {
        let own = match mode {
            Mode::Emacs => EMACS,
            Mode::Insert => INSERT,
            Mode::Command => COMMAND,
        };
        let mut map = Self::default();
        let mut bind = |keys: &[u8], function| map.bind(keys, Binding::Run(function));
        for key in 0..=255 {
            // Some control characters are only text in vi mode, and the
            // digits there are a count.
            let text = match mode {
                Mode::Emacs => is_text(key),
                Mode::Insert => key != ESCAPE,
                Mode::Command => false,
            };
            if text {
                bind(&[key], SelfInsert);
            }
        }
        for digit in b'0'..=b'9' {
            match mode {
                Mode::Emacs => bind(&[ESCAPE, digit], DigitArgument),
                Mode::Command => bind(&[digit], ViArgDigit),
                Mode::Insert => {}
            }
        }
        if mode == Mode::Emacs {
            for letter in b'A'..=b'Z' {
                // `\eO` is the start of the keys that move the cursor.
                if letter != b'O' {
                    bind(&[ESCAPE, letter], DoLowercaseVersion);
                }
                bind(&[0x18, letter], DoLowercaseVersion);
            }
        }
        for (keys, function) in EVERYWHERE.iter().chain(own) {
            bind(keys.as_bytes(), *function);
        }
        map
    }

    pub fn bind(&mut self, keys: &[u8], binding: Binding) {
        if !keys.is_empty() {
            self.0.insert(keys.to_vec(), binding);
        }
    }

    pub fn unbind(&mut self, keys: &[u8]) {
        self.0.remove(keys);
    }

    pub fn get(&self, keys: &[u8]) -> Option<&Binding> {
        self.0.get(keys)
    }

    /// Whether a longer sequence starts with these keys.
    pub fn goes_on(&self, keys: &[u8]) -> bool {
        let after = (Bound::Excluded(keys), Bound::Unbounded);
        let mut after = self.0.range::<[u8], _>(after);
        after.next().is_some_and(|(next, _)| next.starts_with(keys))
    }

    /// Every binding of the sequences that start with some keys, without
    /// those.
    pub fn list<'a>(&'a self, start: &'a [u8]) -> Vec<(&'a [u8], &'a Binding)> {
        let own = self
            .0
            .range::<[u8], _>((Bound::Included(start), Bound::Unbounded));
        let own = own.map_while(move |(keys, binding)| Some((keys.strip_prefix(start)?, binding)));
        let mut own: Vec<_> = own.filter(|(keys, _)| !keys.is_empty()).collect();
        // A sequence comes after the longer ones that start with it.
        let order = |keys: &[u8]| {
            keys.iter()
                .map(|&b| u16::from(b))
                .chain([256])
                .collect::<Vec<_>>()
        };
        own.sort_by_cached_key(|(keys, _)| order(keys));
        own
    }

    /// Remove what is bound to a command.
    pub fn unbind_all(&mut self, start: &[u8], function: Function) {
        self.0
            .retain(|keys, own| !keys.starts_with(start) || *own != Binding::Run(function));
    }
}
