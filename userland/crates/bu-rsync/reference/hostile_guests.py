#!/usr/bin/env python3
"""Clients that mean harm, at a daemon that serves others meanwhile: hostile_guests.py FIRST COUNT PROGRAM HOSTILE [WIDTH [SILENT]]

PROGRAM is the daemon, and HOSTILE the example of userland/rsync with that name. WIDTH clients (50) come at a time, and
beside them good ones copy in both directions without a pause. SILENT more (none) stay connected from four other addresses
and stop talking somewhere ahead of a copy; the daemon has to end each, and a new one takes its place. Somebody on the daemon's computer changes a folder of the
modules for a link that leads out of them all the while. The daemon must serve the good ones, leave what is outside
of the modules alone and untold, not grow, and still be there at the end.

It needs root, in a container. A client ends well here when it is refused, so what counts is what the daemon does.
"""
import concurrent.futures
import os
import random
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

from hostile_copies import build, memory, seen

SECRET = b"what nobody may read"
# Paths of a client. All but the last few lead somewhere else than into the module, or try to.
OUT = ["../outside", "../../outside", "/../outside", "way", "way/d", "turns", "turns/d", "to/way", "./../../../../etc", "/etc", "to/../../outside", "d",
       "to/d", ".p", "/to", ""]
WORDS = ["--backup --backup-dir=OUT", "--backup --suffix=/../x", "--partial --partial-dir=OUT", "--temp-dir=OUT", "--link-dest=OUT", "--copy-dest=OUT",
         "--compare-dest=OUT", "--inplace", "--append", "--delete-during", "--delete-after --force", "--delay-updates", "--mkpath", "--fuzzy", "--sparse",
         "--remove-source-files", "--files-from=OUT --from0", "--files-from=OUT/secret", "--files-from=-", "--log-file=OUT/log", "--copy-links",
         "--copy-dirlinks", "--keep-dirlinks", "--copy-unsafe-links", "--write-devices", "--copy-devices", "--insecure-links", "--fake-super",
         "--super", "--usermap=*:0", "--groupmap=*:0", "--chown=0:0", "--iconv=utf8", "--compress-choice=zstd", "--compress-choice=zlib", "--max-alloc=1",
         "--max-alloc=8E", "--block-size=1", "--timeout=1", "--dry-run", "--no-munge-links", "--safe-links", "--only-write-batch=OUT/b", "--write-batch=OUT/b",
         "--read-batch=OUT/b", "--stats", "--numeric-ids", "--filter=._OUT/secret", "--checksum-choice=none", "--checksum-seed=1", "--delete-missing-args",
         "--ignore-missing-args", "--daemon", "--rsync-path=x", "--protocol=99", "--trust-sender", "--existing", "--bwlimit=1000", "--stop-after=1"]
LETTERS = ["-logDtpre.iLsfxCIvu", "-vvvlogDtpre.iLsfxCIvu", "-rle.iLsfxCIvu", "-logDtprHAXe.iLsfxCIvu", "-logDtprRcze.LsfxCIvu", "-nlogDtpre.iLsfxCIvu",
           "-logDtprSe.iLsfxCIvu", "-lde.LsfxCIvu", "-logDtpKre.iLsfxCIvu", "-logDtprLe.iLsfxCIvu", "-se.LsfxCIvu", "-logDtpryzye.is"]


def text(work, port):
    modules = {"open": "read only = no\n", "tame": "read only = no\nmunge symlinks = no\n", "jail": "read only = no\nuse chroot = yes\n",
               "read": "", "strict": "read only = no\nrefuse options = * !a !v !delete* !z\n", "less": "read only = no\nfilter = - /to/d/ - secret\n",
               "nobody": "read only = no\nuid = nobody\ngid = nogroup\n", "locked": "auth users = me\nsecrets file = %s/password\n" % work}
    out = [f"port = {port}\naddress = 127.0.0.1\nuid = 0\ngid = 0\nuse chroot = no\ntimeout = 20\nmax verbosity = 3\nreverse lookup = no\nlog file = {work}/log\n"]
    for name, more in {**modules, "well": "read only = no\n"}.items():
        out.append(f"[{name}]\npath = {work}/m/{name}\n{more}")
    return modules, "\n".join(out)


def command(r, hostile, port, number, modules):
    words = ["--server"]
    if r.random() < .5:
        words.append("--sender")
    words.append(r.choice(LETTERS))
    for _ in range(r.choice([0, 0, 1, 1, 2, 3])):
        words += r.choice(WORDS).replace("OUT", r.choice(OUT)).replace("_", " ").split(" ")
    module = r.choice(modules)
    paths = [module + "/" + r.choice(["to/", "from/", "", "to", "[a-z]*/", *OUT]) for _ in range(r.choice([1, 1, 1, 2]))]
    return [hostile, f"seed:{number}", "--guest", str(port), module, *words, ".", *paths]


def turn(places, stop):
    """Make the folder `turns` of each module a link that leads out of it, and a folder again, without an end."""
    while not stop.is_set():
        for place in places:
            for link in (True, False):
                new = place + "/new"
                try:
                    if link:
                        os.symlink("../../outside", new)
                        os.rename(place + "/turns", place + "/turned")
                    else:
                        os.rename(place + "/turned", new)
                        os.unlink(place + "/turns")
                    os.rename(new, place + "/turns")
                except OSError:
                    # A client may have taken something away. All is made anew.
                    for name in ("new", "turned", "turns"):
                        way = f"{place}/{name}"
                        if os.path.islink(way) or os.path.isfile(way):
                            os.unlink(way)
                        elif os.path.isdir(way):
                            shutil.rmtree(way, ignore_errors=True)
                    os.makedirs(place + "/turns/d", exist_ok=True)


def good(program, port, work, n, stop, times, wrong):
    """Copy to the daemon and back until STOP."""
    mine = f"{work}/good{n}"
    shutil.copytree(f"{work}/source", mine)
    while not stop.is_set():
        start = time.monotonic()
        for args in (["-a", "--delete", mine + "/", f"rsync://127.0.0.1:{port}/well/{n}/"], ["-a", f"rsync://127.0.0.1:{port}/well/{n}/", f"{mine}.back/"]):
            run = subprocess.run([program, *args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, check=False)
            if run.returncode:
                wrong.append(f"a good client: {run.returncode} {run.stdout[-300:]}")
        if subprocess.run(["diff", "-r", mine, f"{mine}.back"], check=False).returncode:
            wrong.append("a good client got something else")
        shutil.rmtree(f"{mine}.back", ignore_errors=True)
        times.append(time.monotonic() - start)


def silent(port, n, stop, held, wrong):
    """Connect, say a part of what a client says, and wait for the end, until STOP."""
    said = [b"", b"@RSYNCD: 32.0 sha512", b"@RSYNCD: 32.0 sha512\n", b"@RSYNCD: 32.0 sha512\nopen\n", b"@RSYNCD: 32.0 sha512\nopen\n--server\0--sender\0"][n % 5]
    while not stop.is_set():
        with socket.socket() as one:
            one.settimeout(1)
            try:
                one.bind((f"127.0.0.{2 + n % 4}", 0))
                one.connect(("127.0.0.1", port))
                start = time.monotonic()
                one.sendall(said)
                while not stop.is_set():
                    try:
                        if not one.recv(1000):
                            break
                    except TimeoutError:
                        pass
            except OSError as error:
                wrong.append(f"a silent client: {error}")
                return
        if not stop.is_set():
            held.append(time.monotonic() - start)


def main():
    first, count, program, hostile = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3], sys.argv[4]
    width = int(sys.argv[5]) if len(sys.argv) > 5 else 50
    quiet = int(sys.argv[6]) if len(sys.argv) > 6 else 0
    work = tempfile.mkdtemp(prefix="guests.")
    os.chmod(work, 0o755)
    os.makedirs(work + "/m/outside/d")
    for name in ("secret", "d/x"):
        with open(f"{work}/m/outside/{name}", "wb") as out:
            out.write(SECRET)
    os.makedirs(work + "/source/d")
    for n in range(40):
        with open(f"{work}/source/d/{n}", "wb") as out:
            out.write(random.Random(n).randbytes(n * 1000))
    with open(work + "/password", "w", encoding="utf-8") as out:
        out.write("me:open sesame\n")
    os.chmod(work + "/password", 0o600)
    with socket.socket() as one:
        one.bind(("127.0.0.1", 0))
        port = one.getsockname()[1]
    modules, conf = text(work, port)
    with open(work + "/conf", "w", encoding="utf-8") as out:
        out.write(conf)
    for name in [*modules, "well"]:
        os.makedirs(f"{work}/m/{name}")
        os.chdir(f"{work}/m/{name}")
        if name != "well":
            build()
            shutil.rmtree("outside")
            os.makedirs("turns/d")
            os.symlink("../outside", "way")
        if name == "nobody":
            subprocess.run(["chown", "-hR", "nobody:nogroup", "."], check=True)
    os.chdir(work)
    before, kept = seen("m/outside", "source"), seen("m/read/from", "m/read/to", "m/locked/from")
    with open("said", "wb") as said:
        daemon = subprocess.Popen([program, "--daemon", "--no-detach", "--config=conf"], stdin=subprocess.DEVNULL, stdout=said, stderr=said)
    for _ in range(100):
        with socket.socket() as one:
            if one.connect_ex(("127.0.0.1", port)) == 0:
                break
        time.sleep(.05)
    stop, times, wrong, peak, held = threading.Event(), [], [], [0], []

    def look():
        while not stop.is_set():
            peak[0] = max(peak[0], memory(program))
            time.sleep(.05)
    places = [f"{work}/m/{name}" for name in modules if name not in ("read", "locked")]
    helpers = [threading.Thread(target=turn, args=(places, stop)), threading.Thread(target=look)]
    helpers += [threading.Thread(target=good, args=(program, port, work, n, stop, times, wrong)) for n in range(3)]
    helpers += [threading.Thread(target=silent, args=(port, n, stop, held, wrong)) for n in range(quiet)]
    for helper in helpers:
        helper.start()
    told, late = [0], [0]

    def one(number):
        words = command(random.Random(number), hostile, port, number, list(modules))
        try:
            run = subprocess.run(words, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=60, check=False)
            if b"panicked" in run.stdout:
                wrong.append(f"{number}: the hostile client itself failed: {run.stdout[-300:]}")
        except subprocess.TimeoutExpired:
            late[0] += 1
            wrong.append(f"{number}: served for a minute: {' '.join(words[3:])}")
        told[0] += 1
    with concurrent.futures.ThreadPoolExecutor(width) as pool:
        list(pool.map(one, range(first, first + count)))
    stop.set()
    for helper in helpers:
        helper.join()
    after = seen("m/outside", "source")
    wrong += [f"outside: {path}: {before.get(path)} -> {after.get(path)}" for path in sorted({*before, *after}) if before.get(path) != after.get(path)]
    after = seen("m/read/from", "m/read/to", "m/locked/from")
    wrong += [f"read only: {path}" for path in sorted({*kept, *after}) if kept.get(path) != after.get(path)]
    # A secret that somebody read would be in one of the modules, or in the log.
    found = subprocess.run(["grep", "-rlF", SECRET.decode(), *[f"m/{name}" for name in modules], "log"], stdout=subprocess.PIPE, check=False).stdout
    wrong += [f"it told of {found}"] if found else []
    if daemon.poll() is not None:
        wrong.append(f"the daemon ended with {daemon.returncode}")
    with open("said", "rb") as out:
        said = out.read()
    if said:
        wrong.append(f"the daemon said {said[-600:]}")
    with open("log", "rb") as out:
        log = out.read()
    if any(b < 32 and b != 10 or b == 127 for b in log):
        wrong.append("the log has control characters")
    if peak[0] > 150:
        wrong.append(f"{peak[0]} MB")
    if held and not 10 < min(held) <= max(held) < 40:
        wrong.append(f"silent clients were held for {min(held):.1f} to {max(held):.1f} s")
    daemon.terminate()
    daemon.wait()
    for line in wrong[:20]:
        print("==", line)
    print("clients", told[0], "wrong", len(wrong), "good copies", len(times), f"the slowest {max(times, default=0):.2f} s, at most {peak[0]} MB", f"silent {quiet}, ended {len(held)} times")
    if wrong:
        print("the folder stays:", work)
    else:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
