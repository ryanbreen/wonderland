use super::{
    tests::{edit, press},
    *,
};

const TEXT: &str = "one\n  two\nthree\nfour\nfive\nsix\nseven\n";

fn typed(keys: &str) -> Visual {
    let mut vi = edit(TEXT.trim_end().as_bytes(), b"");
    vi.frame(24, 40);
    press(&mut vi, keys.as_bytes());
    vi
}
fn text(vi: &Visual) -> String {
    String::from_utf8(vi.editor.buffer.bytes()).unwrap()
}

/// Vim's reference manual, fold-behavior: an operator takes a closed fold as a whole. So it does
/// what it does for all of the lines where there are no folds, whichever way the motion goes,
/// once, and again with dot.
#[test]
fn an_operator_takes_a_closed_fold_once() {
    // Where the cursor is, the motion, and the first and the last line that go. After those, the
    // motions within lines, whose registers have another shape.
    let motions = [
        (3, "_", 2, 4),
        (3, "2_", 2, 5),
        (1, "j", 1, 4),
        (1, "2j", 1, 5),
        (3, "j", 2, 5),
        (3, "3j", 2, 7),
        (3, "k", 1, 4),
        (5, "k", 2, 5),
        (6, "2k", 2, 6),
        (6, "3k", 1, 6),
        (3, "G", 2, 7),
        (7, "3G", 2, 7),
        (4, "gg", 1, 4),
        (3, "+", 2, 5),
        (5, "-", 2, 5),
        (5, "Vk", 2, 5),
        (3, "V", 2, 4),
        (5, "b", 2, 4),
        (5, "B", 2, 4),
        (5, "?hree\r", 2, 4),
        (5, "?three\r", 2, 4),
        (5, "?wo\r", 2, 4),
        (3, "w", 2, 4),
        (3, "l", 2, 4),
        (4, "$", 2, 4),
        (3, "iw", 2, 4),
    ];
    let operators = ["d", "y", "c", "<", ">", "!", "=", "gq", "gw", "gu", "gU", "g~", "g?", "zf"];
    for operator in operators {
        let after = match operator {
            "c" => "X\x1b",
            "!" => "tr a-z A-Z\r",
            _ => "",
        };
        for (at, (start, motion, low, high)) in motions.into_iter().enumerate() {
            if operator == "g?" && motion.starts_with('?') {
                // That is the operator for the line itself.
                continue;
            }
            let from = format!("{start}G");
            let start = format!(":set sw=2 tw=30\r:2,4fold\r{from}");
            let done = match motion.strip_prefix('V') {
                Some(motion) => format!("V{motion}{operator}{after}"),
                None => format!("{operator}{motion}{after}"),
            };
            let mut vi = typed(&format!("{start}{done}"));
            let mut all = typed(&format!(
                ":set sw=2 tw=30\r{low}GV{high}G{operator}{after}"
            ));
            let name = format!("{operator}{motion} at {start:?}");
            assert_eq!(text(&vi), text(&all), "{name}");
            if operator == "zf" {
                assert_eq!(vi.editor.closed_fold(low), Some((low, high)), "{name}");
                continue;
            }
            if at < 17 && matches!(operator, "d" | "y" | "c") {
                let mut put = typed(&format!("{start}{done}"));
                for vi in [&mut put, &mut all] {
                    press(vi, b":%d _\r\"0P\"1P");
                }
                assert_eq!(text(&put), text(&all), "{name}");
            }
            if operator != "y" {
                press(&mut vi, b"u");
                assert_eq!(text(&vi), TEXT, "{name}");
            }
            if operator == "y" || motion.starts_with('V') {
                continue;
            }
            // The same with dot, where the fold is made again.
            let once = text(&typed(&format!("{start}{done}")));
            let again = format!("{start}{done}u:%foldopen!\rzE:2,4fold\r{from}.");
            assert_eq!(text(&typed(&again)), once, "{name}, again");
        }
    }
}
