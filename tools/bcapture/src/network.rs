//! Cases that run in a private network. A fixture with a `network.sh` sets one
//! up for every case that uses the fixture; the cases only look at it. A
//! fixture with a `change.sh` has one case, which changes the network.
//!
//! The golden is the reference's output. The workspace's own command runs in
//! the same network, or for a change in a second one like it, and must agree:
//! in its output, and after a change in the state that ip(8) then shows.
//! What the kernel told it becomes the fixture's `kernel` file, so that the
//! case replays on every host. See bu-netcfg's README.
use super::container::docker_run;
use super::{cross, scratch_tree, tokens, Oracle, Result};
use bu_case::json::Json;
use bu_case::{Case, Fixture, Goldens, Suite, MAX_OUTPUT};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tempfile::tempdir;

/// A fixture's entries by path, with the fields of each.
type Entries = BTreeMap<String, BTreeMap<String, Json>>;

fn entries(path: &Path) -> Result<Entries> {
    let text = fs::read_to_string(path)?;
    Fixture::parse(&text)?;
    let Json::Object(mut root) = Json::parse(&text)? else {
        return Err("expected a fixture object".into());
    };
    let Some(Json::Array(list)) = root.remove("entries") else {
        return Err("expected fixture entries".into());
    };
    let mut out = Entries::new();
    for entry in list {
        if let Json::Object(fields) = entry {
            if let Some(Json::String(path)) = fields.get("path") {
                out.insert(path.clone(), fields);
            }
        }
    }
    Ok(out)
}
fn entry(path: &str, kind: &str, more: Option<(&str, String)>) -> BTreeMap<String, Json> {
    let mut fields = BTreeMap::from([("path".into(), path.into()), ("kind".into(), kind.into())]);
    fields.extend(more.map(|(key, value)| (key.to_owned(), Json::String(value))));
    fields
}
/// One entry on each line, so that a recapture shows what moved.
fn write(entries: &Entries) -> String {
    let rows: Vec<_> = entries
        .values()
        .map(|e| format!("    {}", Json::Object(e.clone())))
        .collect();
    format!("{{\n  \"entries\": [\n{}\n  ]\n}}\n", rows.join(",\n"))
}

/// The exchanges of a transcript: a request, then the lines of its answer.
fn exchanges(text: &str) -> Vec<(String, String)> {
    let mut list: Vec<(String, String)> = vec![];
    for line in text.lines() {
        match list.last_mut() {
            Some((_, answer)) if line.starts_with('<') => {
                answer.push_str(line);
                answer.push('\n')
            }
            _ => list.push((line.into(), String::new())),
        }
    }
    list
}
/// Join the transcripts of cases that looked at one network. A later answer to
/// the same question replaces an earlier one: only an age can differ.
fn join(texts: &[String]) -> String {
    let mut list: Vec<(String, String)> = vec![];
    for (request, answer) in texts.iter().flat_map(|t| exchanges(t)) {
        match list.iter_mut().find(|e| e.0 == request) {
            Some(e) => e.1 = answer,
            None => list.push((request, answer)),
        }
    }
    list.into_iter()
        .map(|(request, answer)| format!("{request}\n{answer}"))
        .collect()
}

fn terminated<'a>(words: impl Iterator<Item = &'a OsStr>) -> Vec<u8> {
    words
        .flat_map(|w| [w.as_encoded_bytes(), b"\0"].concat())
        .collect()
}
struct Bench<'a> {
    oracle: &'a Oracle,
    /// The workspace's command, which also writes down what the kernel says.
    recorder: PathBuf,
    suite: &'a Path,
}
impl Bench<'_> {
    fn run(
        &self,
        mode: &str,
        fixture: &str,
        listed: &Entries,
        cases: &[&Case],
    ) -> Result<tempfile::TempDir> {
        let dir = tempdir()?;
        // The bind mount's path must not pass through a symbolic link.
        let at = scratch_tree(dir.path())?;
        fs::create_dir(at.join("fixture"))?;
        fs::create_dir(at.join("tables"))?;
        let spec = fs::read_to_string(self.suite.join("fixtures").join(format!("{fixture}.json")))?;
        Fixture::parse(&spec)?.materialize(&at.join("fixture"))?;
        for (i, case) in cases.iter().enumerate() {
            let at = at.join(i.to_string());
            fs::create_dir(&at)?;
            fs::write(
                at.join("argv"),
                terminated(case.argv.iter().map(AsRef::as_ref)),
            )?;
            let mut env = vec![
                "PATH=/usr/bin:/bin".into(),
                "HOME=.".into(),
                "TZ=UTC".into(),
                "LC_ALL=C.UTF-8".into(),
            ];
            for (key, value) in &case.env {
                // The fixture stands in for the network only at replay.
                if key != "BU_NETCFG_ROOT" && key != "LOOPBACK_PEER" && key != "BTEST_TIME" {
                    env.push(
                        format!("{key}={}", value.to_str().ok_or("invalid environment")?).into(),
                    );
                }
            }
            fs::write(
                at.join("env"),
                terminated(env.iter().map(|e: &std::ffi::OsString| e.as_ref())),
            )?;
            let input = self
                .suite
                .join("inputs")
                .join(format!("{}.in", case.input_id()));
            if input.is_file() {
                fs::copy(input, at.join("stdin"))?;
            }
        }
        let driver = dir.path().join("network.pl");
        fs::write(&driver, include_bytes!("network.pl"))?;
        // A container of its own: the case changes its network, or looks at one that a script set up.
        let mut cmd = docker_run(16, false);
        cmd.args(["--tmpfs=/tmp", "--tmpfs=/work:size=64m"]);
        // Both capabilities reach only the container's own network, which
        // has no way out.
        cmd.args([
            "--cap-add=NET_ADMIN",
            "--cap-add=NET_RAW",
            "--hostname=localhost",
        ]);
        // Its loopback addresses are routed as any others are.
        cmd.args([
            "--sysctl=net.ipv4.conf.all.route_localnet=1",
            "--sysctl=net.ipv4.ip_forward=1",
        ]);
        let mut mounts = vec![
            (at.clone(), "/capture".to_owned(), ""),
            (self.recorder.clone(), "/ours".into(), ",readonly"),
            (driver.canonicalize()?, "/network.pl".into(), ",readonly"),
        ];
        // The databases that both commands read.
        for (path, fields) in listed.iter().filter(|(p, _)| p.starts_with("etc/")) {
            if matches!(fields.get("kind"), Some(Json::String(k)) if k == "file") {
                mounts.push((
                    at.join("fixture").join(path),
                    format!("/{path}"),
                    ",readonly",
                ))
            }
        }
        for (from, to, more) in mounts {
            cmd.arg("--mount")
                .arg(format!("type=bind,src={},dst={to}{more}", from.display()));
        }
        let limit = (30 + 2 * cases.len()).to_string();
        let output = cmd
            .args(["-w", "/work", self.oracle.image()])
            .args([
                "/usr/bin/timeout",
                "-s",
                "KILL",
                &limit,
                "/usr/bin/perl",
                "/network.pl",
            ])
            .args([
                mode,
                self.oracle.name(),
                self.oracle.path(),
                &cases.len().to_string(),
            ])
            .stdin(Stdio::null())
            .output()?;
        if !output.status.success() {
            let text = [output.stdout, output.stderr].concat();
            return Err(format!("private network: {}", String::from_utf8_lossy(&text)).into());
        }
        Ok(dir)
    }
}

fn read(path: PathBuf) -> Result<Vec<u8>> {
    let data = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if data.len() > MAX_OUTPUT {
        return Err("output exceeds 1 MiB".into());
    }
    Ok(data)
}
/// One run's results, with the fields that change from run to run replaced.
fn result(at: &Path, label: &str, oracle: &Oracle, id: &str) -> Result<Goldens> {
    let stream = |kind: &str| read(at.join(format!("{label}.{kind}")));
    let raw = stream("err")?;
    let status = String::from_utf8(stream("status")?)?;
    let out = tokens::replace(oracle.name(), id, stream("out")?)?;
    for text in [&out, &raw].map(|t| String::from_utf8_lossy(t)) {
        if text.contains("Operation not permitted") || text.contains("Read-only file system") {
            return Err(format!("{id}: possible sandbox restriction: {text}").into());
        }
        if text.lines().any(|l| l.starts_with("Usage: ")) {
            return Err(format!("{id}: usage text must be written manually").into());
        }
    }
    // Both commands exit 255 for a word or a number they refuse, after saying so.
    if !matches!(status.parse(), Ok(0..=123)) && (status != "255" || raw.is_empty() && out.is_empty()) {
        return Err(format!(
            "{id}: {label} ended with {status}: {}",
            String::from_utf8_lossy(&raw)
        )
        .into());
    }
    let err = bu_case::normalize_stderr(&raw, Path::new(oracle.path()));
    Ok(Goldens {
        out,
        err,
        status,
        tree: None,
    })
}
fn agree(id: &str, what: &str, want: &Goldens, got: &Goldens) -> Result<()> {
    let text = |g: &Goldens| {
        format!(
            "{}{}status {}\n",
            String::from_utf8_lossy(&g.out),
            String::from_utf8_lossy(&g.err),
            g.status
        )
    };
    let (want, got) = (text(want), text(got));
    if want == got {
        return Ok(());
    }
    // Only the lines that the other text lacks.
    let only = |a: &str, b: &str, mark: &str| -> String {
        let rest: Vec<_> = b.lines().collect();
        a.lines()
            .filter(|l| !rest.contains(l))
            .map(|l| format!("{mark}{l}\n"))
            .collect()
    };
    Err(format!(
        "{id}: {what}\n{}{}",
        only(&want, &got, "- "),
        only(&got, &want, "+ ")
    )
    .into())
}

/// The captures of a suite's private networks, and the fixtures to write back.
#[derive(Default)]
pub struct Captures {
    pub goldens: HashMap<String, Goldens>,
    pub fixtures: Vec<(PathBuf, String)>,
}
pub fn capture(dir: &Path, suite: &Suite, oracle: &Oracle) -> Result<Captures> {
    let mut groups: BTreeMap<&str, Vec<&Case>> = BTreeMap::new();
    for case in suite.cases.iter().filter(|c| c.source == "gnu") {
        if let Some(name) = &case.fixture {
            groups.entry(name).or_default().push(case)
        }
    }
    let mut done = Captures::default();
    let mut recorder = None;
    for (name, cases) in groups {
        let path = dir.join("fixtures").join(format!("{name}.json"));
        let mut listed = entries(&path)?;
        let change = listed.contains_key("change.sh");
        if !change && !listed.contains_key("network.sh") {
            continue;
        }
        let bench = Bench {
            oracle,
            suite: dir,
            recorder: match &recorder {
                Some(path) => PathBuf::clone(path),
                None => {
                    let example = format!("{}-record", suite.program);
                    let path = cross::helper(dir, oracle, &suite.program, "--example", &example)?;
                    recorder.insert(path.canonicalize()?).clone()
                }
            },
        };
        let mut kernel;
        if change {
            let [case] = cases[..] else {
                return Err(format!("{name}: one case at a time changes a network").into());
            };
            let want = bench.run("reference", name, &listed, &cases)?;
            let got = bench.run("ours", name, &listed, &cases)?;
            let (want, got) = (want.path().join("work/0"), got.path().join("work/0"));
            let golden = result(&want, "reference", oracle, &case.id)?;
            agree(
                &case.id,
                "the output differs",
                &golden,
                &result(&got, "ours", oracle, &case.id)?,
            )?;
            let state = |at: &Path, label: &str| -> Result<Goldens> {
                Ok(Goldens {
                    out: read(at.join(label))?,
                    err: vec![],
                    status: "0".into(),
                    tree: None,
                })
            };
            let (left, ours) = (state(&want, "reference.state")?, state(&got, "ours.state")?);
            agree(&case.id, "the network differs afterwards", &left, &ours)?;
            done.goldens.insert(case.id.clone(), golden);
            // A command that refuses its arguments asks the kernel nothing.
            let record = got.join("kernel");
            kernel = if record.is_file() {
                String::from_utf8(read(record)?)?
            } else {
                String::new()
            };
        } else {
            let run = bench.run("look", name, &listed, &cases)?;
            let at = run.path().join("work");
            let mut texts = vec![];
            for (i, case) in cases.iter().enumerate() {
                let at = at.join(i.to_string());
                let golden = result(&at, "reference", oracle, &case.id)?;
                agree(
                    &case.id,
                    "the reference is not steady",
                    &golden,
                    &result(&at, "again", oracle, &case.id)?,
                )?;
                agree(
                    &case.id,
                    "the output differs",
                    &golden,
                    &result(&at, "ours", oracle, &case.id)?,
                )?;
                done.goldens.insert(case.id.clone(), golden);
                if at.join("kernel").is_file() {
                    texts.push(fs::read_to_string(at.join("kernel"))?)
                }
            }
            kernel = join(&texts);
            tables(&at, &mut listed)?;
        }
        // A fixture that lists this table stands for a kernel without
        // netlink(7), as Breenix is.
        if listed.contains_key("proc/net/tcp") {
            kernel.clear()
        }
        if !kernel.is_empty() {
            listed.insert(
                "kernel".into(),
                entry("kernel", "file", Some(("text", kernel))),
            );
        }
        let text = write(&listed);
        Fixture::parse(&text)?;
        done.fixtures.push((path, text))
    }
    Ok(done)
}
/// Fill the proc(5) files: the tables that the fixture lists and, where it has
/// some, the processes with sockets open.
fn tables(at: &Path, listed: &mut Entries) -> Result<()> {
    let numbered = |path: &str| {
        path.strip_prefix("proc/")
            .is_some_and(|p| p.starts_with(|c: char| c.is_ascii_digit()))
    };
    let processes = listed.keys().any(|p| numbered(p));
    // A command that shows the command line reads another file too.
    let lines = listed.keys().any(|p| numbered(p) && p.ends_with("/cmdline"));
    listed.retain(|path, _| !numbered(path));
    for (path, fields) in listed.iter_mut() {
        let file = matches!(&fields["kind"], Json::String(kind) if kind == "file");
        let Some(name) = path.strip_prefix("proc/net/").filter(|_| file) else {
            continue;
        };
        // A table in a folder, such as sctp/assocs, has a dash there.
        let name = name.replace('/', "-");
        fields.insert(
            "text".into(),
            Json::String(String::from_utf8(read(at.join("tables").join(name))?)?),
        );
    }
    if !processes {
        return Ok(());
    }
    // A line for each: FD=INODE..., its command line in hexadecimal, and its
    // stat file, with a zero byte between them.
    for line in String::from_utf8(read(at.join("holders"))?)?.lines() {
        let fields: Vec<_> = line.splitn(3, '\0').collect();
        let [sockets, words, stat] = fields[..] else {
            return Err("invalid process record".into());
        };
        let root = format!("proc/{}", stat.split(' ').next().unwrap_or_default());
        let mut add = |path: String, kind: &str, more| {
            let fields = entry(&path, kind, more);
            listed.insert(path, fields);
        };
        add(root.clone(), "directory", None);
        add(format!("{root}/fd"), "directory", None);
        add(
            format!("{root}/stat"),
            "file",
            Some(("text", format!("{stat}\n"))),
        );
        if lines {
            let file = format!("{root}/cmdline");
            add(file, "file", Some(("hex", words.into())))
        }
        for socket in sockets.split(' ') {
            let (fd, inode) = socket.split_once('=').ok_or("invalid process record")?;
            add(
                format!("{root}/fd/{fd}"),
                "symlink",
                Some(("target", format!("socket:[{inode}]"))),
            )
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcripts_join_by_question() {
        let a = "> 0 aa\n< 01\n< 02\n> 0 bb\n< 03\n= 1 /\n".to_owned();
        let b = "> 0 bb\n< 04\n> 4 aa\n< 05\n= 1 /\n".to_owned();
        assert_eq!(
            join(&[a, b]),
            "> 0 aa\n< 01\n< 02\n> 0 bb\n< 04\n= 1 /\n> 4 aa\n< 05\n"
        );
    }

    #[test]
    fn the_processes_of_a_capture_replace_the_old_ones() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("tables")).unwrap();
        fs::write(dir.path().join("tables/raw"), "new\n").unwrap();
        fs::write(dir.path().join("tables/sctp-eps"), "ends\n").unwrap();
        fs::write(dir.path().join("holders"), "3=77 5=78\07065\08 (perl) S 1\n").unwrap();
        let mut listed = Entries::new();
        for (path, kind) in [
            ("proc", "directory"),
            ("proc/net", "directory"),
            ("proc/net/raw", "file"),
            ("proc/net/sctp", "directory"),
            ("proc/net/sctp/eps", "file"),
            ("proc/4", "directory"),
        ] {
            listed.insert(path.into(), entry(path, kind, None));
        }
        tables(dir.path(), &mut listed).unwrap();
        let text = write(&listed);
        Fixture::parse(&text).unwrap();
        assert!(!listed.contains_key("proc/4") && text.contains("\"target\":\"socket:[78]\""));
        assert!(text.contains("\"text\":\"new\\n\"") && text.contains("8 (perl) S 1\\n"));
        assert!(text.contains("\"text\":\"ends\\n\""));
        assert!(!listed.contains_key("proc/8/cmdline"));
        // The fixture that lists a command line gets the new ones.
        listed.insert("proc/4/cmdline".into(), entry("proc/4/cmdline", "file", None));
        tables(dir.path(), &mut listed).unwrap();
        assert!(write(&listed).contains("\"hex\":\"7065\""));
    }
}
