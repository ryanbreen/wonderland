//! Linux helpers are built from the same locked workspace as the guest.
use super::container::Cell;
use super::{Case, Oracle, Result, Suite};

#[test]
fn installed_capture_builds_the_suite_worktree() {
    let checkout = tempfile::tempdir().unwrap();
    let workspace = checkout.path().join("userland");
    let suite = workspace.join("gzip/suite");
    std::fs::create_dir_all(&suite).unwrap();
    std::fs::write(workspace.join("Cargo.toml"), "[workspace]").unwrap();
    assert_eq!(
        workspace_for(&suite).unwrap(),
        workspace.canonicalize().unwrap()
    );
}

fn workspace_for(suite: &Path) -> std::io::Result<PathBuf> {
    // A cargo-installed bcapture may outlive its original checkout.
    // For a temporary manifest copy, use the caller's working tree.
    let dir = suite.canonicalize()?;
    let cwd = std::env::current_dir()?;
    dir.ancestors()
        .chain(cwd.ancestors())
        .map(|root| root.join("userland"))
        .find(|path| path.join("Cargo.toml").is_file())
        .ok_or_else(|| std::io::Error::other("cannot locate userland workspace for capture"))
}
use std::{
    fs::File,
    path::{Path, PathBuf},
    process::Command,
};

pub struct Support {
    pub tree: Option<(PathBuf, PathBuf)>,
    pub encoder: Option<PathBuf>,
    decoder: Option<Oracle>,
    target: String,
}

fn build(
    workspace: &Path,
    target: &str,
    package: &str,
    kind: &str,
    binary: &str,
) -> Result<PathBuf> {
    let dest = workspace.join("target");
    let status = Command::new("cargo")
        .current_dir(workspace)
        .env(
            format!(
                "CARGO_TARGET_{}_LINKER",
                target.replace('-', "_").to_uppercase()
            ),
            "rust-lld",
        )
        .args([
            "build",
            "--locked",
            "--offline",
            "-j",
            "8",
            "--release",
            "--target",
            target,
            "--target-dir",
        ])
        .arg(&dest)
        .args(["-p", package, kind, binary])
        .status()?;
    if !status.success() {
        return Err(format!("cannot build {binary} for {target}").into());
    }
    let mut path = dest.join(target).join("release");
    if kind == "--example" {
        path.push("examples");
    }
    Ok(path.join(binary))
}

/// The musl target of the reference image's architecture.
fn target_of(oracle: &Oracle) -> Result<&'static str> {
    let arch = Command::new("docker")
        .args([
            "image",
            "inspect",
            "--format",
            "{{.Architecture}}",
            oracle.image(),
        ])
        .output()?;
    if !arch.status.success() {
        return Err("cannot identify image architecture".into());
    }
    match arch.stdout.trim_ascii() {
        b"arm64" => Ok("aarch64-unknown-linux-musl"),
        b"amd64" => Ok("x86_64-unknown-linux-musl"),
        _ => Err("unsupported image architecture".into()),
    }
}
/// A static program of the suite's workspace that runs in the image.
pub fn helper(
    dir: &Path,
    oracle: &Oracle,
    package: &str,
    kind: &str,
    name: &str,
) -> Result<PathBuf> {
    if !matches!(oracle, Oracle::Linux { .. }) {
        return Err("private networks require --linux".into());
    }
    build(
        &workspace_for(dir)?,
        target_of(oracle)?,
        package,
        kind,
        name,
    )
}

impl Support {
    pub fn new(
        dir: &Path,
        suite: &Suite,
        oracle: &Oracle,
        decoder: Option<&str>,
    ) -> Result<Option<Self>> {
        let tree = suite
            .cases
            .iter()
            .any(|c| c.source == "gnu" && !c.tree.is_empty());
        let cross = suite.cases.iter().any(|c| {
            c.cross_decode
                || archive_member(c, &suite.binary)
                || compressed_member(c, &suite.binary)
        });
        if cross && decoder.is_none() {
            return Err("cross_decode cases require --linux --cross-decode DECODER".into());
        }
        let decoder = decoder.filter(|_| cross);
        if !tree && !cross {
            return Ok(None);
        }
        let Oracle::Linux { container, .. } = oracle else {
            return Err("tree and cross-decode captures require --linux".into());
        };
        let target = target_of(oracle)?;
        let workspace = workspace_for(dir)?;
        let tree = if tree {
            Some((
                build(&workspace, target, "bu-case", "--example", "bcapture-tree")?,
                dir.join("manifest.json").canonicalize()?,
            ))
        } else {
            None
        };
        let (decoder, encoder) = if let Some(name) = decoder {
            let supported = match suite.binary.as_str() {
                "tar" | "cpio" => name == suite.binary,
                "zip" => name == "unzip",
                "zstd" | "zstdmt" => name == "zstd",
                _ => matches!(
                    name,
                    "gzip" | "bzip2" | "xz" | "lzma" | "lzop" | "base64" | "uudecode"
                ),
            };
            if !supported {
                return Err("unsupported reference decoder".into());
            }
            let decoder = Oracle::linux(name, container.clone())?;
            (
                Some(decoder),
                Some(build(
                    &workspace,
                    target,
                    &suite.program,
                    "--bin",
                    &suite.binary,
                )?),
            )
        } else {
            (None, None)
        };
        Ok(Some(Self {
            tree,
            decoder,
            encoder,
            target: target.into(),
        }))
    }

    pub fn verify(&self, dir: &Path, case: &Case, data: &[u8], name: &str) -> Result<String> {
        let decoder = self.decoder.as_ref().ok_or("missing decoder")?;
        let container = decoder.container().ok_or("missing decoder")?;
        // The decoder sees only the encoded archive, read-only: on standard input, or for unzip, which
        // seeks to the central directory, as a file.
        let decode = |flags: &[&str], keep: usize| -> Result<_> {
            let at = container.directory()?;
            let archive = at.path().join("archive.zip");
            std::fs::write(&archive, data)?;
            let mut cell = Cell::new(false);
            if name == "zip" {
                cell.mount(container, &archive, "/archive.zip", "ro")?;
            }
            cell.args(["/usr/bin/timeout", "-s", "KILL"])
                .arg(format!("{}s", case.timeout.as_secs_f64()))
                .arg(decoder.path())
                .args(flags.iter().copied());
            cell.run(container, at.path(), Some(File::open(archive)?), keep, case.timeout)
        };
        let flags: &[&str] = match decoder.name() {
            "tar" if compressed_member(case, name) => {
                // GNU tar §8.1.1 requires an explicit decoder on a pipe.
                let flag = case
                    .argv
                    .iter()
                    .filter_map(|s| s.to_str())
                    .find(|s| matches!(*s, "-z" | "-j" | "-J" | "--lzma"))
                    .ok_or("compressed-member needs an explicit compression flag")?;
                &[flag, "-xOf", "-", "member"]
            }
            "tar" => &["-xOf", "-", "member"],
            "cpio" => &["-i", "--to-stdout", "--quiet", "member"],
            "unzip" => &["-p", "/archive.zip"],
            "base64" => &["-d"],
            "uudecode" => &["-o", "-"],
            _ => &["-dc"],
        };
        if flags == ["-dc"] && !decode(&["-t"], 0)?.status.success() {
            return Err("reference integrity check failed".into());
        }
        let input = if archive_member(case, name) || compressed_member(case, name) {
            let root = tempfile::tempdir()?;
            let fixture = case.fixture.as_deref().ok_or("missing member fixture")?;
            let spec =
                std::fs::read_to_string(dir.join("fixtures").join(format!("{fixture}.json")))?;
            bu_case::Fixture::parse(&spec)?.materialize(root.path())?;
            let path = root.path().join("member");
            if !path.symlink_metadata()?.is_file() {
                return Err("expected regular file member".into());
            }
            std::fs::read(path)?
        } else {
            std::fs::read(dir.join("inputs").join(format!("{}.in", case.id)))?
        };
        let output = decode(flags, input.len() + 1)?;
        if !output.status.success() || output.stdout != input {
            return Err(format!(
                "reference decoder did not reproduce the input: {}",
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        Ok(format!(
            "Breenix {name} {}\tdecoded by {}",
            self.target,
            decoder.version()?
        ))
    }
}

pub fn archive_member(case: &Case, binary: &str) -> bool {
    matches!(binary, "tar" | "cpio") && case.fixture.as_deref() == Some("archive-member")
}

pub fn compressed_member(case: &Case, binary: &str) -> bool {
    matches!(binary, "tar" | "lzop") && case.fixture.as_deref() == Some("compressed-member")
}
