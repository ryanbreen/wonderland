//! Inputs that end near the end of a block, which is where the last lines are easy to miscount.
//! GNU tail 9.7 prints the same for all of these uses.
use std::process::{Command, Stdio};

/// What `args` leave of a text.
fn expected(text: &[u8], args: &str) -> Vec<u8> {
    let (unit, count) = args.split_once(' ').unwrap();
    let start = count.starts_with('+');
    let count: usize = count.trim_start_matches('+').parse().unwrap();
    let units: Vec<&[u8]> = match unit {
        "-c" => text.chunks(1).collect(),
        _ => text.split_inclusive(|&b| b == b'\n').collect(),
    };
    let skip = match start {
        true => count.saturating_sub(1).min(units.len()),
        false => units.len().saturating_sub(count),
    };
    units[skip..].concat()
}

#[test]
fn an_input_can_end_near_the_end_of_a_block() {
    let path = std::env::temp_dir().join(format!("tail-blocks-{}", std::process::id()));
    for block in [4096, bu_io::PIECE] {
        for size in [block - 1, block, block + 1, 2 * block] {
            for end in ["\nbc", "\nbc\n"] {
                let mut text = b"a\n".repeat(size / 2);
                text.truncate(size - end.len());
                text.extend(end.bytes());
                std::fs::write(&path, &text).unwrap();
                for args in [
                    "-n 1",
                    "-n 2",
                    "-n +2",
                    "-n +40000",
                    "-c 1",
                    "-c 65536",
                    "-c +2",
                    "-c +65536",
                ] {
                    for how in [
                        "\"$0\" $1 \"$2\"",
                        "\"$0\" $1 < \"$2\"",
                        "cat \"$2\" | \"$0\" $1",
                    ] {
                        let out = Command::new("sh")
                            .args(["-c", how, env!("CARGO_BIN_EXE_tail"), args])
                            .arg(&path)
                            .stdin(Stdio::null())
                            .output()
                            .unwrap();
                        assert!(
                            out.status.success() && out.stdout == expected(&text, args),
                            "{how} {args}, {size} bytes that end in {end:?}"
                        );
                    }
                }
            }
        }
    }
    std::fs::remove_file(&path).unwrap();
}
