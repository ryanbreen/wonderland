//! The answer to a question of a command, such as that of `rm -i`.
#![forbid(unsafe_code)]
use bu_bytes::Charset;
use bu_nls::YesExpression;
use bu_regex::{Options, Regex};

/// Whether a line is a yes: it matches the expression that LC_MESSAGES has for one, or
/// starts with a y in the C locale.
pub fn is_yes(line: &[u8]) -> bool {
    match bu_nls::yes_expression() {
        Some(yes) => matches(&yes, line),
        None => line.starts_with(b"y") || line.starts_with(b"Y"),
    }
}

/// An expression that is not valid matches nothing, so the answer is a no.
fn matches(yes: &YesExpression, line: &[u8]) -> bool {
    let charset = match yes.is_utf8 {
        true => Charset::Utf8,
        false => Charset::Bytes,
    };
    let options = Options {
        charset,
        ..Options::default()
    };
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    Regex::new_bytes(&yes.text, options)
        .and_then(|yes| yes.is_match_bytes(line))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Debian 13's rm answers the same in the locales that have these expressions. The
    /// one of four sets is for a locale that a user compiles.
    #[test]
    fn the_whole_expression_decides() {
        let count = |expression: &str, yes: &[&str], no: &[&str]| {
            let expression = YesExpression {
                text: expression.into(),
                is_utf8: true,
            };
            for (answers, expected) in [(yes, true), (no, false)] {
                for answer in answers {
                    let line = format!("{answer}\n");
                    assert_eq!(matches(&expression, line.as_bytes()), expected, "{answer}");
                }
            }
        };
        count(
            "^[+1yY]",
            &["y", "Yes", "1", "+x"],
            &["n", "0", "]", "", "д"],
        );
        count(
            "^[iI][gG][eE][nN]",
            &["igen", "Igen."],
            &["nem", "ige", "y"],
        );
        count("^[+1hHҲҳ]", &["ha", "ҳа"], &["y"]);
        count(
            "^([+1yYｙＹ]|はい|ハイ)",
            &["はい", "y"],
            &["は", "い", "|"],
        );
        let either = "^([+1Yy]|[Тт][Аа][Кк]?)$";
        count(either, &["y", "та", "Так"], &["yes", "т", "ні"]);
        count("^[yY", &[], &["y"]);
    }
}
