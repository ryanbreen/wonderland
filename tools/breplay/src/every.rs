//! Replay every suite in a tree and add up the results.
//!
//! Each suite gets a run of breplay of its own: the Linux restrictions last
//! until a process ends, and each suite has a time limit.
use crate::{Operation, Result};
use bu_case::json::Json;
use std::{
    env,
    ffi::OsStr,
    fs::{self, DirBuilder},
    os::unix::fs::DirBuilderExt,
    path::Path,
    process::Command,
};

/// The programs of the suites under `suites`, in order.
fn programs(suites: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(suites).op("list the suites")? {
        let entry = entry.op("list the suites")?;
        if entry.path().join("suite/manifest.json").is_file() {
            let name = entry.file_name().into_string();
            names.push(name.map_err(|name| format!("{name:?} is not a program's name"))?);
        }
    }
    names.sort();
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
pub fn replay(package: Option<&str>, binaries: &Path, suites: &Path, root: &Path) -> Result<bool> {
    let names = programs(suites)?;
    let runner = env::current_exe().op("find breplay")?;
    DirBuilder::new()
        .mode(0o700)
        .create(root)
        .op("create work root")?;
    let mut totals = [0; 3];
    let (mut ran, mut not_built, mut troubles) = (0, Vec::new(), Vec::new());
    let mut reasons = std::collections::BTreeMap::<String, usize>::new();
    for name in &names {
        let binary = binaries.join(name);
        if !binary.is_file() {
            not_built.push(name.as_str());
            continue;
        }
        let mut command = Command::new(&runner);
        if let Some(package) = package {
            command.args([OsStr::new("--package"), OsStr::new(package)]);
        }
        let output = command
            .arg(&binary)
            .arg(suites.join(name).join("suite"))
            .arg(root.join(name))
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
    fs::remove_dir(root).op("remove work root")?;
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
    Ok(ran > 0 && troubles.is_empty())
}

fn line([passed, failed, unsupported]: [usize; 3]) -> String {
    format!("{passed} passed, {failed} failed, {unsupported} unsupported")
}
