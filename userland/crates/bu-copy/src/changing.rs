//! A source that another program changes ahead of each call of a copy.
use super::{transfer, Ways, BUFFER};
use std::{cell::RefCell, fs, fs::File, os::unix::fs::FileExt, rc::Rc, time::Duration};

type Step = Box<dyn FnMut()>;
thread_local!(static STEP: RefCell<Option<Step>> = const { RefCell::new(None) });

pub(crate) fn step() {
    STEP.with(|step| {
        if let Some(step) = &mut *step.borrow_mut() {
            step()
        }
    })
}

const BLOCK: u64 = 4096;
const PIECE: u64 = BUFFER as u64;
const SIZE: u64 = 4 * PIECE + 3 * BLOCK + 5;

/// Data at the start, zeros up to the third piece, data again, and a hole at the end.
fn fill(file: &File) {
    file.set_len(0).unwrap();
    file.write_all_at(&[b'a'; 5000], 0).unwrap();
    file.write_all_at(&[b'a'; 9000], 2 * PIECE + BLOCK).unwrap();
    file.set_len(SIZE).unwrap();
}

fn change(file: &File, kind: usize) {
    match kind {
        0 => file.set_len(0).unwrap(),
        7 => file.set_len(2 * BLOCK).unwrap(),
        1 => file.set_len(PIECE + 7).unwrap(),
        2 => file.set_len(3 * PIECE).unwrap(),
        3 => file.set_len(6 * PIECE + 1).unwrap(),
        4 => file.write_all_at(&[b'b'; 7 * BUFFER], 0).unwrap(),
        5 => file.write_all_at(&[b'c'; 100], 3 * PIECE + 9).unwrap(),
        _ => punch(file, 2 * PIECE, 4 * BLOCK),
    }
}

#[cfg(target_os = "linux")]
fn punch(file: &File, at: u64, size: u64) {
    // A file system without holes keeps the data, and the copy has to keep them too.
    let _ = bu_sys::fallocate(file, 3, at, size);
}
#[cfg(not(target_os = "linux"))]
fn punch(file: &File, at: u64, size: u64) {
    file.write_all_at(&vec![0; size as usize], at).unwrap();
}

/// Each byte of a copy was at its place in some state of the source, and the copy ends where a state ended,
/// with the last data that were read, or ahead of the end of the last state.
#[test]
fn a_copy_has_only_what_its_source_had() {
    let dir = std::env::temp_dir().join(format!("bu-copy-changing-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let source = Rc::new(File::create_new(dir.join("source")).unwrap());
    let mut buffer = vec![0; BUFFER];
    let changes = (0..8).map(|first| (first, None));
    // A file that shrinks and grows again between two calls.
    let twice = (0..3).flat_map(|first| (3..6).map(move |second| (first, Some(second))));
    for (first, second) in changes.chain(twice) {
        for at in 0.. {
            fill(&source);
            let states = Rc::new(RefCell::new(vec![fs::read(dir.join("source")).unwrap()]));
            let (file, seen, path) = (source.clone(), states.clone(), dir.join("source"));
            let mut count = 0;
            STEP.set(Some(Box::new(move || {
                let kind = match count {
                    n if n == at => Some(first),
                    n if n == at + 1 => second,
                    _ => None,
                };
                count += 1;
                if let Some(kind) = kind {
                    // Other programs take longer than the clock of a file system needs for a step.
                    std::thread::sleep(Duration::from_millis(11));
                    change(&file, kind);
                    seen.borrow_mut().push(fs::read(&path).unwrap());
                }
            })));
            let (input, output) = (
                File::open(dir.join("source")),
                File::create(dir.join("copy")),
            );
            let ways = Ways {
                holes: true,
                size: Some(SIZE),
                kernel: true,
            };
            let done = transfer(&input.unwrap(), &output.unwrap(), ways, &mut buffer, || {
                Ok(())
            });
            STEP.set(None);
            assert!(done.is_ok());
            let (copy, states) = (fs::read(dir.join("copy")).unwrap(), states.borrow());
            let what = format!("changes {first} and {second:?} ahead of call {at}");
            let wrong =
                (0..copy.len()).find(|&i| !states.iter().any(|s| s.get(i) == Some(&copy[i])));
            assert_eq!(wrong, None, "{what}");
            let ends = states.iter().any(|state| state.len() == copy.len());
            let last = &copy[copy.len() - copy.len().min(BLOCK as usize)..];
            assert!(
                ends || last.iter().any(|&byte| byte != 0)
                    || copy.len() < states[states.len() - 1].len(),
                "{what}: {}",
                copy.len()
            );
            if states.len() == 1 {
                break;
            }
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}
