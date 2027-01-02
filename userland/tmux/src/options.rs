//! The options: which there are, what each may be, and the values that they have somewhere.
use crate::{
    cell::{self, Colour},
    keys::Key,
    text,
};
use std::collections::BTreeMap;

pub const SERVER: u8 = 1;
pub const SESSION: u8 = 2;
pub const WINDOW: u8 = 4;
pub const PANE: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Text,
    /// A text that is a style, unless it has formats.
    Style,
    Number(i64, i64),
    Flag,
    Choice(&'static [&'static str]),
    Colour,
    Key,
    Array(&'static str),
    /// Commands to run at an event, any number of them.
    Hook,
}

pub struct Spec {
    pub name: &'static str,
    pub scope: u8,
    pub kind: Kind,
    default: &'static str,
}

const LARGE: i64 = i32::MAX as i64;
const SHORT: i64 = i16::MAX as i64;
const OTHER: Kind = Kind::Choice(&["none", "any", "current", "other"]);
const VISUAL: Kind = Kind::Choice(&["off", "on", "both"]);
const KEYS: Kind = Kind::Choice(&["emacs", "vi"]);
pub const BOXES: &[&str] = &[
    "single", "rounded", "double", "heavy", "simple", "padded", "none",
];
const WP: u8 = WINDOW | PANE;

const fn spec(name: &'static str, scope: u8, kind: Kind, default: &'static str) -> Spec {
    Spec {
        name,
        scope,
        kind,
        default,
    }
}

const STATUS: &str = "#[align=left range=left #{E:status-left-style}]#[push-default]#{T;=/#{status-left-length}:status-left}\
#[pop-default]#[norange default]#[list=on align=#{status-justify}]#[list=left-marker]<#[list=right-marker]>#[list=on]\
#{W:#[range=window|#{window_index} #{E:window-status-style}\
#{?#{&&:#{window_last_flag},#{!=:#{E:window-status-last-style},default}}, #{E:window-status-last-style},}\
#{?#{&&:#{window_bell_flag},#{!=:#{E:window-status-bell-style},default}}, #{E:window-status-bell-style},\
#{?#{&&:#{||:#{window_activity_flag},#{window_silence_flag}},#{!=:#{E:window-status-activity-style},default}}, \
#{E:window-status-activity-style},}}]#[push-default]#{T:window-status-format}#[pop-default]#[norange default]\
#{?window_end_flag,,#{window-status-separator}},#[range=window|#{window_index} list=focus \
#{?#{!=:#{E:window-status-current-style},default},#{E:window-status-current-style},#{E:window-status-style}}\
#{?#{&&:#{window_last_flag},#{!=:#{E:window-status-last-style},default}}, #{E:window-status-last-style},}\
#{?#{&&:#{window_bell_flag},#{!=:#{E:window-status-bell-style},default}}, #{E:window-status-bell-style},\
#{?#{&&:#{||:#{window_activity_flag},#{window_silence_flag}},#{!=:#{E:window-status-activity-style},default}}, \
#{E:window-status-activity-style},}}]#[push-default]#{T:window-status-current-format}#[pop-default]#[norange list=on default]\
#{?window_end_flag,,#{window-status-separator}}}#[nolist align=right range=right #{E:status-right-style}]#[push-default]\
#{T;=/#{status-right-length}:status-right}#[pop-default]#[norange default]";
const PANES: &str = "#[align=centre]#{P:#{?pane_active,#[reverse],}#{pane_index}[#{pane_width}x#{pane_height}]#[default] }";

/// The defaults of an array have an unlikely character between them.
const NEXT: char = '\u{1}';

#[rustfmt::skip]
pub const TABLE: &[Spec] = &[
    spec("backspace", SERVER, Kind::Key, "C-?"),
    spec("buffer-limit", SERVER, Kind::Number(1, LARGE), "50"),
    spec("command-alias", SERVER, Kind::Array(","), "split-pane=split-window\u{1}splitp=split-window\u{1}server-info=show-messages -JT\u{1}info=show-messages -JT\u{1}choose-window=choose-tree -w\u{1}choose-session=choose-tree -s"),
    spec("copy-command", SERVER, Kind::Text, ""),
    spec("default-terminal", SERVER, Kind::Text, "tmux-256color"),
    spec("editor", SERVER, Kind::Text, "/usr/bin/vi"),
    spec("escape-time", SERVER, Kind::Number(0, LARGE), "10"),
    spec("exit-empty", SERVER, Kind::Flag, "on"),
    spec("exit-unattached", SERVER, Kind::Flag, "off"),
    spec("extended-keys", SERVER, Kind::Choice(&["off", "on", "always"]), "off"),
    spec("extended-keys-format", SERVER, Kind::Choice(&["csi-u", "xterm"]), "xterm"),
    spec("focus-events", SERVER, Kind::Flag, "off"),
    spec("history-file", SERVER, Kind::Text, ""),
    spec("message-limit", SERVER, Kind::Number(0, LARGE), "1000"),
    spec("prefix-timeout", SERVER, Kind::Number(0, LARGE), "0"),
    spec("prompt-history-limit", SERVER, Kind::Number(0, LARGE), "100"),
    spec("set-clipboard", SERVER, Kind::Choice(&["off", "external", "on"]), "external"),
    spec("terminal-overrides", SERVER, Kind::Array(","), "linux*:AX@"),
    spec("terminal-features", SERVER, Kind::Array(","), "xterm*:clipboard:ccolour:cstyle:focus:title\u{1}screen*:title\u{1}rxvt*:ignorefkeys"),
    spec("user-keys", SERVER, Kind::Array(","), ""),
    spec("activity-action", SESSION, OTHER, "other"),
    spec("assume-paste-time", SESSION, Kind::Number(0, LARGE), "1"),
    spec("base-index", SESSION, Kind::Number(0, LARGE), "0"),
    spec("bell-action", SESSION, OTHER, "any"),
    spec("default-command", SESSION, Kind::Text, ""),
    spec("default-shell", SESSION, Kind::Text, "/bin/sh"),
    spec("default-size", SESSION, Kind::Text, "80x24"),
    spec("destroy-unattached", SESSION, Kind::Choice(&["off", "on", "keep-last", "keep-group"]), "off"),
    spec("detach-on-destroy", SESSION, Kind::Choice(&["off", "on", "no-detached", "previous", "next"]), "on"),
    spec("display-panes-active-colour", SESSION, Kind::Colour, "red"),
    spec("display-panes-colour", SESSION, Kind::Colour, "blue"),
    spec("display-panes-time", SESSION, Kind::Number(1, LARGE), "1000"),
    spec("display-time", SESSION, Kind::Number(0, LARGE), "750"),
    spec("history-limit", SESSION, Kind::Number(0, LARGE), "2000"),
    spec("key-table", SESSION, Kind::Text, "root"),
    spec("lock-after-time", SESSION, Kind::Number(0, LARGE), "0"),
    spec("lock-command", SESSION, Kind::Text, "lock -np"),
    spec("message-command-style", SESSION, Kind::Style, "bg=black,fg=yellow"),
    spec("message-line", SESSION, Kind::Choice(&["0", "1", "2", "3", "4"]), "0"),
    spec("message-style", SESSION, Kind::Style, "bg=yellow,fg=black"),
    spec("mouse", SESSION, Kind::Flag, "off"),
    spec("prefix", SESSION, Kind::Key, "C-b"),
    spec("prefix2", SESSION, Kind::Key, "None"),
    spec("renumber-windows", SESSION, Kind::Flag, "off"),
    spec("repeat-time", SESSION, Kind::Number(0, 2_000_000), "500"),
    spec("set-titles", SESSION, Kind::Flag, "off"),
    spec("set-titles-string", SESSION, Kind::Text, "#S:#I:#W - \"#T\" #{session_alerts}"),
    spec("silence-action", SESSION, OTHER, "other"),
    spec("status", SESSION, Kind::Choice(&["off", "on", "2", "3", "4", "5"]), "on"),
    spec("status-bg", SESSION, Kind::Colour, "default"),
    spec("status-fg", SESSION, Kind::Colour, "default"),
    spec("status-format", SESSION, Kind::Array(""), ""),
    spec("status-interval", SESSION, Kind::Number(0, LARGE), "15"),
    spec("status-justify", SESSION, Kind::Choice(&["left", "centre", "right", "absolute-centre"]), "left"),
    spec("status-keys", SESSION, KEYS, "emacs"),
    spec("status-left", SESSION, Kind::Text, "[#{session_name}] "),
    spec("status-left-length", SESSION, Kind::Number(0, SHORT), "10"),
    spec("status-left-style", SESSION, Kind::Style, "default"),
    spec("status-position", SESSION, Kind::Choice(&["top", "bottom"]), "bottom"),
    spec("status-right", SESSION, Kind::Text, "#{?window_bigger,[#{window_offset_x}#,#{window_offset_y}] ,}\"#{=21:pane_title}\" %H:%M %d-%b-%y"),
    spec("status-right-length", SESSION, Kind::Number(0, SHORT), "40"),
    spec("status-right-style", SESSION, Kind::Style, "default"),
    spec("status-style", SESSION, Kind::Style, "bg=green,fg=black"),
    spec("update-environment", SESSION, Kind::Array(" "), "DISPLAY\u{1}KRB5CCNAME\u{1}SSH_ASKPASS\u{1}SSH_AUTH_SOCK\u{1}SSH_AGENT_PID\u{1}SSH_CONNECTION\u{1}WINDOWID\u{1}XAUTHORITY"),
    spec("visual-activity", SESSION, VISUAL, "off"),
    spec("visual-bell", SESSION, VISUAL, "off"),
    spec("visual-silence", SESSION, VISUAL, "off"),
    spec("word-separators", SESSION, Kind::Text, "!\"#$%&'()*+,-./:;<=>?@[\\]^`{|}~"),
    spec("cursor-colour", WP, Kind::Colour, "none"),
    spec("cursor-style", WP, Kind::Choice(&["default", "blinking-block", "block", "blinking-underline", "underline", "blinking-bar", "bar"]), "default"),
    spec("menu-style", WINDOW, Kind::Style, "default"),
    spec("menu-selected-style", WINDOW, Kind::Style, "bg=yellow,fg=black"),
    spec("menu-border-style", WINDOW, Kind::Style, "default"),
    spec("menu-border-lines", WINDOW, Kind::Choice(BOXES), "single"),
    spec("aggressive-resize", WINDOW, Kind::Flag, "off"),
    spec("allow-passthrough", WP, Kind::Choice(&["off", "on", "all"]), "off"),
    spec("allow-rename", WP, Kind::Flag, "off"),
    spec("allow-set-title", WP, Kind::Flag, "on"),
    spec("alternate-screen", WP, Kind::Flag, "on"),
    spec("automatic-rename", WINDOW, Kind::Flag, "on"),
    spec("automatic-rename-format", WINDOW, Kind::Text, "#{?pane_in_mode,[tmux],#{pane_current_command}}#{?pane_dead,[dead],}"),
    spec("clock-mode-colour", WINDOW, Kind::Colour, "blue"),
    spec("clock-mode-style", WINDOW, Kind::Choice(&["12", "24"]), "24"),
    spec("copy-mode-match-style", WINDOW, Kind::Style, "bg=cyan,fg=black"),
    spec("copy-mode-current-match-style", WINDOW, Kind::Style, "bg=magenta,fg=black"),
    spec("copy-mode-mark-style", WINDOW, Kind::Style, "bg=red,fg=black"),
    spec("fill-character", WINDOW, Kind::Text, ""),
    spec("main-pane-height", WINDOW, Kind::Text, "24"),
    spec("main-pane-width", WINDOW, Kind::Text, "80"),
    spec("mode-keys", WINDOW, KEYS, "emacs"),
    spec("mode-style", WINDOW, Kind::Style, "bg=yellow,fg=black"),
    spec("monitor-activity", WINDOW, Kind::Flag, "off"),
    spec("monitor-bell", WINDOW, Kind::Flag, "on"),
    spec("monitor-silence", WINDOW, Kind::Number(0, LARGE), "0"),
    spec("other-pane-height", WINDOW, Kind::Text, "0"),
    spec("other-pane-width", WINDOW, Kind::Text, "0"),
    spec("pane-active-border-style", WINDOW, Kind::Style, "#{?pane_in_mode,fg=yellow,#{?synchronize-panes,fg=red,fg=green}}"),
    spec("pane-base-index", WINDOW, Kind::Number(0, u16::MAX as i64), "0"),
    spec("pane-border-format", WP, Kind::Text, "#{?pane_active,#[reverse],}#{pane_index}#[default] \"#{pane_title}\""),
    spec("pane-border-indicators", WINDOW, Kind::Choice(&["off", "colour", "arrows", "both"]), "colour"),
    spec("pane-border-lines", WINDOW, Kind::Choice(&["single", "double", "heavy", "simple", "number"]), "single"),
    spec("pane-border-status", WINDOW, Kind::Choice(&["off", "top", "bottom"]), "off"),
    spec("pane-border-style", WINDOW, Kind::Style, "default"),
    spec("pane-colours", WP, Kind::Array(" ,"), ""),
    spec("popup-style", WINDOW, Kind::Style, "default"),
    spec("popup-border-style", WINDOW, Kind::Style, "default"),
    spec("popup-border-lines", WINDOW, Kind::Choice(BOXES), "single"),
    spec("remain-on-exit", WP, Kind::Choice(&["off", "on", "failed"]), "off"),
    spec("remain-on-exit-format", WP, Kind::Text, "Pane is dead (#{?#{!=:#{pane_dead_status},},status #{pane_dead_status},}#{?#{!=:#{pane_dead_signal},},signal #{pane_dead_signal},}, #{t:pane_dead_time})"),
    spec("scroll-on-clear", WP, Kind::Flag, "on"),
    spec("synchronize-panes", WP, Kind::Flag, "off"),
    spec("window-active-style", WP, Kind::Style, "default"),
    spec("window-size", WINDOW, Kind::Choice(&["largest", "smallest", "manual", "latest"]), "latest"),
    spec("window-style", WP, Kind::Style, "default"),
    spec("window-status-activity-style", WINDOW, Kind::Style, "reverse"),
    spec("window-status-bell-style", WINDOW, Kind::Style, "reverse"),
    spec("window-status-current-format", WINDOW, Kind::Text, "#I:#W#{?window_flags,#{window_flags}, }"),
    spec("window-status-current-style", WINDOW, Kind::Style, "default"),
    spec("window-status-format", WINDOW, Kind::Text, "#I:#W#{?window_flags,#{window_flags}, }"),
    spec("window-status-last-style", WINDOW, Kind::Style, "default"),
    spec("window-status-separator", WINDOW, Kind::Text, " "),
    spec("window-status-style", WINDOW, Kind::Style, "default"),
    spec("wrap-search", WINDOW, Kind::Flag, "on"),
    spec("xterm-keys", WINDOW, Kind::Flag, "on"),
];

const SESSION_HOOKS: &str = "after-bind-key after-capture-pane after-copy-mode after-display-message after-display-panes \
after-kill-pane after-list-buffers after-list-clients after-list-keys after-list-panes after-list-sessions after-list-windows \
after-load-buffer after-lock-server after-new-session after-new-window after-paste-buffer after-pipe-pane after-queue \
after-refresh-client after-rename-session after-rename-window after-resize-pane after-resize-window after-save-buffer \
after-select-layout after-select-pane after-select-window after-send-keys after-set-buffer after-set-environment after-set-hook \
after-set-option after-show-environment after-show-messages after-show-options after-split-window after-unbind-key alert-activity \
alert-bell alert-silence client-active client-attached client-detached client-focus-in client-focus-out client-resized \
client-session-changed command-error session-closed session-created session-renamed session-window-changed window-linked \
window-unlinked";
const PANE_HOOKS: &str = "pane-died pane-exited pane-focus-in pane-focus-out pane-mode-changed pane-set-clipboard pane-title-changed";
const WINDOW_HOOKS: &str =
    "window-layout-changed window-pane-changed window-renamed window-resized";

/// The names of all hooks.
pub fn all_hooks() -> impl Iterator<Item = &'static str> {
    [SESSION_HOOKS, PANE_HOOKS, WINDOW_HOOKS]
        .into_iter()
        .flat_map(|list| list.split(' '))
}

fn hook(name: &str) -> Option<Spec> {
    let in_list = |list: &'static str| list.split(' ').find(|&known| known == name);
    let (name, scope) = in_list(SESSION_HOOKS)
        .map(|name| (name, SESSION))
        .or_else(|| in_list(PANE_HOOKS).map(|name| (name, WP)))
        .or_else(|| in_list(WINDOW_HOOKS).map(|name| (name, WINDOW)))?;
    Some(spec(name, scope, Kind::Hook, ""))
}

/// The hooks of a scope, in the order in which they are shown.
pub fn hooks(scope: u8) -> Vec<&'static str> {
    let lists: &[&'static str] = if scope == SESSION {
        &[SESSION_HOOKS]
    } else {
        &[PANE_HOOKS, WINDOW_HOOKS]
    };
    lists.iter().flat_map(|list| list.split(' ')).collect()
}

/// What an option of this name can be.
pub fn find(name: &str) -> Option<Spec> {
    match TABLE.iter().find(|known| known.name == name) {
        Some(known) => Some(spec(known.name, known.scope, known.kind, known.default)),
        None => hook(name),
    }
}

/// The name that a shorter one stands for.
pub fn complete(name: &str) -> Result<String, String> {
    if name.starts_with('@') || find(name).is_some() {
        return Ok(name.to_owned());
    }
    let hooks = all_hooks();
    let mut like = TABLE
        .iter()
        .map(|known| known.name)
        .chain(hooks)
        .filter(|known| known.starts_with(name));
    match (like.next(), like.next()) {
        (Some(one), None) => Ok(one.to_owned()),
        (Some(_), Some(_)) => Err(format!("ambiguous option: {name}")),
        _ => Err(format!("invalid option: {name}")),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    /// A number, or a flag as 0 or 1.
    Number(i64),
    Key(Option<Key>),
    Array(BTreeMap<u32, String>),
}

impl Value {
    /// How the value reads in a list of options, or, `raw`, in a format.
    pub fn show(&self, kind: Option<Kind>, raw: bool) -> String {
        match self {
            Self::Text(text) if raw => text.clone(),
            Self::Text(text) => text::quoted(text),
            Self::Number(n) if kind == Some(Kind::Flag) => {
                if *n != 0 { "on" } else { "off" }.to_owned()
            }
            Self::Number(n) => n.to_string(),
            Self::Key(key) => key.map_or("None".to_owned(), |key| key.to_string()),
            Self::Array(all) => all.values().cloned().collect::<Vec<_>>().join(" "),
        }
    }
}

/// Read a value for an option of this kind.
pub fn parse(kind: Kind, value: &str) -> Result<Value, String> {
    Ok(match kind {
        Kind::Text | Kind::Hook | Kind::Array(_) => Value::Text(value.to_owned()),
        Kind::Style => {
            if !value.contains("#{")
                && cell::Style::default()
                    .apply(value, &Default::default())
                    .is_none()
            {
                return Err(format!("invalid style: {value}"));
            }
            Value::Text(value.to_owned())
        }
        Kind::Number(least, most) => {
            let digits = value.trim_start();
            let number: i128 = digits
                .parse()
                .map_err(|_| format!("value is invalid: {value}"))?;
            if number < i128::from(least) {
                return Err(format!("value is too small: {value}"));
            }
            if number > i128::from(most) {
                return Err(format!("value is too large: {value}"));
            }
            Value::Number(number as i64)
        }
        Kind::Flag => match &value.to_ascii_lowercase()[..] {
            "1" | "on" | "yes" => Value::Number(1),
            "0" | "off" | "no" => Value::Number(0),
            _ => return Err(format!("bad value: {value}")),
        },
        Kind::Choice(all) => {
            if !all.contains(&value) {
                return Err(format!("unknown value: {value}"));
            }
            Value::Text(value.to_owned())
        }
        Kind::Colour => {
            if value == "none" {
                return Ok(Value::Text(value.to_owned()));
            }
            Value::Text(
                Colour::parse(value)
                    .ok_or_else(|| format!("bad colour: {value}"))?
                    .to_string(),
            )
        }
        Kind::Key => {
            Value::Key(Key::parse_or_none(value).ok_or_else(|| format!("bad key: {value}"))?)
        }
    })
}

/// The parts of a text for an array, whose separator a backslash keeps.
pub fn parts(value: &str, separators: &str) -> Vec<String> {
    if separators.is_empty() {
        return vec![value.to_owned()];
    }
    let mut all = vec![String::new()];
    let mut rest = value.chars().peekable();
    while let Some(c) = rest.next() {
        let kept = c == '\\' && rest.peek().is_some_and(|&next| separators.contains(next));
        let c = if kept { rest.next().unwrap_or(c) } else { c };
        if !kept && separators.contains(c) {
            all.push(String::new());
        } else if let Some(last) = all.last_mut() {
            last.push(c);
        }
    }
    all.retain(|part| !part.is_empty());
    all
}

/// The options that were set in one place: the server, a session, a window, or a pane.
#[derive(Clone, Debug, Default)]
pub struct Options(pub BTreeMap<String, Value>);

impl Options {
    /// All options of a scope with what they are at first.
    pub fn defaults(scope: u8) -> Self {
        let mut all = BTreeMap::new();
        for spec in TABLE.iter().filter(|spec| spec.scope & scope != 0) {
            all.insert(spec.name.to_owned(), default(spec));
        }
        Self(all)
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }
    pub fn set(&mut self, name: &str, value: Value) {
        self.0.insert(name.to_owned(), value);
    }
    pub fn unset(&mut self, name: &str) -> bool {
        self.0.remove(name).is_some()
    }

    /// The list that an array option has here, to be changed.
    pub fn array(&mut self, name: &str) -> &mut BTreeMap<u32, String> {
        let value = self
            .0
            .entry(name.to_owned())
            .or_insert_with(|| Value::Array(BTreeMap::new()));
        if !matches!(value, Value::Array(_)) {
            *value = Value::Array(BTreeMap::new());
        }
        match value {
            Value::Array(all) => all,
            _ => unreachable!(),
        }
    }
}

/// What a name stands for before anyone changes `command-alias`.
pub fn usual_alias(name: &str) -> Option<String> {
    let usual = TABLE
        .iter()
        .find(|spec| spec.name == "command-alias")?
        .default;
    usual
        .split(NEXT)
        .filter_map(|alias| alias.split_once('='))
        .find(|(known, _)| *known == name)
        .map(|(_, value)| value.to_owned())
}

pub fn default(spec: &Spec) -> Value {
    match spec.kind {
        Kind::Array(_) => {
            let all: Vec<&str> = match spec.name {
                "status-format" => vec![STATUS, PANES],
                _ => spec
                    .default
                    .split(NEXT)
                    .filter(|part| !part.is_empty())
                    .collect(),
            };
            Value::Array((0..).zip(all.into_iter().map(str::to_owned)).collect())
        }
        Kind::Hook => Value::Array(BTreeMap::new()),
        kind => parse(kind, spec.default).unwrap_or(Value::Text(String::new())),
    }
}

/// `name[3]` as the name and the index.
pub fn index(name: &str) -> (&str, Option<u32>) {
    let index = name
        .strip_suffix(']')
        .and_then(|start| start.split_once('['));
    index
        .and_then(|(name, index)| Some((name, Some(index.parse().ok()?))))
        .unwrap_or((name, None))
}
