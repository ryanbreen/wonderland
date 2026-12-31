"""Drive the session programs on pseudoterminals, as root, in a container.

The first argument is a directory of Linux builds: login, su, runuser, agetty,
sulogin, vlock, chpasswd, deluser, addgroup, delgroup, useradd, groupadd,
userdel, pwconv, pwunconv, passwd, ftpd, telnetd, and sshd, with ssh and
ssh-keygen of the system. The test replaces /etc/passwd, so it runs only where
/.dockerenv exists. The container needs the SYS_TTY_CONFIG, SYS_RESOURCE, and
SYS_ADMIN capabilities (vhangup, raising a limit, and taking a terminal from
another session).
"""
import fcntl
import os
from pathlib import Path
import pty
import re
import resource
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import termios
import time
import traceback

BINS = Path(sys.argv[1]).resolve()
if not Path("/.dockerenv").exists():
    sys.exit("run this in a container: it replaces the account files")
CLOSED = b"Your account has expired; please contact your system administrator."
GOOD, ROOT_PW, NEW = b"first-secret", b"root-secret", b"second-secret"
# A new password is yescrypt where the program that has the method is there.
NEWEST = "$y$j9T$" if Path("/usr/libexec/yescrypt-hash").exists() else "$6$rounds=500000$"
RECORD = 400 if os.uname().machine == "aarch64" else 384


def put(path, text, mode=0o644):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text.encode() if isinstance(text, str) else text)
    os.chown(path, 0, 0)
    path.chmod(mode)


def reset():
    put("/etc/passwd", "root:x:0:0::/root:/bin/sh\nua:x:2001:2001::/home/ua:/bin/sh\n"
        "ub:x:2002:2002::/home/ub:/bin/sh\nold:x:2003:2001::/:/bin/sh\n"
        "svc:x:101:2001::/:/sbin/nologin\n")
    put("/etc/shadow", "".join(f"{n}:!:20000:0:99999:7:::\n" for n in ("root", "ua", "ub", "old", "svc")), 0o600)
    put("/etc/group", "root:x:0:\ntty:x:5:\nwheel:x:10:ub\nua:x:2001:\nub:x:2002:\nextra:x:2100:ua\n")
    Path("/etc/gshadow").unlink(missing_ok=True)
    shutil.rmtree("/etc/security/limits.d", ignore_errors=True)
    Path("/etc/security/limits.conf").unlink(missing_ok=True)
    put("/etc/shells", "/bin/sh\n/bin/ash\n")
    put("/etc/login.defs", "FAIL_DELAY 1\nLOGIN_RETRIES 1\nUMASK 027\nROOT_LOGIN no\n")
    for name in ("utmp", "wtmp", "btmp", "lastlog"):
        for where in ("/run", "/var/log"):
            Path(where, name).unlink(missing_ok=True)
    put("/var/log/auth.log", "", 0o640)
    put("/dev/kmsg", "")
    Path("/etc/motd").unlink(missing_ok=True)
    for name, uid in (("ua", 2001), ("ub", 2002)):
        home = Path("/home", name)
        home.mkdir(parents=True, exist_ok=True)
        os.chown(home, uid, uid)
    pairs = b"".join(b"%s:%s\n" % p for p in ((b"root", ROOT_PW), (b"ua", GOOD), (b"ub", GOOD), (b"old", GOOD)))
    subprocess.run([BINS / "chpasswd"], input=pairs, check=True)


def shadow(name, field, value):
    rows = [row.split(":") for row in Path("/etc/shadow").read_text().splitlines()]
    for row in rows:
        if row[0] == name:
            row[field] = value
    put("/etc/shadow", "".join(":".join(row) + "\n" for row in rows), 0o600)


class Terminal:
    """A program on a new pseudoterminal, in a session of its own."""

    def __init__(self, *argv, uid=0, env=None, limit=None, attach=True):
        self.master, slave = pty.openpty()
        self.slave = os.ttyname(slave)
        self.seen = b""
        self.at = 0
        groups = {2001: [2001, 2100], 2002: [2002, 10]}.get(uid, [0])

        def setup():
            os.setsid()
            if attach:
                fcntl.ioctl(0, termios.TIOCSCTTY, 0)
            if limit is not None:
                resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit))
            if uid:
                os.setgroups(groups)
                os.setresgid(uid, uid, uid)
                os.setresuid(uid, uid, uid)

        if uid:
            os.fchown(slave, uid, 5)
        argv = [a.replace("@line", self.slave.removeprefix("/dev/")) if isinstance(a, str) else a for a in argv]
        environment = {"PATH": "/bin:/usr/bin", "TERM": "xterm", **(env or {})}
        stdio = slave if attach else subprocess.DEVNULL
        self.child = subprocess.Popen(argv, stdin=stdio, stdout=stdio, stderr=stdio,
                                      preexec_fn=setup, env=environment, cwd="/")
        # Keep the slave open, so its modes can be read after the program ends.
        self.hold = slave if attach else os.close(slave)
        self.ended = os.pidfd_open(self.child.pid)

    def pump(self, seconds):
        """Read what the program wrote. The wait is over when the program ends."""
        watched = [self.master] if self.ended is None else [self.master, self.ended]
        ready = select.select(watched, [], [], seconds)[0]
        if self.ended in ready:
            self.child.wait()
            os.close(self.ended)
            self.ended = None
        if self.master not in ready:
            return False
        try:
            data = os.read(self.master, 4096)
        except OSError:
            # A hung-up line is between two opens, or is closed.
            time.sleep(0.01)
            return False
        self.seen += data
        return True

    def expect(self, text, seconds=20):
        end = time.monotonic() + seconds
        while text not in self.seen[self.at:]:
            assert time.monotonic() < end, (text, self.seen)
            self.pump(0.2)
        self.at = self.seen.index(text, self.at) + len(text)
        return self

    def send(self, text):
        os.write(self.master, text)
        return self

    def password(self, text=GOOD, prompt=b"assword: "):
        return self.expect(prompt).send(text + b"\n")

    def echo(self):
        return bool(termios.tcgetattr(self.hold)[3] & termios.ECHO)

    def end(self, status=None):
        deadline = time.monotonic() + 20
        while self.child.poll() is None:
            assert time.monotonic() < deadline, self.seen
            self.pump(0.05)
        while self.pump(0):
            pass
        for fd in (self.master, self.hold, self.ended):
            if fd is not None:
                os.close(fd)
        assert status is None or self.child.returncode == status, (self.child.returncode, self.seen)
        return self.seen


def records(path):
    data = Path(path).read_bytes() if Path(path).exists() else b""
    assert len(data) % RECORD == 0
    out = []
    for i in range(0, len(data), RECORD):
        kind, _, pid, line, _, user = struct.unpack("<hhi32s4s32s", data[i:i + 76])
        out.append((kind, line.rstrip(b"\0").decode(), user.rstrip(b"\0").decode()))
    return out


def log():
    return Path("/var/log/auth.log").read_text()


def without_rules():
    """The rules of PAM that Debian installs: pam.py has them, and here nobody has any."""
    for folder in ("/etc/pam.d", "/usr/lib/pam.d"):
        shutil.rmtree(folder, ignore_errors=True)
    Path("/etc/pam.conf").unlink(missing_ok=True)


def install():
    without_rules()
    put("/etc/profile", "")
    if not Path("/bin/ash").exists():
        Path("/bin/ash").symlink_to("dash")
    for name, mode in (("su", 0o4755), ("login", 0o755), ("true", 0o755)):
        if (BINS / name).exists():
            Path("/bin", name).unlink(missing_ok=True)
            shutil.copy(BINS / name, f"/bin/{name}")
            os.chmod(f"/bin/{name}", mode)


PROBE = "id -u; id -g; id -G; echo H=$HOME S=$SHELL U=$USER P=$PATH T=$TERM X=$X; umask; pwd; echo end-$0"


def test_login():
    put("/etc/motd", "message of the day\n")
    t = Terminal("/bin/login", "ua", env={"X": "leak", "LD_PRELOAD": "/x"})
    t.password().expect(b"message of the day")
    line = t.slave.removeprefix("/dev/")
    stat = os.stat(t.slave)
    assert (stat.st_uid, stat.st_gid, stat.st_mode & 0o777) == (2001, 5, 0o620)
    t.expect(b"$ ").send(PROBE.encode() + b"\n").expect(b"end--sh").send(b"exit\n")
    seen = t.end(0).replace(b"\r", b"")
    assert b"\n2001\n2001\n2001 2100\n" in seen, seen
    assert b"H=/home/ua S=/bin/sh U=ua P=/usr/bin:/bin:/usr/local/bin T=xterm X=\n" in seen, seen
    # A group of the user's own gets the owner's bits of UMASK 027.
    assert b"\n0007\n/home/ua\n" in seen and GOOD not in seen, seen
    assert records("/run/utmp") == [(8, line, "")] and records("/var/log/wtmp") == [(7, line, "ua"), (8, line, "")]
    assert os.stat("/var/log/wtmp").st_mode & 0o777 == 0o644
    t = Terminal("/bin/login", "2001").password().expect(b"Last login: ").expect(f" on {line}".encode())
    t.send(b"exit\n").end(0)
    put("/home/ua/.hushlogin", "")
    t = Terminal("/bin/login", "ua").password().send(b"exit\n")
    assert b"Last login" not in t.end(0)
    # Debian has no rules for a login from another host, so it gets no message and no locale.
    Path("/home/ua/.hushlogin").unlink()
    put("/etc/default/locale", "LANG=C.UTF-8\n")
    for host, told in (((), True), (("-h", "far.test"), False)):
        t = Terminal("/bin/login", *host, "ua").password().expect(b"$ ").send(b"echo L=$LANG.\nexit\n")
        seen = t.end(0)
        assert (b"message of the day" in seen, b"L=C.UTF-8." in seen) == (told, told), (host, seen)
    Path("/etc/default/locale").unlink()


def test_the_end_of_a_line():
    """A program can take no notice of the hang-up, and the line and the session are free all the same."""
    for keys in (b"", b"sleep 43", b"trap '' HUP; sleep 43", b"exec nohup sleep 43"):
        t = Terminal("/bin/login", "-f", "ua").expect(b"$ ").send(keys + b"\n")
        time.sleep(0.5)
        assert Path("/run/user/2001").is_dir() and records("/run/utmp")[-1][0] == 7
        os.close(t.master)
        assert t.child.wait(10) == 0, keys
        assert not Path("/run/user/2001").exists() and records("/run/utmp")[-1][0] == 8, keys
        os.close(t.hold), os.close(t.ended)


def test_whose_terminal():
    """One of another session goes over only with the right to take it, as in Debian. That of a shell
    of root is afterwards as it was before."""
    about = lambda name: (os.stat(name).st_uid, os.stat(name).st_gid, os.stat(name).st_mode)
    for right in (True, False):
        other = Terminal("sleep", "60")
        before = about(other.slave)
        argv = ["/bin/login", "-f", "ua"]
        login = subprocess.Popen(argv if right else ["setpriv", "--bounding-set=-sys_admin", *argv], start_new_session=True,
                                 stdin=other.hold, stdout=other.hold, stderr=other.hold)
        other.expect(b"$ ").send(b"(echo has it > /dev/tty) 2> /dev/null; echo end-$?\n").expect(b"end-$?").expect(b"end-")
        assert (b"\nhas it\r" in other.seen) == right, other.seen
        assert (about(other.slave) == before) != right and os.stat(other.slave).st_uid == (2001 if right else 0)
        other.send(b"exit\n")
        assert login.wait(20) == 0
        other.child.kill()
        other.end()
    put("/etc/login.defs", "FAIL_DELAY 0\n")
    t = Terminal("/bin/login", "-f", "root").expect(b"# ")
    before = about(t.slave), Path("/run/utmp").read_bytes()
    t.send(b"/bin/login -f ua\n").expect(b"$ ")
    assert os.stat(t.slave).st_uid == 2001 and records("/run/utmp")[-1][2] == "ua"
    t.send(b"exit\n").expect(b"# ")
    assert (about(t.slave), Path("/run/utmp").read_bytes()) == before
    t.send(b"exit\n").end(0)


def test_login_refusals():
    """Every refusal is recorded, and starts nothing. All look the same, but for
    the right password of an account that has expired."""
    shadow("ub", 7, "1")
    shadow("old", 1, "!")
    answers = set()
    for name, secret, why, shown in (
        ("ua", b"wrong", "password", "ua"), ("ub", GOOD, "account-expired", "ub"),
        ("ub", b"wrong", "password", "ub"), ("old", GOOD, "password", "old"), ("svc", GOOD, "password", "svc"),
        ("root", ROOT_PW, "root-login", "root"), ("nobody-here", GOOD, "unknown-or-malformed-account", "UNKNOWN"),
    ):
        start = time.monotonic()
        seen = Terminal("/bin/login", name).password(secret).end(1 if why == "account-expired" else 0)
        assert (CLOSED in seen) == (why == "account-expired"), seen
        answers.add(seen.replace(CLOSED + b"\r\n\r\nAuthentication failure", b"\r\nLogin incorrect"))
        assert time.monotonic() - start > 0.9
        assert f"refused:{why}" in log().splitlines()[-1], log()
        assert records("/var/log/btmp")[-1][2] == shown
    assert answers == {b"Password: \r\n\r\nLogin incorrect\r\n"}, answers
    assert os.stat("/var/log/btmp").st_mode & 0o777 == 0o600
    assert records("/run/utmp") == records("/var/log/wtmp") == []
    put("/etc/nologin", "closed for repairs\n")
    # No one but root is asked for a password, and a name that is not there gets the same answer.
    for name in ("ua", "nobody-here"):
        assert Terminal("/bin/login", name).end(0) == b"closed for repairs\r\n\r\n\r\nLogin incorrect\r\n", name
        assert "refused:nologin" in log().splitlines()[-1], log()
    assert Terminal("/bin/login", "root").password(ROOT_PW).end(0).startswith(b"closed for repairs\r\n\r\nPassword: ")
    # With -f the file does not count.
    Terminal("/bin/login", "-f", "ua").expect(b"$ ").send(b"exit\n").end(0)
    Path("/etc/nologin").unlink()
    Terminal("/bin/login", "ua", uid=2001).end(1)
    put("/etc/login.defs", "FAIL_DELAY 0\nLOGIN_RETRIES 2\nLOGIN_TIMEOUT 2\n")
    t = Terminal("/bin/login", "ua").password(b"x").expect(b"login: ").send(b"ua\n").password().send(b"exit\n")
    t.end(0)
    t = Terminal("/bin/login").expect(b"login: ")
    assert b"timed out" in t.end(0)
    # Where ROOT_LOGIN says nothing, root logs in on any line, as in Debian.
    put("/etc/login.defs", "TTYPERM 0600\nTTYGROUP 0\n")
    t = Terminal("/bin/login", "root").password(ROOT_PW).expect(b"# ")
    stat = os.stat(t.slave)
    assert (stat.st_uid, stat.st_gid, stat.st_mode & 0o777) == (0, 0, 0o600), stat
    t.send(b"exit\n").end(0)


def test_aged_password():
    shadow("ua", 2, "0")
    before = Path("/etc/shadow").read_bytes()
    for program in (("/bin/login", "ua"), ("/bin/su", "ua")):
        uid = 2002 if "su" in program[0] else 0
        due = Terminal(*program, uid=uid).password().password(GOOD, b"Current password: ")
        assert b"required to change your password immediately (administrator enforced)" in due.seen, due.seen
        assert b"do not match" in due.password(NEW, b"New password: ").password(b"other-one").end(1)
        Terminal(*program, uid=uid).password().password(b"wrong", b"Current password: ").end(1)
        due = Terminal(*program, uid=uid).password().password(GOOD, b"Current password: ")
        for _ in range(3):
            due.password(GOOD, b"New password: ").password(GOOD, b"new password: ")
        assert due.end(1).count(b"The password has not been changed.") == 3
        assert Path("/etc/shadow").read_bytes() == before
    # Root needs no password for su, and the account still needs a new one.
    Terminal("/bin/su", "ua").password(b"wrong", b"Current password: ").end(1)
    t = Terminal("/bin/login", "ua").password().password(GOOD, b"Current password: ")
    t.password(NEW, b"New password: ").password(NEW, b"new password: ").send(b"exit\n").end(0)
    row = next(r for r in Path("/etc/shadow").read_text().splitlines() if r.startswith("ua:")).split(":")
    assert row[1].startswith(NEWEST) and int(row[2]) == int(time.time() // 86400)
    assert sorted(p.name for p in Path("/etc").glob("*.lock")) == [".pwd.lock"]
    assert os.stat("/etc/shadow").st_mode & 0o777 == 0o600
    Terminal("/bin/su", "ua", "-c", "true", uid=2002).password(GOOD).end(1)
    Terminal("/bin/su", "ua", "-c", "true", uid=2002).password(NEW).end(0)
    # Past the grace period not even the right password changes it.
    shadow("ua", 2, "100")
    shadow("ua", 4, "10")
    shadow("ua", 6, "1")
    seen = Terminal("/bin/login", "ua").password(NEW).end(1)
    assert b"New password" not in seen and CLOSED in seen, seen


def test_a_warning_goes_to_standard_output():
    """What su says of the days that are left, where Debian's says it."""
    today = int(time.time()) // 86400
    shadow("ua", 2, str(today - 5))
    shadow("ua", 4, "10")
    done = subprocess.run(["/bin/su", "ua", "-c", "echo ran"], capture_output=True)
    want = b"Warning: your password will expire in 5 days.\nran\n"
    assert (done.returncode, done.stdout, done.stderr) == (0, want, b""), done


def test_signals_restore_the_echo():
    for argv, uid in ((("/bin/login", "ua"), 0), (("/bin/su", "ua"), 2002), ((BINS / "sulogin",), 0)):
        t = Terminal(*argv, uid=uid).expect(b": ")
        assert not t.echo()
        t.child.send_signal(signal.SIGTERM)
        t.child.wait(20)
        assert t.echo() and t.child.returncode == -signal.SIGTERM, (argv, t.child.returncode)
        t.end()
    t = Terminal("/bin/su", "ua", uid=2002).expect(b": ").send(b"\x03")
    t.child.wait(20)
    assert t.echo() and t.child.returncode == -signal.SIGINT
    t.end()


def test_su():
    plain = Terminal("/bin/su", "ua", "-c", PROBE, "zero", uid=2002, env={"X": "kept"}).password().end(0)
    plain = plain.replace(b"\r", b"")
    assert b"\n2001\n2001\n2001 2100\nH=/home/ua S=/bin/sh U=ua P=/bin:/usr/bin T=xterm X=kept\n" in plain, plain
    assert plain.endswith(b"\n/\nend-zero\n"), plain
    full = Terminal("/bin/su", "-", "ua", "-c", PROBE, uid=2002, env={"X": "gone", "KEEP": "1"}).password().end(0)
    full = full.replace(b"\r", b"")
    assert b"P=/usr/bin:/bin:/usr/local/bin T=xterm X=\n0007\n/home/ua\n" in full, full
    # As in Debian, UMASK is for every su, and a group of the user's own gets the owner's bits.
    for name, expected in (("ua", b"\r\n0007\r"), ("old", b"\r\n0027\r")):
        shown = Terminal("/bin/su", name, "-c", "umask", uid=2002).password().end(0)
        assert expected in shown, (name, shown)
    assert Terminal("/bin/su", "-c", "umask").end(0) == b"0027\r\n"
    root = Terminal("/bin/su", "-c", PROBE, uid=2002, env={"PATH": "/home/ub:/bin"}).password(ROOT_PW).end(0)
    assert b"P=/usr/sbin:/usr/bin:/sbin:/bin " in root, root
    # Root's password is all it takes. No group is asked for, as in Debian.
    assert b"\nroot\r\n" in Terminal("/bin/su", "-c", "id -un", uid=2001).password(ROOT_PW).end(0)
    # ENV_SUPATH wins in su, and ENV_ROOTPATH in login. A shell that is no
    # login shell takes neither without ALWAYS_SET_PATH.
    items = "ENV_ROOTPATH /r\nENV_SUPATH PATH=/s\n"
    show = "echo P=$PATH"
    for text, argv, expected in (
        (items, ("/bin/su", "-", "-c", show), b"P=/s\r"),
        (items, ("/bin/su", "-c", show), b"P=/usr/sbin:/usr/bin:/sbin:/bin\r"),
        (items + "ALWAYS_SET_PATH yes\n", ("/bin/su", "-c", show), b"P=/s\r"),
        ("ENV_ROOTPATH /r\n", ("/bin/su", "-", "-c", show), b"P=/r\r"),
    ):
        put("/etc/login.defs", text)
        shown = Terminal(*argv).end(0)
        assert expected in shown, (text, argv, shown)
    Terminal("/bin/su", "ua", "-c", "exit 7", uid=2002).password().end(7)
    Terminal("/bin/su", "ua", "-c", "kill -9 $$", uid=2002).password().end(137)
    Terminal("/bin/su", "ua", "-s", "/nosh", uid=2002).password().end(127)
    assert "refused" not in log() and records("/var/log/btmp") == []
    # -m keeps the caller's SHELL and runs it. The target's shell is /bin/sh.
    kept = Terminal("/bin/su", "-m", "ua", "-c", "echo $HOME $SHELL $0", uid=2002,
                    env={"HOME": "/h", "SHELL": "/bin/ash"})
    assert b"/h /bin/ash ash\r\n" in kept.password().end(0)


def test_su_refusals():
    shadow("ub", 7, "1")
    said = {Terminal("/bin/su", name, uid=2001).password(secret).end(1)
            for name, secret in (("ua", b"wrong"), ("missing", GOOD), ("svc", GOOD), ("ub", b"wrong"))}
    assert said == {b"Password: \r\nsu: Authentication failure\r\n"}, said
    assert [r[2] for r in records("/var/log/btmp")] == ["ua", "missing", "svc", "ub"]
    # The date of an account is for who knows its password, and for root.
    for seen in (Terminal("/bin/su", "ub", uid=2001).password().end(1), Terminal("/bin/su", "ub").end(1)):
        assert CLOSED in seen, seen
    assert b"only root" in Terminal("/bin/su", "-g", "root", "ua", uid=2002).end(1)
    # The password can come through a pipe, and the shell gets what follows it.
    for typed, status, out in ((GOOD + b"\necho $(id -u)\n", 0, b"2001\n"), (b"wrong\nid\n", 1, b""), (b"", 1, b"")):
        done = subprocess.run(["/bin/su", "ua"], input=typed, user=2002, group=2002, start_new_session=True,
                              capture_output=True)
        assert (done.returncode, done.stdout) == (status, out), (typed, done)
    # Only root picks another shell for an account whose shell is not in the list.
    put("/etc/shells", "/bin/ash\n")
    seen = Terminal("/bin/su", "-s", "/bin/true", "ua", "-c", "echo I am $(id -u)", uid=2002).password().end(0)
    assert b"using restricted shell /bin/sh" in seen and b"I am 2001" in seen, seen
    put("/etc/shells", "/bin/sh\n/bin/ash\n")
    # The record is written before the delay, and limits do not prevent it.
    count = len(records("/var/log/btmp"))
    logged = log().count("refused:password")
    put("/etc/login.defs", "FAIL_DELAY 5\n")
    t = Terminal("/bin/su", "ua", uid=2002, limit=0).password(b"wrong")
    while len(records("/var/log/btmp")) == count:
        assert t.child.poll() is None, (t.child.returncode, t.end())
        time.sleep(0.02)
    t.child.send_signal(signal.SIGINT)
    t.child.wait(20)
    t.end()
    assert log().count("refused:password") == logged + 1, log()
    # su(1) of Debian: the caller's limit for the size of a file does not stay.
    out = Terminal("/bin/su", "ua", "-c", "ulimit -f", uid=2002, limit=512 * 8).password().end(0)
    assert out.split()[-1] == b"unlimited", out
    put("/etc/login.defs", "FAIL_DELAY 0\n")
    shadow("ua", 7, "1")
    assert CLOSED in Terminal("/bin/su", "ua", uid=2002).password().end(1)


def test_su_passes_signals_on():
    t = Terminal("/bin/su", "ua", "-c", "trap 'echo bye; exit 3' TERM; echo ready; while :; do sleep 0.1; done", uid=2002)
    t.password().expect(b"ready")
    t.child.send_signal(signal.SIGTERM)
    assert b"bye" in t.end(-signal.SIGTERM)
    t = Terminal("/bin/su", "ua", "-c", "trap '' TERM; echo ready; while :; do sleep 0.1; done", uid=2002)
    t.password().expect(b"ready")
    start = time.monotonic()
    t.child.send_signal(signal.SIGTERM)
    t.end(-signal.SIGTERM)
    assert 1.5 < time.monotonic() - start < 10


def test_su_session_and_pty():
    # -c leaves the caller's terminal, so it cannot push input into it.
    t = Terminal("/bin/su", "ua", "-c", "true </dev/tty || echo none", uid=2002).password()
    assert b"none" in t.end(0)
    t = Terminal("/bin/su", "ua", "--session-command", "true </dev/tty && echo same", uid=2002).password()
    assert b"same" in t.end(0)
    t = Terminal("/bin/su", "-P", "ua", "-c", "tty; stty size; read x; echo got-$x; exit 5", uid=2002)
    fcntl.ioctl(t.master, termios.TIOCSWINSZ, struct.pack("4H", 33, 99, 0, 0))
    t.password().expect(b"/dev/pts/").expect(b"33 99").send(b"abc\n").expect(b"got-abc")
    t.child.wait(20)
    assert t.echo() and t.slave.encode() not in t.seen, t.seen
    t.end(5)


def test_runuser():
    run = lambda *a, **k: subprocess.run([BINS / "runuser", *a], capture_output=True, stdin=subprocess.DEVNULL, **k)
    assert run("-u", "ua", "--", "id", "-un").stdout == b"ua\n"
    assert run("-u", "ua", "id", "-u").returncode == 1
    # The user's own groups are left out as soon as one is named.
    assert run("-g", "tty", "ua", "-c", "id -G").stdout == b"5\n"
    both = run("-g", "extra", "-G", "tty", "ua", "-c", "id -g; id -G").stdout.split()
    assert both[0] == b"2100" and sorted(both[1:]) == [b"2100", b"5"], both
    assert run("-s", "/bin/sh", "svc", "-c", "id -u").stdout == b"101\n"
    for argv, text in ((("-u", "ua"), b"no command"), (("-u", "ua", "-l", "--", "id"), b"mutually exclusive"),
                       (("missing",), b"does not exist"), (("-g", "nog", "ua"), b"group nog does not exist")):
        done = run(*argv)
        assert done.returncode == 1 and text in done.stderr, done
    shutil.copy(BINS / "runuser", "/bin/runuser")
    os.chmod("/bin/runuser", 0o4755)
    refused = subprocess.run(["/bin/runuser", "-u", "root", "--", "id"], user=2001, capture_output=True)
    assert refused.returncode == 1 and refused.stdout == b"", refused


def kept():
    return [Path("/var/log", name).read_bytes() for name in ("wtmp", "lastlog")]


def test_limits_of_sessions():
    """limits.conf(5). Debian's programs give the same limits."""
    shutil.copy(BINS / "runuser", "/bin/runuser")
    show = "echo n=$(ulimit -Sn):$(ulimit -Hn) c=$(ulimit -Sc) d=$(ulimit -Sd) nice=$(nice)"
    commands = {"su": ("/bin/su", "ua", "-c", show), "su -": ("/bin/su", "-", "ua", "-c", show),
                "runuser": ("/bin/runuser", "ua", "-c", show), "runuser -u": ("/bin/runuser", "-u", "ua", "--", "sh", "-c", show)}

    def callers():
        resource.setrlimit(resource.RLIMIT_NOFILE, (300, 3000))
        resource.setrlimit(resource.RLIMIT_CORE, (0, 1 << 20))
        resource.setrlimit(resource.RLIMIT_DATA, (1 << 30, 1 << 31))

    def shown():
        answers = {name: subprocess.run(argv, preexec_fn=callers, stdin=subprocess.DEVNULL, capture_output=True, cwd="/")
                   for name, argv in commands.items()}
        out = {(done.returncode, done.stdout) for done in answers.values()}
        assert len(out) == 1, answers
        return out.pop()

    # The caller's limits stay, but for those of su(1).
    assert shown() == (0, b"n=1024:3000 c=0 d=1048576 nice=0\n")
    # The user counts for more than a group, that for more than *, and limits.d comes later.
    put("/etc/security/limits.conf", "ua - nofile 77\n@extra soft core 8\nua - data 7000000\n* - priority 1\n")
    put("/etc/security/limits.d/b.conf", "@extra - nofile 88\n* - core 9\nua - data 6000000\nwrong\n* - priority 3\n")
    assert shown() == (0, b"n=77:77 c=16 d=6000000 nice=3\n")
    t = Terminal("/bin/login", "-f", "ua").expect(b"$ ").send(show.encode() + b"\nexit\n")
    assert b"n=77:77 c=16 d=6000000 nice=3" in t.end(0)
    shutil.rmtree("/etc/security/limits.d")
    # A session that cannot have its root directory does not start, and is no login.
    before = kept()
    assert before[0] and any(before[1])
    put("/etc/security/limits.conf", "ua - chroot /absent\n")
    assert shown() == (1, b"")
    assert b"\nPermission denied" in Terminal("/bin/login", "-f", "ua").end(1).replace(b"\r", b"")
    assert kept() == before
    # login looks at this one from outside, where the shell must not be left.
    put("/etc/security/limits.conf", "ua - chroot /srv\n")
    assert b"failed to execute /bin/sh" in Terminal("/bin/login", "-f", "ua").end(0)
    assert len(kept()[0]) > len(before[0])
    # Two logins on a terminal, and none for a third session of any kind.
    put("/etc/security/limits.conf", "ua - maxlogins 2\n")
    first = Terminal("/bin/login", "-f", "ua").expect(b"$ ")
    assert shown()[0] == 0
    second = Terminal("/bin/login", "-f", "ua").expect(b"$ ")
    many = b"There were too many logins for 'ua'."
    done = subprocess.run(commands["su"], stdin=subprocess.DEVNULL, capture_output=True)
    assert done.returncode == 1 and done.stderr == many + b"\nsu: cannot open session: Permission denied\n", done
    seen = Terminal("/bin/login", "-f", "ua").end(1).replace(b"\r", b"")
    assert many + b"\n\nPermission denied\n" in seen, seen
    assert log().count("refused:too-many-logins") == 2, log()
    # Another user's session that logind(8) knows does not hide these, which it does not, not even on the same terminal.
    put("/run/systemd/sessions/7", f"USER=ub\nCLASS=user\nTTY={first.slave.removeprefix('/dev/')}\nLEADER=1\n")
    assert shown()[0] == 1
    shutil.rmtree("/run/systemd/sessions")
    second.send(b"exit\n").end(0)
    assert shown()[0] == 0
    first.send(b"exit\n").end(0)


def test_limits_of_sshd():
    """One count for a connection, and the limits for a command and a subsystem, as with Debian's sshd."""
    work = Path("/srv/sshd")
    for old in (work, "/srv/jail"):
        shutil.rmtree(old, ignore_errors=True)
    work.mkdir(parents=True)
    for name in ("host", "key"):
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", work / name], check=True)
    put(work / "keys", (work / "key.pub").read_bytes())
    put(work / "config", f"Port 2222\nListenAddress 127.0.0.1\nHostKey {work}/host\nPidFile none\n"
        f"AuthorizedKeysFile {work}/keys\nSubsystem show ulimit -n\nSubsystem sftp internal-sftp\n"
        "Match User ub\nChrootDirectory /users/ub\n")
    shutil.copy(BINS / "sshd", work / "sshd")

    def serve(*before):
        with open(work / "log", "w") as text:
            return subprocess.Popen([*before, work / "sshd", "-De", "-f", work / "config"], stderr=text)

    server = serve()

    options = ("StrictHostKeyChecking=no", "UserKnownHostsFile=/dev/null", "LogLevel=ERROR", "BatchMode=yes",
               "ConnectionAttempts=20", "Port=2222")
    common = ("-F", "none", "-i", work / "key", *(f"-o{o}" for o in options))

    def ask(*words, program="ssh", text=b""):
        done = subprocess.run([program, *common, *words], input=text, capture_output=True, timeout=60)
        return done.returncode, done.stdout, done.stderr

    try:
        put("/etc/security/limits.conf", "ua - nofile 77\n")
        assert ask("ua@127.0.0.1", "ulimit -n") == ask("-s", "ua@127.0.0.1", "show") == (0, b"77\n", b"")
        put("/etc/security/limits.conf", "ua - maxlogins 0\n")
        assert ask("ua@127.0.0.1", "id") == (254, b"There were too many logins for 'ua'.\n", b"")
        put("/etc/security/limits.conf", "ua - chroot /absent\n")
        assert ask("ua@127.0.0.1", "id") == (254, b"", b"")
        # ChrootDirectory is a path in the other root directory, and need not be one outside of it.
        put("/etc/security/limits.conf", "")
        assert ask("-tt", "ua@127.0.0.1", "true")[0] == 0
        before = kept()
        assert before[0] and any(before[1])
        put("/srv/jail/users/ub/inner", "")
        put("/etc/security/limits.conf", "ua - chroot /absent\nub - chroot /srv/jail\n")
        assert not Path("/users").exists()
        status, out, _ = ask("-b", "-", "ub@127.0.0.1", program="sftp", text=b"ls /\n")
        assert status == 0 and out.splitlines()[-1].split() == [b"/inner"], out
        # A session that cannot start leaves no record of a login.
        put("/etc/security/limits.conf", "ua - chroot /absent\nub - chroot /home\n")
        assert [ask("-tt", f"{user}@127.0.0.1", "true")[0] for user in ("ua", "ub")] == [254, 254]
        assert kept() == before
        # A connection that only forwards has the same limits, and none that is barred forwards.
        put("/etc/security/limits.conf", "ua - nofile 78\nua - priority 3\n")
        idle = subprocess.Popen(["ssh", *common, "-N", "-oExitOnForwardFailure=yes", "-R", "2223:127.0.0.1:2222", "ua@127.0.0.1"])
        end = time.monotonic() + 20
        while socket.socket().connect_ex(("127.0.0.1", 2223)):
            assert time.monotonic() < end and idle.poll() is None
            time.sleep(0.05)
        own = int(Path(f"/proc/{server.pid}/task/{server.pid}/children").read_text().split()[-1])
        assert resource.prlimit(own, resource.RLIMIT_NOFILE) == (78, 78)
        assert os.getpriority(os.PRIO_PROCESS, own) == 3
        idle.terminate()
        idle.wait(20)
        to = ("-W", "127.0.0.1:2222", "ua@127.0.0.1")
        assert ask(*to)[1].startswith(b"SSH-2.0-")
        for bar in ("maxlogins 0", "chroot /absent"):
            put("/etc/security/limits.conf", f"ua - {bar}\n")
            assert ask(*to) == (255, b"", b"stdio forwarding failed\r\n"), bar
            assert ask("-oExitOnForwardFailure=yes", "-NR", "2223:127.0.0.1:2222", "ua@127.0.0.1")[0] == 255
        # A connection that was there first gets no session either once the logins are as many as allowed, and its own
        # sessions are one login.
        put("/etc/security/limits.conf", "ua - maxlogins 1\n")
        shared = ("-S", work / "shared", "ua@127.0.0.1")
        idle = subprocess.Popen(["ssh", *common, "-MN", *shared])
        while not (work / "shared").exists():
            assert idle.poll() is None
            time.sleep(0.05)
        other = Terminal("/usr/bin/ssh", *common, "-tt", "ua@127.0.0.1").expect(b"$ ")
        assert ask(*shared, "id") == (254, b"There were too many logins for 'ua'.\n", b"")
        other.send(b"exit\n").end(0)
        own = Terminal("/usr/bin/ssh", *common, "-tt", *shared).expect(b"$ ")
        assert ask(*shared, "echo two") == (0, b"two\n", b"")
        assert ask("ua@127.0.0.1", "id")[0] == 254
        own.send(b"exit\n").end(0)
        idle.terminate()
        idle.wait(20)
        # The socket of the client's agent is in the session's root directory.
        put("/etc/security/limits.conf", "ua - chroot /home/ua\nub - chroot /srv/jail\n")
        put("/srv/jail/users/ub/tmp/file", "")
        os.chmod("/srv/jail/users/ub/tmp", 0o1777)
        agent = subprocess.Popen(["ssh-agent", "-D", "-a", work / "agent"], stdout=subprocess.DEVNULL)
        try:
            while not (work / "agent").exists():
                time.sleep(0.05)
            os.environ["SSH_AUTH_SOCK"] = str(work / "agent")
            status, out, _ = ask("-A", "-b", "-", "ub@127.0.0.1", program="sftp", text=b"ls /tmp\n")
        finally:
            os.environ.pop("SSH_AUTH_SOCK", None)
            agent.terminate()
            agent.wait(20)
        assert status == 0 and b"/tmp/ssh-" in out, out
        # SFTP starts only in a root directory that nobody else can change, and the log says so.
        assert ask("-b", "-", "ua@127.0.0.1", program="sftp", text=b"ls /\n")[0] != 0
        assert "session for 'ua' refused: bad ownership or modes for /\n" in (work / "log").read_text()
        # Without the right to enter ChrootDirectory there is no login either.
        server.terminate()
        server.wait(20)
        before = kept()
        put("/etc/security/limits.conf", "")
        put(work / "config", (work / "config").read_text().replace("/users/ub", "/srv/jail"))
        server = serve("setpriv", "--bounding-set=-sys_chroot", "--inh-caps=-sys_chroot")
        assert ask("-tt", "ub@127.0.0.1", "true")[0] == 254
        assert kept() == before
        assert ask("-tt", "ua@127.0.0.1", "true")[0] == 0
    finally:
        server.terminate()
        server.wait(20)


def test_logins_of_sshd():
    """Passwords, steps, and root, as with Debian's sshd, and a log that never has a password."""
    work = Path("/srv/logins")
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    for name in ("host", "key"):
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", work / name], check=True)
    put(work / "keys", (work / "key.pub").read_bytes())
    put(work / "ask", f'#!/bin/sh\necho "$1" >> {work}/asked\nhead -n 1 {work}/answers\nsed -i 1d {work}/answers\n', 0o755)
    put(work / "config", f"""Port 2224\nListenAddress 127.0.0.1\nHostKey {work}/host\nPidFile none
AuthorizedKeysFile {work}/keys\nPerSourcePenalties no\nMaxAuthTries 2\nUsePAM yes
Match User ub\nAuthenticationMethods publickey,password\nMatch User svc\nPermitEmptyPasswords yes\n""")
    with open(work / "log", "w") as text:
        server = subprocess.Popen([BINS / "sshd", "-De", "-f", work / "config"], stderr=text)
    env = dict(os.environ, SSH_ASKPASS=str(work / "ask"), SSH_ASKPASS_REQUIRE="force")
    options = ("StrictHostKeyChecking=no", "UserKnownHostsFile=/dev/null", "LogLevel=ERROR", "ConnectionAttempts=20", "Port=2224")

    def ask(user, ways, *answers, key="/dev/null"):
        put(work / "answers", b"".join(answer + b"\n" for answer in answers))
        put(work / "asked", "")
        done = subprocess.run(["ssh", "-F", "none", "-i", key, "-oPreferredAuthentications=" + ways, *(f"-o{o}" for o in options),
                               f"{user}@127.0.0.1", "id -u"], capture_output=True, timeout=60, env=env, stdin=subprocess.DEVNULL)
        return done.returncode, done.stdout.decode(), done.stderr.decode().replace("\r", "").splitlines()

    def said(line):
        return line in (work / "log").read_text()

    denied = "Permission denied (publickey,password,keyboard-interactive)."
    key = work / "key"
    try:
        for way in ("password", "keyboard-interactive"):
            assert ask("ua", way, GOOD) == (0, "2001\n", [])
        assert said("Accepted password for ua from 127.0.0.1 port ")
        # The answer to a wrong password, for an account that is there, one that is not, and root.
        times = []
        for user, password in (("ua", b"wr0ng"), ("nobody-here", b"wr0ng"), ("root", ROOT_PW)):
            start = time.monotonic()
            status, out, err = ask(user, "password", password, password)
            times.append(time.monotonic() - start)
            assert (status, out, err[0]) == (255, "", "Permission denied, please try again."), err
            assert "Too many authentication failures" in err[1] or denied in err[1], err
        assert min(times) > 2 and max(times) - min(times) < 0.5, times
        assert said("Failed password for ua from ") and said("Failed password for invalid user nobody-here from ")
        assert ask("root", "publickey", key=key)[:2] == (0, "0\n")
        # An account whose password is locked still has its key.
        locked = Path("/etc/shadow").read_text()
        shadow("ua", 1, "!")
        assert ask("ua", "password", GOOD, GOOD)[0] == 255 and ask("ua", "publickey", key=key)[:2] == (0, "2001\n")
        put("/etc/shadow", locked, 0o600)
        # Who is kept out is in the log with the address.
        put("/etc/nologin", "Closed.\n")
        assert ask("ua", "publickey", key=key)[0] == 255 and said('sshd: login of "ua" from 127.0.0.1:')
        Path("/etc/nologin").unlink()
        # Both steps, in their order.
        assert ask("ub", "publickey,password", GOOD, key=key) == (0, "2002\n", [])
        assert ask("ub", "password", GOOD)[2] == ["ub@127.0.0.1: Permission denied (publickey)."]
        # A password that is too old is changed on the way in.
        shadow("ua", 2, "0")
        assert ask("ua", "keyboard-interactive", GOOD, GOOD, NEW, NEW) == (0, "2001\n", [])
        assert "Changing password for ua." in (work / "asked").read_text()
        assert ask("ua", "password", NEW) == (0, "2001\n", [])
        # An account without a password, where the configuration allows it.
        for user, status in (("svc", 0), ("ua", 255)):
            shadow(user, 1, "")
            put("/etc/passwd", Path("/etc/passwd").read_text().replace("/sbin/nologin", "/bin/sh"))
            assert ask(user, "password", b"", b"")[0] == status
        # sshrc(8) of the system runs before the command.
        put("/etc/ssh/sshrc", "echo begins\n")
        assert ask("ua", "publickey", key=key)[:2] == (0, "begins\n2001\n")
        text = (work / "log").read_text()
        assert not any(word in text for word in ("wr0ng", *(word.decode() for word in (GOOD, NEW, ROOT_PW)))), text
    finally:
        Path("/etc/ssh/sshrc").unlink(missing_ok=True)
        Path("/etc/nologin").unlink(missing_ok=True)
        server.terminate()
        server.wait(20)


def test_default_environment():
    """runuser(1): USER and LOGNAME change unless the target is root. With -u,
    SHELL and PATH stay the caller's. su does the same, and names root only on
    Breenix, where the users suite's su-root-ok case requires it."""
    caller = {"HOME": "/h", "SHELL": "/bin/ash", "USER": "caller", "LOGNAME": "caller", "PATH": "/bin:/usr/bin"}
    show = 'echo "$HOME $SHELL $USER $LOGNAME $PATH"'
    own = "/bin:/usr/bin"
    fixed = "/usr/sbin:/usr/bin:/sbin:/bin"
    for argv, want in (
        (("runuser", "-u", "ua", "--", "/bin/sh", "-c", show), f"/home/ua /bin/ash ua ua {own}"),
        (("runuser", "-u", "root", "--", "/bin/sh", "-c", show), f"/root /bin/ash caller caller {own}"),
        (("runuser", "-p", "-u", "ua", "--", "/bin/sh", "-c", show), f"/h /bin/ash caller caller {own}"),
        (("runuser", "ua", "-c", show), f"/home/ua /bin/sh ua ua {own}"),
        (("runuser", "root", "-c", show), f"/root /bin/sh caller caller {fixed}"),
        (("su", "root", "-c", show), f"/root /bin/sh caller caller {fixed}"),
    ):
        done = subprocess.run([BINS / argv[0], *argv[1:]], env=caller, capture_output=True, stdin=subprocess.DEVNULL)
        assert done.stdout.decode() == want + "\n", (argv, want, done)
    # The variables of the system win, also over PATH and with -m.
    put("/etc/environment", 'PATH="/etc:/bin" # ours\nPROXY=x\\\ny\nMAIL=no\n')
    for argv in (("su", "ua"), ("su", "-m", "ua"), ("su", "-", "ua"), ("login", "-f", "ua")):
        t = Terminal(BINS / argv[0], *argv[1:])
        t.send(b"echo =$PATH=$PROXY=$MAIL=; exit\r")
        t.expect(b"=/etc:/bin=xy=/var/mail/ua=").end(0)
    put("/etc/environment", "")


def test_diagnostics_keep_bytes():
    bad = b"\xff"
    for tool, *argv in (("agetty", "-t", bad), ("getty", "-t", bad), ("agetty", "--nice", bad), ("agetty", b"../\xff"),
                        ("sulogin", "-t", bad), ("sulogin", b"no-\xff"), ("vlock", "-t", bad), ("vlock", bad)):
        done = subprocess.run([BINS / tool, *argv], capture_output=True, stdin=subprocess.DEVNULL, start_new_session=True)
        assert done.returncode == 1 and bad in done.stderr and "\ufffd".encode() not in done.stderr, (tool, argv, done)


def test_large_files():
    """A system can have more accounts than fit in 1 MiB."""
    rows = Path("/etc/passwd").read_text().splitlines()
    padding = "\n" * 1_100_000
    put("/etc/passwd", padding + next(row for row in rows if row.startswith("ub:")) + "\n")
    # vlock checks for a terminal before it reads the account files. Without -a, the
    # option -s does nothing.
    Terminal(BINS / "vlock", "-s", uid=2002).expect(b"unlock it.").send(b"\n").password().end(0)
    reset()
    put("/etc/hushlogins", padding + "ua\n")
    Terminal("/bin/login", "ua").password().send(b"exit\n").end(0)
    assert b"Last login" not in Terminal("/bin/login", "ua").password().send(b"exit\n").end(0)
    Path("/etc/hushlogins").unlink()


def test_getty_issue_operand():
    put("/tmp/test.issue", "banner-text\n")
    show = subprocess.run([BINS / "agetty", "--show-issue", "-f", "test.issue"], cwd="/tmp", capture_output=True,
                          stdin=subprocess.DEVNULL)
    assert show.stdout == b"banner-text\n", show


def test_terminal_types():
    """Without a type for the line, login names a dumb terminal and agetty and
    sulogin a vt102, as util-linux 2.41.5 does on a pseudoterminal."""
    put("/tmp/show", "#!/bin/sh\necho \"T=$TERM P=$PATH\"\n", 0o755)
    show = ("-l", "/tmp/show", "-n", "@line")
    for argv, term in ((show, b"vt102"), ((*show, "9600", "ansi"), b"ansi")):
        t = Terminal(BINS / "agetty", *argv, attach=False)
        t.expect(b"T=" + term + b" ").end()
    put("/etc/login.defs", "ROOT_LOGIN yes\nENV_ROOTPATH /r\nENV_SUPATH /s\n")
    text = Path("/etc/passwd").read_text()
    put("/etc/passwd", text.replace(":/root:/bin/sh", ":/root:/tmp/show"))
    put("/etc/shells", "/bin/sh\n/tmp/show\n")
    for given, term in (("", b"dumb"), ("foo", b"foo")):
        Terminal("/bin/login", "-f", "root", env={"TERM": given}).expect(b"T=" + term + b" P=/r\r").end(0)
    shadow("root", 1, "!")
    for given, term in (("", b"vt102"), ("foo", b"foo")):
        t = Terminal(BINS / "sulogin", "-e", env={"TERM": given, "SUSHELL": "/tmp/show"})
        t.expect(b"continue): ").send(b"\r").expect(b"T=" + term + b" ").end(0)


def test_getty_speeds():
    """agetty(8), --keep-baud: a BREAK goes on to the listed speeds, and then
    back to the speed the line had, here the pseudoterminal's 38400."""
    t = Terminal(BINS / "agetty", "-s", "@line", "9600,1200", attach=False).expect(b"login: ")
    seen = []
    for _ in range(4):
        seen.append(termios.tcgetattr(t.master)[5])
        # A NUL stands for the BREAK, and Control-D sends it on.
        t.send(b"\x00\x04").expect(b"login: ")
    assert seen == [termios.B38400, termios.B9600, termios.B1200, termios.B38400], seen
    t.child.terminate()
    t.end()


def test_getty():
    put("/etc/issue", "line \\l\n")
    t = Terminal(BINS / "agetty", "@line", attach=False)
    line = t.slave.removeprefix("/dev/")
    screen = t.expect(b"login: ").seen
    assert b"\x1b[2J\r\nline " + line.encode() in screen, screen
    assert records("/run/utmp") == [(6, line, "LOGIN")]
    t.send(b"\n").expect(b"login: ").send(b"ua\n").password().expect(b"$ ").send(b"exit\n")
    t.child.wait(20)
    # The next getty takes the line back and closes the session.
    assert os.stat(t.slave).st_uid == 2001
    second = subprocess.Popen([BINS / "agetty", line], stdin=subprocess.DEVNULL, start_new_session=True)
    t.expect(b"login: ")
    assert [r[0] for r in records("/var/log/wtmp")] == [7, 8], records("/var/log/wtmp")
    assert os.stat(t.slave).st_uid == 0 and "cmd=logout" in log()
    t.send(b"-froot\n")
    assert second.wait(20) == 1
    Path("/etc/issue").unlink()
    for argv in (("@line", "-a", "ua"),):
        auto = Terminal(BINS / "agetty", *argv, attach=False)
        auto.expect(b"$ ").send(b"id -un; exit\n").expect(b"\nua\r").end(0)
        asked = auto.seen.replace(b"Last login: ", b"")
        assert b"assword" not in asked and b"login: " not in asked, auto.seen
    quiet = Terminal(BINS / "agetty", "-J", "-t", "1", "@line", attach=False)
    quiet.end(0)
    assert b"\x1b" not in quiet.seen, quiet.seen


SQUATTER = """import fcntl, os, termios, time
os.setsid()
while True:
    try:
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)
        break
    except OSError:
        time.sleep(0.001)
open('/tmp/taken', 'w').close()
time.sleep(60)
"""


def test_a_left_program_does_not_keep_the_line():
    """Something of the last user takes the terminal as soon as the session has ended. The next getty gets it all the same,
    and nobody else has it."""
    put("/tmp/squatter", SQUATTER)
    Path("/tmp/taken").unlink(missing_ok=True)
    t = Terminal(BINS / "agetty", "@line", attach=False)
    line = t.slave.removeprefix("/dev/")
    t.expect(b"login: ").send(b"ua\n").password().expect(b"$ ")
    t.send(b"(trap '' HUP; python3 /tmp/squatter <&1 &); sleep 1; test -e /tmp/taken || echo not yet\n").expect(b"\nnot yet")
    t.send(b"exit\n")
    t.child.wait(20)
    end = time.monotonic() + 10
    while not Path("/tmp/taken").exists():
        assert time.monotonic() < end
        time.sleep(0.01)
    second = subprocess.Popen([BINS / "agetty", line], stdin=subprocess.DEVNULL, start_new_session=True)
    t.expect(b"login: ").send(b"ua\n").password().expect(b"$ ").send(b"ps -o comm= -t " + line.encode() + b"; echo end\n")
    assert b"python" not in t.expect(b"\nend").seen[-200:], t.seen
    t.send(b"exit\n")
    assert second.wait(20) == 0
    t.end()
    subprocess.run(["pkill", "-f", "/tmp/squatter"], check=True)


def test_telnetd():
    """A client that goes ends the shell and its job, and login closes the session."""
    listener = socket.create_server(("127.0.0.1", 0))
    for command, leaves in ((b"exec sleep 47", False), (b"exec sleep 47", True), (b"exec nohup sleep 47", True),
                            (b"trap '' HUP; sleep 46", True)):
        client = socket.create_connection(listener.getsockname())
        server, _ = listener.accept()
        daemon = subprocess.Popen([BINS / "telnetd"], stdin=server, stdout=server, stderr=server)
        server.close()
        seen = b""

        def expect(text):
            nonlocal seen
            client.settimeout(20)
            while text not in seen:
                data = client.recv(4096)
                assert data, seen
                seen += data
            seen = seen.partition(text)[2]
        expect(b"login: ")
        client.sendall(b"ua\r\n")
        expect(b"assword: ")
        client.sendall(GOOD + b"\r\n")
        expect(b"$ ")
        client.sendall(b"ps -o pid=,sid=,pgid= -p $$; echo $XDG_RUNTIME_DIR.\r\n")
        expect(b"$$; echo $XDG_RUNTIME_DIR.")
        expect(b"/run/user/2001.")
        client.sendall(command + b"\r\n")
        expect(command[-2:])
        # What is not read before the close would reset the connection.
        while select.select([client], [], [], 0.5)[0]:
            client.recv(4096)
        assert Path("/run/user/2001").is_dir() and records("/run/utmp")[-1][0] == 7
        client.sendall(b"" if leaves else b"\x03")
        if leaves:
            client.close()
        assert daemon.wait(20) == 0
        client.close()
        assert not Path("/run/user/2001").exists() and records("/run/utmp")[-1][0] == 8
        assert subprocess.run(["pgrep", "-f", "sleep 47"]).returncode == 1


def test_sulogin():
    Terminal(BINS / "sulogin").expect(b"continue): ").send(b"\x04").end(0)
    t = Terminal(BINS / "sulogin", "-p").password(b"wrong", b"continue): ").expect(b"Login incorrect")
    t.password(ROOT_PW, b"continue): ").send(b"echo $0 $(id -u); exit 4\n").expect(b"-sh 0")
    t.end(4)
    assert records("/var/log/btmp")[-1][2] == "root"
    Terminal(BINS / "sulogin", "-t", "1").end(0)
    Terminal(BINS / "sulogin", uid=2001).end(1)
    # A root password of a hash method sulogin cannot check is no reason for
    # --force to skip it: sulogin refuses as it does without --force.
    shadow("root", 1, "$nobody$0123456789abcdef$0123456789abcdefghijklmnopqrstuvwxyzABCDE")
    t = Terminal(BINS / "sulogin", "-e").expect(b"cannot be checked").send(b"\n")
    assert b"# " not in t.end(1)
    # Without a password there, Enter is all it takes. A line may send it as a carriage return.
    shadow("root", 1, "")
    t = Terminal(BINS / "sulogin").expect(b"continue): ").send(b"\r")
    t.expect(b"# ").send(b"exit\n").end(0)
    shadow("root", 1, "!")
    t = Terminal(BINS / "sulogin").expect(b"locked").send(b"\n")
    assert b"# " not in t.end(1)
    # --force still waits for Enter at the console before the shell.
    t = Terminal(BINS / "sulogin", "-e").expect(b"continue): ").send(b"\r")
    t.expect(b"# ").send(b"exit\n").end(0)
    Terminal(BINS / "sulogin", "-e").expect(b"continue): ").send(b"\x04").end(0)


def test_vlock():
    locked = b"Press Enter to unlock it."
    for uid, env in ((0, {"USER": "ua"}), (2001, {})):
        t = Terminal(BINS / "vlock", uid=uid, env=env).expect(locked)
        # Keys, an empty line, and a wrong password leave it locked.
        t.send(b"\x03\x1a\x1c").send(b"\n").password(b"wrong").expect(locked).send(b"\x04")
        time.sleep(0.3)
        assert t.child.poll() is None, t.seen
        t.expect(locked).send(b"\n").password().end(0)
    t = Terminal(BINS / "vlock", env={"USER": "ua", "VLOCK_MESSAGE": "mine"}).expect(b"mine").expect(locked)
    t.send(b"\n").password(ROOT_PW).end(0)
    assert b"virtual console" in Terminal(BINS / "vlock", "-a").end(1)
    assert b"only root" in Terminal(BINS / "vlock", "-a", uid=2001).end(1)
    shadow("root", 1, "!")
    assert b"no password" in Terminal(BINS / "vlock", env={"USER": "svc"}).end(1)


def test_without_shadow():
    # pwunconv(8) leaves the hashes in passwd, and every program finds them there.
    # So they do when pwconv(8) has made shadow and cannot write passwd.
    subprocess.run([BINS / "pwunconv"], check=True)
    assert not Path("/etc/shadow").exists()
    for halfway in (False, True):
        if halfway:
            Path("/etc/passwd-").unlink()
            Path("/etc/passwd-").mkdir()
            assert subprocess.run([BINS / "pwconv"], capture_output=True).returncode == 5
            Path("/etc/passwd-").rmdir()
            assert Path("/etc/shadow").exists() and "ua:$" in Path("/etc/passwd").read_text()
        assert b"\r\n2001\r" in Terminal("/bin/su", "ua", "-c", "id -u", uid=2002).password().end(0)
        Terminal("/bin/su", "ua", uid=2002).password(b"wrong").end(1)
        t = Terminal(BINS / "sulogin", "-e").password(ROOT_PW, b"continue): ")
        t.expect(b"# ").send(b"exit\n").end(0)
        Terminal(BINS / "vlock", uid=2001).expect(b"unlock it.").send(b"\n").password().end(0)
    subprocess.run([BINS / "pwconv"], check=True)
    assert "ua:x:" in Path("/etc/passwd").read_text()
    Terminal("/bin/su", "ua", "-c", "true", uid=2002).password().end(0)
    Path("/etc/shadow").unlink()
    # A lost shadow file is not the same: x is the password of nobody.
    put("/etc/passwd", "root:x:0:0::/root:/bin/sh\nua:x:2001:2001::/home/ua:/bin/sh\n"
        "ub:x:2002:2002::/home/ub:/bin/sh\n")
    Terminal("/bin/su", "ua", uid=2002).password(b"x").end(1)


def test_account_removal():
    def run(tool, *argv, code=0):
        done = subprocess.run([BINS / tool, *argv], capture_output=True)
        assert done.returncode == code, (tool, argv, done)

    run("addgroup", "new")
    run("addgroup", "--gid", "5", "other", code=21)
    run("addgroup", "new", code=11)
    run("addgroup", "--system", "sys")
    run("addgroup", "--system", "sys")
    run("addgroup", "--system", "new", code=13)
    run("addgroup", "--firstgid", "5", "--lastgid", "5", "full", code=22)
    run("addgroup", "Bad:name", code=31)
    run("addgroup", "a", "b", code=51)
    group = Path("/etc/group").read_text()
    assert "new:x:1000:\n" in group and "sys:x:100:\n" in group, group
    run("delgroup", "--system", "new", code=13)
    run("delgroup", "--system", "gone")
    run("delgroup", "gone", code=12)
    run("delgroup", "ua", code=82)
    run("delgroup", "--only-if-empty", "extra", code=41)
    run("deluser", "ub", "extra", code=42)
    run("deluser", "ua", "ua", code=43)
    run("deluser", "ua", "extra")
    run("delgroup", "--only-if-empty", "extra")
    # Debian's deluser ignores --group, and there is no user of that name.
    run("deluser", "--group", "new", code=12)
    run("delgroup", "new")
    run("deluser", "root", code=55)
    run("deluser", "--system", "ua", code=13)
    run("deluser", "--shell", "x", "ua", code=51)
    put("/home/ub/file", "x")
    os.symlink("/etc", "/home/ub/link")
    run("deluser", "--remove-home", "ub")
    assert not Path("/home/ub").exists() and Path("/etc/passwd").exists()
    for name in ("passwd", "shadow", "group"):
        text = Path("/etc", name).read_text()
        # Whole fields: a random hash can contain the letters of a name.
        assert not {"ub", "extra"} & set(re.split("[:,\n]", text)), text
    assert os.stat("/etc/shadow").st_mode & 0o777 == 0o600
    assert subprocess.run([BINS / "deluser", "ua"], user=2001, capture_output=True).returncode == 54
    # A process whose first thread alone has ended runs.
    script = ("import ctypes, threading, time; threading.Thread(target=time.sleep, args=(60,)).start(); "
              "ctypes.CDLL(None).pthread_exit(None)")
    running = subprocess.Popen([sys.executable, "-c", script], user=2003)
    end = time.monotonic() + 20
    while "State:\tZ" not in Path(f"/proc/{running.pid}/status").read_text():
        assert time.monotonic() < end
        time.sleep(0.05)
    run("userdel", "old", code=8)
    running.kill()
    running.wait()
    # A process that ended, and whose parent has not asked about it yet, does not run.
    ended = subprocess.Popen(["true"], user=2003)
    time.sleep(0.5)
    run("userdel", "old")
    ended.wait()


def test_missing_auth_log():
    """Debian installs no auth log, and a container has no /dev/kmsg."""
    path = Path("/var/log/auth.log")

    def run(*argv):
        done = subprocess.run([BINS / argv[0], *argv[1:]], capture_output=True, text=True)
        assert done.returncode == 0, (argv, done)
        return done

    Path("/dev/kmsg").unlink()
    for argv in (("useradd", "-m", "bob"), ("groupadd", "crew"), ("userdel", "bob"),
                 ("su", "root", "-c", "id")):
        path.unlink(missing_ok=True)
        done = run(*argv)
        assert done.stderr == "", done
        found = path.stat()
        assert (found.st_uid, found.st_gid, found.st_mode & 0o7777) == (0, 0, 0o640), (argv, found)
        assert f" {argv[0]}[" in log() and "result=ok" in log(), log()
    # A log that is not safe to write stops a session when nothing else takes the record. An
    # account has changed by then, so that is a warning.
    path.chmod(0o666)
    before = log()
    done = run("useradd", "carol")
    assert done.stderr.startswith("useradd: warning: no record of this in the auth log: /var/log/auth.log: "), done
    assert "carol:" in Path("/etc/passwd").read_text() and log() == before
    refused = subprocess.run([BINS / "su", "root", "-c", "id"], capture_output=True, text=True)
    assert refused.returncode == 1 and refused.stdout == "", refused
    assert refused.stderr.startswith("su: auth log: /var/log/auth.log: "), refused
    put("/dev/kmsg", "")
    done = run("su", "root", "-c", "id -u")
    assert done.stdout == "0\n" and done.stderr.startswith("su: unable to write log file /var/log/auth.log: "), done
    assert " su[" in Path("/dev/kmsg").read_text() and log() == before


def test_refusals_without_an_auth_log():
    """syslogd has the record of each refusal that the file does not take, and a refusal stays one."""
    for old in ("/srv/refusals", "/srv/refusals.pub"):
        Path(old).unlink(missing_ok=True)
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "/srv/refusals"], check=True)
    shutil.copy(BINS / "passwd", "/srv/passwd")
    os.chmod("/srv/passwd", 0o4755)
    put("/srv/refusals.conf", "Port 2225\nListenAddress 127.0.0.1\nHostKey /srv/refusals\nPidFile none\nPerSourcePenalties no\n")
    put("/srv/wrong", "#!/bin/sh\necho wrong\n", 0o755)
    device = Path("/dev/log")
    device.unlink(missing_ok=True)
    Path("/dev/kmsg").unlink()
    Path("/var/log/auth.log").chmod(0o666)
    before = log()
    locked = b"Press Enter to unlock it."

    def su():
        seen = Terminal("/bin/su", "ua", uid=2001).password(b"wrong").end(1)
        assert seen == b"Password: \r\nsu: Authentication failure\r\n", seen

    def login():
        Terminal("/bin/login", "ua").password(b"wrong").expect(b"Login incorrect").end(0)

    def sulogin():
        t = Terminal(BINS / "sulogin").password(b"wrong", b"continue): ").expect(b"Login incorrect")
        t.expect(b"continue): ").send(b"\x04").end(0)

    def vlock():
        t = Terminal(BINS / "vlock", env={"USER": "ua"}).expect(locked).send(b"\n").password(b"wrong").expect(locked)
        t.child.terminate()
        t.end()

    def passwd():
        t = Terminal("/srv/passwd", uid=2001).password(b"wrong")
        assert t.end() and t.child.returncode, t.seen

    def ssh():
        env = dict(os.environ, SSH_ASKPASS="/srv/wrong", SSH_ASKPASS_REQUIRE="force")
        server = subprocess.Popen([BINS / "sshd", "-De", "-f", "/srv/refusals.conf"], stderr=subprocess.DEVNULL)
        try:
            options = ("StrictHostKeyChecking=no", "UserKnownHostsFile=/dev/null", "NumberOfPasswordPrompts=1",
                       "PreferredAuthentications=password", "ConnectionAttempts=20", "Port=2225")
            done = subprocess.run(["ssh", "-F", "none", *(f"-o{o}" for o in options), "ua@127.0.0.1", "id"], env=env,
                                  capture_output=True, timeout=60, stdin=subprocess.DEVNULL)
            assert (done.returncode, done.stdout) == (255, b""), done
        finally:
            server.terminate()
            server.wait(20)

    def ftp():
        server, client = socket.create_server(("127.0.0.1", 0)), socket.socket()
        client.connect(server.getsockname())
        line = server.accept()[0]
        child = subprocess.Popen([BINS / "ftpd"], stdin=line, stdout=line, stderr=subprocess.DEVNULL)
        with server, client, line, client.makefile("rwb", 0) as talk:
            for said, code in ((b"", b"220"), (b"USER ua\r\n", b"331"), (b"PASS wrong\r\n", b"530")):
                talk.write(said)
                answer = talk.readline()
                while answer[3:4] == b"-":
                    answer = talk.readline()
                assert answer.startswith(code), (said, answer)
            talk.write(b"QUIT\r\n")
        child.wait(20)

    try:
        # Without syslogd nothing has the record, and the answer is the same.
        su()
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as heard:
            heard.bind(str(device))
            device.chmod(0o666)
            heard.settimeout(20)
            for refused, name, why in (
                (su, "su", "password"), (login, "login", "password"), (sulogin, "sulogin", "password"),
                (vlock, "vlock", "password"), (passwd, "passwd", "operation"), (ssh, "sshd", "password"), (ftp, "ftpd", "login"),
            ):
                refused()
                # Programs have other messages for syslogd too.
                while not (record := heard.recv(4096).decode()).startswith("<85>") or " result=" not in record:
                    pass
                assert f" {name}: " in record and f" result=refused:{why} " in record, (name, record)
        assert log() == before
    finally:
        device.unlink(missing_ok=True)


def test_interrupted_writer():
    """A kill at any moment leaves each file whole, and the recovery child
    leaves the state before or after the edit, no secret copies, and no locks."""
    names = ("group", "gshadow", "passwd", "shadow")
    state = lambda: tuple(Path("/etc", name).read_bytes() for name in names)
    rows = [row.split(":") for row in Path("/etc/group").read_text().splitlines()]
    put("/etc/gshadow", "".join(f"{row[0]}:!::{row[3]}\n" for row in rows), 0o600)

    def leftovers():
        found = {p.name for p in Path("/etc").iterdir()}
        return {n for n in found if n.endswith(("+", ".lock")) or n.startswith(".account-edit")} - {".pwd.lock"}

    def run(tool):
        subprocess.run([BINS / tool, "kill"], check=True, capture_output=True)

    old = state()
    start = time.monotonic()
    run("addgroup")
    whole = time.monotonic() - start
    new = state()
    # The edit changes group and gshadow, 2 of the 4 files.
    assert [a != b for a, b in zip(old, new)] == [True, True, False, False], new
    run("delgroup")
    assert state() == old
    ends = []
    for step in range(20):
        child = subprocess.Popen([BINS / "addgroup", "kill"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        time.sleep(whole * step / 16)
        child.kill()
        status = child.wait()
        found = state()
        # gshadow is renamed before group. The set is not one transaction.
        assert found in (old, (old[0], *new[1:]), new), (status, found)
        deadline = time.monotonic() + 10
        while leftovers():
            assert time.monotonic() < deadline, leftovers()
            time.sleep(0.002)
        found = state()
        # No later command has run, so this is what the recovery left.
        assert found in ((new,) if status == 0 else (old, new)), (status, found)
        assert status in (0, -signal.SIGKILL), (status, child.stdout.read())
        child.stdout.close()
        ends.append(status)
        if found == new:
            run("delgroup")
            assert state() == old
    assert -signal.SIGKILL in ends, ends


def run_all(cases):
    failed = False
    for name, case in list(cases.items()):
        if name.startswith("test_") and (len(sys.argv) < 3 or name in sys.argv[2:]):
            reset()
            try:
                case()
                print("ok", name, flush=True)
            except Exception:
                failed = True
                print("FAILED", name, flush=True)
                traceback.print_exc()
    sys.exit(failed)


if __name__ == "__main__":
    install()
    run_all(globals())
