"""What the two generators share: texts from templates, the calls of the kernel, and the report.

In a template, ‹a¦b¦c› is one of a, b, and c, ‹2-9› is a number, ‹name› is what G says for the name, and ⏎ ends a line.
An entry that stands several times is taken more often.
"""
import collections, ctypes, functools, json, os, pickle, re, struct, subprocess, sys, time

ORDER = "HPTKXOE"  # hang, panic, tree, kernel (processes, network, and disks), status, output, messages
G = {}


# ---------------------------------------------------------------- templates
@functools.lru_cache(None)
def parse(template):
    parts, options, stack = [], None, []
    for piece in re.split("([‹¦›])", template.replace("⏎", "\n")):
        if piece == "‹":
            stack.append((parts, options))
            parts, options = [], []
        elif piece == "¦" and stack:
            options.append(parts)
            parts = []
        elif piece == "›":
            options.append(parts)
            (parts, above), done = stack.pop(), options
            parts.append(tuple(done))
            options = above
        elif piece:
            parts.append(piece)
    return parts


def x(r, template):
    return fill(r, parse(template))


def fill(r, parts):
    out = []
    for p in parts:
        if isinstance(p, str):
            out.append(p)
        elif len(p) == 1 and len(p[0]) == 1 and isinstance(p[0][0], str):
            name = p[0][0]
            g = G.get(name)
            if g is None:
                low, high = name.rsplit("-", 1)
                out.append(str(r.randint(int(low), int(high))))
            else:
                out.append(x(r, r.choice(g)) if isinstance(g, list) else x(r, g) if isinstance(g, str) else g(r))
        else:
            out.append(fill(r, r.choice(p)))
    return "".join(out)


def lines_of(text):
    """Weighted templates, one in a line: `3 TEXT` stands three times."""
    out = []
    for l in text.strip("\n").split("\n"):
        m = re.match(r"(\d+) (.*)", l)
        out += [m[2]] * int(m[1]) if m else []
    return out


# ---------------------------------------------------------------- the kernel
libc = ctypes.CDLL(None, use_errno=True)
NEWNS, NEWUTS, NEWIPC, NEWPID, NEWNET = 0x20000, 0x4000000, 0x8000000, 0x20000000, 0x40000000
RDONLY, NOSUID, NODEV, NOEXEC, REMOUNT, NOATIME, BIND, REC, PRIVATE = 1, 2, 4, 8, 32, 0x400, 0x1000, 0x4000, 0x40000


def check(result, what):
    if result:
        raise OSError(ctypes.get_errno(), f"{what}: {os.strerror(ctypes.get_errno())}")


def mount(source, target, kind=None, flags=0, data=None):
    check(libc.mount(source.encode(), target.encode(), kind and kind.encode(), flags, data and data.encode()), f"mount {target}")


def unshare(flags):
    """Namespaces of one's own, in which no mount reaches the others."""
    check(libc.unshare(flags), "unshare")
    if flags & NEWNS:
        mount("none", "/", None, REC | PRIVATE)


def send(fd, what):
    data = pickle.dumps(what)
    data = struct.pack("I", len(data)) + data
    while data:
        data = data[os.write(fd, data):]


def get(fd):
    def read(n):
        data = b""
        while len(data) < n:
            part = os.read(fd, n - len(data))
            if not part:
                raise EOFError
            data += part
        return data
    return pickle.loads(read(struct.unpack("I", read(4))[0]))


# ---------------------------------------------------------------- what differs
def opened(data, command, depth=0):
    """What a packed file holds: the packed bytes of two programs may differ. COMMAND gives the call of a tool."""
    tool = next((t for m, t in ((b"\x1f\x8b", "gzip"), (b"\xfd7zXZ", "xz"), (b"\x28\xb5\x2f\xfd", "zstd"), (b"BZh", "bzip2")) if data.startswith(m)), None)
    if tool and depth < 3:
        p = subprocess.run([*command(tool), "-dc"], input=data, capture_output=True)
        return b"PACKED " + opened(p.stdout[:1 << 24], command, depth + 1) + p.stderr
    return data


def first(a, b):
    """The first line in which two texts differ: its number, and both lines near that place."""
    la, lb = a.split(b"\n"), b.split(b"\n")
    for i in range(max(len(la), len(lb))):
        v, w = la[i] if i < len(la) else None, lb[i] if i < len(lb) else None
        if v != w:
            j = next((j for j, (c, d) in enumerate(zip(v or b"", w or b"")) if c != d), min(len(v or b""), len(w or b"")))
            j = max(0, j - 50) if j > 100 else 0
            return f"line {i + 1}", v and v[j:j + 220], w and w[j:j + 220]
    return "", None, None


def crashed(ours, theirs, errors):
    """Whether our program ended by a fault of its own, and Debian's did not."""
    return b"panicked at" in errors or ours in (-6, -11, 134, 139) and ours != theirs


def fewer(pieces, holds):
    """Take away runs of the pieces, long ones first, as long as what is left HOLDS."""
    size = max(1, len(pieces) // 2)
    while size:
        i = 0
        while i < len(pieces):
            some = pieces[:i] + pieces[i + size:]
            if some and holds(some):
                pieces = some
            else:
                i += size
        size //= 2
    return pieces


# ---------------------------------------------------------------- the command line and the report
class Arguments:
    """KIND SEED COUNT, and options with or without a value."""

    def __init__(self, args):
        self.all = args

    def __contains__(self, name):
        return name in self.all

    def get(self, name, other):
        return self.all[self.all.index(name) + 1] if name in self.all else other


def report(args, title, stats, groups, began, form, more=()):
    """Write the groups of differences, grave ones and large ones first. FORM gives the lines of the shortest one."""
    ranked = sorted(groups.items(), key=lambda g: (ORDER.index(g[1][0]["kinds"][0]), -len(g[1])))
    lines = [f"{title}: {', '.join(f'{n} {v}' for n, v in sorted(stats.items()))}; {len(ranked)} groups, {time.time() - began:.0f} s"]
    for name, records in ranked:
        lines += ["", f"{len(records)} x {name}", *form(records)]
    out = args.get("--out", "/dev/stdout")
    with open(out, "w", encoding="utf-8", errors="backslashreplace") as f:
        f.write("\n".join([*lines, *more]) + "\n")
    if "--out" in args:
        print(lines[0])
        with open(out + ".json", "w") as f:
            json.dump(groups, f, default=repr)


def together(results):
    """The counts and the groups of all workers."""
    stats, groups, rest = collections.Counter(), {}, []
    for s, g, *more in results:
        stats += s
        rest += more
        for name, records in g.items():
            groups.setdefault(name, []).extend(records)
    return stats, groups, rest


def broken(what, error):
    print(f"broken: {what}: {error!r}", file=sys.stderr, flush=True)
