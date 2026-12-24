//! What locale(1) shows of each category: the keywords, the elements of the
//! compiled file that hold their values, and the values in the C locale.

/// How a value is stored, and how it is written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Text,
    /// So many strings, in one pair of quotes.
    Texts(usize),
    /// Strings up to an empty one, each in quotes.
    Names,
    /// Eras, as many as the element after `era` says.
    Eras,
    /// The alternative digits, which may be missing.
    Digits,
    Byte,
    Word,
    Words(usize),
    Grouping,
    /// The standards that the categories follow.
    Category,
}
use Kind::*;

pub struct Item {
    pub name: &'static str,
    pub element: usize,
    pub kind: Kind,
    /// The value in the C locale, where `@` stands for its character set.
    pub default: &'static str,
}

const fn item(name: &'static str, element: usize, kind: Kind, default: &'static str) -> Item {
    Item {
        name,
        element,
        kind,
        default,
    }
}

const ABMON: &str = "Jan;Feb;Mar;Apr;May;Jun;Jul;Aug;Sep;Oct;Nov;Dec";
const MON: &str =
    "January;February;March;April;May;June;July;August;September;October;November;December";

/// The number of the element with the number of eras.
pub const ERAS: usize = 50;

pub fn items(category: &str) -> &'static [Item] {
    match category {
        "LC_CTYPE" => {
            const {
                &[
                    item(
                        "ctype-class-names",
                        10,
                        Names,
                        "upper;lower;alpha;digit;xdigit;space;print;graph;blank;cntrl;punct;alnum",
                    ),
                    item("ctype-map-names", 11, Names, "toupper;tolower"),
                    item("ctype-width", 12, Byte, "7"),
                    item("ctype-mb-cur-max", 13, Word, "1"),
                    item("charmap", 14, Text, "@"),
                    item("ctype-class-offset", 17, Word, "72"),
                    item("ctype-map-offset", 18, Word, "84"),
                    item("ctype-indigits_mb-len", 19, Word, "1"),
                    item("ctype-indigits0_mb", 20, Text, "0"),
                    item("ctype-indigits1_mb", 21, Text, "1"),
                    item("ctype-indigits2_mb", 22, Text, "2"),
                    item("ctype-indigits3_mb", 23, Text, "3"),
                    item("ctype-indigits4_mb", 24, Text, "4"),
                    item("ctype-indigits5_mb", 25, Text, "5"),
                    item("ctype-indigits6_mb", 26, Text, "6"),
                    item("ctype-indigits7_mb", 27, Text, "7"),
                    item("ctype-indigits8_mb", 28, Text, "8"),
                    item("ctype-indigits9_mb", 29, Text, "9"),
                    item("ctype-indigits_wc-len", 30, Word, "1"),
                    item("ctype-outdigit0_mb", 41, Text, "0"),
                    item("ctype-outdigit1_mb", 42, Text, "1"),
                    item("ctype-outdigit2_mb", 43, Text, "2"),
                    item("ctype-outdigit3_mb", 44, Text, "3"),
                    item("ctype-outdigit4_mb", 45, Text, "4"),
                    item("ctype-outdigit5_mb", 46, Text, "5"),
                    item("ctype-outdigit6_mb", 47, Text, "6"),
                    item("ctype-outdigit7_mb", 48, Text, "7"),
                    item("ctype-outdigit8_mb", 49, Text, "8"),
                    item("ctype-outdigit9_mb", 50, Text, "9"),
                    item("ctype-outdigit0_wc", 51, Word, "48"),
                    item("ctype-outdigit1_wc", 52, Word, "49"),
                    item("ctype-outdigit2_wc", 53, Word, "50"),
                    item("ctype-outdigit3_wc", 54, Word, "51"),
                    item("ctype-outdigit4_wc", 55, Word, "52"),
                    item("ctype-outdigit5_wc", 56, Word, "53"),
                    item("ctype-outdigit6_wc", 57, Word, "54"),
                    item("ctype-outdigit7_wc", 58, Word, "55"),
                    item("ctype-outdigit8_wc", 59, Word, "56"),
                    item("ctype-outdigit9_wc", 60, Word, "57"),
                    item("ctype-translit-tab-size", 61, Word, "1659"),
                    item("ctype-translit-default-missing-len", 66, Word, "1"),
                    item("ctype-translit-ignore-len", 68, Word, "0"),
                    item("ctype-translit-ignore", 69, Text, ""),
                    item("map-to-nonascii", 70, Word, "0"),
                    item("nonascii-case", 71, Word, "0"),
                ]
            }
        }
        "LC_NUMERIC" => {
            const {
                &[
                    item("decimal_point", 0, Text, "."),
                    item("thousands_sep", 1, Text, ""),
                    item("grouping", 2, Grouping, "-1"),
                    item("numeric-decimal-point-wc", 3, Word, "46"),
                    item("numeric-thousands-sep-wc", 4, Word, "0"),
                    item("numeric-codeset", 5, Text, "@"),
                ]
            }
        }
        "LC_TIME" => {
            const {
                &[
                    item("abday", 0, Texts(7), "Sun;Mon;Tue;Wed;Thu;Fri;Sat"),
                    item(
                        "day",
                        7,
                        Texts(7),
                        "Sunday;Monday;Tuesday;Wednesday;Thursday;Friday;Saturday",
                    ),
                    item("abmon", 14, Texts(12), ABMON),
                    item("mon", 26, Texts(12), MON),
                    item("am_pm", 38, Texts(2), "AM;PM"),
                    item("d_t_fmt", 40, Text, "%a %b %e %H:%M:%S %Y"),
                    item("d_fmt", 41, Text, "%m/%d/%y"),
                    item("t_fmt", 42, Text, "%H:%M:%S"),
                    item("t_fmt_ampm", 43, Text, "%I:%M:%S %p"),
                    item("era", 44, Eras, ""),
                    item("era_year", 45, Text, ""),
                    item("era_d_fmt", 46, Text, ""),
                    item("alt_digits", 47, Digits, ""),
                    item("era_d_t_fmt", 48, Text, ""),
                    item("era_t_fmt", 49, Text, ""),
                    item("time-era-num-entries", 50, Word, "0"),
                    item("time-era-entries", 51, Text, ""),
                    item("week-ndays", 101, Byte, "7"),
                    item("week-1stday", 102, Word, "19971130"),
                    item("week-1stweek", 103, Byte, "4"),
                    item("first_weekday", 104, Byte, "1"),
                    item("first_workday", 105, Byte, "2"),
                    item("cal_direction", 106, Byte, "1"),
                    item("timezone", 107, Text, ""),
                    item("date_fmt", 108, Text, "%a %b %e %H:%M:%S %Z %Y"),
                    item("time-codeset", 110, Text, "@"),
                    item("alt_mon", 111, Texts(12), MON),
                    item("ab_alt_mon", 135, Texts(12), ABMON),
                ]
            }
        }
        "LC_COLLATE" => {
            const {
                &[
                    item("collate-nrules", 0, Word, "0"),
                    item("collate-rulesets", 1, Text, ""),
                    item("collate-symb-hash-sizemb", 13, Word, "0"),
                    item("collate-codeset", 18, Text, "@"),
                ]
            }
        }
        "LC_MONETARY" => {
            const {
                &[
                    item("int_curr_symbol", 0, Text, ""),
                    item("currency_symbol", 1, Text, ""),
                    item("mon_decimal_point", 2, Text, ""),
                    item("mon_thousands_sep", 3, Text, ""),
                    item("mon_grouping", 4, Grouping, "-1"),
                    item("positive_sign", 5, Text, ""),
                    item("negative_sign", 6, Text, ""),
                    item("int_frac_digits", 7, Byte, "-1"),
                    item("frac_digits", 8, Byte, "-1"),
                    item("p_cs_precedes", 9, Byte, "-1"),
                    item("p_sep_by_space", 10, Byte, "-1"),
                    item("n_cs_precedes", 11, Byte, "-1"),
                    item("n_sep_by_space", 12, Byte, "-1"),
                    item("p_sign_posn", 13, Byte, "-1"),
                    item("n_sign_posn", 14, Byte, "-1"),
                    item("crncystr", 15, Text, "-"),
                    item("int_p_cs_precedes", 16, Byte, "-1"),
                    item("int_p_sep_by_space", 17, Byte, "-1"),
                    item("int_n_cs_precedes", 18, Byte, "-1"),
                    item("int_n_sep_by_space", 19, Byte, "-1"),
                    item("int_p_sign_posn", 20, Byte, "-1"),
                    item("int_n_sign_posn", 21, Byte, "-1"),
                    item("duo_int_curr_symbol", 22, Text, ""),
                    item("duo_currency_symbol", 23, Text, ""),
                    item("duo_int_frac_digits", 24, Byte, "-1"),
                    item("duo_frac_digits", 25, Byte, "-1"),
                    item("duo_p_cs_precedes", 26, Byte, "-1"),
                    item("duo_p_sep_by_space", 27, Byte, "-1"),
                    item("duo_n_cs_precedes", 28, Byte, "-1"),
                    item("duo_n_sep_by_space", 29, Byte, "-1"),
                    item("duo_int_p_cs_precedes", 30, Byte, "-1"),
                    item("duo_int_p_sep_by_space", 31, Byte, "-1"),
                    item("duo_int_n_cs_precedes", 32, Byte, "-1"),
                    item("duo_int_n_sep_by_space", 33, Byte, "-1"),
                    item("duo_p_sign_posn", 34, Byte, "-1"),
                    item("duo_n_sign_posn", 35, Byte, "-1"),
                    item("duo_int_p_sign_posn", 36, Byte, "-1"),
                    item("duo_int_n_sign_posn", 37, Byte, "-1"),
                    item("uno_valid_from", 38, Word, "10101"),
                    item("uno_valid_to", 39, Word, "99991231"),
                    item("duo_valid_from", 40, Word, "10101"),
                    item("duo_valid_to", 41, Word, "99991231"),
                    item("conversion_rate", 42, Words(2), "1;1"),
                    item("monetary-decimal-point-wc", 43, Word, "0"),
                    item("monetary-thousands-sep-wc", 44, Word, "0"),
                    item("monetary-codeset", 45, Text, "@"),
                ]
            }
        }
        "LC_MESSAGES" => {
            const {
                &[
                    item("yesexpr", 0, Text, "^[yY]"),
                    item("noexpr", 1, Text, "^[nN]"),
                    item("yesstr", 2, Text, ""),
                    item("nostr", 3, Text, ""),
                    item("messages-codeset", 4, Text, "@"),
                ]
            }
        }
        "LC_PAPER" => {
            const {
                &[
                    item("height", 0, Word, "297"),
                    item("width", 1, Word, "210"),
                    item("paper-codeset", 2, Text, "@"),
                ]
            }
        }
        "LC_NAME" => {
            const {
                &[
                    item("name_fmt", 0, Text, "%p%t%g%t%m%t%f"),
                    item("name_gen", 1, Text, ""),
                    item("name_mr", 2, Text, ""),
                    item("name_mrs", 3, Text, ""),
                    item("name_miss", 4, Text, ""),
                    item("name_ms", 5, Text, ""),
                    item("name-codeset", 6, Text, "@"),
                ]
            }
        }
        "LC_ADDRESS" => {
            const {
                &[
                    item(
                        "postal_fmt",
                        0,
                        Text,
                        "%a%N%f%N%d%N%b%N%s %h %e %r%N%C-%z %T%N%c%N",
                    ),
                    item("country_name", 1, Text, ""),
                    item("country_post", 2, Text, ""),
                    item("country_ab2", 3, Text, ""),
                    item("country_ab3", 4, Text, ""),
                    item("country_car", 5, Text, ""),
                    item("country_num", 6, Word, "0"),
                    item("country_isbn", 7, Text, ""),
                    item("lang_name", 8, Text, ""),
                    item("lang_ab", 9, Text, ""),
                    item("lang_term", 10, Text, ""),
                    item("lang_lib", 11, Text, ""),
                    item("address-codeset", 12, Text, "@"),
                ]
            }
        }
        "LC_TELEPHONE" => {
            const {
                &[
                    item("tel_int_fmt", 0, Text, "+%c %a %l"),
                    item("tel_dom_fmt", 1, Text, ""),
                    item("int_select", 2, Text, ""),
                    item("int_prefix", 3, Text, ""),
                    item("telephone-codeset", 4, Text, "@"),
                ]
            }
        }
        "LC_MEASUREMENT" => {
            const {
                &[
                    item("measurement", 0, Byte, "1"),
                    item("measurement-codeset", 1, Text, "@"),
                ]
            }
        }
        "LC_IDENTIFICATION" => {
            const {
                &[
                    item("title", 0, Text, "ISO/IEC 14652 i18n FDCC-set"),
                    item(
                        "source",
                        1,
                        Text,
                        "ISO/IEC JTC1/SC22/WG20 - internationalization",
                    ),
                    item(
                        "address",
                        2,
                        Text,
                        "C/o Keld Simonsen, Skt. Jorgens Alle 8, DK-1615 Kobenhavn V",
                    ),
                    item("contact", 3, Text, "Keld Simonsen"),
                    item("email", 4, Text, "keld@dkuug.dk"),
                    item("tel", 5, Text, "+45 3122-6543"),
                    item("fax", 6, Text, "+45 3325-6543"),
                    item("language", 7, Text, ""),
                    item("territory", 8, Text, "ISO"),
                    item("audience", 9, Text, ""),
                    item("application", 10, Text, ""),
                    item("abbreviation", 11, Text, ""),
                    item("revision", 12, Text, "1.0"),
                    item("date", 13, Text, "1997-12-20"),
                    item("category", 14, Category, "i18n:1999;@;;;;;;;;;;;"),
                    item("identification-codeset", 15, Text, "@"),
                ]
            }
        }
        _ => &[],
    }
}
