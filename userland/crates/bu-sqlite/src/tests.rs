//! The databases in tests/data were made with sqlite3 of Debian 13. Both have pages of 512
//! bytes, trees of two levels, and a record that goes on in pages of its own. hot.db was
//! copied while a transaction that changed each name was open, after some of its pages were
//! in the file. log.db was copied with such a transaction in its log, after two that were
//! complete.
use super::*;

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}
fn beside(journal: &[u8], log: &[u8]) -> Beside {
    Beside { journal: journal.into(), log: log.into() }
}
type Rows = Vec<Vec<Value>>;
fn things(base: &Database) -> io::Result<Rows> {
    let mut rows = Vec::new();
    let columns = ["ID", "a name", "n", "r", "b", "later", "absent"];
    assert!(base.rows("things", &columns, |row| {
        rows.push(row);
        Ok(())
    })?);
    Ok(rows)
}
fn text(text: &str) -> Value {
    Value::Text(text.into())
}

/// The rows as they were before the open transaction.
fn check(rows: &Rows, from: usize) {
    use Value::{Blob, Integer, Null, Real};
    for (i, row) in rows.iter().enumerate().take(60).skip(from) {
        let i = i as i64 + 1;
        let n = (i - 30) * (1 << (i % 50));
        let quarter = if i % 4 == 0 { Integer(i / 4) } else { Real(i as f64 / 4.0) };
        let want = [Integer(i * 3), text(&format!("row {i}")), Integer(n), quarter, Blob(vec![0, 255]), Null, Null];
        assert_eq!(row[..], want);
    }
    assert_eq!(rows[60], [Integer(1000), text(&"z".repeat(1500)), Integer(0), Integer(1), Null, Null, Null]);
    assert_eq!(rows[61][..4], [Integer(1001), text("small"), Integer(1), Real(2.5)]);
}

#[test]
fn an_open_transaction_is_not_read() {
    let (hot, journal) = (data("hot.db"), data("hot.db-journal"));
    let rows = things(&Database::new(hot.clone(), &beside(&journal, b"")).unwrap()).unwrap();
    assert_eq!(rows.len(), 62);
    check(&rows, 0);
    // The file by itself has the changes, so the journal is what takes them out.
    let bare = Database::new(hot, &beside(b"", b"")).and_then(|base| things(&base));
    assert!(bare.is_err() || bare.is_ok_and(|bare| bare != rows));
}

/// A transaction that is taken back leaves no other trace than the pages that were read.
#[test]
fn a_page_that_was_taken_back_is_not_read() {
    let look = || Ok(Look { start: b"SQL".into(), beside: beside(b"", b""), written: None });
    let mut reads = [&b"SQL open"[..], b"SQL done"].into_iter();
    let (bytes, _) = settled(look, || Ok(reads.next().unwrap().into()), |bytes| same(&b"SQL done"[..], bytes)).unwrap();
    assert_eq!(bytes, b"SQL done");
    // Both reads see it, and the look between them its journal.
    let mut journals = [&b""[..], b"pages", b"", b"", b"", b""].into_iter();
    let look = || Ok(Look { start: b"SQL".into(), beside: beside(journals.next().unwrap(), b""), written: None });
    let mut reads = [&b"SQL open"[..], b"SQL done"].into_iter();
    let (bytes, _) = settled(look, || Ok(reads.next().unwrap().into()), |_| Ok(true)).unwrap();
    assert_eq!(bytes, b"SQL done");
}

#[test]
fn a_second_reading_is_compared_to_its_end() {
    let bytes = vec![7; (1 << 17) + 5];
    let mut other = bytes.clone();
    other[1 << 17] = 8;
    assert!(same(&bytes[..], &bytes).unwrap());
    for file in [&other[..], &bytes[1..], &[&bytes[..], b"x"].concat()] {
        assert!(!same(file, &bytes).unwrap());
    }
}

#[test]
fn a_log_counts_up_to_its_last_whole_transaction() {
    let (base, log) = (data("log.db"), data("log.db-wal"));
    let read = |log: &[u8]| things(&Database::new(base.clone(), &beside(b"", log)).unwrap()).unwrap();
    let rows = read(&log);
    assert_eq!((rows.len(), &rows[0][1]), (63, &text("logged")));
    assert_eq!((&rows[62][1], &rows[62][5]), (&text("new"), &text("late")));
    check(&rows, 1);
    // A byte that is wrong ends the log before its transaction.
    let mut torn = log.clone();
    torn[32 + 24 + 100] ^= 1;
    assert_eq!((read(&torn).len(), read(&log[..100]).len()), (62, 62));
}

#[test]
fn text_of_two_byte_units() {
    let base = Database::new(data("utf.db"), &beside(b"", b"")).unwrap();
    let mut found = Vec::new();
    let each = |row| {
        found.push(row);
        Ok(())
    };
    assert!(base.rows("t", &["b", "a"], each).unwrap());
    assert_eq!(found, [[text("h\u{e9}\u{1f600}"), Value::Integer(7)]]);
    assert!(!base.rows("absent", &[], |_| Ok(())).unwrap());
}

#[test]
fn no_byte_makes_it_fail_badly() {
    let (hot, journal) = (data("hot.db"), data("hot.db-journal"));
    let (base, log) = (data("log.db"), data("log.db-wal"));
    let try_all = |bytes: &[u8], open: &dyn Fn(&[u8]) -> io::Result<Database>| {
        let mut bytes = bytes.to_vec();
        for at in 0..bytes.len() {
            for wrong in [0, 0x7f, 0xff, bytes[at] ^ 1] {
                let right = std::mem::replace(&mut bytes[at], wrong);
                if let Ok(base) = open(&bytes) {
                    let _ = base.rows("Things", &["a name"], |_| Ok(()));
                }
                bytes[at] = right;
            }
        }
        for end in 0..bytes.len() {
            if let Ok(base) = open(&bytes[..end]) {
                let _ = base.rows("Things", &["a name"], |_| Ok(()));
            }
        }
    };
    try_all(&hot, &|bytes| Database::new(bytes.into(), &beside(b"", b"")));
    try_all(&journal[..3000], &|bytes| Database::new(hot.clone(), &beside(bytes, b"")));
    try_all(&log[..3000], &|bytes| Database::new(base.clone(), &beside(b"", bytes)));
}

#[test]
fn columns_of_a_statement() {
    let read = |sql| schema::columns(sql).map(|c| (c.names.into_iter().map(|c| c.0).collect::<Vec<_>>().join("|"), c.id));
    let sql = "CREATE TABLE \"t(\" ( /* a, */ [a b] TEXT DEFAULT (1, 2), `c``` INT, -- d,\n e, PRIMARY KEY (e))";
    assert_eq!(read(sql), Some(("a b|c`|e".into(), None)));
    assert_eq!(read("CREATE TABLE t(a, b INTEGER, PRIMARY KEY(b))"), Some(("a|b".into(), Some(1))));
    assert_eq!(read("CREATE TABLE t(a INTEGER PRIMARY KEY) WITHOUT ROWID"), None);
    assert_eq!(read("CREATE TABLE t(a, 'b"), None);
}
