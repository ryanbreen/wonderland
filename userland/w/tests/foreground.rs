use std::fs;
use w::{activity, Job};

/// A process: its ID, group, terminal, CPU ticks, start, and user.
const PROCESSES: [(u32, u32, u32, u32, u32, u32); 5] = [
    (40, 40, 1026, 100, 12, 1000),
    (41, 41, 1026, 10, 13, 1000),
    (43, 41, 1026, 0, 14, 0),
    (44, 41, 1026, 0, 13, 1000),
    (42, 42, 1027, 200, 12, 1000),
];

#[test]
fn foreground_is_not_the_whole_terminal() {
    let root = std::env::temp_dir().join(format!("w-fixture-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let proc = bu_proc::Proc::new(&root);
    for (pid, group, tty, cpu, start, user) in PROCESSES {
        let dir = proc.process(pid);
        fs::create_dir_all(&dir).unwrap();
        let stat =
            format!("{pid} (job) S 1 {group} 40 {tty} 41 0 0 0 0 0 {cpu} 2 0 0 0 0 1 0 {start}");
        fs::write(dir.join("stat"), stat).unwrap();
        fs::write(dir.join("status"), format!("Uid:\t{user}\t0\t0\t0\n")).unwrap();
        fs::write(dir.join("cmdline"), format!("job\0{pid}\0")).unwrap();
    }
    let mut rows = proc.select(|_| true).unwrap();
    let job = |own, pid| Job {
        all: 118,
        own: Some(own),
        pids: (40, pid),
        what: format!("job {pid}").into(),
    };
    // The user's own process, then whoever's is the newest.
    let of = |rows: &[_], owner| activity(&proc, rows, b"tty2", owner, 40);
    assert_eq!(of(&rows, Some(1000)), Some(job(12, 41)));
    assert_eq!(of(&rows, None), Some(job(2, 43)));
    assert_eq!(of(&rows, Some(7)), Some(job(2, 43)));
    for s in &mut rows {
        let path = proc.process(s.pid).join("stat");
        let stat = fs::read_to_string(&path).unwrap();
        fs::write(&path, stat.replace(" 41 0 0", " -1 0 0")).unwrap();
        *s = proc.stat(s.pid).unwrap();
    }
    assert!(of(&rows, None).is_none());
    fs::remove_dir_all(root).unwrap();
}
