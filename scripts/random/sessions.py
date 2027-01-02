"""Sessions of an administrator at random, run step by step on two systems that begin alike.

Each system is an image with a layer of its own above it, has its own processes, network, and accounts, and gets the
same steps at the same time. After each step the output, the messages, the status, the processes, and all files with
their rights are compared. What Debian's commands do otherwise in a second run is left out.
"""
import collections, ctypes, fcntl, hashlib, io, os, re, resource, shutil, signal, socket, stat, struct, subprocess, tarfile, time, zipfile
from multiprocessing import Pool

import common, sessions_text as text
from common import BIND, NEWIPC, NEWNET, NEWNS, NEWPID, NEWUTS, NODEV, NOEXEC, NOSUID, ORDER, PRIVATE, RDONLY, REC, REMOUNT
from common import check, first, get, libc, mount, send, unshare

ROOTS, ROOM = os.environ.get("ROOTS", "/roots"), os.environ.get("ROOM", "/t")
LIMIT = 12
crypt = ctypes.CDLL("libcrypt.so.1").crypt
crypt.restype = ctypes.c_char_p
# What root may do in a session: Docker's own list, and the network and the attributes of files.
CAPS = {0, 1, 3, 4, 5, 6, 7, 8, 9, 10, 12, 13, 18, 27, 29, 31}
DISKS = False  # with disks, root may mount too, which needs a virtual machine of its own


# ---------------------------------------------------------------- a system, seen from inside
def first_process(pipe, root, said):
    """Process 1 of a system: it has the folder `root` as /, and runs the steps that come through the pipe."""
    os.setsid()
    mount("proc", root + "/proc", "proc", NOSUID | NODEV | NOEXEC)
    mount(root + "/proc/sys", root + "/proc/sys", None, BIND)
    if not DISKS:
        mount("none", root + "/proc/sys", None, BIND | REMOUNT | RDONLY)
        mount(root + "/proc/sys/net", root + "/proc/sys/net", None, BIND)
        mount("none", root + "/proc/sys/net", None, BIND | REMOUNT)
    mount("/dev/null", root + "/proc/sysrq-trigger", None, BIND)
    mount("sysfs", root + "/sys", "sysfs", NOSUID | NODEV | NOEXEC | RDONLY)
    if DISKS:
        mount("/dev", root + "/dev", None, BIND | REC)
    else:
        mount("tmpfs", root + "/dev", "tmpfs", NOSUID, "mode=755,size=1m")
        for n in ("null", "zero", "full", "random", "urandom", "tty"):
            open(f"{root}/dev/{n}", "w").close()
            mount("/dev/" + n, f"{root}/dev/{n}", None, BIND)
        for n, to in (("fd", "/proc/self/fd"), ("stdin", "/proc/self/fd/0"), ("stdout", "/proc/self/fd/1"), ("stderr", "/proc/self/fd/2"), ("ptmx", "pts/ptmx")):
            os.symlink(to, f"{root}/dev/{n}")
        os.mkdir(root + "/dev/pts")
        mount("devpts", root + "/dev/pts", "devpts", NOSUID | NOEXEC, "newinstance,ptmxmode=0666,mode=0620,gid=5")
    libc.sethostname(b"server", 6)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        fcntl.ioctl(s, 0x8914, struct.pack("16sH14s", b"lo", 0x49, b""))
    here = os.open(said, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
    os.chdir(root)
    os.makedirs("mnt", exist_ok=True)
    check(libc.pivot_root(b".", b"mnt"), "pivot_root")
    os.chroot(".")
    check(libc.umount2(b"/mnt", 2), "umount")
    os.chdir("/")
    if not DISKS:
        for cap in range(41):
            if cap not in CAPS:
                libc.prctl(24, cap, 0, 0, 0)
    for what, most in ((resource.RLIMIT_AS, 1 << 29), (resource.RLIMIT_NPROC, 400), (resource.RLIMIT_FSIZE, 1 << 27), (resource.RLIMIT_CPU, LIMIT), (resource.RLIMIT_CORE, 0), (resource.RLIMIT_NOFILE, 1024)):
        resource.setrlimit(what, (most, most)) if not DISKS or what not in (resource.RLIMIT_AS, resource.RLIMIT_FSIZE) else None
    os.umask(0o022)
    signal.signal(signal.SIGALRM, lambda *_: (_ for _ in ()).throw(TimeoutError()))
    send(pipe, "ready")
    while True:
        try:
            what, *more = get(pipe)
        except EOFError:
            os._exit(0)
        send(pipe, run(here, *more) if what == "run" else processes())


def run(here, argv, env, where, given):
    pid = os.fork()
    if not pid:
        for s in (signal.SIGPIPE, signal.SIGXFSZ, signal.SIGINT, signal.SIGALRM):
            signal.signal(s, signal.SIG_DFL)
        os.setsid()
        r, w = os.pipe()
        fds = [r]
        if given:
            if os.fork() == 0:
                os.closerange(0, 3)
                os.close(r)
                try:
                    os.write(w, given)
                except OSError:
                    pass
                os._exit(0)
        else:
            fds = [os.open("/dev/null", os.O_RDONLY)]
        for name in ("out", "err"):
            fds.append(os.open(name, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_APPEND, 0o600, dir_fd=here))
        for n, fd in enumerate(fds):
            os.dup2(fd, n)
        os.closerange(3, 64)
        try:
            os.chdir(where)
        except OSError:
            os.chdir("/")
        if not DISKS:
            data = struct.pack("IIIIII", *([sum(1 << c for c in CAPS if c < 32)] * 3), *([sum(1 << c - 32 for c in CAPS if c > 31)] * 3))
            libc.capset(struct.pack("Ii", 0x20080522, 0), data)
        os.execve(argv[0], argv, env)
    status = "hang"
    signal.setitimer(signal.ITIMER_REAL, LIMIT)
    try:
        while True:
            one, code = os.wait()
            if one == pid:
                status = os.waitstatus_to_exitcode(code)
                break
    except TimeoutError:
        pass
    signal.setitimer(signal.ITIMER_REAL, 0)
    if status == "hang":
        for one in os.listdir("/proc"):
            if one.isdigit() and int(one) != 1:
                try:
                    os.kill(int(one), signal.SIGKILL)
                except OSError:
                    pass
    return status


def processes():
    """What runs besides process 1: the command, its user and groups, and how nice it is."""
    try:
        while os.waitpid(-1, os.WNOHANG)[0]:
            pass
    except ChildProcessError:
        pass
    out = []
    for n in os.listdir("/proc"):
        if not n.isdigit() or n == "1":
            continue
        try:
            with open(f"/proc/{n}/cmdline", "rb") as f:
                words = f.read().split(b"\0")[:-1]
            with open(f"/proc/{n}/status") as f:
                about = dict(l.rstrip("\n").split(":\t", 1) for l in f if ":\t" in l)
            if about["State"][0] == "Z":
                continue
            kept = os.readlink(f"/proc/{n}/cwd")
            if words and words[0].endswith(b"syslogd"):
                words = [w for w in words if w != b"-n"]
            if words and os.path.basename(words[0]) in (b"cron", b"atd"):  # where they wait, and as whom atd does, their pages say
                words, kept, about["Uid"], about["Gid"] = [w for w in words if w != b"-f"], "", "", ""
            out.append((os.path.basename(words[0]) if words else about["Name"].encode(), words[1:], about["Uid"], about["Gid"], about["Groups"].strip(), os.getpriority(os.PRIO_PROCESS, int(n)), kept))
        except (OSError, KeyError):
            pass
    return sorted(out, key=repr)


# ---------------------------------------------------------------- a system, seen from outside
def unlock(where):
    for d, folders, files in os.walk(where):
        for n in folders + files:
            path = os.path.join(d, n)
            if os.path.islink(path) or not (os.path.isdir(path) or os.path.isfile(path)):
                continue
            set_flags(path, 0)


def flags_of(path):
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    except OSError:
        return None
    try:
        return struct.unpack("i", fcntl.ioctl(fd, 0x80086601, b"\0" * 4))[0] & 0x70
    except OSError:
        return None
    finally:
        os.close(fd)


def set_flags(path, flags):
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
        try:
            fcntl.ioctl(fd, 0x40086602, struct.pack("i", flags))
        finally:
            os.close(fd)
    except OSError:
        pass


class System:
    def __init__(self, home, name, which, session):
        self.home, self.which = f"{home}/{name}", which
        self.up, self.root, self.said = (f"{self.home}/{d}" for d in ("up", "root", "said"))
        for d in ("up", "work", "root", "said"):
            os.makedirs(f"{self.home}/{d}")
        os.chmod(self.up, 0o755)
        mount("overlay", self.root, "overlay", 0 if DISKS else NODEV, f"lowerdir={ROOTS}/{which},upperdir={self.up},workdir={self.home}/work")
        text.prepare(session, self.root)
        self.began, self.cache, self.pid, self.images = time.time(), {}, None, {}
        mine, its = socket.socketpair()
        self.keeper = os.fork()
        if not self.keeper:
            try:
                mine.close()
                os.setpgid(0, 0)
                unshare(NEWNS | NEWPID | NEWNET | NEWIPC | NEWUTS)
                pid = os.fork()
                if pid:
                    os.waitpid(pid, 0)
                    os._exit(0)
                first_process(its.fileno(), self.root, self.said)
            except BaseException as e:
                common.broken(which, e)
            os._exit(1)
        its.close()
        self.pipe = mine
        get(mine.fileno())
        with open(f"/proc/{self.keeper}/task/{self.keeper}/children") as f:
            self.pid = int(f.read().split()[0])
        self.start = look(self)

    def end(self):
        try:
            os.kill(self.pid, signal.SIGKILL)
        except (OSError, TypeError):
            pass
        self.pipe.close()
        os.waitpid(self.keeper, 0)
        if DISKS:
            self.let_go()
        for _ in range(50):
            if libc.umount2(self.root.encode(), 0) == 0:
                break
            time.sleep(0.02)
        else:
            libc.umount2(self.root.encode(), 2)
        shutil.rmtree(self.home, ignore_errors=True)
        if os.path.lexists(self.home):
            unlock(self.home)
            shutil.rmtree(self.home, ignore_errors=True)

    def let_go(self):
        """The loop devices that still have a file of this system."""
        swaps = open("/proc/swaps").read()
        mine = os.stat(self.root).st_dev
        for n in os.listdir("/sys/block"):
            if not n.startswith("loop") or not os.path.exists(f"/sys/block/{n}/loop"):
                continue
            try:
                fd = os.open(f"/dev/{n}", os.O_RDONLY)
            except OSError:
                continue
            try:
                about = bytearray(232)
                fcntl.ioctl(fd, 0x4C05, about)
                if struct.unpack_from("Q", about)[0] == mine:
                    if f"/dev/{n} " in swaps:
                        libc.swapoff(f"/dev/{n}".encode())
                    fcntl.ioctl(fd, 0x4C01)
            except OSError:
                pass
            finally:
                os.close(fd)

    def begin(self, argv, env, where, given=b""):
        send(self.pipe.fileno(), ("run", argv, env, where, given))

    def result(self, blur):
        status = get(self.pipe.fileno())
        out = []
        for n in ("out", "err"):
            try:
                with open(f"{self.said}/{n}", "rb") as f:
                    out.append(blur(opened(f.read(1 << 22))))
            except FileNotFoundError:
                out.append(b"")
        return status, *out

    def processes(self):
        send(self.pipe.fileno(), ("ps",))
        return get(self.pipe.fileno())

    def network(self):
        """The state of the network, as Debian's commands show it in both."""
        kept = "/usr/bin/" if self.which == "t" else "/usr/lib/debian/bin/"
        nft = "/usr/sbin/nft" if self.which == "t" else "/usr/lib/debian/bin/nft"
        line = "; ".join(f"echo == {c}; {kept}ip {c}" for c in ("-d link", "addr", "route show table all", "-6 route show table all", "rule", "-6 rule", "neigh", "-6 neigh")) + f"; echo == nft; {nft} -n -s list ruleset"
        return self.ask(line)

    def disks(self):
        kept = "/usr/bin/" if self.which == "t" else "/usr/lib/debian/bin/"
        sbin = "/usr/sbin/" if self.which == "t" else kept
        seen = self.ask(f"echo == mounts; {kept}findmnt -rno TARGET,FSTYPE,OPTIONS | {kept}grep -F /mnt/")
        for image in ("a", "b", "c"):
            now = os.stat(f"{self.root}/srv/img/{image}.img") if os.path.exists(f"{self.root}/srv/img/{image}.img") else None
            key = now and (now.st_ino, now.st_mtime_ns, now.st_size)
            if now and self.images.get(image, (0,))[0] != key:  # what the originals find in it
                i = f"/srv/img/{image}.img"
                text = self.ask(f"{sbin}losetup -nO NAME -j {i} | {kept}grep -q . && echo busy || {{ {sbin}blkid -p -o export {i}; {sbin}sfdisk -d {i} 2>/dev/null; {sbin}dumpe2fs -h {i} 2>/dev/null | {kept}grep -v -i -E 'time|checked|checksum|lifetime|last|first error|hash seed|free|reserved blocks uid'; case $({sbin}blkid -p -o value -s TYPE {i}) in ext*) {sbin}e2fsck -fn {i} 2>&1 | {kept}tail -n +2;; vfat) {sbin}fsck.fat -n {i} 2>&1;; esac; }}")
                self.images[image] = (key, text)
            seen += b"== image %s\n" % image.encode() + (self.images[image][1] if now else b"gone")
        return seen

    def ask(self, line):
        dash = "/usr/bin/dash" if self.which == "t" else "/usr/lib/debian/bin/dash"
        self.begin([dash, "-c", line], {"PATH": "/usr/bin", "LC_ALL": "C"}, "/")
        status, out, err = self.result(lambda b: b)
        return re.sub(rb"(valid_lft|preferred_lft|expires|used|hello_timer|gc_timer|tcn_timer|topology_change_timer) +[\d./a-z]+", rb"\1 N", MAC.sub(b"MAC", out)) + err


def look(system):
    """What the steps changed: what the upper folder has, as the system itself sees it."""
    out, cache, stack = {}, system.cache, [b""]
    up, root = os.fsencode(system.up), os.fsencode(system.root)
    links = {}
    while stack:
        d = stack.pop()
        try:
            names = os.listdir(up + d)
        except OSError:
            continue
        for n in names:
            path = d + b"/" + n
            try:
                u = os.lstat(up + path)
            except OSError:
                continue
            try:
                s = os.lstat(root + path)
            except OSError:
                out[path] = None
                continue
            if stat.S_ISDIR(u.st_mode):
                stack.append(path)
            key = (s.st_ino, s.st_ctime_ns, s.st_mtime_ns, s.st_size, s.st_mode, s.st_nlink)
            if path in cache and cache[path][0] == key:
                out[path] = cache[path][1]
            else:
                out[path] = describe(root + path, s)
                if time.time() - s.st_ctime > 0.02:  # two changes within a tick of the clock have one time
                    cache[path] = (key, out[path])
            if s.st_nlink > 1 and not stat.S_ISDIR(s.st_mode):
                links.setdefault(s.st_ino, []).append(path)
    for some in links.values():
        for p in some:
            out[p] = {**out[p], "links": [x.decode("utf-8", "backslashreplace") for x in sorted(some)]}
    return out


def describe(path, s):
    kind = stat.S_IFMT(s.st_mode)
    out = {"mode": oct(s.st_mode), "owner": f"{s.st_uid}:{s.st_gid}", "time": s.st_mtime_ns, "nlink": s.st_nlink if kind != stat.S_IFDIR else None}
    try:
        names = [n for n in os.listxattr(path, follow_symlinks=False) if not n.startswith("trusted.")]
        if names:
            out["attributes"] = {n: os.getxattr(path, n, follow_symlinks=False) for n in sorted(names)}
            if b := out["attributes"].get("user.rsync.%stat"):  # the device of a file that is none is chance
                out["attributes"]["user.rsync.%stat"] = b if b[:2] in (b"20", b"60") else re.sub(rb" \d+,\d+ ", b" ", b)
                out["attributes"]["user.rsync.%stat"] = re.sub(rb"\d{8,}:\d{8,}", b"N:N", out["attributes"]["user.rsync.%stat"])
    except OSError:
        pass
    if kind == stat.S_IFREG:
        out["size"] = s.st_size
        if s.st_size > 1 << 16:
            out["holes"] = s.st_blocks * 512 < s.st_size // 2 if not path.endswith(b".img") else None
        with open(path, "rb") as f:
            data = opened(f.read(1 << 22)) if not path.endswith(b".img") else b"IMAGE"
            out["data"] = data if len(data) < 1 << 17 or b"ustar" in data[:600] else data[:1 << 14] + hashlib.sha1(data).digest()
    elif kind == stat.S_IFLNK:
        out["to"] = os.fsdecode(os.readlink(path))
    elif kind in (stat.S_IFCHR, stat.S_IFBLK):
        out["device"] = f"{os.major(s.st_rdev)}:{os.minor(s.st_rdev)}"
    if kind in (stat.S_IFREG, stat.S_IFDIR) and (flags := flags_of(path)):
        out["flags"] = oct(flags)
    return out


def opened(data):
    return common.opened(data, lambda tool: ["chroot", f"{ROOTS}/t", f"/usr/bin/{tool}"])


def members(data):
    """An archive as lines, one for each member: two programs write the same member with other headers."""
    data = data.removeprefix(b"PACKED ")
    try:
        if data[257:262] == b"ustar":
            out = []
            with tarfile.open(fileobj=io.BytesIO(data), format=tarfile.PAX_FORMAT) as t:
                for m in t:
                    more = {k: v for k, v in m.pax_headers.items() if v and k not in ("atime", "ctime", "mtime", "path", "linkpath", "size", "uid", "gid", "uname", "gname") and not k.startswith("GNU.sparse")}
                    what = t.extractfile(m).read() if m.isreg() else b""
                    out.append(f"{m.name!r} {m.type} {m.mode:o} {m.uid}:{m.gid} {m.uname}:{m.gname} {float(m.mtime):.0f} {m.size} {m.linkname!r} {m.devmajor},{m.devminor} {sorted(more.items())} {hashlib.sha1(what).hexdigest()}")
            return "\n".join(out).encode("utf-8", "backslashreplace")
        if data[:4] == b"PK\3\4":
            with zipfile.ZipFile(io.BytesIO(data)) as z:
                return "\n".join(sorted(f"{i.filename!r} {i.date_time} {i.external_attr:x} {i.file_size} {i.CRC:x}" for i in z.infolist())).encode("utf-8", "backslashreplace")
    except Exception:
        pass
    return None


# ---------------------------------------------------------------- two systems and a session
HASH = re.compile(rb"\$(?:y|gy|7|6|5|1|2[aby])\$[^:\s'\"]+")
DAYS = rb"(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun)"
MONTHS = rb"(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)"
CLOCK = re.compile(rb"(\d\d):(\d\d)(?::(\d\d)([.,]\d+)?)?(?![\d:])")
MAC = re.compile(rb"(?<![0-9a-f:])(?!02:00|00:00|ff:ff|01:)(?:[0-9a-f]{2}:){5}[0-9a-f]{2}(?![0-9a-f:])|(?<=8000\.)[0-9a-f]{12}|fe80::[0-9a-f]{1,4}:[0-9a-f]{1,2}ff:fe[0-9a-f:]+")
SECONDS = re.compile(rb"(?<![\d.])(1[78]\d{8})(\.\d+)?(?!\d)")


class Blur:
    """It puts the same word for what is another in each run: the salt of a password, a time of now, and a number of a process."""
    known = {}

    def __init__(self, words):
        self.words = words

    def password(self, m):
        h = m[0]
        key = (h, self.words)
        if key not in self.known:
            word = next((w for w in self.words if crypt(w, h) == h), None)
            parts = h.split(b"$")
            self.known[key] = b"$".join(parts[:-2] + [b"SALT%d" % len(parts[-2]), b"OF " + word if word is not None else b"ANOTHER%d" % len(parts[-1])])
        return self.known[key]

    def __call__(self, data, path=b""):
        if not data:
            return data
        if b"$" in data and len(data) < 1 << 18:
            data = HASH.sub(self.password, data)
        if len(data) > 1 << 20:
            return data
        now = time.time()

        def clock(m):
            t = time.gmtime(now)
            off = (t.tm_hour * 3600 + t.tm_min * 60 + t.tm_sec) - (int(m[1]) * 3600 + int(m[2]) * 60 + int(m[3] or 0))
            return b"NOW" if (-5 < off < 60 if m[3] else -5 < off < 120) else m[0]
        data = CLOCK.sub(clock, data)
        data = SECONDS.sub(lambda m: b"NOW" if -5 < now - int(m[1]) < 90 else m[0], data)
        data = re.sub(rb"\[\d+\]", b"[N]", data)
        data = re.sub(rb"(sent|received|speedup is|total size is) [\d,.]+( bytes)?( +[\d.,]+ bytes/sec)?", rb"\1 N", data)
        data = re.sub(rb"\bpid \d+|/d/(roots/[to]|t/[\w./-]+)", b"pid N", data)
        data = re.sub(rb"(?<=\bkill: \()\d+(?=\) - )|(?<=: failed to kill )\d+|(?<=send signal )\d+ to \d+|(?<=Killed )(\w+)\(\d+\)|(?m:(?<=: line )(\d+: ) *\d+(?= +[A-Z]\w+ {3}|: command))", rb"\1\2N", data)
        if DISKS:
            data = re.sub(rb"\bloop\d+", b"loopN", data)
            data = re.sub(rb"(?<=disklabel \(GUID: )(?!AAAAAAAA-BBBB)[\dA-F-]{36}", b"GUID", data)
            data = re.sub(rb"(?<=Disk identifier: )(?!AAAAAAAA-BBBB|11111111-2222)[\dA-F]{8}-[\dA-F-]{27}", b"GUID", data)
            data = re.sub(rb"/usr/(sbin|lib/debian/bin)/e2fsck", b"e2fsck", data)
        data = MAC.sub(b"MAC", data)
        data = re.sub(rb"[\d.?]+[KMG]?i?B/s", b"SPEED", data)
        data = re.sub(rb" at [\w-]+\.c\(\d+\)|(?<=from )\d{10}:\d+", b"", data)
        if path.startswith(b"/var/spool/cron/crontabs/"):  # Debian's has three lines at the top that say who made it
            data = re.sub(rb"\A(# DO NOT EDIT.*\n)(#.*\n){2}", b"", data)
        if path.startswith(b"/var/log/auth.log"):  # our commands write a line of their own for each change
            data = re.sub(rb"(?m)^\S+Z \S+\[N\] user=.*\n", b"", data)
        if b"logrotate" in data or path.startswith(b"/var/lib/logrotate/"):  # the minute of the day does not count
            data = re.sub(rb"(\" \d+-\d+-\d+)-\d+:(?:\d+|NOW)[:\d]*", rb"\1", data).replace(b"-NOW", b"")
        if re.search(rb"(?m)^(reading config file |Handling \d+ logs|Reading state from file)", data):  # -v of logrotate has its own words
            data = b"\n".join(re.findall(rb"(?m)^(?:error|warning|logrotate): .*", data))
        if path.startswith(b"/var/lib/logrotate/"):
            data = b"\n".join(sorted(data.split(b"\n")))
        if path in (b"/var/mail/sent", b"/etc/subuid", b"/etc/subgid"):  # the order of the ranges is its own affair
            data = b"\n".join(sorted(data.split(b"\n")))
        if path.startswith(b"/etc/ssh/ssh_host_"):
            data = b"KEY"
        if path.startswith(b"/srv/snap") or data.startswith(b"GNU tar-"):  # the device and the inode of each folder
            data = re.sub(rb"NOW\0\d+", b"NOW", data)
            data = re.sub(rb"([01]\0(?:NOW|-?\d+\0\d+)\0)\d+\0\d+\0", rb"\1N\0N\0", data)
            head, _, rest = data.partition(b"NOW\0")
            data = head + b"\n".join(sorted(rest.split(b"\0\0\0")))
        if path.endswith(b"pid") or path.endswith(b".lock"):
            data = re.sub(rb"\d+", b"N", data)
        if path.startswith(b"/var/log/wtmp") or path in (b"/run/utmp", b"/var/log/btmp", b"/var/log/lastlog"):
            data = b"RECORDS"
        return data


ACCOUNTS = re.compile(rb"/etc/(passwd|shadow|group|gshadow|subuid|subgid)-?$")  # which of them is written again, and when, is its own affair
IGNORED = re.compile(rb"/(run/network(/\.ifstate\.lock|/ifstate)?|etc/(passwd|shadow|group|gshadow|subuid|subgid)-|etc/default/useradd-|etc/\.pwd\.lock|dev|proc|sys|var/lib/sudo/.*|run/sudo(/.*)?|run/crond\..*|run/(mount|blkid)(/.*)?|var/lib/wtmpdb.*)$")
CHURN = re.compile(rb"/(etc|run|var|tmp|root|usr)(/.*)?$")  # folders in which a program may make a file for a moment


def tree_differences(a, b, x, y, blur):
    """Paths whose state is another, and how."""
    out = []
    for p in sorted(set(a) | set(b)):
        if IGNORED.match(p):
            continue
        s, t = a.get(p, False), b.get(p, False)
        if s is False or t is False:  # one side has it from below
            s, t = (v if v is not False else below(sys_, p) for v, sys_ in ((s, x), (t, y)))
        if s is None and t is None:
            continue
        if p.startswith(b"/var/log/auth.log") and (s is None or t is None) and not blur(opened((s or t).get("data") or b"").removeprefix(b"PACKED "), p):
            continue
        if s is None or t is None:
            out.append((p, "there", None if s is None else brief(s), None if t is None else brief(t)))
            continue
        how = []
        for k in ("mode", "owner", "nlink", "attributes", "size", "holes", "to", "device", "flags", "links", "data"):
            v, w = s.get(k), t.get(k)
            if k == "data" and v != w or k == "size" and v != w:
                v, w = blur(s.get("data") or b"", p), blur(t.get("data") or b"", p)
                if v != w and k != "size" and (one := members(s.get("data") or b"")) is not None and (two := members(t.get("data") or b"")) is not None:
                    v, w = one, two
                if v == w or k == "size" and "data" in s and "data" in t:
                    continue
                k = "data"
            if v != w:
                how.append((k, v, w))
        m, n = s["time"] / 1e9, t["time"] / 1e9
        if s.get("to") is None or "l" in s["mode"]:
            new = x.began - 2
            same = abs(m - n) < 2 if m > new and n > new else s["time"] == t["time"]
            if not same and not ACCOUNTS.match(p) and not (s["mode"].startswith("0o4") and CHURN.match(p)):
                how.append(("time", *("now" if v > new else time.strftime("%F %T", time.gmtime(v)) + f".{int(v % 1 * 1e9):09}" for v in (m, n))))
        seen = set()
        for k, v, w in how:
            if k not in seen:
                seen.add(k)
                out.append((p, k, v, w))
    return out


def below(system, p):
    path = os.fsencode(system.root) + p
    try:
        s = os.lstat(path)
    except OSError:
        return None
    return describe(path, s)


def brief(d):
    return {k: (v[:200] if isinstance(v, bytes) else v) for k, v in d.items() if k not in ("time", "links")}


def compare(session, home, names="to", stop=None):
    """Run a session on two systems, and list the differences: (number of the step, kinds, lines that say how)."""
    words = tuple(w.encode() for w in text.PASSWORDS if any(w in s for s in session["steps"])) + (b"apple", b"banana", b"cherry", b"radish")
    blur = Blur(words)
    systems, found = [], []
    try:
        for i, n in enumerate(names):
            systems.append(System(home, f"{n}{i}", n, session))
        x, y = systems
        # The time begins for both at once.
        x.began = y.began = max(x.began, y.began)
        known, was, nets = set(), None, None
        for i, step in enumerate(session["steps"]):
            for s in systems:
                s.begin(["/bin/bash", "-c", step], session["env"], session["where"])
            a, b = (s.result(blur) for s in systems)
            kinds, lines = "", []
            if a[0] == "hang":
                return found, i
            if b[0] == "hang":
                kinds += "H"
            if common.crashed(b[0], a[0], b[2]):
                kinds += "P"
            if a[0] != b[0]:
                kinds += "X"
                lines.append(f"status {a[0]} | ours {b[0]}")
            for n, k in ((1, "O"), (2, "E")):
                if a[n] != b[n] and not (k == "E" and b"Usage: " in a[2]):
                    kinds += k
                    where, v, w = first(a[n], b[n])
                    lines += [f"{'out' if k == 'O' else 'err'} {where} theirs: {v!r}", f"{'out' if k == 'O' else 'err'} {where}   ours: {w!r}"]
            for wait in (0, 0.02, 0.05, 0.1, 0.2, 0.3, 0.6):
                time.sleep(wait)
                p, q = (s.processes() for s in systems)
                if p == q and not any(b"sendmail" in b" ".join([v[0], *v[1]]) or v[0] == b"sudo" for v in p + q):
                    break
            if (p, q) != was and p != q:
                kinds += "K"
                lines += [f"processes theirs: {[v for v in p if v not in q]}", f"processes   ours: {[v for v in q if v not in p]}"]
            was = (p, q)
            t, u = look(x), look(y)
            tree = [d for d in tree_differences(t, u, x, y, blur) if (d[0], d[1], repr(d[2:])) not in known]
            if tree and (p or q):  # a log may still be on its way
                time.sleep(0.2)
                t, u = look(x), look(y)
                tree = [d for d in tree_differences(t, u, x, y, blur) if (d[0], d[1], repr(d[2:])) not in known]
            if tree:
                kinds += "T"
                known |= {(d[0], d[1], repr(d[2:])) for d in tree}
                for path, how, v, w in tree[:6]:
                    if how == "data":
                        where, v, w = first(v, w)
                        how = f"data {where}"
                    if how == "attributes":  # those that both have alike say nothing
                        v, w = ({k: d for k, d in (one or {}).items() if (other or {}).get(k) != d} for one, other in ((v, w), (w, v)))
                    lines += [f"{os.fsdecode(path)}: {how} theirs: {str(v)[:300]}", f"{os.fsdecode(path)}: {how}   ours: {str(w)[:300]}"]
            if session["kind"] in ("net", "disks"):
                p, q = (s.network() if session["kind"] == "net" else s.disks() for s in systems)
                if p != q and (p, q) != nets and (session["kind"] == "net" or b"busy" not in p + q):
                    kinds += "K"
                    where, v, w = first(p, q)
                    what = "network" if session["kind"] == "net" else "disk"
                    lines += [f"{what} {where} theirs: {v!r}", f"{what} {where}   ours: {w!r}"]
                nets = (p, q)
            session.setdefault("seen", {})[i] = (a, b)
            if kinds:
                found.append((i, "".join(sorted(set(kinds), key=ORDER.index)), lines))
            if kinds and set(kinds) & set("HPTK") or i == stop:
                break
        return found, None
    finally:
        for s in systems:
            s.end()


# ---------------------------------------------------------------- making a session shorter
def blurred(s):
    return re.sub(r"'[^']*'|\"[^\"]*\"|‘[^’]*’|[\d.:]+|/[^\s:]*", "_", s)


def signature(step, kinds, lines):
    commands = [w for w in re.findall(r"(?:^|[;|&({`]\s*|\n|sudo (?:-\S+ )*|-c ['\"])([a-z][a-z0-9_.+-]*)", step) if w not in ("echo", "cat", "export", "cd", "true", "printf", "do", "done", "if", "then", "fi", "for", "while", "else")]
    first_line = next((l for l in lines), "")
    body = " ".join(l.split(":", 1)[-1] if kinds[0] != "T" else blurred(l.split(" ", 1)[-1].split("{")[0]) for l in lines[:2]) if kinds[0] in "TKEO" else first_line
    return f"{kinds[0]} {' '.join(list(dict.fromkeys(commands))[:2])} {blurred(body)[:160]}"


def even(text):
    """Whether each brace of a file has its other one. A block without an end is another mistake."""
    return text.count("{") == text.count("}")


def shorten(session, finding, home, budget=90):
    i, kinds, lines = finding
    want = kinds[0]
    best = {**session, "steps": session["steps"][:i + 1]}
    left, until = budget, time.time() + 60

    def holds(steps):
        nonlocal left, best
        left -= 1
        if left < 0 or time.time() > until:
            return False
        new = {**best, "steps": steps}
        found, _ = compare(new, home)
        hit = next((f for f in found if f[0] == len(steps) - 1), None)
        if hit and hit[1][0] == want and len(found) <= 2 and len(lines) and blurred(lines[0])[:60] == blurred(hit[2][0])[:60]:
            best = new
            return True
        return False
    steps = best["steps"]
    if len(steps) > 1 and not holds([steps[-1]]):
        common.fewer(steps[:-1], lambda some: holds([*some, steps[-1]]))
    for split in (r"(?s)[^\n]*\n|[^\n]+$", r"\s*[^\s]+"):
        for n in reversed(range(len(best["steps"]))):
            pieces = re.findall(split, best["steps"][n])
            if len(pieces) > 1:
                common.fewer(pieces, lambda some: holds(best["steps"][:n] + ["".join(some)] + best["steps"][n + 1:]))
    return best


def work(job):
    kind, seed, numbers, worker, names, show = job
    os.sched_setaffinity(0, range(min(6, os.cpu_count())))
    resource.setrlimit(resource.RLIMIT_AS, (1 << 30, 1 << 30))
    home = f"{ROOM}/w{os.getppid()}-{worker}"
    subprocess.run(["rm", "-rf", home])
    os.makedirs(home)
    unshare(NEWNS)
    groups, stats = {}, collections.Counter()
    for number in numbers:
        session = text.session(kind, seed, number)
        stats[session["kind"]] += 1
        stats["steps"] += len(session["steps"])
        for _ in range(12):  # after a difference that stays, the session goes on without that step
            try:
                found, hangs = compare(session, home, names)
                if hangs is not None and not found:  # a step that waits for something in Debian's too is left out
                    stats["steps that wait"] += 1
                    session = {**session, "steps": session["steps"][:hangs] + session["steps"][hangs + 1:]}
                    continue
                found = [f for f in found if f[0] >= session.get("skip", 0)]
                if not found:
                    break
                sure = []
                short = {**session, "steps": session["steps"][:found[-1][0] + 1]}
                again, _ = compare(short, home, names)
                steady = [f for _ in range(2) for f in compare(short, home, "tt")[0]] if names == "to" else []  # two times Debian's shows all that is unsteady
                shaky = {f[0] for f in steady}
                if steady and min(shaky) <= found[-1][0]:
                    stats["unsteady steps"] += len(shaky)
                for f in found:
                    if names == "to" and (f[0] in shaky or not any(g[0] == f[0] and g[1][0] == f[1][0] for g in again)):
                        stats["not again"] += 1
                        continue
                    if reason := text.purpose(session, f):
                        stats[f"on purpose ({reason})"] += 1
                        continue
                    sure.append(f)
                for f in sure:
                    stats["differ " + session["kind"]] += 1
                    stats["kind " + f[1][0]] += 1
                    name = signature(session["steps"][f[0]], f[1], f[2])
                    have = groups.setdefault(name, [])
                    small, g = {**session, "steps": session["steps"][:f[0] + 1]}, f
                    if names == "to" and len(have) < 2 and sum(len(v) for v in groups.values()) < show * 3:
                        cut = shorten(session, f, home)
                        again, _ = compare(cut, home, names)
                        hit = next((h for h in again if h[0] == len(cut["steps"]) - 1), None)
                        if hit:
                            small, g = cut, hit
                    if len(have) < 40:
                        have.append({"id": f"{session['kind']}/{seed}/{number}", "kinds": g[1], "steps": small["steps"], "lines": g[2], "tree": session["tree"], "whole": f[1]})
                last = found[-1]
                if set(last[1]) & set("HPTK"):
                    session = {**session, "steps": session["steps"][:last[0]] + session["steps"][last[0] + 1:]}
                    session["skip"] = last[0]
                    continue
                break
            except Exception as e:
                stats["broken"] += 1
                common.broken(f"{session['kind']}/{seed}/{number}", e)
                break
    subprocess.run(["rm", "-rf", home])
    return stats, groups


def show(session, home, names="to", verbose=False):
    found, why = compare(session, home, names)
    at = {f[0]: f for f in found}
    for i, step in enumerate(session["steps"]):
        if i not in session.get("seen", {}):
            break
        a, b = session["seen"][i]
        print(f"[{i}] $ {step}")
        for name, r in (("", a), ("   OURS ", b)) if a != b else (("", a),):
            if verbose or a != b:
                print("\n".join(f"{name}  | {l}" for l in (r[1].decode("utf-8", "backslashreplace")[:6000] + "\n-- " + r[2].decode("utf-8", "backslashreplace")[:3000]).split("\n")))
            print(f"{name}  status {r[0]}")
        if i in at:
            print("   DIFFERS", at[i][1])
            print("\n".join("     " + l for l in at[i][2]))
    print("why ended:", why, "differences:", [(f[0], f[1]) for f in found])


def form(records):
    r = min(records, key=lambda r: (len(r["steps"]), len("".join(r["steps"]))))
    yield f"  [{r['id']} tree {r['tree']} {r['kinds']} {' '.join(v['id'].split('/')[-1] for v in records[1:6])}]"
    yield from ("  $ " + s.replace("\n", "\n  > ") for s in r["steps"])
    yield from ("      " + l for l in r["lines"])


def main(args):
    global DISKS, LIMIT
    names = "tt" if "--self" in args else "to"
    kind = args.all[0]
    DISKS = kind == "disks"
    if kind == "cron":
        LIMIT = 100  # a minute has to pass
    if "--try" in args or "--only" in args:
        home = f"{ROOM}/try{os.getpid()}"
        os.makedirs(home)
        unshare(NEWNS)
        if "--try" in args:
            with open(args.get("--try", ""), encoding="utf-8") as f:
                session = text.wrap(kind, f.read().rstrip("\n").split("\n%%\n"), int(args.get("--folder", 1)))
        else:
            session = text.session(kind, int(args.all[1]), int(args.get("--only", 0)))
        if "--short" in args:
            found, _ = compare(session, home, names)
            if found:
                session = shorten(session, found[-1], home)
        show(session, home, names, "-v" in args)
        subprocess.run(["rm", "-rf", home])
        return
    seed, count = int(args.all[1]), int(args.all[2])
    jobs, began = int(args.get("--jobs", 4)), time.time()
    pieces = [(kind, seed, range(n, count, jobs * 4), n, names, int(args.get("--show", 40))) for n in range(min(jobs * 4, count))]
    with Pool(jobs, maxtasksperchild=1) as pool:
        stats, groups, _ = common.together(pool.imap_unordered(work, pieces))
    common.report(args, f"{kind}: seed {seed}", stats, groups, began, form)
