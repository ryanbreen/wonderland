//! The variables of the editor, as readline(3) names them.

macro_rules! switches {
    ($($own:ident $name:literal $on:literal,)*) => {
        /// A variable that is on or off.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Switch {
            $($own,)*
        }
        const SWITCHES: &[(&str, bool)] = &[$(($name, $on),)*];
    };
}

switches! {
    BindTtySpecialChars "bind-tty-special-chars" true,
    BlinkMatchingParen "blink-matching-paren" false,
    ByteOriented "byte-oriented" false,
    ColoredCompletionPrefix "colored-completion-prefix" false,
    ColoredStats "colored-stats" false,
    CompletionIgnoreCase "completion-ignore-case" false,
    CompletionMapCase "completion-map-case" false,
    ConvertMeta "convert-meta" true,
    DisableCompletion "disable-completion" false,
    EchoControlCharacters "echo-control-characters" true,
    EnableActiveRegion "enable-active-region" true,
    EnableBracketedPaste "enable-bracketed-paste" true,
    EnableKeypad "enable-keypad" false,
    EnableMetaKey "enable-meta-key" true,
    ExpandTilde "expand-tilde" false,
    HistoryPreservePoint "history-preserve-point" false,
    HorizontalScrollMode "horizontal-scroll-mode" false,
    InputMeta "input-meta" false,
    MarkDirectories "mark-directories" true,
    MarkModifiedLines "mark-modified-lines" false,
    MarkSymlinkedDirectories "mark-symlinked-directories" false,
    MatchHiddenFiles "match-hidden-files" true,
    MenuCompleteDisplayPrefix "menu-complete-display-prefix" false,
    MetaFlag "meta-flag" false,
    OutputMeta "output-meta" false,
    PageCompletions "page-completions" true,
    PreferVisibleBell "prefer-visible-bell" true,
    PrintCompletionsHorizontally "print-completions-horizontally" false,
    RevertAllAtNewline "revert-all-at-newline" false,
    ShowAllIfAmbiguous "show-all-if-ambiguous" false,
    ShowAllIfUnmodified "show-all-if-unmodified" false,
    ShowModeInPrompt "show-mode-in-prompt" false,
    SkipCompletedText "skip-completed-text" false,
    VisibleStats "visible-stats" false,
}

/// What the editor cannot do.
const MISSING: [Switch; 3] = [
    Switch::BlinkMatchingParen,
    Switch::ColoredCompletionPrefix,
    Switch::ColoredStats,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Bell {
    None,
    Visible,
    #[default]
    Audible,
}

/// The value of every variable.
#[derive(Clone)]
pub struct Settings {
    switches: Vec<bool>,
    pub bell: Bell,
    /// What `insert-comment` puts before the line.
    pub comment: Vec<u8>,
    pub display_width: i64,
    pub prefix_length: i64,
    pub query_items: i64,
    /// What starts and ends the active region, in place of the terminal's
    /// highlight. `bind -v` does not list them.
    pub colors: [Option<Vec<u8>>; 2],
    pub emacs_text: Vec<u8>,
    pub insert_text: Vec<u8>,
    pub command_text: Vec<u8>,
    /// The keys that end an incremental search without a use of their own.
    pub terminators: Option<Vec<u8>>,
    pub timeout: i64,
    /// The size of the history, if the variable set one.
    pub history_size: Option<i64>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            switches: SWITCHES.iter().map(|(_, on)| *on).collect(),
            bell: Bell::Audible,
            comment: b"#".to_vec(),
            display_width: -1,
            prefix_length: 0,
            query_items: 100,
            colors: [None, None],
            emacs_text: b"@".to_vec(),
            insert_text: b"(ins)".to_vec(),
            command_text: b"(cmd)".to_vec(),
            terminators: None,
            timeout: 500,
            history_size: None,
        }
    }
}

/// What a caller does after a variable changed.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Done,
    /// `editing-mode`: whether it is vi mode.
    Mode(bool),
    /// `keymap`: which one the next bindings change.
    Keymap,
    /// The editor does not have what this would turn on.
    Missing,
    /// The name is none of the editor's.
    Unknown,
    /// The variable does not take this value.
    Refused,
}

/// The number at the start of a value, as atoi(3) reads it.
fn number(value: &[u8]) -> i64 {
    let digits = value.strip_prefix(b"-").unwrap_or(value);
    let digits = digits.iter().take_while(|b| b.is_ascii_digit());
    let size = digits.fold(0_i64, |size, &digit| {
        size.saturating_mul(10)
            .saturating_add((digit - b'0').into())
    });
    if value.starts_with(b"-") {
        -size
    } else {
        size
    }
}

impl Settings {
    pub fn is(&self, switch: Switch) -> bool {
        self.switches[switch as usize]
    }

    pub fn turn(&mut self, switch: Switch, on: bool) {
        self.switches[switch as usize] = on;
    }

    /// The three variables that follow the locale: whether characters have
    /// bytes above 127.
    pub fn follow_locale(&mut self, wide: bool) {
        self.turn(Switch::ConvertMeta, !wide);
        for switch in [Switch::InputMeta, Switch::MetaFlag, Switch::OutputMeta] {
            self.turn(switch, wide);
        }
    }

    /// Give a variable a value. A switch is on with `on`, `1`, or nothing.
    pub fn set(&mut self, name: &[u8], value: &[u8]) -> Change {
        let is = |own: &str| own.as_bytes().eq_ignore_ascii_case(name);
        if let Some(index) = SWITCHES.iter().position(|(own, _)| is(own)) {
            let on = value.is_empty() || value.eq_ignore_ascii_case(b"on") || value == b"1";
            if on && MISSING.iter().any(|own| *own as usize == index) {
                return Change::Missing;
            }
            self.switches[index] = on;
            // These two are one variable.
            if is("meta-flag") || is("input-meta") {
                self.turn(Switch::MetaFlag, on);
                self.turn(Switch::InputMeta, on);
            }
            return Change::Done;
        }
        let convert = self.is(Switch::ConvertMeta);
        let text = |value: &[u8]| crate::keys::parse(unquoted(value), convert);
        let name = String::from_utf8_lossy(name).to_ascii_lowercase();
        match name.as_str() {
            "active-region-start-color" => self.colors[0] = Some(text(value)),
            "active-region-end-color" => self.colors[1] = Some(text(value)),
            "bell-style" => {
                self.bell = match value.to_ascii_lowercase().as_slice() {
                    b"none" | b"off" => Bell::None,
                    b"visible" => Bell::Visible,
                    b"" | b"on" | b"audible" => Bell::Audible,
                    _ => return Change::Refused,
                };
            }
            "comment-begin" if value.is_empty() => return Change::Refused,
            "comment-begin" => self.comment = value.to_vec(),
            "completion-display-width" => self.display_width = number(value),
            "completion-prefix-display-length" => self.prefix_length = number(value),
            "completion-query-items" => self.query_items = number(value).max(0),
            "emacs-mode-string" => self.emacs_text = text(value),
            "vi-ins-mode-string" => self.insert_text = text(value),
            "vi-cmd-mode-string" => self.command_text = text(value),
            "isearch-terminators" => self.terminators = Some(text(value)),
            "keyseq-timeout" => self.timeout = number(value).max(0),
            "history-size" => self.history_size = Some(number(value)),
            "editing-mode" => {
                return match value.to_ascii_lowercase().as_slice() {
                    b"vi" => Change::Mode(true),
                    b"emacs" => Change::Mode(false),
                    _ => Change::Refused,
                }
            }
            "keymap" => return Change::Keymap,
            _ => return Change::Unknown,
        }
        Change::Done
    }

    /// Every variable with its value, in the order of `bind -v`. The caller
    /// knows the mode, the keymap, and the size of the history.
    pub fn list(&self, vi: bool, keymap: &str, history: i64) -> Vec<(&'static str, Vec<u8>)> {
        let state = |on: bool| if on { "on" } else { "off" };
        let switches = SWITCHES.iter().zip(&self.switches);
        let mut all: Vec<_> = switches
            .map(|((name, _), on)| (*name, state(*on).into()))
            .collect();
        let bell = match self.bell {
            Bell::None => "none",
            Bell::Visible => "visible",
            Bell::Audible => "audible",
        };
        let count = |n: i64| n.to_string().into_bytes();
        all.push(("bell-style", bell.into()));
        all.push(("comment-begin", self.comment.clone()));
        all.push(("completion-display-width", count(self.display_width)));
        all.push((
            "completion-prefix-display-length",
            count(self.prefix_length),
        ));
        all.push(("completion-query-items", count(self.query_items)));
        all.push(("editing-mode", if vi { "vi" } else { "emacs" }.into()));
        all.push(("emacs-mode-string", self.emacs_text.clone()));
        all.push(("history-size", count(history)));
        if let Some(keys) = &self.terminators {
            all.push(("isearch-terminators", keys.clone()));
        }
        all.push(("keymap", keymap.into()));
        all.push(("keyseq-timeout", count(self.timeout)));
        all.push(("vi-cmd-mode-string", self.command_text.clone()));
        all.push(("vi-ins-mode-string", self.insert_text.clone()));
        all
    }
}

/// A value without the quotes around it.
fn unquoted(value: &[u8]) -> &[u8] {
    match value {
        [b'"', text @ .., b'"'] | [b'\'', text @ .., b'\''] => text,
        _ => value,
    }
}
