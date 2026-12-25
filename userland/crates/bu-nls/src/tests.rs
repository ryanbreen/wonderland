use crate::find::is_language;
use crate::{current_in, is_yes_in, order, Letters, Numbers, Order, Reader, Times};
use std::ffi::OsString;
use std::path::PathBuf;
use std::{env, fs, process};

/// A directory for the files of one test.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = env::temp_dir().join(format!("bu-nls-{}-{name}", process::id()));
        fs::create_dir_all(path.join("xx_YY")).unwrap();
        Self(path)
    }

    fn file(&self, category: &str, data: &[u8]) {
        fs::write(self.0.join("xx_YY").join(category), data).unwrap();
    }

    /// The variables that name the locale of the test for these keys.
    fn variables(&self, keys: &'static [&'static str]) -> impl Fn(&str) -> Option<OsString> + '_ {
        move |key| match key {
            "PATH_LOCALE" | "LOCPATH" => Some(self.0.clone().into()),
            key => keys.contains(&key).then(|| "xx_YY".into()),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A compiled category with these elements.
fn compiled(magic: u32, elements: &[&[u8]]) -> Vec<u8> {
    let mut data = magic.to_le_bytes().to_vec();
    data.extend((elements.len() as u32).to_le_bytes());
    let mut at = 8 + 4 * elements.len();
    for element in elements {
        data.extend((at as u32).to_le_bytes());
        at += element.len();
    }
    data.extend(elements.concat());
    data
}

/// Without the locale of one category, no other category counts.
#[test]
fn a_missing_category_leaves_the_c_locale() {
    let scratch = Scratch::new("missing");
    scratch.file("LC_NUMERIC", b",\n \n3\n");
    let one = Numbers::of(&scratch.variables(&["LC_NUMERIC"]), Reader::Program);
    assert_eq!(&one.point[..], b",");
    let two = |key: &str| match key {
        "LC_TIME" => Some("xx_ZZ".into()),
        key => scratch.variables(&["LC_NUMERIC"])(key),
    };
    assert!(Numbers::of(&two, Reader::Program).is_plain());
    // The categories of a shell count alone, but at its start only with LANG.
    assert_eq!(Numbers::of(&two, Reader::Shell), one);
    assert!(Numbers::of(&two, Reader::ShellStart).is_plain());
    let with = |lang: &'static str| {
        move |key: &str| match key {
            "LANG" => Some(OsString::from(lang)),
            key => two(key),
        }
    };
    assert_eq!(Numbers::of(&with("C"), Reader::ShellStart), one);
    assert_eq!(Numbers::of(&with("xx_YY"), Reader::ShellStart), one);
    assert!(Numbers::of(&with("xx_ZZ"), Reader::ShellStart).is_plain());
    // LANG names the locale of a missing category.
    let missing = |key: &str| match key {
        "LC_NUMERIC" => Some("xx_ZZ".into()),
        key => with("xx_YY")(key),
    };
    assert_eq!(Numbers::of(&missing, Reader::Shell), one);
    assert!(Numbers::of(&missing, Reader::Program).is_plain());
}

/// macOS has the text of one category in a directory.
#[test]
fn a_category_can_be_in_a_directory() {
    let scratch = Scratch::new("directory");
    scratch.file("LC_NUMERIC", b",\n \n3\n");
    let variables = |key: &str| match key {
        "LC_MESSAGES" => Some("xx_ZZ".into()),
        key => scratch.variables(&["LC_NUMERIC"])(key),
    };
    let is_plain = || Numbers::of(&variables, Reader::Program).is_plain();
    let directory = scratch.0.join("xx_ZZ/LC_MESSAGES");
    fs::create_dir_all(&directory).unwrap();
    assert!(is_plain());
    fs::write(directory.join("LC_MESSAGES"), b"^[yY]\n").unwrap();
    assert!(!is_plain());
}

/// A system may know a locale and have no weights for it that can be read.
#[test]
fn a_locale_without_weights_names_its_language() {
    let scratch = Scratch::new("order");
    fs::create_dir_all(scratch.0.join("yy_ZZ.UTF-8")).unwrap();
    fs::create_dir_all(scratch.0.join("yy_ZZ.ISO8859-1")).unwrap();
    for name in ["yy_ZZ.UTF-8", "yy_ZZ.ISO8859-1"] {
        fs::write(scratch.0.join(name).join("LC_COLLATE"), b"1.2\n").unwrap();
    }
    let language = |name: &'static str| {
        let get = |key: &str| match key {
            "LC_COLLATE" => Some(name.into()),
            key => scratch.variables(&[])(key),
        };
        match order(&get, Reader::Program) {
            Some(Order::Language(name)) => Some(name),
            _ => None,
        }
    };
    let expected = (!cfg!(target_os = "linux")).then(|| "yy_ZZ.UTF-8".into());
    assert_eq!(language("yy_ZZ.UTF-8"), expected);
    // The weights are for UTF-8 only.
    assert_eq!(language("yy_ZZ.ISO8859-1"), None);
    assert_eq!(language("yy_AA.UTF-8"), None);
}

#[test]
fn a_language_has_a_name_in_utf_8() {
    let is_language = |name: &str| is_language(name.as_ref());
    assert!(["de_DE.UTF-8", "fil.utf8", "sr_RS.UTF-8@latin"].map(is_language) == [true; 3]);
    let others = [
        "de_DE",
        "C.UTF-8",
        "de_DE.ISO-8859-1",
        "de_.UTF-8",
        "../x.UTF-8",
    ];
    assert!(others.map(is_language) == [false; 5]);
}

#[test]
fn numbers_are_grouped_as_the_locale_says() {
    let scratch = Scratch::new("numbers");
    let group = |separator: &str, sizes: &[u8], digits: &str| {
        let elements: [&[u8]; 3] = [b",\0", &[separator.as_bytes(), b"\0"].concat(), sizes];
        scratch.file("LC_NUMERIC", &compiled(0x2003_1114, &elements));
        let numbers = Numbers::of(&scratch.variables(&["LC_NUMERIC"]), Reader::Program);
        assert!(!numbers.is_plain());
        String::from_utf8(numbers.localize(digits.as_bytes(), true).into_owned()).unwrap()
    };
    assert_eq!(group(".", b"\x03\0", "-1234567.25"), "-1.234.567,25");
    assert_eq!(group("\u{202f}", b"\x03\0", "1234"), "1\u{202f}234");
    assert_eq!(group(".", b"\x03\x02\0", "123456789"), "12.34.56.789");
    assert_eq!(group(".", b"\x03\x7f", "123456789"), "123456.789");
    assert_eq!(group("", b"\x03\0", "123456789.5e+07"), "123456789,5e+07");
    assert_eq!(group(".", b"\x03\0", "inf"), "inf");
    scratch.file("LC_NUMERIC", b",\n.\n3;2\n");
    let lines = Numbers::of(&scratch.variables(&["LC_NUMERIC"]), Reader::Program);
    assert_eq!(lines.group(b"123456789"), b"12.34.56.789");
    // No character has as many bytes as this mark.
    scratch.file(
        "LC_NUMERIC",
        format!(",\n{}\n3\n", ".".repeat(17)).as_bytes(),
    );
    let long = Numbers::of(&scratch.variables(&["LC_NUMERIC"]), Reader::Program);
    assert!(long.is_plain());
    // Nor does a locale have this much text.
    scratch.file(
        "LC_NUMERIC",
        format!(",\n.\n3\n{}", "\n".repeat(1 << 16)).as_bytes(),
    );
    let long = Numbers::of(&scratch.variables(&["LC_NUMERIC"]), Reader::Program);
    assert!(long.is_plain());
}

#[test]
fn letters_come_from_the_tables_for_bytes() {
    let scratch = Scratch::new("letters");
    let get = scratch.variables(&["LC_CTYPE"]);
    // A capital E with an accent, and the small one, as Latin-1 has them.
    let (mut classes, mut upper) = (vec![0; 2 * 384], Vec::new());
    for b in [0xc9, 0xe9] {
        classes[2 * (128 + b)..][..2].copy_from_slice(&(1_u16 << 11 | 1 << 6).to_be_bytes());
    }
    for b in (0_u32..384).map(|at| at.wrapping_sub(128)) {
        upper.extend(if b == 0xe9 { 0xc9 } else { b }.to_le_bytes());
    }
    scratch.file("LC_CTYPE", &compiled(0x2009_0720, &[&classes, &upper]));
    let letters = Letters::of(&get, Reader::Program);
    assert_eq!(letters.upper[0xe9], 0xc9);
    assert_eq!(letters.upper[usize::from(b'a')], b'a');
    assert!(letters.is_alnum[0xc9] && letters.is_print[0xe9]);
    assert!(!letters.is_alnum[usize::from(b'a')]);
    // Without the whole tables, the letters are those of ASCII.
    scratch.file(
        "LC_CTYPE",
        &compiled(0x2009_0720, &[&classes, &upper[..900]]),
    );
    assert_eq!(Letters::of(&get, Reader::Program), Letters::default());
}

#[test]
fn dates_come_from_lines_of_text() {
    let scratch = Scratch::new("lines");
    let mut lines: Vec<String> = (0..58).map(|n| format!("line {n}")).collect();
    lines[57].clear();
    scratch.file("LC_TIME", lines.join("\n").as_bytes());
    let times = Times::of(&scratch.variables(&["LC_TIME"]), Reader::Program);
    let text = |s: &[u8]| String::from_utf8(s.to_vec()).unwrap();
    assert_eq!(text(&times.short_months[11]), "line 11");
    assert_eq!(text(&times.months[0]), "line 12");
    assert_eq!(text(&times.short_days[6]), "line 30");
    assert_eq!(text(&times.days[0]), "line 31");
    assert_eq!(text(&times.time), "line 38");
    assert_eq!(text(&times.date), "line 39");
    assert_eq!(text(&times.date_and_time), "line 40");
    assert_eq!(text(&times.halves[1]), "line 42");
    assert_eq!(text(&times.months_alone[0]), "line 44");
    assert_eq!(text(&times.short_time), "%I:%M:%S %p");
    // A file that is too short is not used.
    scratch.file("LC_TIME", b"one\ntwo\n");
    let times = Times::of(&scratch.variables(&["LC_TIME"]), Reader::Program);
    assert_eq!(text(&times.months[0]), "January");
}

#[test]
fn eras_count_from_their_first_day() {
    let mut elements: Vec<&[u8]> = vec![b"\0"; 159];
    elements[44] = b"+:2:2020/01/01:+*:New:%EC%Ey\0+:1:2019/05/01:2019/12/31:New:%EC1\0-:1:0000/12/31:-*:Before:%Ey %EC\0";
    elements[50] = b"\x03\0\0\0";
    let scratch = Scratch::new("eras");
    scratch.file("LC_TIME", &compiled(0x2003_1117, &elements));
    let times = Times::of(&scratch.variables(&["LC_TIME"]), Reader::Program);
    let year = |day: (i64, i64, i64)| {
        let era = times.era(day)?;
        Some((era.year(day.0), era.format.to_vec()))
    };
    assert_eq!(year((2024, 8, 9)), Some((6, b"%EC%Ey".to_vec())));
    assert_eq!(year((2019, 5, 1)), Some((1, b"%EC1".to_vec())));
    assert_eq!(year((2019, 4, 30)), None);
    assert_eq!(year((-4, 1, 1)), Some((-3, b"%Ey %EC".to_vec())));
}

#[test]
fn the_first_variable_with_a_value_counts() {
    let get = |pairs: &'static [(&str, &str)]| {
        move |key: &str| {
            let pair = pairs.iter().find(|(name, _)| *name == key);
            pair.map(|(_, value)| OsString::from(value))
        }
    };
    let time = |pairs| current_in(&get(pairs), "LC_TIME");
    assert_eq!(time(&[]), ("POSIX".into(), false));
    assert_eq!(time(&[("LANG", "a"), ("LC_ALL", "")]), ("a".into(), false));
    assert_eq!(time(&[("LANG", "a"), ("LC_TIME", "b")]), ("b".into(), true));
    assert_eq!(
        time(&[("LC_ALL", "c"), ("LC_TIME", "b")]),
        ("c".into(), false)
    );
}

/// A yes is what the expression of LC_MESSAGES has, and always a y.
#[test]
fn an_answer_is_a_yes_by_the_locale() {
    let scratch = Scratch::new("answers");
    fs::create_dir_all(scratch.0.join("xx_YY/LC_MESSAGES")).unwrap();
    let is_yes = |expression: &[u8], answer: &str| {
        let data = compiled(0x2003_1110, &[expression, b"\0", b"\0", b"\0", b"UTF-8\0"]);
        scratch.file("LC_MESSAGES/SYS_LC_MESSAGES", &data);
        is_yes_in(&scratch.variables(&["LC_MESSAGES"]), answer.as_bytes())
    };
    let answers = ["y\n", "Yes", "1", "+", "д", "n", "0", "]", "\n", ""];
    let yes = |expression: &str| answers.map(|answer| is_yes(expression.as_bytes(), answer));
    let (t, f) = (true, false);
    assert_eq!(yes("^[+1yY]\0"), [t, t, t, t, f, f, f, f, f, f]);
    assert_eq!(yes("^[+1дДyY]\0"), [t, t, t, t, t, f, f, f, f, f]);
    assert_eq!(yes("yes|1\0"), [t, t, f, f, f, f, f, f, f, f]);
    assert!(!is_yes_in(&|_| None, b"1"));
}
