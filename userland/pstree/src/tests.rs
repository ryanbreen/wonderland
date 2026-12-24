use super::*;
use std::{fs, path::Path};

/// A made-up /proc, without ties, so that the order does not depend on a directory's.
struct Machine(std::path::PathBuf);
impl Machine {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("pstree-{name}-{}", std::process::id()));
        fs::create_dir_all(root.join("proc")).unwrap();
        fs::create_dir_all(root.join("etc")).unwrap();
        fs::write(root.join("proc/uptime"), "10000.00 5000.00\n").unwrap();
        fs::write(
            root.join("etc/passwd"),
            "root:x:0:0::/:/\ngames:x:5:60::/:/\nbin:x:2:2::/:/\nalice:x:1000:1000::/:/\n",
        )
        .unwrap();
        Self(root)
    }
    fn stat(dir: &Path, id: u32, parent: u32, name: &str, start: u32) {
        fs::create_dir_all(dir).unwrap();
        let line = format!(
            "{id} ({name}) S {parent} {id} {id} 0 -1 0 0 0 0 0 1 0 0 0 20 0 1 0 {start} 10240 2"
        );
        fs::write(dir.join("stat"), line).unwrap();
    }
    fn process(&self, id: u32, parent: u32, uid: u32, name: &str, start: u32, args: &str) {
        let dir = self.0.join(format!("proc/{id}"));
        Self::stat(&dir, id, parent, name, start);
        Self::stat(&dir.join(format!("task/{id}")), id, parent, name, start);
        // The first number is the real ID, and the second is the one in effect.
        fs::write(
            dir.join("status"),
            format!("Uid:\t77\t{uid}\t{uid}\t{uid}\n"),
        )
        .unwrap();
        fs::write(dir.join("cmdline"), args).unwrap();
        for name in NAMESPACES {
            self.namespace(id, name, 1);
        }
    }
    fn thread(&self, pid: u32, tid: u32, name: &str) {
        let task = self.0.join(format!("proc/{pid}/task/{tid}"));
        Self::stat(&task, tid, 1, name, 999_999);
    }
    fn namespace(&self, id: u32, kind: &str, inode: u32) {
        let dir = self.0.join(format!("proc/{id}/ns"));
        fs::create_dir_all(&dir).unwrap();
        let _ = fs::remove_file(dir.join(kind));
        std::os::unix::fs::symlink(format!("{kind}:[{inode}]"), dir.join(kind)).unwrap();
    }
    fn try_run(&self, width: usize, args: &str) -> Result<String, String> {
        let words: Vec<_> = args.split_whitespace().map(OsString::from).collect();
        let opt = Options {
            width: Some(width),
            ..Options::default()
        };
        let mut out = Vec::new();
        match execute(&Proc::new(&self.0), 1, &words, opt, &mut out) {
            Ok(()) => Ok(String::from_utf8(out).unwrap()),
            Err(Stop::Message(text)) => Err(text.into_string().unwrap()),
            Err(Stop::Io(error)) => panic!("{error}"),
        }
    }
    fn run(&self, args: &str) -> String {
        self.try_run(132, args).unwrap()
    }
}
impl Drop for Machine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn machine(name: &str) -> Machine {
    let m = Machine::new(name);
    m.process(1, 0, 0, "init", 1, "/sbin/init\0--opt\0");
    m.process(100, 1, 0, "daemon", 100_000, "daemon\0-f\0/etc/a b\0");
    for (tid, name) in [(101, "daemon"), (102, "worker-b"), (103, "worker-a")] {
        m.thread(100, tid, name);
    }
    m.process(200, 1, 1000, "bash", 999_000, "");
    m.process(201, 200, 1000, "sleep", 999_100, "sleep\x00100\0");
    m.process(202, 200, 1000, "sleep", 999_200, "sleep\x00200\0");
    m.process(210, 200, 0, "sudo", 900_000, "sudo\0-s\0");
    m.process(211, 210, 5, "we ird)\\", 900_000, "x\0\t\u{e9}\\\0");
    m.process(600, 599, 0, "orphan", 100_000, "orphan\0");
    for id in [201, 210] {
        m.namespace(id, "net", 2);
        m.namespace(id, "uts", 2);
    }
    m
}

/// What pstree 23.7 (Debian 13) prints with the same files mounted over /proc.
#[test]
fn trees_match_the_reference() {
    let m = machine("trees");
    for (args, expected) in [
        (
            "",
            "init-+-?---orphan
     |-bash-+-2*[sleep]
     |      `-sudo---we ird)\\\\
     `-daemon---3*[{daemon}]
",
        ),
        (
            "-t",
            "init-+-?---orphan
     |-bash-+-2*[sleep]
     |      `-sudo---we ird)\\\\
     `-daemon-+-{daemon}
              |-{worker-a}
              `-{worker-b}
",
        ),
        (
            "-T -G 1",
            "init\x1b(0\x0fqwq\x1b(B?\x1b(0\x0fqqq\x1b(Borphan
     \x1b(0\x0ftq\x1b(Bbash\x1b(0\x0fqwq\x1b(B2*[sleep]
     \x1b(0\x0fx\x1b(B      \x1b(0\x0fmq\x1b(Bsudo\x1b(0\x0fqqq\x1b(Bwe ird)\\\\
     \x1b(0\x0fmq\x1b(Bdaemon
",
        ),
        (
            "-ap",
            "init,1 --opt
  |-?,599
  |  `-orphan,600
  |-(bash,200)
  |   |-sleep,201 100
  |   |-sleep,202 200
  |   `-sudo,210 -s
  |       `-we ird)\\\\,211 \\011\\303\\251\\\\
  `-daemon,100 -f /etc/a b
      |-{daemon},101
      |-{daemon},102
      `-{daemon},103
",
        ),
        (
            "-Spu",
            "init(1)-+-?(599)---orphan(600)
        |-bash(200,alice)-+-sleep(201,net,uts)
        |                 |-sleep(202)
        |                 `-sudo(210,root,net,uts)---we ird)\\\\(211,games,net,uts)
        `-daemon(100)-+-{daemon}(101)
                      |-{daemon}(102)
                      `-{daemon}(103)
",
        ),
        (
            "-Z -T",
            "init(`')
 |-?(`')
 | `-orphan(`')
 |-bash(`')
 |  |-sleep(`')
 |  |-sleep(`')
 |  `-sudo(`')
 |     `-we ird)\\\\(`')
 `-daemon(`')
",
        ),
        ("-sp 201", "init(1)---bash(200)---sleep(201)\n"),
        ("-s 600", "init---?---orphan\n"),
        ("games", "we ird)\\\\\n"),
        (
            "-C age 200",
            "\x1b[32mbash\x1b[0m-+-2*[\x1b[32msleep\x1b[0m]
     `-\x1b[33msudo\x1b[0m---\x1b[33mwe ird)\\\\\x1b[0m
",
        ),
        ("-C age -T 100", "\x1b[31mdaemon\x1b[0m\n"),
        (
            "-N net -p",
            "[1]
init(1)-+-bash(200)---sleep(202)
        `-daemon(100)
orphan(600)
we ird)\\\\(211)
[0]
?(599)
{daemon}(101)
{daemon}(102)
{daemon}(103)
[2]
sleep(201)
sudo(210)
",
        ),
        ("99999999", ""),
    ] {
        assert_eq!(m.run(args), expected, "{args}");
    }
    for (args, expected) in [
        ("nosuch", "No such user name: nosuch"),
        ("bin", "No processes found."),
        ("-s 77777", "Process 77777 not found."),
        ("-N bogus", "pstree: unknown namespace type: 'bogus'"),
        ("-C bogus", "pstree: unknown color type: 'bogus'"),
        ("1 2", "pstree: expected one PID or user"),
    ] {
        assert_eq!(m.try_run(132, args), Err(expected.into()), "{args}");
    }
}

/// Equal branches with branches of their own close on each line, and the reference's lines
/// end in a + at the edge.
#[test]
fn narrow_and_nested_lines_match_the_reference() {
    let m = Machine::new("narrow");
    m.process(1, 0, 0, "top", 1, "top\0");
    for i in [2, 3] {
        m.process(i, 1, 0, "mid", 1, "mid\0");
        m.process(i * 10, i, 0, "low", 1, "low\0");
        m.process(i * 10 + 1, i, 0, "lox", 1, "lox\0");
    }
    let tree = "top---2*[mid-+-low]
             `-lox]
";
    assert_eq!(m.run(""), tree);
    assert_eq!(
        m.try_run(17, "").unwrap(),
        "top---2*[mid-+-l+\n             `-l+\n"
    );
    // The second branch is past the edge.
    assert_eq!(m.try_run(13, "").unwrap(), "top---2*[mid+\n");
    assert_eq!(m.try_run(13, "-l").unwrap(), tree);
    m.process(1, 0, 0, "argy", 1, "argy\0bbb\0cc\0d\0efg\x01\0h\0");
    fs::remove_dir_all(m.0.join("proc/2")).unwrap();
    fs::remove_dir_all(m.0.join("proc/3")).unwrap();
    for (width, line) in [
        (4, "arg+"),
        (9, "argy ..."),
        (12, "argy ..."),
        (13, "argy bbb ..."),
        (25, "argy bbb cc d ..."),
        (26, "argy bbb cc d efg\\001 ..."),
        (28, "argy bbb cc d efg\\001 h"),
    ] {
        let mut out = Vec::new();
        for arg in ["bbb", "cc", "d", "efg\x01", "h"] {
            draw::argument(&mut out, arg.as_bytes());
        }
        let cut = draw::fit(&[b"argy".as_slice(), &out].concat(), Some(width));
        assert_eq!(String::from_utf8(cut).unwrap(), line, "{width}");
    }
    // An argument that does not fit is cut. The reference drops the space and the +, as in
    // argybb.
    let cut = |width| draw::fit(b"argy\0bbb", Some(width));
    assert_eq!(cut(7), b"argy b+");
    assert_eq!(cut(5), b"argy+");
}

/// A cut inside a color or the VT100's line set puts the terminal back.
#[test]
fn cuts_leave_the_terminal_as_it_was() {
    let line = "a───\x1b[1mlongname\x1b[0m".as_bytes();
    assert_eq!(draw::fit(line, Some(7)), "a───\x1b[1mlo\x1b[0m+".as_bytes());
    assert_eq!(
        draw::fit(b"ab\x1b(0\x0fqwq\x1b(Bcd", Some(4)),
        b"ab\x1b(0\x0fq\x1b(B+"
    );
}

/// FreeBSD lists the kernel as process 0, which is its own parent.
#[test]
fn a_kernel_process_is_the_first_ancestor() {
    let m = machine("kernel");
    m.process(0, 0, 0, "kernel", 0, "");
    assert_eq!(m.run("-Tsp 100"), "kernel(0)---init(1)---daemon(100)\n");
    assert!(m.run("-T 0").starts_with("kernel---init-+-?---orphan\n"));
    assert!(m.run("-T").starts_with("init-+-"));
}

#[test]
fn help_lists_every_option() {
    assert_eq!(bu_opt::unlisted(SPECS, HELP), [""; 0]);
}
