#!/usr/bin/env python3
"""Make shell programs at random, run them with Debian's commands and with ours, and show what differs.

    python3 scripts/random-programs.py KIND SEED COUNT [--show N] [--jobs N] [--out FILE] [--self]
    python3 scripts/random-programs.py KIND SEED --only WORKER/NUMBER [--short]   # one program
    python3 scripts/random-programs.py --try FILE [INTERPRETER [LOCALE]]   # a program of your own, in both

KIND is pipe (pipelines of two to seven commands), script (small scripts for sh and bash), awk, sed, jq, or all. A
SEED gives the same programs each time. It runs as root in a Debian container with CAP_SYS_ADMIN, where /ours holds our
commands under the names that Debian uses, and it starts each program as the user with the number 1000, without a
network, in a folder of its own. For a week's round, with the folder OURS from `sh scripts/install.sh OURS`:

    docker run --rm --cap-add SYS_ADMIN --cap-add NET_ADMIN --tmpfs /t:size=1500m -v OURS:/ours:ro -v "$PWD/scripts:/s0:ro" IMAGE \\
        python3 /s0/random-programs.py all "$(date +%G%V)" 50000

A copy of what passes between two commands of a pipeline is kept, so the first command that differs is known. What
differs is made shorter as long as it still differs, and is grouped. A program that Debian's commands run with two
results is left out, and counted.
"""
import collections, ctypes, fcntl, functools, gzip, hashlib, io, json, os, pickle, random, re, resource, shutil, signal, socket
import stat, struct, subprocess, sys, time, zipfile
from multiprocessing import Pool

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import random_programs_text as text  # noqa: E402

ROOT, NEUTRAL = "/t", "/neutral"
LIMIT, ORDER = 5, "HPXTOE"
libc = ctypes.CDLL(None, use_errno=True)
NEWNS, NEWPID, NEWNET, NEWIPC = 0x20000, 0x20000000, 0x40000000, 0x8000000


# ---------------------------------------------------------------- the folder
def build(where, entries, big=True):
    late = []
    for e in entries:
        kind, name = e[0], os.fsencode(where + "/" + e[1])
        if kind == "d":
            os.makedirs(name, exist_ok=True)
            late.append(e)
        elif kind == "l":
            os.symlink(e[2], name)
            os.utime(name, (e[3], e[3]), follow_symlinks=False)
        elif kind == "h":
            os.link(where + "/" + e[2], name)
        elif big or not os.path.lexists(name):
            with open(name, "wb") as f:
                f.write(e[2])
            os.chmod(name, e[4])
            os.utime(name, (e[3], e[3]))
    for e in reversed(late):
        os.utime(where + "/" + e[1], (e[3], e[3]))
        os.chmod(where + "/" + e[1], e[4])
    os.chown(where, 1000, 1000)
    subprocess.run(["/usr/bin/chown", "-hR", "1000:1000", where])
    os.utime(where, (1.7e9, 1.7e9))


def look(where):
    out, stack, top = {}, [os.fsencode(where)], len(where)
    while stack:
        d = stack.pop()
        s = os.lstat(d)
        out[d[top:]] = s
        if stat.S_ISDIR(s.st_mode):
            stack += [d + b"/" + n for n in os.listdir(d)]
    return out


def opened(data, depth=0):
    """What a packed file holds: the packed bytes of two programs may differ."""
    tool = next((t for m, t in ((b"\x1f\x8b", "gzip"), (b"\xfd7zXZ", "xz"), (b"\x28\xb5\x2f\xfd", "zstd"), (b"BZh", "bzip2")) if data.startswith(m)), None)
    if tool and depth < 3:
        p = subprocess.run([NEUTRAL + "/" + tool, "-dc"], input=data, capture_output=True)
        return b"PACKED " + opened(p.stdout, depth + 1) + p.stderr
    if data.startswith(b"PK\x03\x04"):
        try:
            z = zipfile.ZipFile(io.BytesIO(data))
            return b"ZIP " + repr(sorted((i.filename, z.read(i), i.external_attr) for i in z.infolist())).encode()
        except Exception as e:
            return b"ZIP " + repr(e).encode()
    return data


def describe(where, seen, pristine, start):
    """What a run changed in its folder, without the times of this run."""
    out, links = {n: "gone" for n in pristine if n not in seen}, {}
    for n, s in sorted(seen.items()):
        p = pristine.get(n)
        if p and p.st_ino == s.st_ino and p.st_ctime_ns == s.st_ctime_ns:
            continue
        kind, path = stat.S_IFMT(s.st_mode), os.fsencode(where) + n
        when, what, size = "now" if s.st_mtime > start - 5 else s.st_mtime_ns, None, None
        if kind == stat.S_IFREG:
            with open(path, "rb") as f:
                data = opened(f.read(1 << 26))
            size, what = len(data), hashlib.sha1(data).hexdigest()[:12] + " " + repr(data[:400])
        elif kind == stat.S_IFLNK:
            what = os.fsdecode(os.readlink(path))
        link = links.setdefault(s.st_ino, repr(n)) if s.st_nlink > 1 and kind != stat.S_IFDIR else None
        out[n] = (oct(s.st_mode), size, s.st_uid, when if kind != stat.S_IFDIR or n else None, link, what)
    return out


# ---------------------------------------------------------------- running
def mount(source, target, kind=None, flags=0):
    if libc.mount(source.encode(), target.encode(), kind and kind.encode(), flags, None):
        raise OSError(ctypes.get_errno(), f"mount {target}")


def unshare(flags):
    if libc.unshare(flags):
        raise OSError(ctypes.get_errno(), "unshare")


def side(pipe, home, name, ours):
    """One of the two systems: it has its commands in /usr/bin, and its folders in /w, /p, /s, and /tmp."""
    unshare(NEWNS | NEWNET | NEWIPC)
    mount("none", "/", None, 0x4000 | 0x40000)
    for source, target in ((f"{home}/{name}", "/w"), (f"{home}/p", "/p"), (f"{home}/{name}.s", "/s"), (f"{home}/{name}.tmp", "/tmp"), (NEUTRAL, "/n")):
        mount(source, target, None, 0x1000)
        mount("none", target, None, 0x1000 | 0x20 | 0x400)  # a tmpfs of Docker refuses to start programs, and keeps times
    if ours:
        mount(ours, "/usr/bin", None, 0x1000)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        fcntl.ioctl(s, 0x8914, struct.pack("16sH14s", b"lo", 0x49, b""))
    while True:
        job = pickle.loads(read(pipe, struct.unpack("I", read(pipe, 4))[0]))
        r, w = os.pipe()
        pid = os.fork()
        if not pid:
            os.close(r)
            inside(job, w)
        os.close(w)
        got = b""
        while part := os.read(r, 4096):
            got += part
        os.close(r)
        os.waitpid(pid, 0)
        os.write(pipe, struct.pack("I", len(got)) + got)


def read(fd, n):
    data = b""
    while len(data) < n:
        part = os.read(fd, n - len(data))
        if not part:
            os._exit(0)
        data += part
    return data


def inside(job, w):
    """Run a program with a process 1 of our own, which ends all that the program leaves behind."""
    try:
        unshare(NEWPID | NEWNS)
        first = os.fork()
        if first:
            os.waitpid(first, 0)
            os._exit(0)
        mount("proc", "/proc", "proc")
        argv, env, files = job
        pid = os.fork()
        if not pid:
            os.setsid()
            for what, most in ((resource.RLIMIT_AS, 1 << 29), (resource.RLIMIT_NPROC, 700), (resource.RLIMIT_FSIZE, 1 << 26), (resource.RLIMIT_CPU, LIMIT), (resource.RLIMIT_CORE, 0), (resource.RLIMIT_NOFILE, 256)):
                resource.setrlimit(what, (most, most))
            os.chdir("/w")
            for n, (path, flags) in enumerate(files):
                fd = os.open(path, flags, 0o600)
                if fd != n:
                    os.dup2(fd, n)
                    os.close(fd)
            os.closerange(3, 64)
            os.setgroups([])
            os.setgid(1000)
            os.setuid(1000)
            os.umask(0o022)
            for s in (signal.SIGPIPE, signal.SIGXFSZ, signal.SIGINT):
                signal.signal(s, signal.SIG_DFL)
            os.execve(argv[0], [os.path.basename(argv[0]), *argv[1:]], env)
        signal.signal(signal.SIGALRM, lambda *_: (_ for _ in ()).throw(TimeoutError()))
        signal.setitimer(signal.ITIMER_REAL, LIMIT)
        status = "hang"
        try:
            while True:
                one, code = os.wait()
                if one == pid:
                    status = os.waitstatus_to_exitcode(code)
                    signal.setitimer(signal.ITIMER_REAL, 3)
        except ChildProcessError:
            pass
        except TimeoutError:
            status = "hang" if status == "hang" else f"{status} and something still runs"
        signal.setitimer(signal.ITIMER_REAL, 0)
        use = resource.getrusage(resource.RUSAGE_CHILDREN)
        os.write(w, pickle.dumps((status, use.ru_utime + use.ru_stime)))
    except BaseException as e:
        os.write(w, pickle.dumps((f"broken: {e!r}", 0)))
    os._exit(0)


class Box:
    """A worker's two systems, and the folder in both."""

    def __init__(self, number, ours):
        self.home, self.seed, self.pristine, self.ours = f"{ROOT}/b{number}", None, {}, ours
        shutil.rmtree(self.home, ignore_errors=True)
        os.makedirs(self.home + "/p")
        os.mkdir(self.home + "/p/ours")
        for d in ("/p", "/p/ours"):
            os.chmod(self.home + d, 0o755)
        for n in COLUMNS:
            shutil.copy(f"{ours}/{n}", self.home + "/p/ours")
        self.pipes = {}
        for name, its in (("t", None), ("o", ours)):
            for d in (name, name + ".s", name + ".tmp"):
                os.mkdir(f"{self.home}/{d}")
                os.chmod(f"{self.home}/{d}", 0o1777)
            a, b = socket.socketpair()
            if not os.fork():
                a.close()
                try:
                    side(b.fileno(), self.home, name, its)
                except BaseException as e:
                    print(f"{name}: {e!r}", file=sys.stderr, flush=True)
                os._exit(1)
            b.close()
            self.pipes[name] = a

    def folder(self, name, seed):
        where = f"{self.home}/{name}"
        if seed != self.seed:
            self.seed, self.entries, self.pristine = seed, text.folder(seed), {}
        if name in self.pristine:
            old, new = self.pristine[name], look(where)
            if all(n in new and new[n].st_ctime_ns == s.st_ctime_ns for n, s in old.items() if not stat.S_ISDIR(s.st_mode)) and all(n in new for n in old):
                for n in sorted((n for n in new if n not in old), reverse=True):
                    path = os.fsencode(where) + n
                    os.rmdir(path) if stat.S_ISDIR(new[n].st_mode) else os.unlink(path)
                for n, s in old.items():
                    if stat.S_ISDIR(s.st_mode) and (new[n].st_mtime_ns, new[n].st_mode) != (s.st_mtime_ns, s.st_mode):
                        os.chmod(os.fsencode(where) + n, stat.S_IMODE(s.st_mode))
                        os.utime(os.fsencode(where) + n, ns=(s.st_mtime_ns, s.st_mtime_ns))
                self.pristine[name] = look(where)
                return
        for n in os.listdir(where):
            path = where + "/" + n
            shutil.rmtree(path) if os.path.isdir(path) and not os.path.islink(path) else os.unlink(path)
        build(where, self.entries)
        self.pristine[name] = look(where)

    def start(self, name, prog):
        self.folder(name, prog["folder"])
        for d in (name + ".s", name + ".tmp"):
            for n in os.listdir(f"{self.home}/{d}"):
                path = f"{self.home}/{d}/{n}"
                shutil.rmtree(path) if os.path.isdir(path) and not os.path.islink(path) else os.unlink(path)
        out = os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_APPEND
        job = pickle.dumps((prog["argv"], prog["env"], [(prog.get("stdin", "/dev/null"), os.O_RDONLY), ("/s/out", out), ("/s/err", out)]))
        self.pipes[name].sendall(struct.pack("I", len(job)) + job)
        return time.time()

    def finish(self, name, began):
        fd = self.pipes[name].fileno()
        status, used = pickle.loads(read(fd, struct.unpack("I", read(fd, 4))[0]))
        where, got = f"{self.home}/{name}", {}
        for n in os.listdir(where + ".s"):
            with open(f"{where}.s/{n}", "rb") as f:
                got[n] = opened(f.read(1 << 25))
                got[n] = re.sub(rb"\b141\b", b"0", got[n])  # whether a writer learns that its reader left is chance
                got[n] = re.sub(rb"(?m)^(\++ p=)\d+$", rb"\1N", got[n])
        tree = describe(where, look(where), self.pristine[name], began)
        tree[b"/tmp"] = len(os.listdir(where + ".tmp"))
        status = 0 if status == 141 else status
        return {"status": status, "used": used, "tree": tree, **got}

    def both(self, prog, names="to"):
        with open(self.home + "/p/s", "w", encoding="utf-8", errors="surrogateescape") as f:
            f.write(source(prog))
        os.chmod(self.home + "/p/s", 0o755)
        if names == "to":
            a, b = self.start("t", prog), self.start("o", prog)
            return self.finish("t", a), self.finish("o", b)
        return tuple(self.finish(n, self.start(n, prog)) for n in names)

    def differs(self, prog, names="to"):
        a, b = self.both(prog, names)
        kinds = ""
        if str(a["status"]).startswith("broken") or str(b["status"]).startswith("broken"):
            raise RuntimeError(f"{a['status']} {b['status']}")
        if a["status"] == "hang" or a["status"] in (-11, -6, 139) or b"memory exhausted" in a["err"] or len(a["out"]) > 1 << 24:
            return "", a, b
        if b["status"] == "hang" or "still" in str(b["status"]) and "still" not in str(a["status"]):
            kinds += "H"
        if b"panicked at" in b["err"] or isinstance(b["status"], int) and b["status"] in (-6, -11, 134, 139) and a["status"] != b["status"] or re.search(rb"Aborted|Segmentation", b["err"]) and not re.search(rb"Aborted|Segmentation", a["err"]):
            kinds += "P"
        if a["status"] != b["status"]:
            kinds += "X"
        if a["tree"] != b["tree"]:
            kinds += "T"
        b["step"] = next((n for n in sorted((n for n in {*a, *b} if n.isdigit()), key=int) if a.get(n) != b.get(n)), None)
        if a["out"] != b["out"] or b["step"]:
            kinds += "O"
        if a["err"] != b["err"] and not b"Usage: " in a["err"] and not (b"+ " in a["err"] and sorted(a["err"].split(b"\n")) == sorted(b["err"].split(b"\n"))):  # the traces of a pipeline come in any order
            kinds += "E"
        return "".join(sorted(kinds, key=ORDER.index)), a, b

    def steady(self, prog):
        return not self.differs(prog, "tt")[0]

    def shorten(self, prog, kinds, step=None, budget=300):
        """Take away lines, then words, then characters, as long as the same kind of difference stays."""
        best, left, until = prog, budget, time.time() + 30
        errors = lambda a: {blur(l.decode("utf-8", "replace")) for l in a["err"].split(b"\n")}
        known = errors(self.both(prog)[0])

        def attempt(nodes):
            nonlocal best, left
            left = left - 1 if time.time() < until else 0
            new = {**best, "nodes": nodes}
            k, a, b = self.differs(new)
            if k and k[0] == kinds[0] and errors(a) <= known and not purpose(self, new, k, a, b):
                best = new
                return True
            return False

        def fewer(pieces, whole, low=1):
            """Take away runs of the pieces, long ones first."""
            size = max(1, len(pieces) // 2)
            while size >= low and left > 0:
                i = 0
                while i < len(pieces) and left > 0:
                    some = pieces[:i] + pieces[i + size:]
                    if some and attempt(whole(some)):
                        pieces = some
                    else:
                        i += size
                size //= 2
        if step and prog["kind"] == "pipe":  # nothing after the first command that differs
            here = next((i for i, n in enumerate(prog["nodes"]) if f"/s/{step} " in n), None)
            if here:
                attempt(prog["nodes"][:here])
        fewer(best["nodes"], lambda some: some)
        again = True
        while again and left > 0:
            again = False
            for path in reversed(list(walk(best["nodes"]))):
                for nodes in cut_node(best["nodes"], path) if left > 0 else ():
                    if attempt(nodes):
                        again = True
                        break
        left, until = max(left, 0) + budget // 2, until + 15
        for split in (r"\s*[^\s]+", r"[^\w\s]|\w+|\s+", r"(?s).")[:3 if budget > 400 else 2]:
            for path in reversed(list(walk(best["nodes"]))):
                for which in (0, 2):
                    node = at(best["nodes"], path)
                    if isinstance(node, str) and which:
                        break
                    fewer(re.findall(split, node if isinstance(node, str) else node[which]), lambda some: put(best["nodes"], path, "".join(some), which))
        for lc in ("C", "C.UTF-8"):
            if best["env"]["LC_ALL"] != lc:
                new = {**best, "env": {**best["env"], "LC_ALL": lc}}
                if self.differs(new)[0][:1] == kinds[0]:
                    best = new
                    break
        return best


def blur(s):
    return re.sub(r"'[^']*'|\"[^\"]*\"|\d+|‘[^’]*’", "_", s)


# A program is a list of nodes: a text, or (head, nodes, tail).
def source(prog):
    def lines(nodes):
        for n in nodes:
            if isinstance(n, str):
                yield n
            else:
                yield n[0]
                yield from lines(n[1])
                yield n[2]
    return prog.get("joint", "\n").join(lines(prog["nodes"])) + "\n"


def walk(nodes, path=()):
    for i, n in enumerate(nodes):
        yield path + (i,)
        if not isinstance(n, str):
            yield from walk(n[1], path + (i,))


def at(nodes, path):
    return nodes[path[0]] if len(path) == 1 else at(nodes[path[0]][1], path[1:])


def swap(nodes, path, new):
    i, n = path[0], nodes[path[0]] if path[0] < len(nodes) else None
    if len(path) == 1:
        return nodes[:i] + new + nodes[i + 1:]
    return nodes[:i] + [(n[0], swap(n[1], path[1:], new), n[2])] + nodes[i + 1:]


def put(nodes, path, new, which):
    n = at(nodes, path)
    return swap(nodes, path, [new] if isinstance(n, str) else [tuple(new if j == which else n[j] for j in range(3))])


def cut_node(nodes, path):
    try:
        n = at(nodes, path)
    except IndexError:
        return
    yield swap(nodes, path, [])
    if not isinstance(n, str):
        yield swap(nodes, path, n[1])


# ---------------------------------------------------------------- the report
def first(a, b):
    la, lb = a.split(b"\n"), b.split(b"\n")
    for i in range(max(len(la), len(lb))):
        x, y = la[i] if i < len(la) else None, lb[i] if i < len(lb) else None
        if x != y:
            j = next((j for j, (c, d) in enumerate(zip(x or b"", y or b"")) if c != d), min(len(x or b""), len(y or b"")))
            j = max(0, j - 50) if j > 100 else 0
            return f"line {i + 1}", x and x[j:j + 220], y and y[j:j + 220]
    return "", None, None


# What our commands do otherwise on purpose, as their pages say: the command, what such a difference shows, and why.
PURPOSE = (
    ("col", r"\\xcc", "a mark stays with its letter"),
    ("unzip|zipinfo|zip", "#U", "the true names in every locale"),
    ("numfmt", r"\d\.\d", "the decimal number that is written is rounded"),
    ("sed", r"\\xff", "a part of a character has no capital"),
    ("file", "OpenPGP|Public Key", "a name for random bytes"),
    ("dc", "dc: dc:", "the name of the program comes once"),
    ("col", "theirs: b''", "the last line can lack its end"),
    (r"[a-z]\w*", r"Usage: [^|]*ours: b\"(Try '|\w+: )", "a plain message about wrong use"),
)


# The commands that count the columns and characters of UTF-8 in every locale. Debian's other commands with these of ours do what ours do.
COLUMNS = ("fold", "expand", "unexpand", "pr", "rev", "colrm")


def purpose(box, prog, kinds, a, b):
    """Why a difference is on purpose, if it is."""
    r = record(prog, kinds, a, b)
    shown = "\n".join(r["diff"])
    if prog["kind"] == "sed" and kinds == "T" and a["status"] in (1, 2, 4):
        return "a script with an error makes no file"
    sizes = lambda x: {n: v[:2] if isinstance(v, tuple) else v for n, v in x["tree"].items()}
    lines = lambda x: [re.sub(rb"(line |err )\d+", rb"\1N", x[n]) for n in ("out", "err")]
    if prog["argv"][0].endswith("bash") and "T" not in kinds and a["status"] == b["status"] and lines(a) == lines(b):
        return "the numbers of the lines after a pipeline in a group"
    if prog["kind"] == "awk" and "X" not in kinds and "E" not in kinds and sorted(a["out"]) == sorted(b["out"]):
        text = source(prog)
        if re.search(r'\|\s*"', text) and sizes(a) == sizes(b):
            return "whole lines go out before those of a command"
        if re.search(r"\bin\s+\w+\)", text) and sizes(a) == sizes(b):
            return "the order of a loop over an array"
    text = source(prog)
    if prog["argv"][0].endswith("bash") and re.search(r"(declare|local|typeset) -\w*A", text) and not set(kinds) & set("HPXE") and sorted(a["out"]) == sorted(b["out"]):
        if sizes(a) == sizes(b):
            return "the order of an associative array"
    alike = lambda c: all(c.get(n) == b.get(n) for n in {*c, *b} - {"used", "step"})
    if re.search(rf"(?<![\w./-])({'|'.join(COLUMNS)})(?![\w./])", text) and "P" not in kinds:
        if alike(box.both({**prog, "env": {**prog["env"], "PATH": "/p/ours:" + prog["env"]["PATH"]}}, "t")[0]):
            return "columns and characters of UTF-8 in every locale"
    if prog["env"]["LC_ALL"] != "C" and re.search(r"\b(read|mapfile|readarray)\b", text) and alike(box.both({**prog, "env": {**prog["env"], "LC_ALL": "C"}}, "t")[0]):
        return "a new line ends a line also after bytes that are no character"
    return next((why for name, what, why in PURPOSE if re.search(rf"(?<![\w./-])({name})(?![\w./])", r["culprit"]) and re.search(what, shown)), None)


def record(prog, kinds, a, b):
    out = {"kinds": kinds, "id": prog["id"], "run": f"{os.path.basename(prog['argv'][0])} {' '.join(prog['argv'][1:])}", "lc": prog["env"]["LC_ALL"], "tz": prog["env"]["TZ"], "folder": prog["folder"], "text": source(prog), "diff": []}
    if a["status"] != b["status"]:
        out["diff"].append(f"status {a['status']} | ours {b['status']}")
    steps = [b["step"]] if b["step"] else []
    for n in steps + ["out", "err"]:
        if a.get(n) != b.get(n):
            where, x, y = first(a.get(n, b""), b.get(n, b""))
            out["diff"] += [f"{'step ' + n if n.isdigit() else n} {where} theirs: {x!r}", f"{'step ' + n if n.isdigit() else n} {where}   ours: {y!r}"]
    for n in sorted(set(a["tree"]) | set(b["tree"])):
        if a["tree"].get(n) != b["tree"].get(n) and len(out["diff"]) < 12:
            out["diff"] += [f"tree {n!r}", f"   theirs {str(a['tree'].get(n))[:400]}", f"     ours {str(b['tree'].get(n))[:400]}"]
    culprit = ""
    if b["step"]:
        culprit = next((l for l in source(prog).split("/n/tee -p /s/") if l.startswith(b["step"] + " ")), "")
        culprit = source(prog).split(f"/n/tee -p /s/{b['step']} ")[0].rsplit("/s/", 1)[-1]
    words = re.findall(r"(?<![\w./-])[a-z][a-z0-9_-]+(?![\w/.])", culprit or source(prog))
    names = [w for w in words if os.path.exists("/usr/bin/" + w)] if prog["kind"] in ("pipe", "script") else re.findall(r"\b[a-z]\w+\b", source(prog))
    out["culprit"] = culprit or source(prog)
    message = blur(out["diff"][-2] + "/" + out["diff"][-1])[:150] if kinds[0] in "E" and len(out["diff"]) > 1 else ""
    out["group"] = f"{prog['kind']} {kinds[0]} {' '.join(dict.fromkeys(names))[:60] or blur(source(prog))[:60]} {message}".strip()
    return out


def work(job):
    kinds_of, seed, count, number, ours, show = job
    box, groups, stats, slow = Box(number, ours), {}, collections.Counter(), []
    shrunk = 0
    for i in range(count):
        kind = kinds_of[i % len(kinds_of)]
        prog = text.program(kind, seed, number, i)
        stats[kind] += 1
        try:
            kinds, a, b = box.differs(prog)
            stats["ended by the limit in Debian's"] += a["status"] == "hang"
            if b["used"] > 2 * a["used"] + 0.1 and a["status"] == b["status"]:
                slow.append((round(a["used"], 2), round(b["used"], 2), prog["id"], source(prog)))
            if not kinds:
                continue
            if any(not box.steady(prog) for _ in range(4 if kinds == "E" else 2)) or not (again := box.differs(prog))[0] or again[0][0] != kinds[0]:
                stats["unsteady " + kind] += 1
                continue
            if why := purpose(box, prog, kinds, a, b):
                stats[f"on purpose ({why})"] += 1
                continue
            stats["differ " + kind] += 1
            small = prog
            if shrunk < show:
                shrunk += 1
                small = box.shorten(prog, kinds, b["step"])
                k, a, b = box.differs(small)
                if not k or not box.steady(small):
                    small, (k, a, b) = prog, box.differs(prog)
                kinds = k or kinds
            new = record(small, kinds, a, b)
            groups.setdefault(new["group"], []).append(new)
        except Exception as e:
            stats["broken"] += 1
            print(f"broken: {prog['id']}: {e!r}", file=sys.stderr, flush=True)
            box = Box(number, ours)
    return stats, groups, slow


def main():
    args = sys.argv[1:]
    value = lambda name, other: args[args.index(name) + 1] if name in args else other
    ours = None if "--self" in args else os.environ.get("OURS", "/ours")
    os.makedirs(NEUTRAL, exist_ok=True)
    for d in ("/w", "/p", "/s", "/n"):
        os.makedirs(d, exist_ok=True)
    for n in ("tee", "gzip", "xz", "zstd", "bzip2"):
        if not os.path.exists(f"{NEUTRAL}/{n}"):
            shutil.copy("/usr/bin/" + n, NEUTRAL)
    os.sched_setaffinity(0, range(min(6, os.cpu_count())))
    if args[0] == "--try" or "--only" in args:
        if args[0] == "--try":
            prog = text.wrap("script", [open(args[1], encoding="utf-8").read().rstrip("\n")], args[2] if len(args) > 2 else "bash", args[3] if len(args) > 3 else "C.UTF-8", int(os.environ.get("FOLDER", 1)), args[1])
        else:
            number, i = value("--only", "").split("/")
            kinds_of = text.KINDS if args[0] == "all" else [args[0]]
            prog = text.program(kinds_of[int(i) % len(kinds_of)], int(args[1]), int(number), int(i))
        box = Box(f"try{os.getpid()}", ours)
        kinds, a, b = box.differs(prog)
        if kinds and "--short" in args:
            prog = box.shorten(prog, kinds, b["step"])
            kinds, a, b = box.differs(prog)
        if args[0] != "--try":
            print(source(prog))
        print("differs:", kinds or "no", "" if not kinds or box.steady(prog) else "(and Debian's from run to run)", f"seconds {a['used']:.2f} ours {b['used']:.2f}")
        if kinds:
            print("\n".join(record(prog, kinds, a, b)["diff"]))
        if not kinds or "-v" in args:
            for x in (a, b) if "-v" in args else (a,):
                print(f"status {x['status']}\n{x['out'].decode('utf-8', 'backslashreplace')[:6000]}\n-- err\n{x['err'].decode('utf-8', 'backslashreplace')[:2000]}")
        shutil.rmtree(box.home, ignore_errors=True)
        return
    kind, seed, count = args[0], int(args[1]), int(args[2])
    jobs, began = int(value("--jobs", 4)), time.time()
    kinds_of = text.KINDS if kind == "all" else [kind]
    with Pool(jobs) as pool:
        results = pool.map(work, [(kinds_of, seed, -(-count // jobs), n, ours, int(value("--show", 60))) for n in range(jobs)], chunksize=1)
    stats, groups, slow = collections.Counter(), {}, []
    for s, g, l in results:
        stats += s
        slow += l
        for name, records in g.items():
            groups.setdefault(name, []).extend(records)
    ranked = sorted(groups.items(), key=lambda g: (ORDER.index(g[1][0]["kinds"][0]), -len(g[1])))
    lines = [f"{kind}: seed {seed}: {', '.join(f'{n} {v}' for n, v in sorted(stats.items()))}; {len(ranked)} groups, {time.time() - began:.0f} s"]
    for name, records in ranked:
        r = min(records, key=lambda r: len(r["text"]))
        lines += ["", f"{len(records)} x {name}", f"  [{r['run']}  {r['lc']} {r['tz']} folder {r['folder']} id {r['id']} {r['kinds']}]", *("  | " + l for l in r["text"].rstrip("\n").split("\n")), *("    " + d for d in r["diff"])]
    lines += ["", f"{len(slow)} programs for which ours took more than twice the time, and a tenth of a second more:"]
    lines += [f"  {a} {b} {i} {t[:300]!r}" for a, b, i, t in sorted(slow, key=lambda s: s[0] / s[1])[:40]]
    with open(value("--out", "/dev/stdout"), "w", encoding="utf-8", errors="backslashreplace") as f:
        f.write("\n".join(lines) + "\n")
    if "--out" in args:
        print(lines[0])
        with open(value("--out", "") + ".json", "w") as f:
            json.dump([r for g in groups.values() for r in g], f)


if __name__ == "__main__":
    main()
