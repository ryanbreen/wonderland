#!/usr/bin/env python3
"""Time Wonderland's commands beside Debian's, in one container, in alternating pairs.

Run inside Debian 13, with two empty memory file systems at /work and /tmp:
  python3 run.py --ours DIR --repo DIR [--rows NAME...] [--pairs 12] > raw.jsonl
DIR for --ours holds the static programs. DIR for --repo is a clone of Wonderland: its
sources are inputs, and its scripts/speedbench-rows.tsv has most of the rows.
Each line of the output is one JSON object: first the setting, then the start-up times,
then one line for each row with every sample.
"""
import argparse
import hashlib
import json
import math
import os
import re
import shutil
import stat
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import inputs

IN, SCRATCH, OUT, OTHER = "/work/in", "/work/scratch", "/tmp/out", "/tmp/other"
ENOUGH = 0.055  # seconds of work that a sample should have
MOST = 200      # but not more runs in a sample than this
CHANGES = {"rm-tree": "tree", "rm-wide": "wide", "mv-cross": "tree", "sed-inplace": "tree"}
# The table was written for a kernel image that nobody else has. Debian's python3.13 stands in.
RENAMED = {"kernel": "binary"}


class Failed(Exception):
    pass


def load(path):
    rows = []
    with open(path, encoding="utf-8") as f:
        for line in f.read().splitlines():
            if not line or line.startswith("#"):
                continue
            name, tool, data, options, *args = line.split("\t")
            row = {"mode": "args", "verify": "exact", "locale": "C", "names": "", "setup": "",
                   "status": "0", "threads": "default", "decode": "", "cpus": "", "ref": "/usr/bin/" + tool}
            if tool == "awk":
                row["ref"] = "/usr/bin/gawk"
            if options != "-":
                row.update(o.split("=", 1) for o in options.split())
            for old, new in RENAMED.items():
                name = name.replace("." + old, "." + new)
                data = " ".join(new if d == old else d for d in data.split())
            row.update(name=name, tool=tool, data=data.split(),
                       args=[a.replace("/other/", OTHER + "/") for a in args])
            rows.append(row)
    return rows


def spawn(path, args, env, stdin, stdout, stderr):
    actions = [(os.POSIX_SPAWN_DUP2, stdin, 0), (os.POSIX_SPAWN_DUP2, stdout, 1),
               (os.POSIX_SPAWN_DUP2, stderr, 2)]
    return os.posix_spawn(path, [path, *args], env, file_actions=actions)


def threads_of(pid):
    try:
        with open(f"/proc/{pid}/status") as f:
            found = re.search(r"^Threads:\s+(\d+)", f.read(), re.M)
        return int(found.group(1)) if found else 1
    except OSError:
        return 1


def environment(locale):
    return {"PATH": "/usr/bin:/bin", "HOME": "/tmp", "LC_ALL": locale, "TZ": "UTC"}


def count(status):
    return os.waitstatus_to_exitcode(status)


def listing(top, began):
    """Path, type, mode, links, size, target, time, and contents of all below top."""
    out = []
    for folder, dirs, files in os.walk(top):
        for name in dirs + files:
            path = os.path.join(folder, name)
            s = os.lstat(path)
            extra = ""
            if stat.S_ISLNK(s.st_mode):
                extra = os.readlink(path)
            elif stat.S_ISREG(s.st_mode):
                with open(path, "rb") as f:
                    extra = hashlib.file_digest(f, "sha256").hexdigest()
            when = "now" if s.st_mtime >= began - 0.05 else s.st_mtime_ns
            size = 0 if stat.S_ISDIR(s.st_mode) else s.st_size
            out.append((os.path.relpath(path, top), oct(s.st_mode), s.st_nlink, size, extra, when))
    return sorted(out)


def clear(path):
    if os.path.lexists(path):
        subprocess.run(["/usr/bin/rm", "-rf", path], check=True)


class Row:
    def __init__(self, spec, ours, processors):
        self.spec = spec
        self.path = {"ours": os.path.join(ours, spec["tool"]), "debian": spec["ref"]}
        self.args = list(spec["args"])
        if spec["names"]:
            with open(os.path.join(IN, spec["names"]), "rb") as f:
                self.args += [os.fsdecode(n) for n in f.read().split(b"\0") if n]
        self.env = environment(spec["locale"])
        self.isolated = spec["mode"] in ("tree", "startup") or spec["setup"] == "tee"
        self.makes = spec["mode"] == "startup" and spec["setup"] in ("mkdir", "mv", "mktemp")
        self.stdin = "/dev/null"
        if spec["mode"] in ("filter", "codec"):
            self.stdin = os.path.join(SCRATCH if self.isolated else IN, spec["data"][0])
        self.cwd = SCRATCH if self.isolated else IN
        self.runs = 1
        self.changed = CHANGES.get(spec["name"])
        self.processors = processors[:1] if spec["cpus"] == "1" else processors

    # Inputs move into the scratch folder for the row, and back after it.
    def open(self):
        clear(SCRATCH)
        os.mkdir(SCRATCH)
        if self.isolated:
            for name in self.spec["data"]:
                if name != self.changed:
                    os.rename(f"{IN}/{name}", f"{SCRATCH}/{name}")

    def close(self):
        if self.isolated:
            for name in self.spec["data"]:
                if name != self.changed and os.path.lexists(f"{SCRATCH}/{name}"):
                    os.rename(f"{SCRATCH}/{name}", f"{IN}/{name}")

    def prepare(self):
        """Bring the folder back to where it was before the last run. Not timed."""
        if not self.isolated:
            return
        keep = {n for n in self.spec["data"] if n != self.changed}
        for name in os.listdir(SCRATCH):
            if name not in keep:
                clear(f"{SCRATCH}/{name}")
        clear(OTHER)
        os.mkdir(OTHER)
        setup = self.spec["setup"]
        if self.changed:
            subprocess.run(["/usr/bin/cp", "-a", f"{IN}/{self.changed}", SCRATCH], check=True)
        if setup in ("destination", "create") or self.spec["name"] == "mkdir-many":
            if setup:
                os.mkdir(f"{SCRATCH}/dst")
        if self.spec["name"] == "chmod-tree":
            for folder, _, files in os.walk(f"{SCRATCH}/tree"):
                os.chmod(folder, 0o775)
                for f in files:
                    if not os.path.islink(os.path.join(folder, f)):
                        os.chmod(os.path.join(folder, f), 0o664)
        if self.makes and setup == "mv":
            for i in range(self.runs):
                with open(f"{SCRATCH}/from.{i}", "w") as f:
                    f.write(f"{i}\n")
                os.utime(f"{SCRATCH}/from.{i}", (inputs.STAMP, inputs.STAMP))

    def arguments(self, i):
        if self.makes and self.spec["setup"] == "mv":
            return [f"from.{i}", f"to.{i}"]
        if self.makes and self.spec["setup"] == "mkdir":
            return [*self.args, f"made.{i}"]
        return self.args

    def sample(self, side, watch=False):
        """Run the command self.runs times. Only from the start to the end of each is timed."""
        self.prepare()
        os.chdir(self.cwd)
        wall = cpu = 0
        most = 1
        for i in range(self.runs):
            stdin = os.open(self.stdin, os.O_RDONLY)
            stdout = os.open(f"{OUT}/{side}", os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o644)
            stderr = os.open(f"{OUT}/{side}.err", os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o644)
            args = self.arguments(i)
            begin = time.perf_counter_ns()
            pid = spawn(self.path[side], args, self.env, stdin, stdout, stderr)
            if watch:
                while True:
                    most = max(most, threads_of(pid))
                    done, status, used = os.wait4(pid, os.WNOHANG)
                    if done:
                        break
                    time.sleep(0.0005)
            else:
                _, status, used = os.wait4(pid, 0)
            wall += time.perf_counter_ns() - begin
            cpu += used.ru_utime + used.ru_stime
            for fd in (stdin, stdout, stderr):
                os.close(fd)
            if count(status) != int(self.spec["status"]):
                with open(f"{OUT}/{side}.err", errors="replace") as f:
                    raise Failed(f"{side}: exit status {count(status)}: {f.read(400).strip()}")
        return wall / 1e9, cpu, most

    # The comparison of what both sides give, once for each row.
    def result(self, side):
        began = time.time()
        _, _, most = self.sample(side, watch=True)
        with open(f"{OUT}/{side}", "rb") as f:
            data = f.read()
        verify, setup = self.spec["verify"], self.spec["setup"]
        size = len(data)
        if verify == "sorted":
            end = b"\0" if b"\0" in data else b"\n"
            if data and not data.endswith(end):
                raise Failed(f"{side}: the last line has no end")
            value = sorted(data.split(end))
        elif verify == "structural":
            lines = data.decode().splitlines()
            if setup == "ps":
                value = [" ".join(lines[0].split()), all(len(line.split()) >= 8 for line in lines[1:])]
                value.append(sum(1 for line in lines if "ps -ef" in line))
            elif setup == "date":
                value = [len(lines), abs(int(lines[0]) - began) < 5]
            else:
                made = [n for n in os.listdir(SCRATCH) if n.startswith("temp.")]
                value = [sorted(lines) == sorted(made), len(made), bool(re.fullmatch(r"temp\.[A-Za-z0-9]{10}", made[0])),
                         oct(os.stat(f"{SCRATCH}/{made[0]}").st_mode)]
        elif self.spec["mode"] == "codec":
            value = None
        elif verify == "roundtrip":
            # Debian's tar unpacks both archives.
            clear(f"{OUT}/unpacked")
            os.mkdir(f"{OUT}/unpacked")
            subprocess.run(["/usr/bin/tar", "-C", f"{OUT}/unpacked", "-xpf", f"{OUT}/{side}"], check=True)
            value = listing(f"{OUT}/unpacked", began)
            if len(value) < 10:
                raise Failed("an empty archive")
            clear(f"{OUT}/unpacked")
        elif verify == "tree-digest" or setup == "tee":
            value = [data, listing(SCRATCH, began), listing(OTHER, began)]
        elif setup == "tls":
            with open(f"{OUT}/curl", "rb") as f:
                value = [data, hashlib.file_digest(f, "sha256").hexdigest()]
            size = os.path.getsize(f"{OUT}/curl")
        else:
            value = data
        with open(f"{OUT}/{side}.err", errors="replace") as f:
            message = f.read(400)
        return value, size, most, message

    def codec(self):
        """Debian's program must restore our stream, and ours Debian's. Returns the original."""
        with open(self.stdin, "rb") as f:
            original = f.read()
        for maker, reader in (("ours", "debian"), ("debian", "ours")):
            with open(f"{OUT}/{maker}", "rb") as f:
                back = subprocess.run([self.path[reader], "-d", "-c"], stdin=f, capture_output=True, env=self.env)
            if back.returncode or back.stdout != original:
                raise Failed(f"{reader} cannot restore the stream of {maker}")
        return original

    def measure(self, pairs):
        spec = self.spec
        report = {"row": spec["name"], "tool": spec["tool"], "reference": spec["ref"], "locale": spec["locale"],
                  "args": spec["args"], "stdin": spec["data"][0] if spec["mode"] in ("filter", "codec") else "",
                  "names": spec["names"], "mode": spec["mode"], "threads": spec["threads"],
                  "processors": len(self.processors), "load": os.getloadavg()[0]}
        os.sched_setaffinity(0, self.processors)
        self.open()
        encoded = f"{IN}/encoded.{spec['tool']}"
        try:
            ours, debian = self.result("ours"), self.result("debian")
            if spec["mode"] == "codec":
                original = self.codec()
                if spec["decode"]:
                    shutil.copyfile(f"{OUT}/debian", encoded)
                    self.stdin, self.args = encoded, ["-d", "-c"]
                    report.update(args=self.args, stdin=f"{spec['data'][0]} packed by Debian's {spec['tool']} "
                                  + " ".join(spec["args"]))
                    ours, debian = self.result("ours"), self.result("debian")
                    for side in ("ours", "debian"):
                        with open(f"{OUT}/{side}", "rb") as f:
                            if f.read() != original:
                                raise Failed(f"{side}: the unpacked data is wrong")
            elif ours[0] != debian[0]:
                raise Failed("the outputs differ")
            elif not ours[0] and spec["setup"] != "true":
                raise Failed("no output to compare")
            report.update(ours_bytes=ours[1], debian_bytes=debian[1], ours_threads=ours[2], debian_threads=debian[2],
                          ours_message=ours[3], debian_message=debian[3])
            warm = [self.sample(side)[0] for side in ("ours", "debian")]
            if spec["mode"] != "tree" and spec["setup"] != "tee":
                self.runs = min(MOST, max(1, math.ceil(ENOUGH / min(warm))))
            report["runs"] = self.runs
            samples = []
            for i in range(pairs):
                pair = {}
                for side in (("ours", "debian") if i % 2 == 0 else ("debian", "ours")):
                    wall, cpu, _ = self.sample(side)
                    pair[side] = [round(wall, 7), round(cpu, 6)]
                samples.append(pair)
            report.update(status="measured", samples=samples)
        except Failed as reason:
            report.update(status="failed", reason=str(reason))
        finally:
            os.chdir("/")
            self.close()
            if os.path.exists(encoded):
                os.remove(encoded)
            for name in os.listdir(OUT):
                clear(f"{OUT}/{name}")
        return report


def start_up(ours, tools, processors):
    """What the start of each program costs: it prints its version, or a shell runs `:`."""
    os.sched_setaffinity(0, processors)
    os.chdir("/tmp")
    null = os.open("/dev/null", os.O_RDWR)
    special = {"psh": ["-c", ":"], "bash": ["-c", ":"], "bzip2": ["--help"]}
    found = {}
    for tool, ref in tools:
        times = {"ours": [], "debian": []}
        for i in range(10):
            for side in (("ours", "debian") if i % 2 == 0 else ("debian", "ours")):
                path = os.path.join(ours, tool) if side == "ours" else ref
                args = special.get(tool, ["--version"])
                if side == "debian" and ref.endswith("/mawk"):
                    args = ["-W", "version"]
                begin = time.perf_counter_ns()
                for _ in range(10):
                    os.waitpid(spawn(path, args, environment("C"), null, null, null), 0)
                times[side].append((time.perf_counter_ns() - begin) / 1e10)
        found[f"{tool} {ref}"] = {side: sorted(t)[len(t) // 2] for side, t in times.items()}
    return found


def tls():
    """A certificate authority, a certificate for localhost, and the server."""
    ssl = "/usr/bin/openssl"
    quiet = {"check": True, "stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
    new = [ssl, "req", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"]
    subprocess.run([*new, "-x509", "-days", "30", "-subj", "/CN=Speed Test CA", "-keyout", "ca.key", "-out", "ca.pem",
                    "-addext", "keyUsage=critical,keyCertSign"], **quiet)
    subprocess.run([*new, "-subj", "/CN=localhost", "-keyout", "leaf.key", "-out", "leaf.csr"], **quiet)
    with open("leaf.ext", "w") as f:
        f.write("subjectAltName=DNS:localhost\nbasicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n")
    subprocess.run([ssl, "x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-days", "30",
                    "-extfile", "leaf.ext", "-out", "leaf.pem"], **quiet)
    server = subprocess.Popen([sys.executable, f"{HERE}/tls_server.py", "leaf.pem", "leaf.key", "/tmp/tls.log",
                               "big", "tiny"], stdout=subprocess.PIPE)
    server.stdout.readline()
    return server


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ours", default="/ours")
    parser.add_argument("--repo", default="/w")
    parser.add_argument("--commit", default="unknown")
    parser.add_argument("--rows", nargs="+")
    parser.add_argument("--half", type=int, choices=(1, 2), help="only the odd, or only the even rows")
    parser.add_argument("--every", type=int, default=1, help="only every Nth row")
    parser.add_argument("--pairs", type=int, default=12)
    parser.add_argument("--processors", type=int, default=4)
    opts = parser.parse_args()
    os.umask(0o022)
    began = time.time()
    rows = load(f"{opts.repo}/scripts/speedbench-rows.tsv") + load(f"{HERE}/extra-rows.tsv")
    if opts.rows:
        rows = [r for r in rows if r["name"] in opts.rows]
    rows = rows[::opts.every]
    if opts.half:
        rows = rows[opts.half - 1::2]
    processors = sorted(os.sched_getaffinity(0))[:opts.processors]
    for folder in (IN, OUT, OTHER):
        os.makedirs(folder)
    os.chdir(IN)
    inputs.generate(opts.repo)
    with open("log", "rb") as f:
        inputs.write("small.log", b"".join(f.readlines()[:3000]))
    os.mkdir("scripts")
    for name in ("bash.sh", "posix.sh", "forks.sh"):
        shutil.copyfile(f"{HERE}/{name}", f"scripts/{name}")
    tools = sorted({(r["tool"], r["ref"]) for r in rows})
    with open("/proc/cpuinfo") as f:
        model = re.search(r"^model name\s*:\s*(.*)$", f.read(), re.M)
    packages = {}
    for ref in sorted({r for _, r in tools}):
        real = os.path.realpath(ref)
        owner = subprocess.run(["/usr/bin/dpkg", "-S", ref, real, real.replace("/usr/", "/", 1)],
                               capture_output=True, text=True).stdout.splitlines()
        name = owner[0].split(":")[0] if owner else "?"
        packages[ref] = subprocess.run(["/usr/bin/dpkg-query", "-W", "-f", "${Package} ${Version}", name],
                                       capture_output=True, text=True).stdout
    with open("/etc/debian_version") as f:
        debian = f.read().strip()
    print(json.dumps({"setting": {
        "commit": opts.commit, "machine": os.uname().machine, "kernel": os.uname().release,
        "processor": model.group(1) if model else "", "processors": len(processors), "pairs": opts.pairs,
        "debian": debian, "packages": packages, "started": began,
        "ours": {t: sha256(f"{opts.ours}/{t}") for t in sorted({t for t, _ in tools})},
        "inputs": {n: [os.path.getsize(n), sha256(n)] for n in sorted(os.listdir(".")) if os.path.isfile(n)},
        "prepared": time.time() - began}}), flush=True)
    server = tls() if any(r["setup"] == "tls" for r in rows) else None
    try:
        print(json.dumps({"start_up": start_up(opts.ours, tools, processors)}), flush=True)
        for spec in rows:
            at = time.time()
            report = Row(spec, opts.ours, processors).measure(opts.pairs)
            report["took"] = round(time.time() - at, 2)
            print(json.dumps(report), flush=True)
            print(f"{time.time() - began:7.1f} s  {report['took']:6.2f} s  {spec['name']}  {report['status']} "
                  f"{report.get('reason', '')}", file=sys.stderr, flush=True)
        if server:
            with open("/tmp/tls.log") as f:
                print(json.dumps({"tls": sorted(set(f.read().splitlines()))}), flush=True)
    finally:
        if server:
            server.terminate()
            server.wait()


if __name__ == "__main__":
    main()
