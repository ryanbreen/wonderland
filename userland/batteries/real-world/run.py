#!/usr/bin/env python3
"""Run real-world scripts against the reference programs and against ours (see README.md).

    run.py build                 build our programs from this checkout, and the two images
    run.py list                  print each script's name
    run.py record SCRIPT...      one live run with the reference, recorded
    run.py check [SCRIPT...]     replay twice with the reference alone: a difference, or a wrong
                                 inventory, is the script's or a mask's to settle
    run.py compare [SCRIPT...]   replay: compare each result, time the programs, and write
                                 results.tsv. --pairs N times N pairs (10), and 0 times none
    run.py whole [SCRIPT...]     the fresh scripts on whole machines, shells included: Debian's
                                 programs, then ours alone, and with --breenix SSH_CONFIG:HOST a
                                 Breenix too. --pairs N times as above (5). The first result of
                                 each script and side goes to fresh-scripts/results.tsv and stays
    run.py readme                write the table of scripts in each README

A SCRIPT is a name `list` prints, such as curl/real-world/NAME, or a folder of them.
"""
import argparse
import base64
import contextlib
import datetime
import difflib
import fcntl
import hashlib
import io
import json
import os
import re
import select
import shlex
import shutil
import statistics
import struct
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
USERLAND = HERE.parents[1]
ROOT = USERLAND.parent
CACHE = Path.home() / "Library/Caches/breenix-wonderland/real-scripts"
FRESH = HERE.parent / "fresh-scripts"  # These ask nothing of the network, so they have no recordings.
FOLDERS = [USERLAND / "curl/real-world", USERLAND / "wget/real-world", HERE, HERE / "proof", FRESH]
TARGET = "aarch64-unknown-linux-musl" if os.uname().machine in ("arm64", "aarch64") else "x86_64-unknown-linux-musl"
NETWORK, PROXY, GUEST = "real-world", "198.18.77.2", "198.18.77.3"  # the range RFC 2544 sets aside for benchmarks
BAR = 1.20
SHORT = 20.0  # milliseconds: when both programs take less, a ratio is not a measurement
PASSES = 2  # live runs of one script, ever
BEGIN, END = "<!-- scripts: written by run.py readme -->", "<!-- scripts: end -->"
RESULTS = ["script", "exit", "output", "speed", "reference ms", "ours ms", "ratio", "spread", "cpu ratio", "note"]
WHOLE = ["script", "side", "wonderland", "exit", "first run", "ms", "debian ms", "ratio", "spread",
         "first command that differs", "shortest command", "fault"]  # the last three are written by hand
RECORDINGS = ["script", "passes", "recorded", "requests", "bytes", "sha256", "hosts"]


def table(path):
    """The rows of a tab-separated table whose first line that is not a comment names the columns."""
    if not path.exists():
        return []
    lines = [line for line in path.read_text(encoding="utf-8").splitlines() if line and not line.startswith("#")]
    head = lines[0].split("\t") if lines else []
    rows = [dict(zip(head, line.split("\t"), strict=True)) for line in lines[1:]]
    return rows


def write_table(path, columns, rows, comment=""):
    lines = ["\t".join(columns)] + ["\t".join(str(row[c]) for c in columns) for row in rows]
    path.write_text(comment + "\n".join(lines) + "\n", encoding="utf-8")


def scripts():
    """Every script, by its name: its row, with its folder and the program it is about."""
    found = {}
    for folder in FOLDERS:
        for row in table(folder / "scripts.tsv"):
            row["dir"] = folder / row["name"]
            row["program"] = folder.parent.name if folder.parent.parent == USERLAND else None
            row["commands"] = row["commands"].split()
            if row["program"] == "batteries":
                row["program"] = None
            found[row["dir"].relative_to(USERLAND).as_posix()] = row
    return found


def docker(*args, **kwargs):
    return subprocess.run(["docker", *args], check=True, stdout=subprocess.PIPE, **kwargs).stdout


def programs_commit():
    return subprocess.run(["git", "log", "-1", "--format=%H", "--", "userland", "libs",
                           ":!userland/batteries", ":!userland/*/real-world/*"],
                          check=True, cwd=ROOT, capture_output=True, text=True).stdout.strip()


def build():
    env = dict(os.environ, CARGO_TARGET_DIR=str(CACHE / "target"))
    env[f"CARGO_TARGET_{TARGET.upper().replace('-', '_')}_LINKER"] = "rust-lld"
    subprocess.run(["nice", "-n", "15", "cargo", "build", "-j", "4", "--release", "--locked", "-p", "bu", "--target",
                    TARGET, "--manifest-path", str(USERLAND / "Cargo.toml")], check=True, env=env, cwd=ROOT)
    context = CACHE / "image"
    context.mkdir(parents=True, exist_ok=True)
    subprocess.run(["rustc", "--edition", "2021", "-O", "--target", TARGET, "-C", "linker=rust-lld", "-o",
                    str(context / "timed"), str(HERE / "timed.rs")], check=True, cwd=ROOT)
    shutil.copy(CACHE / "target" / TARGET / "release/bu", context / "bu")
    for name in ("Dockerfile", "proxy.py", "guest.sh", "at.sh"):
        shutil.copy(HERE / name, context / name)
    commit = programs_commit()
    for target in ("proxy", "test"):
        subprocess.run(["docker", "build", "-q", "--target", target, "--label", f"wonderland={commit}", "-t",
                        f"real-world-{target}", str(context)], check=True)


class Proxy:
    """The proxy container for one script, recording or replaying."""

    def __init__(self, recording=None, post=False):
        self.name = f"real-world-proxy-{os.getpid()}"
        mode = [] if recording else ["-e", "RECORD=1", "-e", f"HIDDEN={os.environ['PUBLIC_ADDRESS']}"]
        mode += ["-e", "ALLOW_POST=1"] if post else []
        docker("create", "--name", self.name, "--network", NETWORK, "--ip", PROXY, "-e", f"ADDRESS={PROXY}", *mode,
               "--cpuset-cpus", "2,3", "--memory", "1g", "real-world-proxy")
        if recording:
            docker("cp", str(recording), f"{self.name}:/recording.flows", stderr=subprocess.DEVNULL)
        else:
            docker("network", "connect", "bridge", self.name)

    def __enter__(self):
        docker("start", self.name)
        return self

    def __exit__(self, *_):
        docker("rm", "-f", "-v", self.name)


def packed(row):
    """A tar of the work folder: the script at its path in its project, and what is in input/."""
    path, given = row["path"], row["dir"] / "input"
    files = {p.relative_to(given).as_posix(): p for p in given.rglob("*") if p.is_file()} if given.exists() else {}
    files[path] = row["dir"] / Path(path).name
    folders = {parent.as_posix() for name in files for parent in Path(name).parents} - {"."}
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w") as tar:
        for name in sorted({*folders, *files}):
            info = tarfile.TarInfo(name)
            info.uid = info.gid = 1000
            info.mtime = 1_700_000_000
            if name in folders:
                info.type, info.mode = tarfile.DIRTYPE, 0o755
                tar.addfile(info)
            else:
                data = files[name].read_bytes()
                info.size, info.mode = len(data), 0o755 if name == path else 0o644
                tar.addfile(info, io.BytesIO(data))
    return out.getvalue()


# The system calls, by their numbers for arm64 and x86-64, that Docker's filter admits because the container may
# administer: lookup_dcookie, umount2, mount, quotactl, unshare, syslog, perf_event_open, fanotify_init, setns, bpf,
# open_tree, fsconfig, mount_setattr, and quotactl_fd.
ADMINISTRATION = [(18, 212), (39, 166), (40, 165), (60, 179), (97, 272), (116, 103), (241, 298), (262, 300),
                  (268, 308), (280, 321), (428, 428), (431, 431), (442, 442), (443, 443)]


def call_filter():
    """A classic BPF program (seccomp(2)) that refuses them, and namespaces, as in a container without privileges."""
    load, equal, any_bit, give = 0x20, 0x15, 0x45, 0x06
    allow, error, kill = 0x7FFF0000, 0x00050000, 0x80000000
    code = []
    # seccomp_data has the call's number at 0, the architecture at 4, and the first argument at 16.
    for column, (architecture, clone) in enumerate([(0xC00000B7, 220), (0xC000003E, 56)]):
        rules = [(load, 0, 0, 0)]
        for call in ADMINISTRATION:
            rules += [(equal, 0, 1, call[column]), (give, 0, 0, error | 1)]
        # clone3(2) answers that it does not exist, so that the C library uses clone(2).
        rules += [(equal, 0, 1, 435), (give, 0, 0, error | 38), (equal, 0, 3, clone), (load, 0, 0, 16),
                  (any_bit, 0, 1, 0x7E020000), (give, 0, 0, error | 1), (give, 0, 0, allow)]
        code += [(load, 0, 0, 4), (equal, 0, len(rules), architecture), *rules]
    return b"".join(struct.pack("=HBBI", *line) for line in [*code, (give, 0, 0, kill)])


class Breenix:
    """A Breenix that a run may fill and empty, over ssh: a throwaway copy of a virtual machine, never one in use."""

    def __init__(self, place):
        config, host = place.rsplit(":", 1)
        self.ssh = ["ssh", "-F", config, "-o", "BatchMode=yes", host]

    def __enter__(self):
        lib = "/usr/local/lib/real-world"
        folders = f"{lib} /work /box /home/user"
        subprocess.run([*self.ssh, f"sudo -n mkdir -p {folders} && sudo -n chown 1000:1000 {folders} && "
                        "sudo -n find /tmp -mindepth 1 -delete"], check=True, stdin=subprocess.DEVNULL)
        for name in ("guest.sh", "at.sh"):
            subprocess.run([*self.ssh, f"cat > {lib}/{name} && chmod 755 {lib}/{name}"], check=True,
                           input=(HERE / name).read_bytes())
        return self

    def __exit__(self, *_):
        pass

    def run(self, given, seconds, *args):
        command = shlex.join(["bash", "/usr/local/lib/real-world/guest.sh", *args[:5]])
        return subprocess.run([*self.ssh, command], check=True, input=given, stdout=subprocess.PIPE,
                              timeout=seconds + 60).stdout


class Box:
    """The throwaway container that all runs of a comparison share. box.sh gives each run a private space in it."""

    def __init__(self, whole=False):
        self.image = ["--network", "none", "fresh-scripts"] if whole else [
            "--network", NETWORK, "--ip", GUEST, "--dns", PROXY, "real-world-test"]

    def __enter__(self):
        self.name = f"real-world-test-{os.getpid()}"
        self.folder = tempfile.TemporaryDirectory()
        self.share = Path(self.folder.name).resolve()
        shutil.copy(HERE / "box.sh", self.share)
        (self.share / "filter").write_bytes(call_filter())
        mounts = [arg for path in ("/work", "/home/user", "/tmp", "/box")
                  for arg in ("--tmpfs", f"{path}:exec,uid=1000,gid=1000,mode=755,size=400m")]
        # box.sh needs the capabilities to make the private spaces. No run holds any.
        caps = [f"--cap-add={cap}" for cap in ("SYS_ADMIN", "SETUID", "SETGID", "SETPCAP", "DAC_OVERRIDE")]
        self.process = subprocess.Popen(
            ["docker", "run", "-i", "--rm", "--name", self.name, "--hostname", "test", "--read-only", *mounts, "--mount", f"type=bind,src={self.share},dst=/mnt",
             "--cap-drop", "ALL", *caps, "--security-opt", "no-new-privileges", "--memory", "1g",
             "--memory-swap", "1g", "--pids-limit", "256", "--cpuset-cpus", "0,1", *self.image,
             "bash", "/mnt/box.sh"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
        return self

    def __exit__(self, *_):
        self.process.stdin.close()  # The container ends with it.
        self.process.wait()
        self.folder.cleanup()

    def run(self, given, seconds, *args):
        """The tar that guest.sh writes, for the tar GIVEN of a work folder."""
        (self.share / "in").write_bytes(given)
        self.process.stdin.write("\t".join(args).encode() + b"\n")
        if not select.select([self.process.stdout], [], [], seconds + 60)[0]:
            docker("rm", "-f", "-v", self.name)
            raise subprocess.TimeoutExpired(args, seconds + 60)
        status = self.process.stdout.readline().decode().strip()
        if status != "0":
            raise subprocess.CalledProcessError(int(status or 125), args)
        return (self.share / "out").read_bytes()


def run(box, row, side, names, mode="plain", seconds=150, keep=None):
    """One run in a private space of the container BOX: what the script wrote, made, and asked for."""
    out = box.run(packed(row), seconds, side, mode, str(seconds), row["run"], row["absent"], " ".join(names))
    if keep:
        keep.write_bytes(out)
    result, made = {}, {}
    with tarfile.open(fileobj=io.BytesIO(out)) as tar:
        members = tar.getmembers()
        for m in members:
            data = tar.extractfile(m).read() if m.isreg() or m.islnk() else m.linkname.encode()
            if m.name.startswith("box/out/"):
                result[m.name[8:]] = data
            elif m.name not in ("box/out", "work", "home/user", "tmp"):
                made["/" + m.name] = (m, data)
    started = int(result["started"])
    # A time before the run began was set by an option (curl -R, wget, tar, or touch).
    result["files"] = {
        path: (f"{m.mode:04o} {'directory' if m.isdir() else 'link' if m.issym() else 'file'} "
               f"{int(m.mtime) if m.isreg() and m.mtime < started else 'now'}", data)
        for path, (m, data) in made.items()}
    result["requests"] = (json.loads(result["requests"].split(b"\r\n\r\n", 1)[1]) if result["requests"]
                          else {"requests": []})
    return result


def masked(where, name, data):
    for mask in MASKS:
        if where in mask["where"].split(",") and (mask["scripts"] == "*" or name in mask["scripts"].split(",")):
            data = re.sub(mask["pattern"].encode(), mask["replacement"].encode(), data, flags=re.M)
    return data


def aspects(name, result):
    """The five things compared, each as bytes, after the masks."""
    requests = b""
    for r in result["requests"]["requests"]:
        fields = [base64.b64decode(k) + b": " + base64.b64decode(v) for k, v in r["headers"]]
        requests += b"\n".join([r["line"].encode(), *fields, b"", base64.b64decode(r["body"]), b""])
    files = {}
    for path, (kind, data) in result["files"].items():
        data = masked(path, name, masked("files", name, data))
        files[masked("files", name, path.encode())] = kind.encode() + b"\n" + data
    return {"stdout": masked("stdout", name, result["stdout"]), "stderr": masked("stderr", name, result["stderr"]),
            "status": result["status"], "files": files, "requests": masked("requests", name, requests)}


def shown(data):
    """Bytes as lines for a diff, or one line that identifies them when they are not text."""
    if b"\0" in data or len(data) > 400_000:
        return [f"{len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()}"]
    return data.decode("utf-8", "backslashreplace").replace("\r", "\\r").split("\n")


def differences(a, b, title="ours"):
    """The aspects in which A and B differ, and a readable diff of each."""
    found, text = [], []
    for aspect, left in a.items():
        right = b[aspect]
        if left == right:
            continue
        found.append(aspect)
        pairs = [(aspect, left, right)]
        if aspect == "files":
            pairs = [(path.decode(errors="replace"), left.get(path, b"(not made)"), right.get(path, b"(not made)"))
                     for path in sorted({*left, *right}) if left.get(path) != right.get(path)]
        for part, x, y in pairs:
            text += difflib.unified_diff(shown(x), shown(y), f"reference {part}", f"{title} {part}", lineterm="")
    return found, "\n".join(text) + "\n"


def busy(result, names):
    """Milliseconds in which at least one of NAMES was running, and their processor milliseconds."""
    spans = [line.split() for line in result["times"].decode().splitlines()]
    spans = sorted((int(s), int(e), int(c)) for n, s, e, c in spans if n in names)
    total, until = 0, 0
    for start, end, _ in spans:
        total += max(0, end - max(start, until))
        until = max(until, end)
    return total / 1e6, sum(c for _, _, c in spans) / 1e3


def recording_path(name, row):
    if row["dir"].parent == FRESH:
        (CACHE / "none.flows").touch()
        return CACHE / "none.flows"
    kept = row["dir"] / "recording.flows"
    return kept if kept.exists() else CACHE / "recordings" / (name.replace("/", "-") + ".flows")


def record(name, row, post):
    rows = {r["script"]: r for r in table(HERE / "recordings.tsv")}
    # Each third-party script had one live run before it was chosen, to check that it works.
    passes = int(rows[name]["passes"]) if name in rows else 0 if "/proof/" in name else 1
    if passes >= PASSES:
        sys.exit(f"{name}: it has had its {PASSES} live passes")
    entry = {"script": name, "passes": passes + 1, "recorded": datetime.date.today().isoformat(), "requests": 0,
             "bytes": 0, "sha256": "none", "hosts": "none"}
    path = CACHE / "recordings" / (name.replace("/", "-") + ".flows")
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        with Proxy(post=post) as proxy, Box() as box:
            result = run(box, row, "reference", [])
            docker("cp", f"{proxy.name}:/tmp/recording.flows", str(path), stderr=subprocess.DEVNULL)
        requests = result["requests"]["requests"]
        if not any(r["known"] for r in requests):
            entry["passes"] = passes  # nothing reached a server
        if result["requests"]["stopped"]:
            print(f"{name}: stopped: {result['requests']['stopped']}")
            path.unlink()
        else:
            entry.update(requests=len(requests), bytes=path.stat().st_size,
                         sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
                         hosts=" ".join(sorted({r["line"].split("/")[2] for r in requests})))
    finally:
        rows[name] = entry
        write_table(HERE / "recordings.tsv", RECORDINGS, [rows[k] for k in sorted(rows)])
    print(f"{name}: exit {result['status'].decode().strip()}, {len(requests)} requests")
    sys.stdout.write(result["stdout"].decode(errors="replace")[:2000] + result["stderr"].decode(errors="replace")[:2000])


def twice(box, name, row, ours, every):
    """Two replays with the reference: the first one, what weakens it, and how the two differ."""
    notes = []
    first = run(box, row, "reference", ours)
    again = run(box, row, "reference", every, "watched")
    if not all(r["known"] for r in first["requests"]["requests"]):
        notes.append("the reference made a request the recording lacks")
    ran = {line.split()[0] for line in again["times"].decode().splitlines()}
    if ran != set(row["commands"]):
        notes.append(f"the inventory is wrong: it ran {' '.join(sorted(ran))}")
    unsteady, wobble = differences(aspects(name, first), aspects(name, again), "reference again")
    if unsteady:
        notes.append("the reference differs from itself: " + ", ".join(unsteady))
    return first, notes, wobble if unsteady else ""


def check(name, row, every):
    with Proxy(recording=recording_path(name, row)), Box() as box:
        first, notes, wobble = twice(box, name, row, [row["program"]] if row["program"] else row["commands"], every)
    print(f"{name}: exit {first['status'].decode().strip()}, {'; '.join(notes) or 'steady'}\n{wobble}", flush=True)


def compare(name, row, pairs, every):
    """Replay one script with both programs, and give its row of results.tsv."""
    ours = [row["program"]] if row["program"] else row["commands"]
    out = dict.fromkeys(RESULTS, "-") | {"script": name}
    path = recording_path(name, row)
    known = {r["script"]: r["sha256"] for r in table(HERE / "recordings.tsv")}
    if row["dir"].parent != FRESH and (not path.exists() or hashlib.sha256(path.read_bytes()).hexdigest() != known.get(name)):
        print(f"{name}: no recording with the SHA-256 in recordings.tsv")
        return out | {"note": "no recording with the SHA-256 in recordings.tsv"}
    with Proxy(recording=path), Box() as box:
        reference, notes, wobble = twice(box, name, row, ours, every)
        mine = run(box, row, "wonderland", ours)
        differ, text = differences(aspects(name, reference), aspects(name, mine))
        out["exit"] = reference["status"].decode().strip()
        out["output"] = "differs: " + ", ".join(differ) if differ else "same"
        report = CACHE / "diffs" / (name.replace("/", "-") + ".diff")
        report.parent.mkdir(parents=True, exist_ok=True)
        report.write_text(text + ("\nThe reference against itself:\n" + wobble if wobble else ""), encoding="utf-8")
        if pairs and reference["status"] == mine["status"]:
            sides = {"reference": [], "wonderland": []}
            for i in range(pairs):
                for side in sorted(sides, reverse=i % 2 == 1):
                    sides[side].append(busy(run(box, row, side, ours, "timed"), ours))
            wall = {side: [w for w, _ in values] for side, values in sides.items()}
            cpu = {side: statistics.median(c for _, c in values) for side, values in sides.items()}
            left, right = (statistics.median(wall[s]) for s in ("reference", "wonderland"))
            ratios = sorted(y / x for x, y in zip(wall["reference"], wall["wonderland"]) if x)
            if ratios:
                out["spread"] = f"{ratios[0]:.2f}-{ratios[-1]:.2f}"
                out["ratio"] = f"{right / left:.2f}"
                out["speed"] = "too short" if max(left, right) < SHORT else "ok" if right <= BAR * left else "slow"
            out["reference ms"], out["ours ms"] = f"{left:.1f}", f"{right:.1f}"
            out["cpu ratio"] = f"{cpu['wonderland'] / cpu['reference']:.2f}" if cpu["reference"] else "-"
        elif pairs:
            notes.append("not timed, because the exit statuses differ")
    out["note"] = "; ".join(notes) or "-"
    print("  ".join(f"{k}: {v}" for k, v in out.items() if v != "-"), flush=True)
    if differ or wobble:
        print(f"  {report}")
    return out


def committed(row):
    """Whether the script and its table are in a commit, as they are here."""
    paths = [str(row["dir"]), str(row["dir"].parent / "scripts.tsv")]
    state = subprocess.run(["git", "status", "--porcelain", "--", *paths], cwd=ROOT, check=True, capture_output=True)
    return not state.stdout


def commands(fresh=False):
    """Every command of ours, by the names the image's `bu` lists. For FRESH scripts it is every program of
    Debian's but the shells, so that their inventory does not say what we lack."""
    if fresh:
        names = docker("run", "--rm", "--network", "none", "real-world-test", "ls", "/usr/bin", text=True).split()
        return [name for name in names if name not in ("bash", "dash", "sh")]
    return docker("run", "--rm", "--network", "none", "real-world-test", "cat",
                  "/usr/local/lib/real-world/names", text=True).split()


def compare_all(chosen, pairs):
    for name, row in chosen.items():
        if not committed(row):
            sys.exit(f"{name}: commit the script and its table before our program runs it")
    versions = docker("run", "--rm", "--network", "none", "real-world-test", "dpkg-query", "-W", "-f",
                      "${Package} ${Version}, ", "curl", "wget", text=True).strip(", ")
    commit = docker("image", "inspect", "real-world-test", "--format", '{{index .Config.Labels "wonderland"}}',
                    text=True).strip()
    rows = {r["script"]: r for r in table(HERE / "results.tsv")}
    for name, row in chosen.items():
        rows[name] = compare(name, row, pairs, commands(row["dir"].parent == FRESH))
        write_table(HERE / "results.tsv", RESULTS, [rows[k] for k in sorted(rows) if k in scripts()],
                    f"# Written by run.py compare; README.md says what each column means.\n"
                    f"# Last run {datetime.date.today()}: Wonderland {commit[:12]} against Debian's {versions}.\n")
    counted = [r for n, r in rows.items() if "/proof/" not in n]
    print(f"{len(counted)} real-world scripts: {sum(r['output'] == 'same' for r in counted)} the same, "
          f"{sum(r['output'] not in ('same', '-') for r in counted)} different, and "
          f"{sum(r['speed'] == 'slow' for r in counted)} over {BAR:.2f} times the reference's time")


def build_whole():
    """The image of the whole-machine runs: the test image, with our programs for box.sh to put in place."""
    names = sorted({"bash", "psh", "chmod", "env", "md5sum", "whoami"}.union(
        *(row["commands"] for row in scripts().values() if row["dir"].parent == FRESH)))
    env = dict(os.environ, CARGO_TARGET_DIR=str(USERLAND / "target"))
    env[f"CARGO_TARGET_{TARGET.upper().replace('-', '_')}_LINKER"] = "rust-lld"
    subprocess.run(["nice", "-n", "15", "cargo", "build", "-j", "4", "--release", "--locked",
                    *(arg for name in names for arg in ("-p", name)), "--target", TARGET, "--manifest-path",
                    str(USERLAND / "Cargo.toml")], check=True, env=env, cwd=ROOT)
    context = CACHE / "whole"
    shutil.rmtree(context, ignore_errors=True)
    (context / "programs").mkdir(parents=True)
    for name in names:
        shutil.copy(USERLAND / "target" / TARGET / "release" / name, context / "programs")
    (context / "programs/sh").symlink_to("psh")
    for name in ("guest.sh", "at.sh"):
        shutil.copy(HERE / name, context)
    (context / "Dockerfile").write_text("FROM real-world-test\nCOPY guest.sh at.sh /usr/local/lib/real-world/\n"
                                        "COPY programs /programs\n", encoding="utf-8")
    subprocess.run(["docker", "build", "-q", "--label", f"wonderland={programs_commit()}", "-t", "fresh-scripts",
                    str(context)], check=True)


def whole(chosen, pairs, breenix):
    """Each script once on each machine, compared with Debian's result, and then the times."""
    path = FRESH / "results.tsv"
    rows = {(r["script"], r["side"]): r for r in table(path)}
    commit = docker("image", "inspect", "fresh-scripts", "--format", '{{index .Config.Labels "wonderland"}}',
                    text=True).strip()[:12]
    kept = CACHE / "first"
    kept.mkdir(exist_ok=True)
    with Box(whole=True) as box, Breenix(breenix) if breenix else contextlib.nullcontext() as other:
        machines = {"debian": box, "ours": box} | ({"breenix": other} if breenix else {})
        results = {}
        for name, row in chosen.items():
            for side, machine in machines.items():
                results[name, side] = run(machine, row, side, [], keep=kept / f"{row['name']}.{side}.tar")
        for (name, side), result in results.items():
            reference = results[name, "debian"]
            differ, text = differences(aspects(name, reference), aspects(name, result), side)
            (kept / f"{chosen[name]['name']}.{side}.diff").write_text(text, encoding="utf-8")
            entry = dict.fromkeys(WHOLE, "-") | {
                "script": chosen[name]["name"], "side": side, "wonderland": "-" if side == "debian" else commit,
                "exit": result["status"].decode().strip(),
                "first run": "the reference" if side == "debian" else "differs: " + ", ".join(differ) if differ else "same"}
            print("  ".join(entry[c] for c in WHOLE[:5]), flush=True)
            rows.setdefault((entry["script"], side), entry)
        write_whole(path, rows)
        for name, row in chosen.items():
            times = {side: [] for side in machines}
            for i in range(pairs):
                for side in sorted(["debian", "ours"], reverse=i % 2 == 1):
                    times[side].append(int(run(box, row, side, [], "timed")["elapsed"]) / 1000)
                if breenix:
                    times["breenix"].append(int(run(other, row, "breenix", [], "timed")["elapsed"]) / 1000)
            for side, taken in times.items() if pairs else ():
                entry = rows[row["name"], side]
                if entry["ms"] != "-":
                    print(f"{row['name']} {side}: {statistics.median(taken):.1f} ms now")
                    continue
                left, right = statistics.median(times["debian"]), statistics.median(taken)
                entry["ms"], entry["debian ms"] = f"{right:.1f}", f"{left:.1f}"
                if side == "ours":
                    ratios = sorted(y / x for x, y in zip(times["debian"], taken))
                    entry["ratio"], entry["spread"] = f"{right / left:.2f}", f"{ratios[0]:.2f}-{ratios[-1]:.2f}"
                print("  ".join(entry.values()), flush=True)
            write_whole(path, rows)


def write_whole(path, rows):
    write_table(path, WHOLE, [rows[k] for k in sorted(rows)],
                "# The first run of each script on each machine, which stays. Written by run.py whole, and its\n"
                "# last three columns by hand. README.md says what each column means.\n")


def readme():
    for folder in FOLDERS:
        path = folder / "README.md"
        rows = table(folder / "scripts.tsv")
        if not path.exists() or BEGIN not in path.read_text(encoding="utf-8"):
            continue
        before, rest = path.read_text(encoding="utf-8").split(BEGIN)
        lines = ["| Script | Project | Author | License | What it does | Options | Commands |", "|---|---|---|---|---|---|---|"]
        for r in rows:
            source = f"[{r['project']}]({r['url']})" if r["url"] != "-" else r["project"]
            terms = f"[{r['license']}]({r['name']}/LICENSE)" if (folder / r["name"] / "LICENSE").exists() else r["license"]
            cells = [f"[{r['name']}]({r['name']}/{Path(r['path']).name})", source, r["author"], terms, r["what"],
                     f"`{r['options']}`", r["commands"]]
            lines.append("| " + " | ".join(c.replace("|", "\\|") for c in cells) + " |")
        path.write_text(before + BEGIN + "\n" + "\n".join(lines) + "\n" + END + rest.split(END)[1], encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("action", choices=["build", "list", "record", "check", "compare", "whole", "readme"])
    parser.add_argument("script", nargs="*")
    parser.add_argument("--pairs", type=int)
    parser.add_argument("--breenix", metavar="SSH_CONFIG:HOST", help="a throwaway copy of a virtual machine")
    parser.add_argument("--allow-post", action="store_true", help="record a script whose POST only reads")
    args = parser.parse_args()
    if args.action in ("build", "readme"):
        return {"build": build, "readme": readme}[args.action]()
    found = scripts()
    wanted = [w.rstrip("/") for w in args.script] or ([] if args.action == "record" else [""])
    chosen = {n: r for n, r in found.items() if any(w in ("", n) or n.startswith(w + "/") for w in wanted)}
    if args.action == "list":
        return print("\n".join(chosen))
    if not chosen:
        sys.exit("no such script")
    if args.action in ("compare", "whole"):  # The fresh scripts have a runner of their own.
        chosen = {n: r for n, r in chosen.items() if (r["dir"].parent == FRESH) == (args.action == "whole")}
    if args.action == "record" and not os.environ.get("PUBLIC_ADDRESS"):
        sys.exit("set PUBLIC_ADDRESS to your address on the Internet: a recording must not hold it")
    CACHE.mkdir(parents=True, exist_ok=True)
    with open(CACHE / "lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)  # one run at a time: they share the network and the timings
        if args.action == "whole":
            for name, row in chosen.items():
                if not committed(row):
                    sys.exit(f"{name}: commit the script and its table before our programs run it")
            build_whole()
            return whole(chosen, 5 if args.pairs is None else args.pairs, args.breenix)
        if subprocess.run(["docker", "network", "inspect", NETWORK], capture_output=True).returncode:
            docker("network", "create", "--internal", "--subnet", "198.18.77.0/24", NETWORK)
        if args.action == "record":
            for name, row in chosen.items():
                record(name, row, args.allow_post)
        elif args.action == "check":
            for name, row in chosen.items():
                check(name, row, commands(row["dir"].parent == FRESH))
        else:
            compare_all(chosen, 10 if args.pairs is None else args.pairs)


MASKS = table(HERE / "masks.tsv")
if __name__ == "__main__":
    main()
