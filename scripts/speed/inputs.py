"""Make every input of the speed comparison, the same bytes each time.

The text is the Rust source of Wonderland itself (userland/**/*.rs of the commit that was
measured). The binary is the start of /usr/bin/python3.13 of Debian. All else comes from
Python's random module with fixed seeds.
"""
import base64
import io
import os
import random
import re
import subprocess
import tarfile

MIB = 1 << 20
STAMP = 1_600_000_000
D = "/usr/bin/"


def write(name, data):
    with open(name, "wb") as f:
        f.write(data)


def names(name, entries):
    write(name, b"".join(os.fsencode(e) + b"\0" for e in entries))


def rust_sources(repo):
    """Each .rs file below userland, without build output, in byte order of the path."""
    found = []
    top = os.path.join(repo, "userland")
    for folder, dirs, files in os.walk(top):
        if folder == top and "target" in dirs:
            dirs.remove("target")
        found += [os.path.join(folder, f) for f in files if f.endswith(".rs")]
    return sorted((os.path.relpath(p, top), p) for p in found if not os.path.islink(p))


def log_lines(rng, count):
    weights = [1 / i for i in range(1, 50_001)]
    out = []
    for path in rng.choices(range(1, 50_001), weights=weights, k=count):
        out.append(b"client%06d - - [10/Oct/2000:13:55:%02d +0000] \"%s /articles/%d HTTP/1.1\" %d %d - \"reader/1.0\"\n"
                   % (rng.randrange(100000), rng.randrange(60), rng.choice([b"GET", b"POST"]), path,
                      rng.choice([200, 200, 304, 404]), rng.randrange(10000)))
    return b"".join(out)


def trees(rng):
    paths, sizes, dirs = [], {}, ["tree"]
    os.mkdir("tree")
    for i in range(1000):
        parent = "tree" if i % 5 == 0 else dirs[-1]
        dirs.append(f"{parent}/d{i}")
        os.mkdir(dirs[-1])
    for i in range(10_000):
        suffix = " café" if i % 317 == 0 else ""
        name = f"{dirs[i % 1000 + 1]}/f{i}{suffix}.rs"
        size = min(4 * MIB, int(rng.lognormvariate(7.625, 1.51)))
        line = f"let value = {i}; // command fixture\n".encode()
        write(name, (line * (size // len(line) + 1))[:size])
        paths.append(name)
        sizes[name] = size
        if i < 200:
            os.symlink(name.split("/")[-1], f"{dirs[i + 1]}/link{i}")
    for folder, count in (("wide", 20_000), ("medium", 2000)):
        os.mkdir(folder)
        for i in range(count):
            write(f"{folder}/f{i:06d}", b"")
    names("paths", paths)
    names("largest", sorted(paths, key=sizes.get, reverse=True)[:1000])
    names("first", paths[:2000])
    names("fork", paths[:500])
    names("nested", [f"dst/{i}/a/b" for i in range(5000)])
    names("new", [f"dst/{i}" for i in range(20_000)])
    stamp_all("tree", "wide", "medium")
    subprocess.run([D + "cp", "-a", "tree", "tree.b"], check=True)
    for name in rng.sample(paths, 200):
        with open(name.replace("tree/", "tree.b/", 1), "ab") as f:
            f.write(b"\nchanged\n")
    stamp_all("tree.b")
    subprocess.run([D + "tar", "--sort=name", "-cf", "tree.tar", "tree"], check=True)
    with open("tree.tar.gz", "wb") as f:
        subprocess.run([D + "gzip", "-n", "-6", "-c", "tree.tar"], stdout=f, check=True)
    with open("checks", "wb") as f, open("paths", "rb") as p:
        subprocess.run([D + "xargs", "-0", D + "sha256sum"], stdin=p, stdout=f, check=True)


def stamp_all(*tops):
    for top in tops:
        for folder, dirs, files in os.walk(top, topdown=False):
            for f in files + dirs:
                os.utime(os.path.join(folder, f), (STAMP, STAMP), follow_symlinks=False)
        os.utime(top, (STAMP, STAMP))


def generate(repo):
    sources = rust_sources(repo)
    text, archive = bytearray(), io.BytesIO()
    with tarfile.open(fileobj=archive, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for name, path in sources:
            with open(path, "rb") as f:
                data = f.read()
            if len(text) < 16 * MIB:
                text += data + b"\n"
            if archive.tell() < 4 * MIB:
                info = tarfile.TarInfo(name)
                info.size, info.mode, info.mtime = len(data), 0o644, 0
                tar.addfile(info, io.BytesIO(data))
            target = os.path.join("src", name)
            os.makedirs(os.path.dirname(target), exist_ok=True)
            write(target, data)
    stamp_all("src")
    subprocess.run([D + "tar", "--sort=name", "-cf", "src.tar", "src"], check=True)
    source = bytes(text[:16 * MIB - 1] + b"\n").replace(b"\0", b" ")
    write("source", source)
    write("tar", archive.getvalue())
    with open("/usr/bin/python3.13", "rb") as f:
        write("binary", f.read(4 * MIB))
    write("random", random.Random(472).randbytes(4 * MIB))
    rng = random.Random(507)
    write("hex", rng.randbytes(3_000_000).hex().encode())
    write("dna", rng.randbytes(6_000_000).translate(bytes(b"ACGT"[i % 4] for i in range(256))))
    write("decimal", b"".join(b"%09d %09d\n" % (rng.randrange(10**9), rng.randrange(10**9))
                              for _ in range(300_000)))

    rng = random.Random(534)
    tokens = sorted(set(re.findall(rb"[a-zA-Z_][a-zA-Z_0-9]+", source)))
    write("patterns", b"".join(t + b"\n" for t in rng.sample(tokens, 1000)))
    words = rng.choices(tokens, weights=[1 / i for i in range(1, len(tokens) + 1)], k=400_000)
    write("words", b"\n".join(words) + b"\n")
    write("words.sorted", b"\n".join(sorted(words)) + b"\n")
    lines = source.split(b"\n")
    eligible = [i for i, line in enumerate(lines) if line.strip()]
    for i in rng.sample(eligible, len(lines) // 100):
        lines[i] = (b"X" if lines[i][:1] != b"X" else b"Y") + lines[i][1:]
    write("pair", b"\n".join(lines))
    write("log", log_lines(rng, 125_000))
    write("biglog", log_lines(rng, 600_000))
    csv, dates, left, right = [], [], [], []
    for i in range(250_000):
        day = b"2020-%02d-%02d" % (rng.randint(1, 12), rng.randint(1, 28))
        if i < 50_000:
            dates.append(day + b"\n")
        category = rng.choice([b"red", b"blue", b"gold", b"green"])
        csv.append(b"%d,%d.%02d,%s,%s,name%d,short text\n"
                   % (i, rng.randrange(1000), rng.randrange(100), day, category, rng.randrange(10000)))
        left.append(b"%06d,%s\n" % (i, day))
        right.append(b"%06d,%s\n" % (i, category))
    for name, rows in (("csv", csv), ("dates", dates), ("left", left), ("right", right)):
        write(name, b"".join(rows))
    write("nums", b"".join(b"%d\n" % rng.randrange(-10**7, 10**7) for _ in range(400_000)))
    alphabet = "aAbBcC éèêñåαβγЯБЖ語字界🙂🌱\n"
    write("utf8", "".join(rng.choices(alphabet, k=1_500_000)).encode())
    big = rng.randbytes(64 * MIB)
    write("big", big)
    write("big.copy", big[:-1] + bytes([big[-1] ^ 1]))
    write("raw", big[:16 * MIB])
    write("encoded", base64.encodebytes(big[:16 * MIB]))
    write("tiny", b"tiny file\n")
    write("REF", b"")
    os.utime("REF", (1_262_347_200, 1_262_347_200))
    trees(rng)
