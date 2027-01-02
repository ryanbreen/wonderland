#!/usr/bin/env python3
"""Run real-world scripts against the reference programs and against ours (see README.md).

    run.py build                 build our programs from this checkout, and the two images
    run.py list                  print each script's name
    run.py record SCRIPT...      one live run with the reference, recorded
    run.py check [SCRIPT...]     replay twice with the reference alone: a difference, or a wrong
                                 inventory, is the script's or a mask's to settle
    run.py compare [SCRIPT...]   replay: compare each result, time the programs, and write
                                 results.tsv. --pairs N times N pairs (10), and 0 times none
    run.py whole [SCRIPT...]     the fresh scripts, those about jq, and the large ones, on whole machines, shells
                                 included: Debian's programs, then ours alone, and with --breenix
                                 SSH_CONFIG:HOST a Breenix too. --pairs N times as above (5). The first
                                 result of each script and side goes to the folder's results.tsv and stays
    run.py trace [SCRIPT...]     the traced copies of the fresh scripts, on the same machines: each hop
                                 compared with Debian's, and then each hop alone, --pairs N times (10).
                                 fresh-scripts/traces/ gets a file for each script and side
    run.py readme                write the table of scripts in each README

A SCRIPT is a name `list` prints, such as curl/real-world/NAME, or a folder of them. --set FOLDER adds a
folder of scripts from outside this repository, laid out as fresh-scripts is, for `check` and `whole`.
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
WHOLE_SETS = [FRESH, USERLAND / "jq/real-world", USERLAND / "batteries/large-scripts"]  # Their scripts run on whole machines.
FOLDERS = [USERLAND / "curl/real-world", USERLAND / "wget/real-world", HERE, HERE / "proof", *WHOLE_SETS]
GUEST_FILES = ("guest.sh", "at.sh", "trace.sh", "clock.sh")
TARGET = "aarch64-unknown-linux-musl" if os.uname().machine in ("arm64", "aarch64") else "x86_64-unknown-linux-musl"
NETWORK, PROXY, GUEST = "real-world", "198.18.77.2", "198.18.77.3"  # the range RFC 2544 sets aside for benchmarks
MAC = "10.0.2.2"  # where a guest of QEMU's user network finds the machine that it runs on
BAR = 1.20
SHORT = 20.0  # milliseconds: when both programs take less, a ratio is not a measurement
GIVEN = 1_700_000_000  # the time of each file in a run's work folder
PASSES = 2  # live runs of one script, ever
BEGIN, END = "<!-- scripts: written by run.py readme -->", "<!-- scripts: end -->"
RESULTS = ["script", "exit", "output", "speed", "reference ms", "ours ms", "ratio", "spread", "cpu ratio", "note"]
WHOLE = ["script", "side", "wonderland", "exit", "first run", "later wonderland", "later run", "ms",
         "debian ms", "ratio", "spread", "first command that differs", "shortest command", "fault"]  # the last three are written by hand
HOPS = ["script", "hop", "command", "passes", "debian ms", "ours ms", "ratio", "share", "breenix ms"]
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
            row["key"] = (row["dir"].relative_to(USERLAND) if USERLAND in folder.parents else
                          Path(folder.name, row["name"])).as_posix()
            found[row["key"]] = row
    return found


def docker(*args, **kwargs):
    return subprocess.run(["docker", *args], check=True, stdout=subprocess.PIPE, **kwargs).stdout


def programs_commit():
    return subprocess.run(["git", "log", "-1", "--format=%H", "--", "userland", "libs",
                           ":!userland/batteries", ":!userland/*/real-world/*"],
                          check=True, cwd=ROOT, capture_output=True, text=True).stdout.strip()


def build():
    context = CACHE / "image"
    shutil.rmtree(context, ignore_errors=True)
    context.mkdir(parents=True)
    subprocess.run(["sh", str(ROOT / "scripts/install.sh"), "--target", TARGET, "--privileged",
                    str(context / "programs")], check=True)
    subprocess.run(["rustc", "--edition", "2021", "-O", "--target", TARGET, "-C", "linker=rust-lld", "-o",
                    str(context / "timed"), str(HERE / "timed.rs")], check=True, cwd=ROOT)
    for name in ("Dockerfile", "proxy.py", "guest.sh", "at.sh"):
        shutil.copy(HERE / name, context / name)
    commit = programs_commit()
    for target in ("proxy", "test"):
        subprocess.run(["docker", "build", "-q", "--target", target, "--label", f"wonderland={commit}", "-t",
                        f"real-world-{target}", str(context)], check=True)


class Proxy:
    """The proxy container for one script, recording or replaying. PUBLISH lets a Breenix on this machine ask it too."""

    def __init__(self, recording=None, post=False, publish=False):
        self.name = f"real-world-proxy-{os.getpid()}"
        mode = [] if recording else ["-e", "RECORD=1", "-e", f"HIDDEN={os.environ['PUBLIC_ADDRESS']}"]
        mode += ["-e", "ALLOW_POST=1"] if post else []
        if publish:
            mode += ["-p", "127.0.0.1:80:80", "-p", "127.0.0.1:443:443"]
        docker("create", "--name", self.name, "--network", NETWORK, "--ip", PROXY, "-e", f"ADDRESS={PROXY}", *mode,
               "--cpuset-cpus", "2,3", "--memory", "1g", "real-world-proxy")
        docker("cp", str(HERE / "proxy.py"), f"{self.name}:/proxy.py", stderr=subprocess.DEVNULL)
        if recording:
            place = "/fixture" if recording.is_dir() else "/recording.flows"
            docker("cp", str(recording), f"{self.name}:{place}", stderr=subprocess.DEVNULL)
        if publish or not recording:
            docker("network", "connect", "bridge", self.name)

    def __enter__(self):
        docker("start", self.name)
        return self

    def __exit__(self, *_):
        docker("rm", "-f", "-v", self.name)


def packed(row, script=None, trace=()):
    """A tar of the work folder: the script, or its traced copy SCRIPT, at its path in its project, what is in
    input/, and the files of TRACE in .from."""
    path, given = row["path"], row["dir"] / "input"
    files = {p.relative_to(given).as_posix(): p for p in given.rglob("*") if p.is_file()} if given.exists() else {}
    files[path] = script or row["dir"] / Path(path).name
    folders = {parent.as_posix() for name in files for parent in Path(name).parents} - {"."}
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w") as tar:
        for name in sorted({*folders, *files}):
            info = tarfile.TarInfo(name)
            info.uid = info.gid = 1000
            info.mtime = GIVEN
            if name in folders:
                info.type, info.mode = tarfile.DIRTYPE, 0o755
                tar.addfile(info)
            else:
                data = files[name].read_bytes()
                info.size, info.mode = len(data), 0o755 if name == path else 0o644
                tar.addfile(info, io.BytesIO(data))
        for name, data in trace:
            info = tarfile.TarInfo(f".from/{name}")
            info.uid = info.gid = 1000
            info.size, info.mode = len(data), 0o644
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
    """A Breenix that a run may fill and empty, over ssh: a throwaway copy of a virtual machine, never one in use.
    Whoever makes the copy says so with a file /etc/throwaway in it."""

    def __init__(self, place):
        config, self.host = place.rsplit(":", 1)
        self.ssh = ["ssh", "-F", config, "-o", "BatchMode=yes", self.host]

    def __enter__(self):
        if subprocess.run([*self.ssh, "test -e /etc/throwaway"], stdin=subprocess.DEVNULL).returncode:
            sys.exit(f"{self.host}: it has no /etc/throwaway, and a run empties /tmp, /work, /box, and /home/user there")
        # What Breenix's bdev wrote when it put the programs there.
        synced = json.loads(subprocess.run([*self.ssh, "cat /var/lib/btest/userland-sync.json"], check=True,
                                           stdin=subprocess.DEVNULL, stdout=subprocess.PIPE).stdout)
        self.programs, self.image = synced["programs"], synced["wonderland"]  # since the image was made, and the image's
        lib = "/usr/local/lib/real-world"
        folders = f"{lib} /work /box /home/user"
        # It knows only the names of a script's fixture, trusts only the proxy, and so has no way to a server.
        certificate = docker("run", "--rm", "--network", "none", "real-world-test", "cat", "/usr/local/share/ca-certificates/replay.crt")
        subprocess.run([*self.ssh, "sudo -n rm -f /etc/resolv.conf && echo nameserver 127.0.0.1 | sudo -n tee /etc/resolv.conf > /dev/null && "
                        "sudo -n mkdir -p /etc/ssl/certs && sudo -n tee /etc/ssl/certs/ca-certificates.crt > /dev/null"],
                       check=True, input=certificate)
        subprocess.run([*self.ssh, f"sudo -n mkdir -p {folders} && sudo -n chown 1000:1000 {folders} && "
                        "sudo -n find /tmp -mindepth 1 -delete"], check=True, stdin=subprocess.DEVNULL)
        for name in GUEST_FILES:
            subprocess.run([*self.ssh, f"cat > {lib}/{name} && chmod 755 {lib}/{name}"], check=True,
                           input=(HERE / name).read_bytes())
        return self

    def __exit__(self, *_):
        pass

    def know(self, recording):
        """Lead every host of the fixture RECORDING to the proxy."""
        lines = (recording / "fixture.tsv").read_text(encoding="utf-8").splitlines() if recording.is_dir() else []
        hosts = {line.split("\t")[1].split("/")[2] for line in lines if "\t" in line and line[0] != "#"}
        names = "".join(f"{MAC} {host}\n" for host in sorted({"control.real-world.invalid", *hosts}))
        subprocess.run([*self.ssh, "sudo -n tee /etc/hosts > /dev/null"], check=True,
                       input=f"127.0.0.1 localhost\n::1 localhost\n{names}".encode())

    def commit(self, row):
        """The commit of the programs that the script of ROW calls there, or each when they are not from one."""
        names = {"bash", "psh", *row["commands"]}
        return " ".join(sorted({self.programs.get(name, {}).get("wonderland", self.image)[:12] for name in names}))

    def run(self, given, seconds, *args):
        command = shlex.join(["bash", "/usr/local/lib/real-world/guest.sh", *args[:5]])
        return subprocess.run([*self.ssh, command], check=True, input=given, stdout=subprocess.PIPE,
                              timeout=seconds + 60).stdout


class Box:
    """The throwaway container that all runs of a comparison share. box.sh gives each run a private space in it."""

    def __init__(self, whole=False):
        self.image = ["--network", NETWORK, "--ip", GUEST, "--dns", PROXY, "fresh-scripts" if whole else "real-world-test"]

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


def run(box, row, side, names, mode="plain", seconds=150, keep=None, given=None):
    """One run in a private space of the container BOX: what the script wrote, made, and asked for."""
    out = box.run(given or packed(row), seconds, side, mode, str(seconds), row["run"], row["absent"], " ".join(names))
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
    result["requests"] = json.loads(result["requests"].split(b"\r\n\r\n", 1)[1])
    return result


def timed(box, row, side, names, first):
    """One timed run. One that did not end as the FIRST of its side did would be the time of other work."""
    result, name = run(box, row, side, names, "timed"), row["key"]
    for part in ("status", "stdout"):
        if masked(part, name, result[part]) != masked(part, name, first[part]):
            sys.exit(f"{name} {side}: the {part} of a timed run is not that of the first run")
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
        files.setdefault(masked("files", name, path.encode()), []).append(kind.encode() + b"\n" + data)
    # Files whose names are alike after the masks stay apart.
    files = {path + b" (%d)" % n if n else path: data for path, alike in files.items() for n, data in enumerate(sorted(alike))}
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
    if (row["dir"] / "fixture").exists():
        return row["dir"] / "fixture"
    if row["dir"].parent in WHOLE_SETS:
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
    if not path.exists() or hashlib.sha256(path.read_bytes()).hexdigest() != known.get(name):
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
                    sides[side].append(busy(timed(box, row, side, ours, reference if side == "reference" else mine), ours))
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
    state = subprocess.run(["git", "status", "--porcelain", "--", *paths], cwd=row["dir"].parent, check=True, capture_output=True)
    return not state.stdout


def commands(whole=False):
    """Every command of ours, by the names in the image. For scripts on WHOLE machines it is every program of
    Debian's but the shells, so that their inventory does not say what we lack."""
    if whole:
        names = docker("run", "--rm", "--network", "none", "real-world-test", "ls", "/usr/bin", text=True).split()
        return [name for name in names if name not in ("bash", "dash", "sh")]
    return docker("run", "--rm", "--network", "none", "real-world-test", "ls",
                  "/usr/local/lib/real-world/programs", text=True).split()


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
        rows[name] = compare(name, row, pairs, commands())
        write_table(HERE / "results.tsv", RESULTS, [rows[k] for k in sorted(rows) if k in scripts()],
                    f"# Written by run.py compare; README.md says what each column means.\n"
                    f"# Last run {datetime.date.today()}: Wonderland {commit[:12]} against Debian's {versions}.\n")
    counted = [r for n, r in rows.items() if "/proof/" not in n]
    print(f"{len(counted)} real-world scripts: {sum(r['output'] == 'same' for r in counted)} the same, "
          f"{sum(r['output'] not in ('same', '-') for r in counted)} different, and "
          f"{sum(r['speed'] == 'slow' for r in counted)} over {BAR:.2f} times the reference's time")


def build_whole():
    """The image of the whole-machine runs: the test image, with our programs for box.sh to put in place."""
    names = sorted({"bash", "psh", "chmod", "cmp", "env", "md5sum", "tee", "whoami"}.union(
        *(row["commands"] for row in scripts().values() if row["dir"].parent in WHOLE_SETS)))
    env = dict(os.environ, CARGO_TARGET_DIR=str(USERLAND / "target"))
    env[f"CARGO_TARGET_{TARGET.upper().replace('-', '_')}_LINKER"] = "rust-lld"
    subprocess.run(["cargo", "build", "--release", "--locked",
                    *(arg for name in names for arg in ("-p", name)), "--target", TARGET, "--manifest-path",
                    str(USERLAND / "Cargo.toml")], check=True, env=env, cwd=ROOT)
    context = CACHE / "whole"
    shutil.rmtree(context, ignore_errors=True)
    (context / "programs").mkdir(parents=True)
    for name in names:
        shutil.copy(USERLAND / "target" / TARGET / "release" / name, context / "programs")
    (context / "programs/sh").symlink_to("psh")
    for name in GUEST_FILES:
        shutil.copy(HERE / name, context)
    (context / "Dockerfile").write_text("FROM real-world-test\nCOPY *.sh /usr/local/lib/real-world/\n"
                                        "COPY programs /programs\n", encoding="utf-8")
    subprocess.run(["docker", "build", "-q", "--label", f"wonderland={programs_commit()}", "-t", "fresh-scripts",
                    str(context)], check=True)


def golden(name, kept):
    """What Debian's programs did, from the aspects KEPT of a run, as one text without the files that it was given."""
    text = [f"== status\n{kept['status'].decode().strip()}"]
    text += [f"== {part}\n" + "\n".join(shown(kept[part])) for part in ("stdout", "stderr", "requests") if kept[part]]
    for path, data in sorted(kept["files"].items()):
        kind, _, data = data.partition(b"\n")
        if not kind.endswith(str(GIVEN).encode()):
            text += [f"== {path.decode(errors='replace')} {kind.decode()}", *(shown(data) if data else [])]
    return masked("golden", name, ("\n".join(text) + "\n").encode()).decode()


def whole(chosen, pairs, breenix):
    """Each script once on each machine, compared with Debian's result, and then the times."""
    commit = docker("image", "inspect", "fresh-scripts", "--format", '{{index .Config.Labels "wonderland"}}',
                    text=True).strip()[:12]
    kept = CACHE / "first"
    kept.mkdir(exist_ok=True)
    strayed = []
    with Box(whole=True) as box, Breenix(breenix) if breenix else contextlib.nullcontext() as other:
        machines = {"debian": box, "ours": box} | ({"breenix": other} if breenix else {})
        for name, row in chosen.items():
            path = row["dir"].parent / "results.tsv"
            rows = {(r["script"], r["side"]): r for r in table(path)}
            if breenix:
                other.know(recording_path(name, row))
            with Proxy(recording=recording_path(name, row), publish=bool(breenix)):
                results = {side: run(machine, row, side, [], keep=kept / f"{row['name']}.{side}.tar")
                           for side, machine in machines.items()}
                reference = aspects(name, results["debian"])
                if row["dir"].parent != FRESH:
                    text, place = golden(name, reference), row["dir"] / "golden"
                    if not place.exists():
                        place.write_text(text, encoding="utf-8")
                    elif place.read_text(encoding="utf-8") != text:
                        now = kept / f"{row['name']}.golden"
                        now.write_text(text, encoding="utf-8")
                        print(f"{name}: not compared: Debian's programs did not do what {place} says, but {now}", flush=True)
                        strayed.append(name)
                        continue
                for side, result in results.items():
                    differ, text = differences(reference, aspects(name, result), side)
                    (kept / f"{row['name']}.{side}.diff").write_text(text, encoding="utf-8")
                    entry = dict.fromkeys(WHOLE, "-") | {
                        "script": row["name"], "side": side,
                        "wonderland": {"debian": "-", "ours": commit}.get(side) or other.commit(row),
                        "exit": result["status"].decode().strip(),
                        "first run": "the reference" if side == "debian" else "differs: " + ", ".join(differ) if differ else "same"}
                    print("  ".join(entry[c] for c in WHOLE[:5]), flush=True)
                    first = rows.setdefault((entry["script"], side), entry)
                    if side != "debian" and first is not entry:
                        first["later wonderland"], first["later run"] = entry["wonderland"], entry["first run"]
                write_whole(path, rows)
                time_whole(machines, row, pairs, results, rows)
            write_whole(path, rows)
    if strayed:
        sys.exit(f"not compared: {' '.join(strayed)}")


def time_whole(machines, row, pairs, results, rows):
    """The times of one script, in ROWS, the table of its folder."""
    box, other, breenix = machines["debian"], machines.get("breenix"), "breenix" in machines
    times = {side: [] for side in machines}
    for i in range(pairs):
        for side in sorted(["debian", "ours"], reverse=i % 2 == 1):
            times[side].append(int(timed(box, row, side, [], results[side])["elapsed"]) / 1000)
        if breenix:
            times["breenix"].append(int(timed(other, row, "breenix", [], results["breenix"])["elapsed"]) / 1000)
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


def write_whole(path, rows):
    write_table(path, WHOLE, [rows[k] for k in sorted(rows)],
                "# The first run of each script on each machine, which stays, and the last one since.\n"
                "# Written by run.py whole, and the last three columns by hand.\n"
                "# README.md says what each column means.\n")


def checkpoints(name, result):
    """What a traced run kept, by (line, hop, pass), with hop 0 for a look: when it began, its milliseconds,
    and the parts that are compared, after the masks of the script's output, its files, and its traces."""
    kept = {path[6:]: data for path, data in result.items() if path.startswith("trace/")}

    def plain(data):
        for where in ("stdout", "files", "trace"):
            data = masked(where, name, data)
        return data

    points = {}
    for path in [path for path in kept if path.endswith(".time")]:
        stem = path[:-4]
        numbers = [int(n) for n in stem.split(".")[:-1]]
        line, hop, number = numbers if len(numbers) == 3 else (numbers[0], 0, numbers[1])
        if hop:
            words = plain(kept[stem + "argv"]).decode("utf-8", "backslashreplace").split("\0")[:-1]
            parts = {"command": shlex.join(words).encode(), "status": kept[stem + "status"].strip()}
            parts |= {part: plain(kept[stem + part]) for part in ("in", "out", "err") if stem + part in kept}
        else:
            status, *values = plain(kept[stem + "see"]).split(b"\0")[:-1]
            parts = {"status": status.removeprefix(b"status=")}
            parts |= {"$" + v.partition(b"=")[0].decode(): v.partition(b"=")[2] for v in values}
            for k in range(1, 1 + sum(stem + str(k) + ".name" in kept for k in range(1, 20))):
                file = kept[f"{stem}{k}.name"].decode()
                parts[plain(file.encode()).decode()] = (
                    plain(masked(file, name, kept[f"{stem}{k}.file"])) if f"{stem}{k}.file" in kept
                    else b"(a folder)" if f"{stem}{k}.folder" in kept else b"(none)")
        start, *end = map(int, kept[path].split())  # A builtin of the shell has no end.
        points[line, hop, number] = {"start": start, "ms": (end[0] - start) / 1000 if end else None, "parts": parts}
    return points


def unlike(left, right):
    """The parts in which two checkpoints differ, each with the first byte that does and what follows it there."""
    if not left or not right:
        return {"reached": {"at": 0, "debian": "yes" if left else "no", "this": "yes" if right else "no"}}
    found = {}
    for part in {**left["parts"], **right["parts"]}:
        a, b = (side["parts"].get(part, b"(none)") for side in (left, right))
        if a != b:
            at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
            found[part] = {"at": at, "debian": a[at:at + 24].decode("utf-8", "backslashreplace"),
                           "this": b[at:at + 24].decode("utf-8", "backslashreplace")}
    return found


def compared(key, left, right, begin, alone):
    """One line of a trace: the checkpoint RIGHT beside Debian's, LEFT, and the runs of the hop alone."""
    point = right or left
    line = {"line": key[0], "hop": key[1], "pass": key[2]}
    if right:
        line["at"] = round((right["start"] - begin) / 1000, 2)
    if point["ms"] is not None:
        line["ms"] = round(point["ms"], 2)
    for part, data in point["parts"].items():
        text = data.decode("utf-8", "backslashreplace")
        if part in ("command", "status") or part.startswith("$"):
            line[part] = text[:120]
        elif part in ("in", "out", "err") and not data:
            continue
        else:
            line[part] = [len(data), hashlib.sha256(data).hexdigest()[:12], text[:40]]
    if found := unlike(left, right):
        line["differs"] = found
    if not left:  # With what Debian's wrote, a script does not come here.
        alone = [point for point in alone if point]
    times = [point["ms"] for point in alone if point and point["ms"] is not None]
    # What a hop is given is the original's here, but for the words that the shell itself puts together.
    given = ("command", "in") if key[1] else ()
    differ = [found for point in alone if (found := {p: d for p, d in unlike(left, point).items() if p not in given})]
    if key[1] and alone or differ:
        line["alone"] = {"ms": round(statistics.median(times), 3)} if times else {}
    if differ:
        line["alone"]["differs"] = {part: d for found in reversed(differ) for part, d in found.items()}
        line["alone"]["runs"] = f"{len(differ)} of {len(alone)}"
    return line


def trace(chosen, pairs, breenix):
    """The traced copy of each script on each machine, its checkpoints beside Debian's, and each hop alone."""
    kept, folder = CACHE / "traces", FRESH / "traces"
    kept.mkdir(exist_ok=True)
    folder.mkdir(exist_ok=True)
    hops = table(FRESH / "hops.tsv")
    first = {row["name"] for row in chosen.values()} - {r["script"] for r in hops}  # Their records stay.
    (CACHE / "none.flows").touch()
    with (Proxy(recording=CACHE / "none.flows", publish=bool(breenix)), Box(whole=True) as box,
          Breenix(breenix) if breenix else contextlib.nullcontext() as other):
        machines = {"debian": box, "ours": box} | ({"breenix": other} if breenix else {})
        if breenix:
            other.know(CACHE / "none.flows")
        for name, row in chosen.items():
            short, own = row["name"], f"/work/{row['path']}"
            script = row["dir"] / (Path(row["path"]).name + ".traced")
            text = re.sub(r"^\s*see \d+.*\n|^\. /usr/local/lib/real-world/trace\.sh\n", "", script.read_text("utf-8"), flags=re.M)
            if re.sub(r"\b(hop|stage) \d+\.\d+ ", "", text) != (row["dir"] / Path(row["path"]).name).read_text("utf-8"):
                sys.exit(f"{script}: it is not the original with only hop, stage, and see added")
            points, raw = {}, {}
            for side, machine in machines.items():
                before = run(machine, row, side, [])
                raw[side] = run(machine, row, side, [], "trace", keep=kept / f"{short}.{side}.tar",
                                given=packed(row, script))
                points[side] = checkpoints(name, raw[side])
                del before["files"][own], raw[side]["files"][own]
                differ, text = differences(aspects(name, before), aspects(name, raw[side]), "traced")
                print(f"{short} {side}: {len(points[side])} checkpoints; "
                      f"the script's own result {'differs: ' + ', '.join(differ) if differ else 'is the same'}", flush=True)
                (kept / f"{short}.{side}.diff").write_text(text, encoding="utf-8")
            recorded = [(path[6:], data) for path, data in raw["debian"].items()
                        if path.startswith("trace/") and path.endswith((".in", ".out", ".err", ".status", ".file"))]
            given, replays = packed(row, script, recorded), {side: [] for side in machines}
            for i in range(pairs):
                for side in [*sorted(("debian", "ours"), reverse=i % 2 == 1), *(["breenix"] if breenix else [])]:
                    result = run(machines[side], row, side, [], "trace", given=given)
                    replays[side].append(checkpoints(name, result))
            total = {}
            for side in machines:
                begin = min(p["start"] for p in points[side].values())
                lines = [compared(key, points["debian"].get(key), points[side].get(key), begin, [a.get(key) for a in replays[side]])
                         for key in points["debian"].keys() | points[side].keys()]
                lines.sort(key=lambda line: line.get("at", 0))
                place = folder / (f"{short}.{side}.jsonl" if short in first else f"{short}.{side}.later.jsonl")
                (kept / place.name if short not in first and side == "debian" else place).write_text(
                    "".join(json.dumps(line, ensure_ascii=False, separators=(",", ":")) + "\n" for line in lines), encoding="utf-8")
                for line in lines:
                    alone = line.get("alone", {})
                    for how, found in (("", line.get("differs")), (f" alone, {alone.get('runs')},", alone.get("differs"))):
                        for part, d in (found or {}).items():
                            print(f"  {side}{how} {line['line']}.{line['hop']} pass {line['pass']}, {part} at byte {d['at']}: "
                                  f"{d['debian']!r} {d['this']!r}")
                    if "ms" in line.get("alone", {}):
                        hop = total.setdefault((line["line"], line["hop"]), {"command": line["command"], "passes": {}} | dict.fromkeys(machines, 0))
                        hop[side] += line["alone"]["ms"]
                        hop["passes"][line["pass"]] = True
            whole_time = sum(hop["ours"] for hop in total.values())
            for (line, number), hop in sorted(total.items()):
                row = {"script": short, "hop": f"{line}.{number}", "command": " ".join(hop["command"].split())[:60],
                       "passes": len(hop["passes"]), "debian ms": f"{hop['debian']:.2f}", "ours ms": f"{hop['ours']:.2f}",
                       "ratio": f"{hop['ours'] / hop['debian']:.2f}", "share": f"{100 * hop['ours'] / whole_time:.1f}%",
                       "breenix ms": f"{hop['breenix']:.2f}" if breenix else "-"}
                if short in first:
                    hops.append(row)
                if hop["ours"] > BAR * hop["debian"]:
                    print("  slow: " + "  ".join(map(str, row.values())), flush=True)
            if pairs:
                write_table(FRESH / "hops.tsv", HOPS, sorted(hops, key=lambda r: r["script"]),
                            "# Each program that a hop runs, by itself on the input that Debian's had. Written by run.py trace;\n"
                            "# README.md says what each column means.\n")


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
    parser.add_argument("action", choices=["build", "list", "record", "check", "compare", "whole", "trace", "readme"])
    parser.add_argument("script", nargs="*")
    parser.add_argument("--pairs", type=int)
    parser.add_argument("--breenix", metavar="SSH_CONFIG:HOST", help="a throwaway copy of a virtual machine")
    parser.add_argument("--allow-post", action="store_true", help="record a script whose POST only reads")
    parser.add_argument("--set", type=Path, help="a folder of scripts from outside this repository")
    args = parser.parse_args()
    if args.set:
        for sets in (FOLDERS, WHOLE_SETS):
            sets.append(args.set.resolve())
    if args.action in ("build", "readme"):
        return {"build": build, "readme": readme}[args.action]()
    found = scripts()
    wanted = [w.rstrip("/") for w in args.script] or ([] if args.action == "record" else [""])
    if args.action in ("compare", "whole", "trace"):  # The scripts for whole machines have a runner of their own.
        found = {n: r for n, r in found.items() if (r["dir"].parent in WHOLE_SETS) == (args.action != "compare")
                 and (r["dir"].parent == FRESH or args.action != "trace")}
    chosen = {n: r for n, r in found.items() if any(w in ("", n) or n.startswith(w + "/") for w in wanted)}
    if args.action == "list":
        return print("\n".join(chosen))
    for w in wanted or [""]:
        if not any(w in ("", n) or n.startswith(w + "/") for n in chosen):
            sys.exit(f"{w or 'no script'}: nothing that `{args.action}` runs" + ("" if args.action == "record" else
                     ". The fresh scripts have `whole` and `trace`, those about jq and the large ones `whole`, and the others `compare`"))
    if args.action == "record" and not os.environ.get("PUBLIC_ADDRESS"):
        sys.exit("set PUBLIC_ADDRESS to your address on the Internet: a recording must not hold it")
    CACHE.mkdir(parents=True, exist_ok=True)
    with open(CACHE / "lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)  # one run at a time: they share the network and the timings
        if subprocess.run(["docker", "network", "inspect", NETWORK], capture_output=True).returncode:
            docker("network", "create", "--internal", "--subnet", "198.18.77.0/24", NETWORK)
        if args.action in ("whole", "trace"):
            for name, row in chosen.items():
                if args.action == "whole" and not committed(row):
                    sys.exit(f"{name}: commit the script and its table before our programs run it")
            build_whole()
            if args.action == "trace":
                return trace(chosen, 10 if args.pairs is None else args.pairs, args.breenix)
            return whole(chosen, 5 if args.pairs is None else args.pairs, args.breenix)
        if args.action == "record":
            for name, row in chosen.items():
                record(name, row, args.allow_post)
        elif args.action == "check":
            for name, row in chosen.items():
                check(name, row, commands(row["dir"].parent in WHOLE_SETS))
        else:
            compare_all(chosen, 10 if args.pairs is None else args.pairs)


MASKS = table(HERE / "masks.tsv")
if __name__ == "__main__":
    main()
