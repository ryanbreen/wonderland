//! Replay every suite in a tree and add up the results.
//!
//! Each suite gets a run of breplay of its own, because the Linux restrictions last
//! until a process ends.
use crate::{Operation, Result};
use bu_case::json::Json;
use bu_harness::scratch::remove_scratch;
use std::{
    env,
    fs::{self, DirBuilder},
    io,
    os::unix::fs::DirBuilderExt,
    path::Path,
    process::Command,
};

/// Whether something has this name. Any other error than its absence is the
/// caller's, because a suite left out of the totals would pass for one that ran.
fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(e) => Err(io::Error::new(e.kind(), format!("look for {}: {e}", path.display()))),
    }
}

/// The programs of the suites under `suites`, in order, with renice last. Its
/// `user` case raises the nice value of all the account's processes, this one
/// among them. The suites after it would inherit that, and snice's `change`
/// case would fail.
fn programs(suites: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(suites).op("list the suites")? {
        let entry = entry.op("list the suites")?;
        if exists(&entry.path().join("suite/manifest.json"))? {
            let name = entry.file_name().into_string();
            names.push(name.map_err(|name| format!("{name:?} is not a program's name"))?);
        }
    }
    names.sort_by(|a, b| (a == "renice", a).cmp(&(b == "renice", b)));
    if names.is_empty() {
        return Err(format!("no PROGRAM/suite/manifest.json in {}", suites.display()).into());
    }
    Ok(names)
}

fn count(record: &Json, field: &str) -> Option<usize> {
    let Json::Object(record) = record else {
        return None;
    };
    record.get(field)?.to_string().parse().ok()
}

/// Each case with this status, with its detail.
fn cases(record: &Json, wanted: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    if let Json::Object(record) = record {
        if let Some(Json::Array(cases)) = record.get("cases") {
            for case in cases {
                let Json::Object(case) = case else { continue };
                let text = |field| match case.get(field) {
                    Some(Json::String(text)) => text.as_str(),
                    _ => "",
                };
                if text("status") == wanted {
                    found.push((text("id").into(), text("detail").into()));
                }
            }
        }
    }
    found
}

/// Print a program's results, the totals, and then everything that went wrong.
/// The answer is true when some suite ran and no case failed.
pub fn replay(machine: bool, binaries: &Path, suites: &Path, root: &Path) -> Result<bool> {
    let names = programs(suites)?;
    let mut not_built = Vec::new();
    for name in &names {
        if !exists(&binaries.join(name))? {
            not_built.push(name.as_str());
        }
    }
    let runner = env::current_exe().op("find breplay")?;
    DirBuilder::new()
        .mode(if machine { 0o755 } else { 0o700 })
        .create(root)
        .op("create work root")?;
    let mut totals = [0; 3];
    let (mut ran, mut troubles) = (0, Vec::new());
    let mut reasons = std::collections::BTreeMap::<String, usize>::new();
    for name in &names {
        if not_built.contains(&name.as_str()) {
            continue;
        }
        let output = Command::new(&runner)
            .args(machine.then_some("--root"))
            .arg("--installed")
            .arg(binaries.join(name))
            .arg(suites.join(name).join("suite"))
            // Some commands take a folder of their own name on the way to a file for that of the
            // system, as man does.
            .arg(root.join(format!("{name}-suite")))
            .output()
            .op("run breplay")?;
        let record = std::str::from_utf8(&output.stdout)
            .ok()
            .and_then(|text| Json::parse(text).ok());
        let counts = record.as_ref().and_then(|record| {
            let counts = ["passed", "failed", "unsupported"].map(|field| count(record, field));
            Some([counts[0]?, counts[1]?, counts[2]?])
        });
        let (Some(record), Some(counts)) = (record, counts) else {
            println!("{name}: did not run");
            let said = String::from_utf8_lossy(&output.stderr);
            troubles.push(format!("{name}: did not run ({})\n{said}", output.status));
            continue;
        };
        // With --root, a suite without a case for root adds nothing.
        if machine && counts == [0; 3] {
            continue;
        }
        ran += 1;
        println!("{name}: {}", line(counts));
        for (total, n) in totals.iter_mut().zip(counts) {
            *total += n;
        }
        for (id, detail) in cases(&record, "fail") {
            troubles.push(format!("{name} {id}:\n{detail}"));
        }
        for (_, reason) in cases(&record, "unsupported") {
            *reasons.entry(reason).or_default() += 1;
        }
    }
    println!("\n{ran} of {} suites ran: {}", names.len(), line(totals));
    for (reason, n) in reasons {
        println!("  {n} unsupported: {reason}");
    }
    if !not_built.is_empty() {
        println!("No program for {}", not_built.join(", "));
    }
    for trouble in &troubles {
        println!("\n{}", trouble.trim_end());
    }
    // A run that was killed leaves its files here.
    remove_scratch(root).op("remove work root")?;
    Ok(ran > 0 && troubles.is_empty())
}

fn line([passed, failed, unsupported]: [usize; 3]) -> String {
    format!("{passed} passed, {failed} failed, {unsupported} unsupported")
}
