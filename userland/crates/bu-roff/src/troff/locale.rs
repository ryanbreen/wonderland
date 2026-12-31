//! What a language changes: the names of the manual's sections, hyphenation,
//! the space after a sentence, and where Japanese and Chinese text breaks.
use super::{Node, Troff};

pub(crate) struct Locale {
    /// The name that `-m` and `.mso NAME.tmac` load it by.
    name: &'static str,
    /// The language to hyphenate in; none leaves it as it was.
    hyphens: Option<&'static str>,
    /// What `.hy` is once the file is loaded, and at a page's title.
    mode: i64,
    title_mode: i64,
    /// Whether a second space follows a sentence.
    sentences: bool,
    /// The names of sections 1 to 9 (groff_man(7), ".TH").
    manuals: [&'static str; 9],
    /// Whether a line may end after a character, and before it.
    breaks: Option<fn(char) -> (bool, bool)>,
}

impl Locale {
    pub(crate) fn manual(&self, section: &str) -> &'static str {
        match section.as_bytes() {
            [digit @ b'1'..=b'9'] => self.manuals[usize::from(digit - b'1')],
            _ => "",
        }
    }
}

const GERMAN: [&str; 9] = [
    "Handbuch für allgemeine Befehle",
    "Handbuch für Systemaufrufe",
    "Handbuch zu Bibliotheksfunktionen",
    "Handbuch zu Kernel-Schnittstellen",
    "Handbuch zu Dateiformaten",
    "Spielehandbuch",
    "Sonstiges Informationshandbuch",
    "Handbuch des Systemmanagers",
    "Handbuch für Kernel-Entwickler",
];

pub(crate) static ENGLISH: Locale = Locale {
    name: "en",
    hyphens: Some("en"),
    mode: 4,
    title_mode: 4,
    sentences: true,
    manuals: [
        "General Commands Manual",
        "System Calls Manual",
        "Library Functions Manual",
        "Kernel Interfaces Manual",
        "File Formats Manual",
        "Games Manual",
        "Miscellaneous Information Manual",
        "System Manager's Manual",
        "Kernel Developer's Manual",
    ],
    breaks: None,
};

static OTHERS: [Locale; 8] = [
    Locale {
        name: "cs",
        hyphens: Some("cs"),
        mode: 1,
        title_mode: 1,
        sentences: false,
        manuals: [
            "Manuál uživatelských příkazů",
            "Manuál systémových volání",
            "Manuál funkcí knihovny",
            "Manuál rozhraní jádra",
            "Manuál pro formáty souborů",
            "Herní manuál",
            "Různé informační manuál",
            "Manuál správce systému",
            "Manuál vývojáře jádra",
        ],
        breaks: None,
    },
    Locale {
        name: "de",
        hyphens: Some("de"),
        mode: 1,
        title_mode: 1,
        sentences: false,
        manuals: GERMAN,
        breaks: None,
    },
    Locale {
        name: "den",
        hyphens: Some("den"),
        mode: 1,
        title_mode: 1,
        sentences: false,
        manuals: GERMAN,
        breaks: None,
    },
    Locale {
        name: "fr",
        hyphens: Some("fr"),
        mode: 4,
        title_mode: 4,
        sentences: false,
        manuals: [
            "Manuel des commandes générales",
            "Manuel des appels système",
            "Manuel des fonctions de la bibliothèque",
            "Manuel des interfaces du noyau",
            "Manuel des formats de fichiers",
            "Manuel des jeux",
            "Manuel d'informations diverses",
            "Manuel du gestionnaire de système",
            "Manuel du développeur de noyau",
        ],
        breaks: None,
    },
    Locale {
        name: "it",
        hyphens: Some("it"),
        mode: 1,
        title_mode: 1,
        sentences: false,
        manuals: [
            "Manuale dei comandi generali",
            "Manuale delle chiamate di sistema",
            "Manuale delle funzioni di libreria",
            "Manuale delle interfacce del kernel",
            "Manuale dei formati di file",
            "Manuale dei giochi",
            "Manuale di informazioni varie",
            "Manuale del gestore di sistema",
            "Manuale dello sviluppatore del kernel",
        ],
        breaks: None,
    },
    Locale {
        name: "ja",
        hyphens: None,
        mode: 4,
        title_mode: 0,
        sentences: true,
        manuals: [""; 9],
        breaks: Some(japanese),
    },
    Locale {
        name: "sv",
        hyphens: Some("sv"),
        mode: 32,
        title_mode: 32,
        sentences: false,
        manuals: [
            "Handbok för allmänna kommandon",
            "Handbok för systemsamtal",
            "Handbok för biblioteksfunktioner",
            "Handbok för kärngränssnitt",
            "Handbok för filformat",
            "Spelhandbok",
            "Handbok för diverse information",
            "Systemchefens handbok",
            "Handbok för kärnutvecklare",
        ],
        breaks: None,
    },
    Locale {
        name: "zh",
        hyphens: None,
        mode: 4,
        title_mode: 0,
        sentences: true,
        manuals: [""; 9],
        breaks: Some(chinese),
    },
];

fn is_hyphen(c: char) -> bool {
    matches!(c, '-' | '‐' | '—')
}

fn is_ideograph(c: char) -> bool {
    matches!(c, '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

fn japanese(c: char) -> (bool, bool) {
    // These do not begin a line.
    let held = "ぁぃぅぇぉっゃゅょァィゥェォッャュョ・ー".contains(c);
    let whole =
        matches!(c, 'ぁ'..='ゖ' | '゠'..='ヿ') || "「『【〔（［｛".contains(c) || is_ideograph(c);
    (whole, whole && !held || is_hyphen(c))
}

fn chinese(c: char) -> (bool, bool) {
    let whole = "“〈《「『【（".contains(c) || is_ideograph(c);
    (whole, whole || is_hyphen(c))
}

/// The locale that `-m NAME` or `.mso NAME.tmac` loads.
pub(crate) fn named(name: &str) -> Option<&'static Locale> {
    std::iter::once(&ENGLISH)
        .chain(&OTHERS)
        .find(|locale| locale.name == name)
}

/// Whether there is a macro file for the language.
pub fn has_locale(name: &str) -> bool {
    named(name).is_some()
}

impl Troff<'_> {
    pub(crate) fn set_locale(&mut self, locale: &'static Locale) {
        self.locale = locale;
        if let Some(language) = locale.hyphens {
            self.env.hyphen_language = language.into();
        }
        self.env.hyphenation = locale.mode;
        self.env.sentence = if locale.sentences { self.env.space } else { 0 };
    }

    /// What `.hy` is in a manual page, unless the register HY says it.
    pub(crate) fn title_hyphenation(&mut self) -> i64 {
        let given = self.man.as_ref().and_then(|man| man.hyphenation);
        if !self.dev.tty {
            // The last line of a page is not divided either.
            return if given == Some(0) {
                0
            } else {
                self.locale.title_mode | 2
            };
        }
        given.unwrap_or(self.locale.title_mode)
    }

    /// Whether the language lets a line end between two characters.
    pub(crate) fn breaks_between(&self, before: &Node, after: &Node) -> bool {
        match (self.locale.breaks, before, after) {
            (Some(breaks), Node::Glyph(a), Node::Glyph(b)) => breaks(a.code).0 && breaks(b.code).1,
            _ => false,
        }
    }
}
