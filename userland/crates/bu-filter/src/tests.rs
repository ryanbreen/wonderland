use super::*;

/// NAME, SIZE, RO, START, and LABEL of three rows. A dash is no value.
const ROWS: [[&str; 5]; 3] = [
    ["loop0", "67108864", "1", "-", "-"],
    ["sda", "536870912000", "0", "-", "-"],
    ["sda2", "535797170176", "0", "4096", "root"],
];

fn columns(word: &[u8]) -> Result<(String, Kind)> {
    let name = String::from_utf8_lossy(word).to_uppercase();
    let kind = match name.as_str() {
        "NAME" | "LABEL" => Kind::Text,
        "SIZE" | "START" => Kind::Number,
        "RO" => Kind::Flag,
        _ => return Err(syntax("unknown")),
    };
    Ok((name, kind))
}

/// The rows that an expression picks, or the reason it fails for.
fn picked(text: &str) -> std::result::Result<String, String> {
    let filter = parse(text.as_bytes(), &columns).map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    for row in ROWS {
        let cell = |name: &str| {
            let i = ["NAME", "SIZE", "RO", "START", "LABEL"]
                .iter()
                .position(|column| *column == name)
                .unwrap();
            if row[i] == "-" {
                Vec::new()
            } else {
                row[i].into()
            }
        };
        if filter.test(&cell).map_err(|e| e.to_string())? {
            names.push(row[0]);
        }
    }
    Ok(names.join(" "))
}

/// Each line is what lsblk of util-linux 2.41.5 picks for the same values.
#[test]
fn expressions_pick_rows() {
    for (text, rows) in [
        ("RO", "loop0"),
        ("!RO", "sda sda2"),
        ("NOT NOT RO", "loop0"),
        ("RO == true", "loop0"),
        ("RO == 1", "loop0"),
        ("RO == \"1\"", ""),
        ("RO == \"false\"", "sda sda2"),
        ("SIZE == 499GiB", "sda2"),
        ("SIZE == 535797170176.0", "sda2"),
        ("SIZE == \"499G\"", ""),
        ("SIZE =~ \"^53\"", "sda sda2"),
        ("SIZE == true", "loop0 sda sda2"),
        ("NAME == 'sda'", "sda"),
        ("name eq \" sda \"", "sda"),
        ("\"sda\" == NAME", "sda"),
        ("NAME =~ \"sda|sr\"", "sda sda2"),
        ("NAME !~ \"sd[ab]\"", "loop0"),
        // `and` and `or` group from the left, and `!` takes one operand.
        ("NAME == \"sda\" || NAME == \"loop0\" && RO", "loop0"),
        ("NAME == \"sda\" || (NAME == \"loop0\" && RO)", "loop0 sda"),
        ("!NAME == \"sda\"", "loop0 sda sda2"),
        ("!(NAME == \"sda\")", "loop0 sda2"),
        ("3 > 2 == 1", "loop0 sda sda2"),
        ("1 == 3 > 2", ""),
        ("1 < 1.5", "loop0 sda sda2"),
        ("1 == \"01\"", "loop0 sda sda2"),
        ("\"01\" == 1", ""),
        // A number without a value compares with none, but is zero as another
        // kind. Text without one differs from any, and comes first.
        ("START", "sda2"),
        ("START == 0", ""),
        ("START != 0", "sda2"),
        ("START == 0.0", "loop0 sda"),
        ("START !~ \"4\"", "loop0 sda"),
        ("RO == START", "sda"),
        ("LABEL == \"\"", ""),
        ("LABEL != \"\"", "loop0 sda sda2"),
        ("LABEL < \"a\"", "loop0 sda"),
        ("LABEL =~ \"^$\"", "loop0 sda"),
        ("RO == LABEL", "sda2"),
        ("true", "loop0 sda sda2"),
        ("\"\"", ""),
    ] {
        assert_eq!(picked(text), Ok(rows.into()), "{text}");
    }
}

#[test]
fn a_wrong_expression_has_a_reason() {
    for (text, reason) in [
        ("NAME ==", "it ends too early"),
        ("(NAME", "a parenthesis is not closed"),
        ("NAME == \"x", "a quote is not closed"),
        ("NAME = 1", "unexpected text: = 1"),
        ("NAME NAME", "unexpected text: NAME"),
        ("SIZE == 499GB", "499GB is not a number"),
        ("SIZE > 1Z", "1Z is too large"),
        ("NAME =~ sda", "a pattern has to be in quotes"),
        ("NAME =~ \"(\"", "Unmatched ( or \\("),
        ("True", "unknown"),
        ("NAME == 1", "a value is not a number"),
    ] {
        assert_eq!(picked(text), Err(reason.into()), "{text}");
    }
    assert!(picked(&"(".repeat(4000)).is_err());
    assert!(picked(&"!".repeat(4000)).is_err());
}
