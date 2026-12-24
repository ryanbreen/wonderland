//! The categories whose lines are a keyword and its values.
use crate::ctype::{garbage, Translit};
use crate::iso;
use crate::lexer::{Lexer, Names, Token};
use crate::source::{Context, Fatal};
use bu_regex::{Options, Regex};
use locale::format::{Builder, Category, CATEGORIES};
use std::collections::HashMap;

/// How the values of a keyword are written in a source.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    /// A string of one character at most.
    Character,
    /// So many strings.
    Texts(usize),
    /// Any number of strings.
    Eras,
    Number,
    /// So many numbers.
    Numbers(usize),
    Grouping,
    /// A standard and the category that follows it.
    Standard,
    /// A date that no source can set.
    Fixed,
}
use Kind::*;

const NUMERIC: &[(&str, Kind)] = &[
    ("decimal_point", Character),
    ("thousands_sep", Character),
    ("grouping", Grouping),
];
/// What a locale says of its own currency, and of a second one after `duo_`.
const MONETARY: &[(&str, Kind)] = &[
    ("int_curr_symbol", Text),
    ("currency_symbol", Text),
    ("mon_decimal_point", Character),
    ("mon_thousands_sep", Character),
    ("mon_grouping", Grouping),
    ("positive_sign", Text),
    ("negative_sign", Text),
    ("int_frac_digits", Number),
    ("frac_digits", Number),
    ("p_cs_precedes", Number),
    ("p_sep_by_space", Number),
    ("n_cs_precedes", Number),
    ("n_sep_by_space", Number),
    ("p_sign_posn", Number),
    ("n_sign_posn", Number),
    ("int_p_cs_precedes", Number),
    ("int_p_sep_by_space", Number),
    ("int_n_cs_precedes", Number),
    ("int_n_sep_by_space", Number),
    ("int_p_sign_posn", Number),
    ("int_n_sign_posn", Number),
    ("duo_int_curr_symbol", Text),
    ("duo_currency_symbol", Text),
    ("duo_int_frac_digits", Number),
    ("duo_frac_digits", Number),
    ("duo_p_cs_precedes", Number),
    ("duo_p_sep_by_space", Number),
    ("duo_n_cs_precedes", Number),
    ("duo_n_sep_by_space", Number),
    ("duo_int_p_cs_precedes", Number),
    ("duo_int_p_sep_by_space", Number),
    ("duo_int_n_cs_precedes", Number),
    ("duo_int_n_sep_by_space", Number),
    ("duo_p_sign_posn", Number),
    ("duo_n_sign_posn", Number),
    ("duo_int_p_sign_posn", Number),
    ("duo_int_n_sign_posn", Number),
    ("uno_valid_from", Fixed),
    ("uno_valid_to", Fixed),
    ("duo_valid_from", Fixed),
    ("duo_valid_to", Fixed),
    ("conversion_rate", Numbers(2)),
];
const TIME: &[(&str, Kind)] = &[
    ("abday", Texts(7)),
    ("day", Texts(7)),
    ("abmon", Texts(12)),
    ("mon", Texts(12)),
    ("am_pm", Texts(2)),
    ("d_t_fmt", Text),
    ("d_fmt", Text),
    ("t_fmt", Text),
    ("t_fmt_ampm", Text),
    ("era", Eras),
    ("era_year", Text),
    ("era_d_fmt", Text),
    ("alt_digits", Texts(100)),
    ("era_d_t_fmt", Text),
    ("era_t_fmt", Text),
    ("week", Numbers(3)),
    ("first_weekday", Number),
    ("first_workday", Number),
    ("cal_direction", Number),
    ("timezone", Text),
    ("date_fmt", Text),
    ("alt_mon", Texts(12)),
    ("ab_alt_mon", Texts(12)),
];
const MESSAGES: &[(&str, Kind)] = &[
    ("yesexpr", Text),
    ("noexpr", Text),
    ("yesstr", Text),
    ("nostr", Text),
];
const PAPER: &[(&str, Kind)] = &[("height", Number), ("width", Number)];
const NAME: &[(&str, Kind)] = &[
    ("name_fmt", Text),
    ("name_gen", Text),
    ("name_mr", Text),
    ("name_mrs", Text),
    ("name_miss", Text),
    ("name_ms", Text),
];
const ADDRESS: &[(&str, Kind)] = &[
    ("postal_fmt", Text),
    ("country_name", Text),
    ("country_post", Text),
    ("country_ab2", Text),
    ("country_ab3", Text),
    ("country_car", Text),
    ("country_num", Number),
    ("country_isbn", Text),
    ("lang_name", Text),
    ("lang_ab", Text),
    ("lang_term", Text),
    ("lang_lib", Text),
];
const TELEPHONE: &[(&str, Kind)] = &[
    ("tel_int_fmt", Text),
    ("tel_dom_fmt", Text),
    ("int_select", Text),
    ("int_prefix", Text),
];
const MEASUREMENT: &[(&str, Kind)] = &[("measurement", Number)];
const IDENTIFICATION: &[(&str, Kind)] = &[
    ("title", Text),
    ("source", Text),
    ("address", Text),
    ("contact", Text),
    ("email", Text),
    ("tel", Text),
    ("fax", Text),
    ("language", Text),
    ("territory", Text),
    ("audience", Text),
    ("application", Text),
    ("abbreviation", Text),
    ("revision", Text),
    ("date", Text),
    ("category", Standard),
];

fn keywords(category: Category) -> &'static [(&'static str, Kind)] {
    match category.name {
        "LC_NUMERIC" => NUMERIC,
        "LC_MONETARY" => MONETARY,
        "LC_TIME" => TIME,
        "LC_MESSAGES" => MESSAGES,
        "LC_PAPER" => PAPER,
        "LC_NAME" => NAME,
        "LC_ADDRESS" => ADDRESS,
        "LC_TELEPHONE" => TELEPHONE,
        "LC_MEASUREMENT" => MEASUREMENT,
        "LC_IDENTIFICATION" => IDENTIFICATION,
        _ => &[],
    }
}

/// A string in the character map, and as code points.
#[derive(Clone, Default)]
struct Pair(Vec<u8>, Vec<u32>);
impl Pair {
    fn ascii(text: &str) -> Self {
        Self(text.into(), text.bytes().map(u32::from).collect())
    }
}

#[derive(Default)]
pub struct Fields {
    texts: HashMap<&'static str, Vec<Pair>>,
    numbers: HashMap<&'static str, Vec<i64>>,
    /// The standard of each category, for LC_IDENTIFICATION.
    standards: [Option<Vec<u8>>; 12],
}

impl Fields {
    pub fn section(
        &mut self,
        context: &Context<'_>,
        translit: &Translit,
        lexer: &mut Lexer<'_>,
        category: Category,
        depth: usize,
    ) -> Result<(), Fatal> {
        let names = context.names(Some(translit));
        let name = category.name;
        let (mut started, mut copied) = (false, false);
        loop {
            let word = match lexer.next(&names) {
                Token::Eol => continue,
                Token::Eof => {
                    lexer.error(format!("{name}: premature end of file"));
                    return Ok(());
                }
                Token::Word(word) => word,
                _ => {
                    syntax_error(lexer, category);
                    continue;
                }
            };
            let first = !std::mem::replace(&mut started, true);
            if word == b"END" {
                context.end(lexer, category);
                return Ok(());
            }
            if copied {
                lexer.error("no other keyword shall be specified when `copy' is used");
                lexer.skip_section(name.as_bytes());
                return Ok(());
            }
            if word == b"copy" && first {
                copied = true;
                if let Some(from) = context.copied(lexer) {
                    let copied = context.translit(&from);
                    let translit = copied.as_deref().unwrap_or(translit);
                    context.copy(&from, category, depth, |context, lexer, depth| {
                        self.section(context, translit, lexer, category, depth)
                    })?;
                }
                continue;
            }
            let known = keywords(category)
                .iter()
                .find(|(key, _)| key.as_bytes() == word);
            match known {
                Some(&(key, kind)) => self.line(lexer, &names, category, key, kind),
                None => syntax_error(lexer, category),
            }
        }
    }

    fn line(
        &mut self,
        lexer: &mut Lexer<'_>,
        names: &Names<'_>,
        category: Category,
        key: &'static str,
        kind: Kind,
    ) {
        if kind == Fixed || self.texts.contains_key(key) || self.numbers.contains_key(key) {
            lexer.error(format!(
                "{}: field `{key}' declared more than once",
                category.name
            ));
            return lexer.skip_line();
        }
        let done = match kind {
            Fixed => Some(()),
            Standard => self.standard(lexer, names, category),
            Grouping => self.grouping(lexer, names, category, key),
            Number | Numbers(_) => self.numbers(lexer, names, category, key, kind),
            Text | Character | Texts(_) | Eras => self.texts(lexer, names, category, key, kind),
        };
        if done.is_none() {
            syntax_error(lexer, category);
        }
    }

    fn texts(
        &mut self,
        lexer: &mut Lexer<'_>,
        names: &Names<'_>,
        category: Category,
        key: &'static str,
        kind: Kind,
    ) -> Option<()> {
        let most = match kind {
            Texts(n) => n,
            Eras => usize::MAX,
            _ => 1,
        };
        let mut list = Vec::new();
        loop {
            let pair = match lexer.next(names) {
                Token::Text(Some(bytes), Some(wide)) => Pair(bytes, wide),
                Token::Text(bytes, wide) => {
                    lexer.error(format!(
                        "{}: unknown character in field `{key}'",
                        category.name
                    ));
                    Pair(bytes.unwrap_or_default(), wide.unwrap_or_default())
                }
                Token::Number(n) if key == "country_isbn" => Pair::ascii(&n.to_string()),
                Token::Eol | Token::Eof if matches!(kind, Texts(_)) => {
                    // An unfinished list keeps what it has.
                    if key != "alt_digits" {
                        lexer.error(format!(
                            "{}: too few values for field `{key}'",
                            category.name
                        ));
                        list.resize(most, Pair::default());
                    }
                    self.texts.insert(key, list);
                    return Some(());
                }
                _ => return None,
            };
            if kind == Character && pair.1.len() > 1 {
                lexer.error(format!(
                    "{}: value for field `{key}' must be a single character",
                    category.name
                ));
                lexer.skip_line();
                return Some(());
            }
            list.push(pair);
            match lexer.next(names) {
                Token::Eol | Token::Eof => break,
                Token::Semicolon if list.len() == most && most > 1 && lexer.at_line_end(names) => {
                    lexer.error("extra trailing semicolon");
                    break;
                }
                Token::Semicolon if list.len() == most && most > 1 => {
                    lexer.error(format!(
                        "{}: too many values for field `{key}'",
                        category.name
                    ));
                    lexer.skip_line();
                    break;
                }
                Token::Semicolon if most > 1 => {}
                _ => {
                    self.texts.insert(key, list);
                    return None;
                }
            }
        }
        let short = matches!(kind, Texts(n) if list.len() < n) && key != "alt_digits";
        // The names of a second kind of months are as many as the first.
        if !short || !matches!(key, "abday" | "day" | "abmon" | "mon" | "am_pm") {
            if let Texts(n) = kind {
                list.resize(n, Pair::default());
            }
            self.texts.insert(key, list);
        }
        (!short).then_some(())
    }

    fn numbers(
        &mut self,
        lexer: &mut Lexer<'_>,
        names: &Names<'_>,
        category: Category,
        key: &'static str,
        kind: Kind,
    ) -> Option<()> {
        let count = match kind {
            Numbers(n) => n,
            _ => 1,
        };
        let mut list = Vec::new();
        while list.len() < count {
            if !list.is_empty() && lexer.next(names) != Token::Semicolon {
                return None;
            }
            match lexer.next(names) {
                Token::Number(n) => list.push(i64::from(n)),
                Token::MinusOne if category.name == "LC_MONETARY" => list.push(-1),
                _ => return None,
            }
        }
        if key == "conversion_rate" && list.contains(&0) {
            lexer.error("conversion rate value cannot be zero");
            list = vec![1, 1];
        }
        self.numbers.insert(key, list);
        if count > 1 {
            lexer.finish_line(names, garbage);
            return Some(());
        }
        matches!(lexer.next(names), Token::Eol | Token::Eof).then_some(())
    }

    /// The sizes of groups, as the bytes of the compiled file.
    fn grouping(
        &mut self,
        lexer: &mut Lexer<'_>,
        names: &Names<'_>,
        category: Category,
        key: &'static str,
    ) -> Option<()> {
        let mut list = Vec::new();
        loop {
            match lexer.next(names) {
                Token::Number(0) => list.push(0xff),
                Token::Number(n @ 1..=126) => list.push(i64::from(n)),
                Token::Number(_) => lexer.error(format!(
                    "{}: values for field `{key}' must be smaller than 127",
                    category.name
                )),
                Token::MinusOne => {
                    // No more groups, which is also what no number means.
                    if !list.is_empty() {
                        list.push(0x7f);
                    }
                    let is_last = match lexer.next(names) {
                        Token::Eol | Token::Eof => true,
                        Token::Semicolon => lexer.at_line_end(names),
                        _ => false,
                    };
                    if !is_last {
                        lexer.error(format!(
                            "{}: `-1' must be last entry in `{key}' field",
                            category.name
                        ));
                        return None;
                    }
                    break;
                }
                _ => return None,
            }
            match lexer.next(names) {
                Token::Eol | Token::Eof => break,
                Token::Semicolon if lexer.at_line_end(names) => break,
                Token::Semicolon => {}
                _ => return None,
            }
        }
        self.numbers.insert(key, list);
        Some(())
    }

    fn standard(
        &mut self,
        lexer: &mut Lexer<'_>,
        names: &Names<'_>,
        category: Category,
    ) -> Option<()> {
        let Token::Text(Some(standard), _) = lexer.next(names) else {
            return None;
        };
        if lexer.next(names) != Token::Semicolon {
            return None;
        }
        let Token::Word(word) = lexer.next(names) else {
            return None;
        };
        let at = CATEGORIES.iter().position(|c| c.name.as_bytes() == word)?;
        if self.standards[at].is_some() {
            lexer.error(format!(
                "{}: duplicate category version definition",
                category.name
            ));
        } else {
            self.standards[at] = Some(standard);
        }
        lexer.finish_line(names, garbage);
        Some(())
    }

    fn text(&self, key: &str) -> Option<&Pair> {
        self.texts.get(key)?.first()
    }
    fn number(&self, key: &str) -> Option<i64> {
        self.numbers.get(key)?.first().copied()
    }

    /// Check a category, and compile it.
    pub fn encode(
        &self,
        context: &Context<'_>,
        category: Category,
        currencies: bool,
        big: bool,
    ) -> Vec<u8> {
        let mut writer = Writer {
            fields: self,
            context,
            name: category.name,
            out: Builder::new(category, big),
        };
        match category.name {
            "LC_NUMERIC" => writer.numeric(),
            "LC_MONETARY" => writer.monetary(currencies),
            "LC_TIME" => writer.time(),
            "LC_MESSAGES" => writer.messages(),
            "LC_PAPER" => writer.paper(),
            "LC_NAME" => writer.names(),
            "LC_ADDRESS" => writer.address(),
            "LC_TELEPHONE" => writer.telephone(),
            "LC_MEASUREMENT" => writer.measurement(),
            _ => writer.identification(),
        }
        writer.out.string(&context.charmap.name);
        if category.name == "LC_TIME" {
            writer.other_months();
        }
        writer.out.finish()
    }
}

fn syntax_error(lexer: &mut Lexer<'_>, category: Category) {
    lexer.error(format!("{}: syntax error", category.name));
    lexer.skip_line();
}

struct Writer<'a> {
    fields: &'a Fields,
    context: &'a Context<'a>,
    name: &'static str,
    out: Builder,
}

/// The letters after `%`, or after `%R`, in a format that names its parts.
fn bad_escape(format: &[u8], letters: &[u8]) -> Option<Vec<u8>> {
    let mut rest = format;
    while let Some(at) = rest.iter().position(|&b| b == b'%') {
        rest = &rest[at + 1..];
        let start = rest;
        if let Some(tail) = rest.strip_prefix(b"R") {
            rest = tail;
        }
        match rest.split_first() {
            Some((b, tail)) if letters.contains(b) => rest = tail,
            // The reference has nothing against a `%` at the end.
            None => return None,
            Some(_) => {
                let len = (start.len() - rest.len() + 1).min(start.len());
                return Some(start[..len].to_vec());
            }
        }
    }
    None
}

impl<'a> Writer<'a> {
    fn error(&self, message: &str) {
        self.context
            .report
            .error(format!("{}: {message}", self.name));
    }
    fn warning(&self, message: &str) {
        self.context
            .report
            .warning(format!("{}: {message}", self.name));
    }
    fn pair(&self, key: &str, default: &str) -> Pair {
        self.fields
            .text(key)
            .cloned()
            .unwrap_or_else(|| Pair::ascii(default))
    }
    /// Write a string, which may be left out.
    fn string(&mut self, key: &str, default: &str) {
        let pair = self.pair(key, default);
        self.out.string(&pair.0);
    }
    fn byte(&mut self, value: i64) {
        self.out.bytes(&[value as u8]);
    }

    fn grouping(&mut self, key: &str, default: &[u8]) {
        let bytes = match self.fields.numbers.get(key) {
            Some(list) => list.iter().map(|&n| n as u8).chain([0]).collect(),
            None => default.to_vec(),
        };
        self.out.bytes(&bytes);
    }

    fn numeric(&mut self) {
        let point = self.pair("decimal_point", ".");
        if self.fields.text("decimal_point").is_none() {
            self.error("field `decimal_point' not defined");
        } else if point.0.is_empty() {
            self.error("value for field `decimal_point' must not be an empty string");
        }
        let separator = self.pair("thousands_sep", "");
        if !self.fields.numbers.contains_key("grouping") {
            self.error("field `grouping' not defined");
        }
        self.out.string(&point.0);
        self.out.string(&separator.0);
        self.grouping("grouping", b"");
        for pair in [point, separator] {
            self.out.words([pair.1.first().copied().unwrap_or(0)]);
        }
    }

    /// Check a symbol of ISO 4217, and also with its list when `is_known`.
    fn currency(&self, key: &str, is_known: bool) {
        let Some(pair) = self.fields.text(key).filter(|p| !p.0.is_empty()) else {
            return;
        };
        if pair.0.len() != 4 {
            self.error(&format!("value of field `{key}' has wrong length"));
        } else if is_known
            && !iso::CURRENCIES
                .split(' ')
                .any(|c| c.as_bytes() == &pair.0[..3])
        {
            self.warning(&format!(
                "value of field `{key}' does not correspond to a valid name in ISO 4217 [--no-warnings=intcurrsym]"
            ));
        }
    }

    /// Check a number that stands for one of a few ways to write a value.
    fn in_range(&self, key: &str) {
        let most = match key {
            _ if key.ends_with("cs_precedes") => 1,
            _ if key.ends_with("sep_by_space") => 2,
            _ if key.ends_with("sign_posn") => 4,
            _ => return,
        };
        if self.fields.number(key).is_some_and(|value| value > most) {
            self.error(&format!(
                "value for field `{key}' must be in range -1...{most}"
            ));
        }
    }

    fn monetary(&mut self, currencies: bool) {
        let fields = self.fields;
        let missing = |key: &str| match keywords_kind(key) {
            Some(Number) | Some(Grouping) => !fields.numbers.contains_key(key),
            _ => fields.text(key).is_none(),
        };
        for &(key, _) in &MONETARY[..15] {
            if missing(key) {
                let more = if key == "mon_decimal_point" || key == "mon_thousands_sep" {
                    ", using defaults"
                } else {
                    ""
                };
                self.warning(&format!("field `{key}' not defined{more}"));
            }
            if key == "int_curr_symbol" {
                self.currency(key, currencies);
            }
            self.in_range(key);
        }
        self.currency("duo_int_curr_symbol", currencies);
        for (key, _) in &MONETARY[15..] {
            self.in_range(key);
        }

        let number = |key: &str| fields.number(key).unwrap_or(-1);
        let point = self.pair("mon_decimal_point", ".");
        let separator = self.pair("mon_thousands_sep", "");
        let symbol = self.pair("currency_symbol", "");
        self.string("int_curr_symbol", "");
        self.out.string(&symbol.0);
        self.out.string(&point.0);
        self.out.string(&separator.0);
        self.grouping("mon_grouping", &[0x7f]);
        self.string("positive_sign", "");
        self.string("negative_sign", "");
        for &(key, _) in &MONETARY[7..15] {
            self.byte(number(key));
        }
        let sign: &[u8] = if number("p_cs_precedes") == 0 {
            b"+"
        } else {
            b"-"
        };
        self.out.string(&[sign, &symbol.0].concat());
        // What is not said of a currency in its international form is as in
        // the national one, and what is not said of a second is as the first.
        let plain = |key: &str| match fields.number(key) {
            Some(n) => n,
            None => number(key.trim_start_matches("int_")),
        };
        for &(key, _) in &MONETARY[15..21] {
            self.byte(plain(key));
        }
        for &(key, kind) in &MONETARY[21..37] {
            let first = key.trim_start_matches("duo_");
            if kind == Text {
                let text = self.pair(first, "");
                let text = fields.text(key).cloned().unwrap_or(text);
                self.out.string(&text.0);
                continue;
            }
            let value = fields
                .number(key)
                .or_else(|| {
                    let national = first.strip_prefix("int_")?;
                    (!national.ends_with("frac_digits"))
                        .then(|| fields.number(&format!("duo_{national}")))?
                })
                .unwrap_or_else(|| {
                    if first.ends_with("frac_digits") {
                        number(first)
                    } else {
                        plain(first)
                    }
                });
            self.byte(value);
        }
        for date in [10101, 99_991_231, 10101, 99_991_231] {
            self.out.words([date]);
        }
        let rate = fields.numbers.get("conversion_rate");
        self.out
            .words(rate.map_or([1, 1], |r| [r[0] as u32, r[1] as u32]));
        for pair in [point, separator] {
            self.out.words([pair.1.first().copied().unwrap_or(0)]);
        }
    }

    fn messages(&mut self) {
        for (key, default) in [("yesexpr", "^[yY]"), ("noexpr", "^[nN]")] {
            match self.fields.text(key) {
                None => self.error(&format!("field `{key}' undefined")),
                Some(pair) if pair.0.is_empty() => self.error(&format!(
                    "value for field `{key}' must not be an empty string"
                )),
                Some(pair) => {
                    if let Err(e) = Regex::new_bytes(&pair.0, Options::default()) {
                        self.error(&format!(
                            "no correct regular expression for field `{key}': {}",
                            e.regcomp(&pair.0)
                        ));
                    }
                }
            }
            self.string(key, default);
        }
        self.string("yesstr", "");
        self.string("nostr", "");
    }

    fn paper(&mut self) {
        for (key, default) in [("height", 297), ("width", 210)] {
            let value = self.fields.number(key).filter(|&n| n != 0);
            if value.is_none() {
                self.error(&format!("field `{key}' not defined"));
            }
            self.out.words([value.unwrap_or(default) as u32]);
        }
    }

    fn measurement(&mut self) {
        let value = self.fields.number("measurement").filter(|&n| n != 0);
        match value {
            None => self.error("field `measurement' not defined"),
            Some(n) if n > 3 => self.error("invalid value for field `measurement'"),
            _ => {}
        }
        self.byte(value.unwrap_or(1));
    }

    fn undefined(&self, keys: &[(&str, Kind)]) {
        if self.context.report.verbose {
            for (key, _) in keys {
                if self.fields.text(key).is_none() {
                    self.warning(&format!("field `{key}' not defined"));
                }
            }
        }
    }

    fn names(&mut self) {
        match self.fields.text("name_fmt") {
            None => self.error("field `name_fmt' not defined"),
            Some(pair) if pair.0.is_empty() => self.error("field `name_fmt' must not be empty"),
            Some(pair) => {
                if bad_escape(&pair.0, b"dfFgGlomMpsSt").is_some() {
                    self.error("invalid escape sequence in field `name_fmt'");
                }
            }
        }
        self.undefined(&NAME[1..]);
        self.string("name_fmt", "%p%t%g%t%m%t%f");
        for (key, _) in &NAME[1..] {
            self.string(key, "");
        }
    }

    fn telephone(&mut self) {
        match self.fields.text("tel_int_fmt") {
            None => self.error("field `tel_int_fmt' not defined"),
            Some(pair) if pair.0.is_empty() => self.error("field `tel_int_fmt' must not be empty"),
            _ => {}
        }
        for key in ["tel_int_fmt", "tel_dom_fmt"] {
            let text = self.pair(key, "");
            if bad_escape(&text.0, b"aAlecCt").is_some() {
                self.error(&format!("invalid escape sequence in field `{key}'"));
            }
        }
        self.undefined(&TELEPHONE[1..]);
        self.string("tel_int_fmt", "+%c %a%t%l");
        for (key, _) in &TELEPHONE[1..] {
            self.string(key, "");
        }
    }

    fn address(&mut self) {
        match self.fields.text("postal_fmt") {
            None => self.error("field `postal_fmt' not defined"),
            Some(pair) if pair.0.is_empty() => self.error("field `postal_fmt' must not be empty"),
            Some(pair) => {
                if let Some(bad) = bad_escape(&pair.0, b"nafdbshNtreCzTSc%") {
                    self.error(&format!(
                        "invalid escape `%{}' sequence in field `postal_fmt'",
                        String::from_utf8_lossy(&bad)
                    ));
                }
            }
        }
        self.undefined(&ADDRESS[1..6]);
        self.undefined(&ADDRESS[7..8]);
        let text = |key: &str| {
            let pair = self.fields.text(key)?;
            (!pair.0.is_empty()).then(|| String::from_utf8_lossy(&pair.0).into_owned())
        };
        let number = self.fields.number("country_num").unwrap_or(0) as u32;
        if number != 0 {
            match iso::country(number) {
                None => self.error(&format!("numeric country code `{number}' not valid")),
                Some((two, three)) => {
                    for (key, code) in [("country_ab2", two), ("country_ab3", three)] {
                        let value = self.fields.text(key);
                        if value.is_some_and(|value| value.0 != code.as_bytes()) {
                            self.error(&format!(
                                "`{key}' value does not match `country_num' value"
                            ));
                        }
                    }
                }
            }
        }
        let (two, term, library) = (text("lang_ab"), text("lang_term"), text("lang_lib"));
        let of_term = term.as_deref().and_then(iso::language);
        if let (Some(term), None) = (&term, of_term) {
            self.error(&format!("terminology language code `{term}' not defined"));
        }
        match of_term {
            // A language without a code of two letters goes with any.
            Some("") => {}
            Some(code) if two.as_deref() == Some(code) => {}
            Some(_) => {
                if two.is_some() {
                    self.error("`lang_ab' value does not match `lang_term' value");
                }
                if library.is_some() {
                    self.error("`lang_lib' value does not match `lang_term' value");
                }
            }
            None => {
                if let Some(two) = two.as_deref().filter(|two| !iso::is_language(two)) {
                    self.error(&format!("language abbreviation `{two}' not defined"));
                }
            }
        }
        self.string("postal_fmt", "%a%N%f%N%d%N%b%N%s %h %e %r%N%C-%z %T%N%c%N");
        for (key, default) in [
            ("country_name", ""),
            ("country_post", ""),
            ("country_ab2", "  "),
            ("country_ab3", "   "),
            ("country_car", ""),
        ] {
            self.string(key, default);
        }
        self.out.words([number]);
        for (key, _) in &ADDRESS[7..11] {
            self.string(key, "");
        }
        let term = term.unwrap_or_default();
        self.string("lang_lib", &term);
    }

    fn identification(&mut self) {
        let optional = ["audience", "application", "abbreviation"];
        for keyword in &IDENTIFICATION[..14] {
            if !optional.contains(&keyword.0) {
                self.undefined(std::slice::from_ref(keyword));
            }
        }
        for (at, category) in CATEGORIES.iter().enumerate() {
            match &self.fields.standards[at] {
                None if self.context.report.verbose => self.warning(&format!(
                    "no identification for category `{}'",
                    category.name
                )),
                None => {}
                Some(name) => {
                    let known: [&[u8]; 3] = [b"i18n:2004", b"i18n:2012", b"posix:1993"];
                    if !known.contains(&name.as_slice()) {
                        self.error(&format!(
                            "unknown standard `{}' for category `{}'",
                            String::from_utf8_lossy(name),
                            category.name
                        ));
                    }
                }
            }
        }
        for (key, _) in &IDENTIFICATION[..14] {
            self.string(key, "");
        }
        let standards = self
            .fields
            .standards
            .each_ref()
            .map(|s| s.as_deref().unwrap_or(b""));
        self.out.strings(&standards, false);
    }

    fn list(&self, key: &str, default: &str) -> Vec<Pair> {
        self.fields
            .texts
            .get(key)
            .cloned()
            .unwrap_or_else(|| default.split(';').map(Pair::ascii).collect())
    }

    fn time(&mut self) {
        let fields = self.fields;
        for key in [
            "abday", "day", "abmon", "mon", "am_pm", "d_t_fmt", "d_fmt", "t_fmt",
        ] {
            if !fields.texts.contains_key(key) {
                self.error(&format!("field `{key}' not defined"));
            }
        }
        let lists: Vec<Pair> = [
            ("abday", "Sun;Mon;Tue;Wed;Thu;Fri;Sat"),
            (
                "day",
                "Sunday;Monday;Tuesday;Wednesday;Thursday;Friday;Saturday",
            ),
            ("abmon", ABMON),
            ("mon", MON),
            ("am_pm", "AM;PM"),
        ]
        .into_iter()
        .flat_map(|(key, default)| self.list(key, default))
        .collect();
        let formats: Vec<Pair> = [
            ("d_t_fmt", "%a %b %e %H:%M:%S %Y"),
            ("d_fmt", "%m/%d/%y"),
            ("t_fmt", "%H:%M:%S"),
            ("t_fmt_ampm", "%I:%M:%S %p"),
        ]
        .map(|(key, default)| {
            // A locale without names for the halves of a day has one format.
            let no_halves = |names: &Vec<Pair>| names.iter().all(|name| name.0.is_empty());
            let key = match (fields.texts.get(key), fields.texts.get("am_pm")) {
                (None, Some(names)) if key == "t_fmt_ampm" && no_halves(names) => "t_fmt",
                _ => key,
            };
            self.pair(key, if key == "t_fmt" { "%H:%M:%S" } else { default })
        })
        .into();
        let of_era: Vec<Pair> = ["era_year", "era_d_fmt", "era_d_t_fmt", "era_t_fmt"]
            .map(|key| self.pair(key, ""))
            .into();
        let mut digits = self.list("alt_digits", "");
        digits.resize(100, Pair::default());
        let eras = fields.texts.get("era").map_or(&[][..], Vec::as_slice);
        let entries: Vec<Era> = eras
            .iter()
            .enumerate()
            .filter_map(|(n, text)| self.era(n + 1, text))
            .collect();

        for pair in lists.iter().chain(&formats) {
            self.out.string(&pair.0);
        }
        let all: Vec<&[u8]> = eras.iter().map(|e| &e.0[..]).collect();
        self.out.strings(&all, false);
        self.out.string(&of_era[0].0);
        self.out.string(&of_era[1].0);
        let all: Vec<&[u8]> = digits.iter().map(|d| &d.0[..]).collect();
        self.out.strings(&all, false);
        self.out.string(&of_era[2].0);
        self.out.string(&of_era[3].0);
        self.out.words([entries.len() as u32]);
        self.out.bytes(b"");
        for era in &entries {
            era.write(&mut self.out);
        }
        for pair in lists.iter().chain(&formats).chain(&of_era[..2]) {
            self.out.wide(&pair.1);
        }
        let mut wide = Vec::new();
        for digit in &digits {
            wide.extend(&digit.1);
            wide.push(0);
        }
        self.out.words(wide);
        for pair in &of_era[2..] {
            self.out.wide(&pair.1);
        }
        self.week();
        self.string("timezone", "");
        let format = self.pair("date_fmt", "%a %b %e %H:%M:%S %Z %Y");
        self.out.string(&format.0);
        self.out.wide(&format.1);
    }

    fn week(&mut self) {
        let fields = self.fields;
        let week = fields
            .numbers
            .get("week")
            .map_or(&[7, 19_971_130, 7][..], Vec::as_slice);
        let or = |n: i64, default: i64| if n == 0 { default } else { n };
        let first_week = or(week[2], 7);
        if first_week > 7 {
            self.error("third operand for value of field `week' must not be larger than 7");
        }
        self.byte(or(week[0], 7));
        self.out.words([or(week[1], 19_971_130) as u32]);
        self.byte(first_week);
        for (key, default, most) in [
            ("first_weekday", 1, 7),
            ("first_workday", 2, 7),
            ("cal_direction", 1, 3),
        ] {
            let value = fields.number(key).filter(|&n| n != 0).unwrap_or(default);
            if value > most {
                self.error(&format!(
                    "values for field `{key}' must not be larger than {most}"
                ));
            }
            self.byte(value);
        }
    }

    /// The names of months that stand alone, which follow the name of the
    /// character map.
    fn other_months(&mut self) {
        for (key, plain, default) in [("alt_mon", "mon", MON), ("ab_alt_mon", "abmon", ABMON)] {
            let list = match self.fields.texts.get(key) {
                Some(list) => list.clone(),
                None => self.list(plain, default),
            };
            for pair in &list {
                self.out.string(&pair.0);
            }
            for pair in &list {
                self.out.wide(&pair.1);
            }
        }
    }

    /// One era, `direction:offset:start:end:name:format`.
    fn era(&self, n: usize, text: &Pair) -> Option<Era> {
        let place = format!("in string {n} in `era' field");
        let mut parts = text.0.splitn(6, |&b| b == b':');
        let mut wide = text.1.splitn(6, |&c| c == u32::from(b':'));
        let direction = parts.next().unwrap_or(b"");
        if !matches!(direction.first(), Some(b'+' | b'-')) {
            self.error(&format!("direction flag {place} is not '+' nor '-'"));
        }
        if direction.len() != 1 {
            self.error(&format!("direction flag {place} is not a single character"));
            return None;
        }
        let mut offset = 0;
        match parts.next().map(|p| std::str::from_utf8(p).unwrap_or("")) {
            Some(number) if !number.is_empty() => match number.parse::<i32>() {
                Ok(n) => offset = n,
                Err(_) => self.error(&format!("invalid number for offset {place}")),
            },
            _ => {
                self.error(&format!("garbage at end of offset value {place}"));
                return None;
            }
        }
        let mut dates = [[0; 3]; 2];
        for (date, which) in dates.iter_mut().zip(["starting", "stopping"]) {
            match parts.next().and_then(era_date) {
                None => {
                    self.error(&format!("invalid {which} date {place}"));
                    return None;
                }
                Some((value, valid)) => {
                    *date = value;
                    if !valid {
                        self.error(&format!("{which} date is invalid {place}"));
                    }
                }
            }
        }
        let name = parts.next().unwrap_or(b"");
        let format = parts.next().unwrap_or(b"");
        if format.is_empty() {
            self.error(&format!("missing era format {place}"));
        }
        let mut wide = wide.by_ref().skip(4).map(<[u32]>::to_vec);
        Some(Era {
            direction: if direction == b"-" { b'-' } else { b'+' },
            offset,
            dates,
            name: Pair(name.to_vec(), wide.next().unwrap_or_default()),
            format: Pair(format.to_vec(), wide.next().unwrap_or_default()),
        })
    }
}

const ABMON: &str = "Jan;Feb;Mar;Apr;May;Jun;Jul;Aug;Sep;Oct;Nov;Dec";
const MON: &str =
    "January;February;March;April;May;June;July;August;September;October;November;December";

fn keywords_kind(key: &str) -> Option<Kind> {
    MONETARY
        .iter()
        .find(|(name, _)| *name == key)
        .map(|&(_, kind)| kind)
}

struct Era {
    direction: u8,
    offset: i32,
    dates: [[i32; 3]; 2],
    name: Pair,
    format: Pair,
}

impl Era {
    fn write(&self, out: &mut Builder) {
        out.word(u32::from(self.direction));
        for &n in [self.offset].iter().chain(self.dates.iter().flatten()) {
            out.word(n as u32);
        }
        for text in [&self.name.0, &self.format.0] {
            out.append(text);
            out.append(&[0]);
        }
        out.align();
        for text in [&self.name.1, &self.format.1] {
            text.iter().for_each(|&c| out.word(c));
            out.word(0);
        }
    }
}

/// A date of an era: years from 1900, months from 0, and the day, and
/// whether there is such a day.
fn era_date(text: &[u8]) -> Option<([i32; 3], bool)> {
    match text {
        b"-*" => return Some(([i32::MIN; 3], true)),
        b"+*" => return Some(([i32::MAX; 3], true)),
        _ => {}
    }
    let mut numbers = std::str::from_utf8(text).ok()?.split('/');
    let mut number = || numbers.next()?.parse::<i32>().ok();
    let (year, month, day) = (number()?, number()?, number()?);
    if numbers.next().is_some() {
        return None;
    }
    // There is no year 0, so that the year before 1 is -1.
    let from_1900 = year.checked_sub(1900)?.checked_add(i32::from(year < 0))?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match month {
        2 => 28 + i32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    Some((
        [from_1900, month.checked_sub(1)?, day],
        (1..=last).contains(&day),
    ))
}
