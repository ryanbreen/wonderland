"""pam_setquota beside the module of that name in Debian's libpam. Each case gives a user quotas on a few
file systems, begins a session, and reads the quotas back from the kernel. Runs with python3, e2fsprogs,
and xfsprogs as root of a Debian whose kernel has quotas and that may mount:

    python3 quotas.py PAMTRY [PART OF A NAME]... [--show]"""
import ctypes
import os
import re
import struct
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import modules as M
from players import Debians, Log, Ours

C = ctypes.CDLL(None, use_errno=True)
QUOTACTL_FD, GET, SET = 443, 0x800007 << 8, 0x800008 << 8
PLACES = {"/home": "ext4", "/x": "xfs"}
UIDS = {"root": 0, "ann": 1000, "bob": 1001}


def quota(place, uid, new=None):
    """Limits: blocks hard and soft, files hard and soft."""
    fd = os.open(place, os.O_RDONLY)
    try:
        data = ctypes.create_string_buffer(72)
        if new:
            struct.pack_into("=8QI", data, 0, new[0], new[1], 0, new[2], new[3], 0, 0, 0, 5)
        if C.syscall(QUOTACTL_FD, fd, SET if new else GET, uid, data) < 0:
            return f"error {ctypes.get_errno()}"
        found = struct.unpack("=8QI", data.raw[:68])
        return f"{found[0]} {found[1]} {found[3]} {found[4]}"
    finally:
        os.close(fd)


CASES = []


def case(name, args, user="ann", before=(0, 0, 0, 0), do="", undo="", defs="UID_MIN 1000\n", steps="call o;call x"):
    CASES.append(dict(name=name, args=args, user=user, before=before, do=do, undo=undo, defs=defs, steps=steps))


B, I, HAS = "bsoftlimit=100 bhardlimit=200 ", "isoftlimit=30 ihardlimit=40 ", (900, 800, 700, 600)
ALL = B + I
case("home", ALL)
case("blocks", B)
case("files", I)
for one in ALL.split():
    case(f"only {one}", one)
    case(f"without {one}", ALL.replace(one, ""))
    case(f"without {one}, with fs", "fs=/x " + ALL.replace(one, ""))
case("nothing", "")
case("nothing but fs", "fs=/home")
case("nothing, fs missing", "fs=/none")
for fs in "/home", "/x", "/none", "/", "/home/", "/home/ann", "/x/dir", "/link", "", "/b", "home", "/dev/loop-h", "/dev/loop-x", "/n", "/dev/loop-n", "/gone", "tmpfs", "/hom", "/homes", "proc", "/proc":
    case(f"fs {fs}", f"fs={fs} " + ALL)
for had in (900, 800, 700, 600), (900, 800, 0, 0), (0, 0, 700, 600), (900, 0, 0, 0), (0, 800, 0, 0), (0, 0, 700, 0), (0, 0, 0, 600), (200, 100, 40, 30):
    for args, what in (ALL, "all"), (B, "blocks"), (I, "files"):
        for over in "", " overwrite=1":
            case(f"had {had}, {what}{over}", args + over, before=had)
for word in "0", "1", "2", "-1", "yes", "", "01", " 1", "1x":
    case(f"overwrite={word}", ALL + "overwrite=" + word, before=HAS)
case("overwrite", ALL + "overwrite", before=HAS)
for word in "0", "1", "2", "3", "x":
    case(f"debug={word}", ALL + "debug=" + word, before=HAS)
    case(f"debug={word}, overwrite", ALL + "overwrite=1 debug=" + word, before=HAS)
for start, end in ("", 0), (0, 0), (1000, ""), (1001, ""), (999, ""), (1000, 1000), (0, 999), (0, 1000), (0, 1001), (1001, 1000), (1001, 1001), ("", 999), ("", 1000), (1000, 0), ("-1", ""), ("x", ""), ("1000x", ""), ("0x3e8", ""), ("01750", ""), ("4294967295", ""), ("4294968296", ""), ("", "x"), ("", "-1"), ("", "4294967295"), ("", "4294968296"), (" 1000", " 1000"):
    case(f"from {start!r} to {end!r}", ALL + (f"startuid={start} " if start != "" else "") + (f"enduid={end}" if end != "" else ""))
for start, end in (1000, 1000), (999, 1000), (0, 1000), ("", 1000), (0, 999), (1, 999), (1, 1000), (500, 999), (1001, 1001), (1001, 1000), (1001, 1002):
    case(f"bob, from {start!r} to {end!r}", ALL + (f"startuid={start} " if start != "" else "") + f"enduid={end}", user="bob")
case("a user without a file on xfs", "fs=/x " + ALL, user="bob")
for user in "root", "bob", "nobody-here", "":
    case(f"user {user}", ALL, user=user)
    case(f"user {user}, all", ALL + "startuid=0", user=user)
for defs in "", "UID_MIN 1001\n", "UID_MIN 500\n", "UID_MIN\n", "UID_MIN x\n", "#UID_MIN 2000\n", "uid_min 2000\n", "UID_MIN\t1001 # x\n", "UID_MIN 2000\nUID_MIN 100\n", "UID_MIN=2000\n", "SYS_UID_MIN 100\nUID_MIN 01777\n", None:
    case(f"login.defs {defs!r}", ALL, defs=defs)
case("login.defs and startuid", ALL + "startuid=1000", defs="UID_MIN 2000\n")
for word in "0", "-1", "x", "", "1x", "01", "010", "0x10", "18446744073709551615", "18446744073709551616", "9223372036854775807", "9223372036854775808", " 5", "+5", "5 ", "1k", "1.5", "4503599627370496", "18014398509481983", "18014398509481984":
    for one in "bhardlimit", "ihardlimit", "bsoftlimit":
        case(f"{one}={word}", re.sub(one + r"=\d+", f"[{one}={word}]", ALL), before=(9, 8, 7, 6), do="")
        CASES[-1]["args"] += " overwrite=1"
case("soft above hard", "bsoftlimit=200 bhardlimit=100 isoftlimit=40 ihardlimit=30")
case("both 0", "bsoftlimit=0 bhardlimit=0 isoftlimit=0 ihardlimit=0")
case("both 0, had", "bsoftlimit=0 bhardlimit=0 isoftlimit=0 ihardlimit=0 overwrite=1", before=HAS)
case("blocks 0 and files, had", "bsoftlimit=0 bhardlimit=0 " + I + "overwrite=1", before=HAS)
case("blocks 0, had none", "bsoftlimit=0 bhardlimit=0")
case("twice the same word", ALL + "bsoftlimit=150 fs=/none fs=/home")
case("unknown word", ALL + "bogus")
case("unknown word with a value", ALL + "bogus=1")
case("unknown word alone", "bogus")
case("upper case", ALL.replace("bsoft", "BSOFT"))
case("silent", ALL, steps="call o silent;call x silent")
case("again", ALL, steps="call o;call o;call x")
case("home, another mount in it", ALL, do="mount --bind /x /home/ann", undo="umount /home/ann")
case("home, mounted twice", ALL, do="mount --bind /x /home", undo="umount /home")
case("home on no quota", ALL, do="mount --bind /n /home", undo="umount /home")
case("home is a link", ALL, do="mv /home/ann /home/ann.x; ln -s /x /home/ann", undo="rm /home/ann; mv /home/ann.x /home/ann")
case("home missing", ALL, do="mv /home/ann /home/ann.x", undo="mv /home/ann.x /home/ann")
case("home, a neighbor of a name that begins alike", ALL, do="mkdir -p /home/an; mount --bind /x /home/an", undo="umount /home/an")
# 0 is success, 14 is that the module has no say, and what else there is comes from it.
RULES = """session [success=1 ignore=ignore default=die] pam_setquota.so {}
session [default=die] pam_deny.so
session required pam_permit.so
"""
# The cases, and what ours says there instead.
MEANT = [
    (r"fs (/link|/dev/loop-[hx])$|a user without a file on xfs", r"[ox]=0 |/(home|x) (ann|bob) 200 100 40 30$", "a link leads to a file system too, and a user of XFS without a file has no limits yet"),
    (r"from |bob, from ", r"/home (ann|bob) 0 0 0 0$|[ox]=6 ", "nobody after enduid gets limits, and a number that is none fails the call"),
    (r"login.defs 'UID_MIN.*# x", r"/home ann 0 0 0 0$", "a comment behind the number is none of it"),
    (r"[bi](soft|hard)limit=", r"[ox]=6 |/home ann 9 8 7 6$", "a number that is none, or that the kernel has no room for, fails the call"),
    (r"home, |home (is|on|missing)", r"[ox]=[06] |/(x|home) ann 200 100 40 30$|/home ann 0 0 0 0$", "a home's file system is the one that it is on"),
]


def play(player, one, log):
    M.put("/etc/pam.d/t", RULES.format(one["args"]))
    M.put("/etc/login.defs", one["defs"])
    for place in PLACES:
        for uid in UIDS.values():
            if uid:
                quota(place, uid, (0, 0, 0, 0))
        quota(place, 1000, one["before"])
    os.system(one["do"])
    log.take()
    found = player.play([f"start t {one['user']}"] + one["steps"].split(";"), env={"PATH": "/usr/bin:/bin"})
    for place in PLACES:
        for name, uid in UIDS.items():
            found.append(f"{place} {name} {quota(place, uid)}")
    os.system(one["undo"])
    return found + ["log" + re.sub(r"\[\d+\]", "", re.sub(r"^(\d+ )?(python3|pamtry)", "", line)) for line in log.take()]


def prepare():
    def run(line):
        subprocess.run(line, shell=True, check=True)
    for path, text in {**M.BASE, "/etc/pam.d/other": "auth required pam_deny.so\n"}.items():
        M.put(path, text)
    run("mkdir -p /home /x /n /b /homes /disks; mount -t tmpfs tmpfs /disks; ln -sfn /home /link")
    run("cd /disks; truncate -s 64M h n; truncate -s 320M x; mkfs.ext4 -q -O quota -E quotatype=usrquota h; mkfs.ext4 -q n; mkfs.xfs -q x")
    for name, place, how in ("h", "/home", "usrquota"), ("n", "/n", "defaults"), ("x", "/x", "uquota"):
        run(f"d=$(losetup -f --show /disks/{name}); ln -sfn $d /dev/loop-{name}; mount -o {how} $d {place}")
    run("mount --bind /home /b; mkdir -p /x/dir /home/ann /home/bob; chown 1000:1000 /home/ann /x; echo '/dev/none /gone ext4 defaults 0 0' > /etc/fstab")


def main():
    show = "--show" in sys.argv
    program, *names = [arg for arg in sys.argv[1:] if arg != "--show"]
    prepare()
    log = Log()
    wrong = many = meant = 0
    for one in CASES:
        if names and not any(one["name"].startswith(name) for name in names):
            continue
        many += 1
        theirs = play(Debians(), one, log)
        if show:
            print(f"## {one['name']}: {one['args']}\n   " + "\n   ".join(line for line in theirs if not line.endswith(" 0 0 0 0")))
            continue
        ours = play(Ours(program), one, log)
        theirs, ours = [[line for line in lines if not line.startswith("log")] for lines in (theirs, ours)]
        if theirs == ours:
            continue
        own = [line for line in ours if line not in theirs]
        if any(re.match(names, one["name"]) and all(re.match(lines, line) for line in own) for names, lines, _ in MEANT):
            meant += 1
            continue
        wrong += 1
        print(f"## {one['name']}: {one['args']}")
        for lines, who in (theirs, "Debian"), (ours, "ours"):
            print("\n".join(f"   {who:6} {line}" for line in lines if line not in (ours if lines is theirs else theirs)))
    print(f"{many} cases, {wrong} differ, and {meant} on purpose")
    return wrong > 0


if __name__ == "__main__":
    sys.exit(main())
