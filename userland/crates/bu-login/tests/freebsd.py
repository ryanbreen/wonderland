"""Try the programs that know accounts on FreeBSD, as root and as ordinary users.

    python3 freebsd.py DIRECTORY --throwaway

The directory has FreeBSD builds of su, sudo, login, passwd, chsh, chfn, chage, vipw, useradd,
usermod, userdel, groupadd, gpasswd, and chpasswd, of which su, sudo, passwd, chsh, chfn, and
gpasswd are root's and set-user-ID, and of agetty, updatedb, locate, sa, and dmesg. The test makes accounts of its own and changes /etc/sudoers,
/etc/login.conf, and /var/run/nologin, so it is only for a machine that is thrown away afterward.

What our programs write is read back with the system's own: pw, id, su, chsh, and pwd_mkdb.
"""
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import signal
import subprocess
import sys
import termios
import time
import traceback

if len(sys.argv) != 3 or sys.argv[2] != "--throwaway" or os.uname().sysname != "FreeBSD" or os.getuid():
    sys.exit(__doc__)
BINS = Path(sys.argv[1]).resolve()
MASTER = Path("/etc/master.passwd")
DAY = 86400
PEOPLE = ("una", "ben", "shut", "gone", "due", "star", "wheel1", "wheel2", "short")
CLOSED = "Your account has expired; please contact your system administrator."
SCENES = []


def scene(function):
    SCENES.append(function)
    return function


def sh(*words, check=True, **more):
    done = subprocess.run([str(w) for w in words], capture_output=True, text=True, **more)
    assert not check or done.returncode == 0, (words, done)
    return done


def ours(name, *words, **more):
    return sh(BINS / name, *words, **more)


def row(user):
    """The ten fields that master.passwd has for a user."""
    found = [line.split(":") for line in MASTER.read_text().splitlines() if line.startswith(user + ":")]
    assert len(found) == 1, (user, found)
    return found[0]


def agree():
    """The system's databases say what master.passwd says, and nothing is left lying in /etc."""
    sh("pwd_mkdb", "-C", MASTER)
    for line in MASTER.read_text().splitlines():
        if line and not line.startswith("#"):
            shown = sh("pw", "usershow", line.split(":")[0]).stdout.strip()
            assert shown == line, (shown, line)
    public = [":".join([f[0], "*", *f[2:4], *f[7:]]) for f in
              (line.split(":") for line in MASTER.read_text().splitlines() if ":" in line)]
    assert [line for line in Path("/etc/passwd").read_text().splitlines() if ":" in line] == public
    modes = {"master.passwd": 0o600, "spwd.db": 0o600, "passwd": 0o644, "pwd.db": 0o644, "group": 0o644}
    for name, mode in modes.items():
        info = Path("/etc", name).stat()
        assert (info.st_uid, info.st_gid, info.st_mode & 0o7777) == (0, 0, mode), name
    left = [f.name for f in Path("/etc").iterdir() if f.name.endswith("+") or f.name.startswith(".account-edit")]
    assert not left, left


def reset():
    """The accounts as they are at the start of a scene, made with the system's own programs."""
    Path("/var/run/nologin").unlink(missing_ok=True)
    for left in Path("/etc").glob("master.passwd.edited*"):
        left.unlink()
    for user in ("uma", "bea"):
        sh("pw", "userdel", user, check=False)
    for user in PEOPLE:
        if sh("pw", "usershow", user, check=False).returncode:
            sh("pw", "useradd", user, "-m", "-s", "/bin/sh")
        sh("pw", "usermod", user, "-h", "0", "-s", "/bin/sh", "-L", "", "-e", "0", "-p", "0", "-c", user, "-G", "",
           input=f"{user}-pw\n")
        Path("/home", user, ".hushlogin").touch()
    sh("pw", "usermod", "toor", "-h", "0", input="toor-pw\n")
    sh("pw", "lock", "shut")
    yesterday = str(int(time.time()) - DAY)
    sh("pw", "usermod", "gone", "-e", yesterday)
    sh("pw", "usermod", "due", "-p", yesterday)
    sh("pw", "usermod", "star", "-w", "no")
    sh("pw", "groupmod", "wheel", "-m", "wheel1")
    sh("pw", "usermod", "wheel2", "-g", "wheel")
    sudoers = Path("/etc/sudoers")
    sudoers.write_text("root ALL=(ALL:ALL) ALL\n%wheel ALL=(ALL:ALL) ALL\n"
                       "shut ALL=(ALL) NOPASSWD: ALL\ngone ALL=(ALL) NOPASSWD: ALL\ndue ALL=(ALL) ALL\n")
    sudoers.chmod(0o440)


class Terminal:
    """A program on a terminal of its own, which a user started."""

    def __init__(self, *argv, user=None, env=None):
        ids = [int(n) for n in row(user)[2:4]] if user else [0, 0]
        groups = [int(n) for n in sh("id", "-G", user).stdout.split()] if user else [0, 5]
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.setgroups(groups)
            os.setresgid(ids[1], ids[1], ids[1])
            os.setresuid(ids[0], ids[0], ids[0])
            os.chdir("/")
            os.execve(argv[0], [str(a) for a in argv],
                      {"PATH": "/bin:/usr/bin:/sbin:/usr/sbin", "TERM": "dumb", "HOME": "/", **(env or {})})
        self.seen, self.at = "", 0

    def pump(self, seconds):
        if not select.select([self.fd], [], [], seconds)[0]:
            return False
        try:
            data = os.read(self.fd, 4096)
        except OSError:
            return False
        self.seen += data.decode("utf-8", "replace").replace("\r\n", "\n")
        return bool(data)

    def expect(self, text, seconds=20):
        end = time.monotonic() + seconds
        while text not in self.seen[self.at:]:
            assert time.monotonic() < end, (text, self.seen)
            self.pump(0.2)
        self.at = self.seen.index(text, self.at) + len(text)
        return self

    def answer(self, prompt, text):
        self.expect(prompt)
        # The program turns the echo off before it asks, and throws away what came before.
        time.sleep(0.1)
        os.write(self.fd, text.encode() + b"\n")
        return self

    def end(self, status=None):
        end = time.monotonic() + 30
        while True:
            more = self.pump(0.05)
            pid, code = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                break
            assert more or time.monotonic() < end, self.seen
        while self.pump(0.05):
            pass
        os.close(self.fd)
        code = os.waitstatus_to_exitcode(code)
        assert status is None or code == status, (code, self.seen)
        return self.seen


def su(target, password, *more, user="ben", path=None):
    program = Terminal(path or BINS / "su", *more, target, "-c", "echo it is $(id -un)", user=user)
    return program.answer("assword:", password)


def refused(text):
    assert "it is" not in text, text
    return text


@scene
def su_asks_for_the_password_of_the_target():
    assert "it is una" in su("una", "una-pw").end(0)
    refused(su("una", "ben-pw").end(1))
    refused(su("una", "").end(1))
    refused(su("star", "*").end(1))
    refused(su("nobody", "").end(1))
    refused(su("not-there", "x").end(1))


@scene
def only_wheel_becomes_root():
    # In wheel by group(5), and with it as the primary group. This is a system hash of root's other name.
    for user in ("wheel1", "wheel2"):
        assert "it is root" in su("toor", "toor-pw", user=user).end(0)
        refused(su("toor", "ben-pw", user=user).end(1))
    # Anybody else is not asked for a password, whether the account has one or not.
    said = set()
    for target in ("toor", "root"):
        program = Terminal(BINS / "su", target, "-c", "echo it is $(id -un)", user="ben")
        said.add(refused(program.end(1)))
    assert len(said) == 1 and "assword" not in said.pop(), said
    # What counts is the entry, as for the system's su, and not the groups that a process has.
    sh("pw", "groupmod", "wheel", "-d", "wheel1")
    assert "assword" not in refused(Terminal(BINS / "su", "toor", "-c", "echo it is $(id -un)", user="wheel1").end(1))
    # Root needs no group.
    assert "it is root" in Terminal(BINS / "su", "toor", "-c", "echo it is $(id -un)").end(0)


@scene
def su_refuses_locks_and_ends():
    # A locked password says nothing of the lock.
    assert CLOSED not in refused(su("shut", "shut-pw").end(1))
    refused(su("shut", "*LOCKED*").end(1))
    assert CLOSED in refused(su("gone", "gone-pw").end(1))
    assert CLOSED not in refused(su("gone", "wrong").end(1))
    for user in ("shut", "gone"):
        assert CLOSED in refused(Terminal(BINS / "su", user, "-c", "echo it is $(id -un)").end(1))
    assert "it is star" in Terminal(BINS / "su", "star", "-c", "echo it is $(id -un)").end(0)


@scene
def an_old_password_has_to_be_changed():
    refused(su("due", "wrong").end(1))
    program = su("due", "due-pw").expect("You are required to change your password")
    program.answer("Current password:", "due-pw").answer("New password:", "brand-new").answer("Retype", "brand-new")
    assert "it is due" in program.end(0)
    assert row("due")[1].startswith("$6$") and row("due")[5:7] == ["0", "0"], row("due")[5:7]
    agree()
    # Neither the system's su nor ours takes the old one after that.
    assert "it is due" in su("due", "brand-new", path="/usr/bin/su").end(0)
    refused(su("due", "due-pw", path="/usr/bin/su").end(1))
    refused(su("due", "due-pw").end(1))
    # Somebody who does not choose one does not get in.
    sh("pw", "usermod", "due", "-p", "1")
    program = su("due", "brand-new").answer("Current password:", "brand-new").answer("New password:", "a")
    program.answer("Retype", "a").answer("New password:", "").answer("Retype", "")
    program.answer("New password:", "x").answer("Retype", "y")
    refused(program.end(1))
    assert row("due")[5] == "1"


@scene
def sudo_asks_the_caller():
    def sudo(user, *words, password=None):
        program = Terminal(BINS / "sudo", *words, "/bin/sh", "-c", "echo it is $(id -un)", user=user)
        return program.answer("assword", password) if password else program

    assert "it is root" in sudo("wheel1", "-k", password="wheel1-pw").end(0)
    program = sudo("wheel1", "-k", password="wrong")
    for _ in range(2):
        program.answer("assword", "wrong")
    refused(program.end(1))
    refused(sudo("ben", password="ben-pw").end(1))
    # NOPASSWD does not open a locked account, or one that has ended.
    for user in ("shut", "gone"):
        refused(sudo(user).end(1))
        refused(sudo(user, "-n").end(1))
    refused(sudo("due", "-n").end(1))


def login(user, password=None, *words):
    program = Terminal(BINS / "login", *words, user)
    if password is not None:
        program.answer("assword:", password)
    return program


def inside(program):
    program.expect("$ ")
    os.write(program.fd, b"echo it is $(id -un) $(logname) $LOGNAME; umask; echo $PATH; exit\n")
    return program.end()


@scene
def login_lets_in_whom_it_should():
    seen = inside(login("una", "una-pw"))
    assert "it is una una una\n0022\n/sbin:/bin:/usr/sbin:/usr/bin" in seen, seen
    login("una", "wrong").expect("Login incorrect")
    for user in ("shut", "star"):
        login(user, f"{user}-pw").expect("Login incorrect")
    login("gone", "gone-pw").expect(CLOSED)
    # Without a password too, a lock holds.
    for user in ("shut", "gone"):
        assert "$ " not in login(user, None, "-f").end(1)
    assert "it is star" in inside(login("star", None, "-f"))
    # Pseudoterminals are not secure in ttys(5), so root does not log in there.
    login("toor", "toor-pw").expect("Login incorrect")


@scene
def nologin_and_the_login_class():
    Path("/var/run/nologin").write_text("Closed for the night.\n")
    login("una", None).expect("Closed for the night.").expect("Login incorrect")
    Path("/var/run/nologin").unlink()
    conf = Path("/etc/login.conf")
    before = conf.read_text()
    try:
        conf.write_text(before + "\nstrict:\\\n\t:ttys.deny=pts/*:\\\n\t:tc=default:\n"
                        "\ntight:\\\n\t:umask=077:\\\n\t:openfiles=99:\\\n\t:setenv=TIGHT=yes:\\\n"
                        "\t:passwordtime=10d:\\\n\t:tc=default:\n"
                        "\nnever:\\\n\t:times.deny=Any0000-2359:\\\n\t:tc=default:\n")
        sh("cap_mkdb", conf)
        for name in ("strict", "never"):
            sh("pw", "usermod", "una", "-L", name)
            login("una", "una-pw").expect("Login incorrect")
        sh("pw", "usermod", "una", "-L", "tight")
        program = login("una", "una-pw").expect("$ ")
        os.write(program.fd, b"echo $(umask) $(ulimit -n) $TIGHT $(ps -o class= -p $$); exit\n")
        assert "0077 99 yes tight" in program.end()
        # A new password is good for as long as the class says.
        ours("chpasswd", input="una:another-one\n")
        due = int(row("una")[5]) - time.time()
        assert row("una")[4] == "tight" and 9.9 * DAY < due < 10.1 * DAY, row("una")
        agree()
    finally:
        conf.write_text(before)
        sh("cap_mkdb", conf)


@scene
def every_hash_of_the_system():
    conf = Path("/etc/login.conf")
    before = conf.read_text()
    assert before.count(":passwd_format=sha512:") == 1
    try:
        for name, made in (("sha512", "$6$"), ("sha256", "$5$"), ("blf", "$2b$"), ("md5", "$6$"), ("des", "$6$")):
            conf.write_text(before.replace("passwd_format=sha512", f"passwd_format={name}"))
            sh("cap_mkdb", conf)
            sh("pw", "usermod", "una", "-h", "0", input="of-pw\n")
            seen = su("una", "of-pw")
            assert "it is una" in seen.end(), (name, seen.seen)
            ours("chpasswd", input="una:of-ours\n")
            assert row("una")[1].startswith(made), (name, row("una")[1][:4])
            assert "it is una" in su("una", "of-ours", path="/usr/bin/su").end(0)
            assert "it is una" in su("una", "of-ours").end(0)
    finally:
        conf.write_text(before)
        sh("cap_mkdb", conf)


@scene
def users_change_their_own_entries():
    program = Terminal(BINS / "passwd", user="una").answer("Current password:", "una-pw")
    program.answer("New password:", "my-new-one").answer("Retype", "my-new-one").end(0)
    agree()
    assert "it is una" in su("una", "my-new-one", path="/usr/bin/su").end(0)
    assert "it is una" in su("una", "my-new-one").end(0)
    before = MASTER.read_bytes()
    program = Terminal(BINS / "passwd", user="una").answer("Current password:", "wrong")
    program.end(10)
    Terminal(BINS / "passwd", "ben", user="una").end(1)
    for options in (["-l", "ben"], ["-d", "una"], ["-u", "una"], ["-S", "ben"]):
        assert Terminal(BINS / "passwd", *options, user="una").end() and MASTER.read_bytes() == before
    program = Terminal(BINS / "passwd", user="una").answer("Current password:", "my-new-one")
    program.answer("New password:", "l" * 128).answer("Retype", "l" * 128).end(1)
    assert MASTER.read_bytes() == before
    program = Terminal(BINS / "chsh", "-s", "/bin/tcsh", user="una").answer("assword:", "my-new-one")
    program.end(0)
    assert row("una")[9] == "/bin/tcsh"
    program = Terminal(BINS / "chsh", "-s", "/bin/ls", user="una").answer("assword:", "my-new-one")
    assert program.end() and row("una")[9] == "/bin/tcsh"
    Terminal(BINS / "chsh", "-s", "/bin/sh", "ben", user="una").end(1)
    agree()


@scene
def root_changes_the_rest():
    hashed = row("una")[1]
    ours("passwd", "-l", "una")
    assert row("una")[1] == "*LOCKED*" + hashed
    assert sh("pw", "unlock", "una") and row("una")[1] == hashed
    ours("passwd", "-u", "shut")
    assert "*LOCKED*" not in row("shut")[1]
    ours("chage", "-E", "2030-01-02", "una")
    assert row("una")[6] == "1893542400"
    ours("chage", "-E", "-1", "una")
    ours("passwd", "-e", "una")
    assert row("una")[5:7] == ["1", "0"]
    before = MASTER.read_bytes()
    for options in (["chage", "-M", "90"], ["chage", "-m", "3"], ["chage", "-I", "3"], ["passwd", "-w", "3"]):
        done = ours(*options, "ben", check=False)
        assert done.returncode and "has no place for" in done.stderr, done
    assert MASTER.read_bytes() == before
    agree()
    sh("pw", "usermod", "una", "-L", "staff")
    ours("usermod", "-l", "uma", "-c", "Uma", "una")
    assert row("uma")[4] == "staff" and row("uma")[1] == hashed
    ours("usermod", "-l", "una", "uma")
    # So does a record that is not the last one, which moves.
    sh("pw", "usermod", "ben", "-L", "staff", "-p", "2000000000", "-e", "2100000000")
    before = row("ben")
    ours("usermod", "-l", "bea", "ben")
    assert row("bea") == ["bea", *before[1:]], (row("bea"), before)
    agree()
    ours("usermod", "-l", "ben", "bea")
    assert row("ben") == before
    ours("groupadd", "ours")
    ours("useradd", "-m", "-G", "ours", "newbie")
    assert row("newbie")[1:2] + row("newbie")[4:7] == ["*", "", "0", "0"] and row("newbie")[9] == "/bin/sh"
    assert "ours" in sh("id", "-Gn", "newbie").stdout
    ours("gpasswd", "-d", "newbie", "ours")
    # There is no place for these, so they are not passed over.
    for words in (["-A", "una"], ["-r"], ["-R"]):
        assert "no administrators or password" in ours("gpasswd", *words, "ours", check=False).stderr
    assert re.search(r"^ours:\*:\d+:$", Path("/etc/group").read_text(), re.M)
    ours("userdel", "-r", "newbie")
    ours("groupdel", "ours")
    assert not Path("/home/newbie").exists() and "newbie" not in Path("/etc/group").read_text()
    ours("chfn", "-f", "Una U", "-r", "12", "una")
    assert row("una")[7].startswith("Una U,12")
    ours("groupadd", "ours")
    for option in ("-a", "-d"):
        ours("groupmems", "-g", "ours", option, "ben")
        assert ("ours" in sh("id", "-Gn", "ben").stdout.split()) == (option == "-a")
    ours("groupdel", "ours")
    assert "it is una" in ours("runuser", "-u", "una", "--", "sh", "-c", "echo it is $(id -un)").stdout
    ours("adduser", "--disabled-password", "--comment", "New", "newbie")
    assert row("newbie")[1:2] + row("newbie")[9:] == ["*", "/bin/sh"]
    ours("deluser", "--remove-home", "newbie")
    ours("newusers", input="newbie:newbie-pw:::New:/home/newbie:/bin/sh\n")
    assert "it is newbie" in su("newbie", "newbie-pw", path="/usr/bin/su").end(0)
    ours("userdel", "-r", "newbie")
    for name in ("pwck", "pwconv"):
        assert "/etc/master.passwd" in ours(name, check=False).stderr
    agree()


@scene
def vipw_edits_the_one_file():
    editor = Path("/tmp/editor")
    editor.write_text('#!/bin/sh\nsed -i "" -e "$SCRIPT" "$1"\n')
    editor.chmod(0o755)

    def vipw(script, answers=""):
        env = {"EDITOR": str(editor), "SCRIPT": script, "PATH": os.environ["PATH"]}
        return ours("vipw", check=False, env=env, input=answers)

    assert vipw("s/^una:\\(.*\\):una:/una:\\1:Una herself:/").returncode == 0
    assert row("una")[7] == "Una herself"
    agree()
    before = MASTER.read_bytes()
    for script in ("s/^una:.*/una:x:1/", "/:0:0:/d", "s/^una:/ben:/", "s/^una:\\([^:]*\\):[0-9]*/una:\\1:abc/"):
        done = vipw(script, "n\n")
        assert done.returncode and MASTER.read_bytes() == before, (script, done)
    agree()


@scene
def vipw_keeps_what_was_edited():
    editor = Path("/tmp/editor")
    editor.write_text('#!/bin/sh\nsed -i "" -e "s/^una:.*/una:x:1/" "$1"\n[ -z "$STOP" ] || kill -"$STOP" $PPID\n')
    editor.chmod(0o755)
    before = MASTER.read_bytes()
    kept = [Path("/etc", name) for name in ("master.passwd.edited", "master.passwd.edited-2")]
    try:
        for place, stop in zip(kept, ("", "KILL")):
            env = {"EDITOR": str(editor), "STOP": stop, "PATH": os.environ["PATH"]}
            done = ours("vipw", check=False, env=env, input="n\n")
            assert MASTER.read_bytes() == before
            # A killed one leaves it to what waits for its end, or to the next program.
            said = done.stderr + (ours("usermod", "-c", "after", "ben").stderr if stop else "")
            assert str(place) in said and b"\nuna:x:1\n" in place.read_bytes(), said
            assert place.stat().st_mode & 0o7777 == 0o600 and row("una")[7] == "una"
        agree()
    finally:
        for place in kept:
            place.unlink(missing_ok=True)
    # Without a change there is nothing to keep.
    ours("vipw", env={"EDITOR": "/usr/bin/true", "PATH": os.environ["PATH"]})
    assert not kept[0].exists()


@scene
def another_root_can_be_named_from_here():
    tree = Path("/tmp/tree")
    sh("mkdir", "-p", tree / "etc")
    for name in ("master.passwd", "group"):
        sh("cp", "-p", Path("/etc", name), tree / "etc" / name)
    sh("pwd_mkdb", "-p", "-d", tree / "etc", tree / "etc/master.passwd")
    before = MASTER.read_bytes()
    ours("usermod", "-P", "tree", "-c", "Elsewhere", "una", cwd="/tmp")
    ours("usermod", "-P", "./tree/", "-s", "/bin/csh", "una", cwd="/tmp")
    fields = [line.split(":") for line in (tree / "etc/master.passwd").read_text().splitlines()]
    assert [f[7:] for f in fields if f[0] == "una"] == [["Elsewhere", "/home/una", "/bin/csh"]]
    assert "Elsewhere" in sh("pw", "-V", tree / "etc", "usershow", "una").stdout
    assert MASTER.read_bytes() == before


@scene
def locks_are_shared_with_the_system():
    holder = "import fcntl, sys, time; f = open(sys.argv[1]); fcntl.flock(f, 2); print('held', flush=True); time.sleep(60)"
    for name in ("master.passwd", "group"):
        held = subprocess.Popen([sys.executable, "-c", holder, f"/etc/{name}"], stdout=subprocess.PIPE)
        held.stdout.readline()
        before = MASTER.read_bytes()
        done = ours("usermod", "-c", "never", "una", check=False)
        assert done.returncode and "try again later" in done.stderr and MASTER.read_bytes() == before, done
        held.kill()
        held.wait()
        ours("usermod", "-c", "then", "una")
    # The system's program waits for ours, and finds the new file.
    editor = Path("/tmp/editor")
    editor.write_text('#!/bin/sh\nsleep 2\nsed -i "" -e "s/^una:\\(.*\\):then:/una:\\1:ours:/" "$1"\n')
    editor.chmod(0o755)
    env = {"EDITOR": str(editor), "PATH": os.environ["PATH"]}
    slow = subprocess.Popen([BINS / "vipw", "-q"], env=env)
    time.sleep(1)
    assert "busy" in sh("chsh", "-s", "/bin/csh", "ben", check=False).stderr
    sh("pw", "usermod", "ben", "-c", "theirs")
    assert slow.wait() == 0
    assert (row("una")[7], row("ben")[7]) == ("ours", "theirs")
    agree()


@scene
def a_lost_writer_leaves_whole_accounts():
    """Kill usermod at many moments. The next program puts everything in order."""
    for step in range(60):
        name = f"lost {step}"
        writer = subprocess.Popen([BINS / "usermod", "-c", name, "una"], start_new_session=True)
        time.sleep(step / 1000)
        try:
            os.killpg(writer.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        writer.wait()
        ours("usermod", "-c", "whole", "ben")
        agree()
        ours("usermod", "-c", "again", "ben")


@scene
def a_lost_writer_does_not_stop_the_system():
    """The same, but the system's program comes first, and what it changes stays."""
    for step in range(60):
        ours("usermod", "-c", "before", "-G", "", "una")
        writer = subprocess.Popen([BINS / "usermod", "-c", "after", "-G", "operator", "una"], start_new_session=True)
        time.sleep(step / 1000)
        try:
            os.killpg(writer.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        writer.wait()
        sh("pw", "usermod", "ben", "-c", f"theirs {step}")
        ours("usermod", "-c", "whole", "star")
        assert row("ben")[7] == f"theirs {step}"
        # All of the change, or none of it. A member of a group whose record was not replaced yet is none.
        member = "operator" in sh("id", "-Gn", "una").stdout.split()
        assert (row("una")[7], member) in (("before", False), ("after", True)), (step, row("una")[7], member)
        agree()


@scene
def writers_of_both_kinds_at_once():
    for step in range(40):
        ours_now = subprocess.Popen([BINS / "usermod", "-c", f"ours {step}", "una"], stderr=subprocess.PIPE, text=True)
        time.sleep(step / 2000)
        sh("pw", "usermod", "ben", "-c", f"theirs {step}")
        said = ours_now.communicate()[1]
        assert ours_now.returncode == 0, said
        assert (row("una")[7], row("ben")[7]) == (f"ours {step}", f"theirs {step}")
        agree()


@scene
def agetty_starts_the_login_of_the_system():
    for more in ([], ["-E", "--nohostname", "-H", "192.0.2.7"]):
        program = Terminal(BINS / "agetty", *more, "-a", "una", "-").expect("$ ")
        os.write(program.fd, b"echo it is $(id -un); who; exit\n")
        seen = program.end()
        assert "it is una" in seen and "illegal" not in seen and ("192.0.2.7" in seen) == bool(more), seen


@scene
def no_names_that_nobody_cannot_see():
    top = Path("/tmp/names")
    sh("rm", "-rf", top)
    (top / "open").mkdir(parents=True)
    (top / "closed").mkdir(mode=0o700)
    for folder in ("open", "closed"):
        (top / folder / f"in-{folder}").touch()
    store = Path("/tmp/names.db")

    def names(*options, reader="una", **env):
        ours("updatedb", f"--output={store}", "--prunepaths=/nowhere", *options, env={**os.environ, **env})
        mode = store.stat().st_mode & 0o7777
        ids = {"user": reader, "group": reader, "extra_groups": []} if reader else {}
        done = ours("locate", "-d", store, "in-", check=False, **ids)
        return mode, [Path(line).name for line in done.stdout.splitlines()]

    for way in ("--localpaths", "--netpaths"):
        other = "--netpaths=" if way == "--localpaths" else "--localpaths="
        user = "--localuser" if way == "--localpaths" else "--netuser"
        assert names(f"{way}={top}", other) == (0o644, ["in-open"])
        # Who asks for root's view gets it alone.
        assert names(f"{way}={top}", other, f"{user}=root") == (0o600, [])
        assert names(f"{way}={top}", other, reader=None, **{user[2:].upper(): "root"}) == (0o600, ["in-closed", "in-open"])
    sh("rm", "-rf", top, store)


@scene
def the_units_of_sa():
    records = Path("/tmp/records")
    records.write_bytes(b"")
    records.chmod(0o600)
    sh("accton", records)
    try:
        sh("dd", "if=/dev/zero", "of=/tmp/records.big", "bs=64k", "count=100", "oflag=sync")
        sh("sort", "-o", "/dev/null", "/usr/share/dict/words")
    finally:
        sh("accton")
        Path("/tmp/records.big").unlink()

    def read(text):
        rows = re.findall(r"([\d.]+)k mem\s+([\d.]+) io (\S+)", text)
        return [(int(memory), int(io), name) for memory, io, name in rows]
    theirs, own = read(sh("sa", "-iu", records).stdout), read(ours("sa", "-iu", records).stdout)
    assert theirs == own and any(io > 50 for _, io, _ in own) and any(memory > 50 for memory, _, _ in own), (theirs, own)


@scene
def the_kernel_log_is_cleared():
    ours("dmesg", "-C")
    Path("/dev/console").write_text("one of ours\n")
    assert "one of ours" in ours("dmesg").stdout
    assert "one of ours" in ours("dmesg", "-c").stdout
    assert "one of ours" not in ours("dmesg").stdout
    # What does not fit is not thrown away.
    line = "x" * 60
    with open("/dev/console", "w") as console:
        for number in range(1000):
            console.write(f"{number:04} {line}\n")
    seen = re.findall(rf"(\d{{4}}) {line}", ours("dmesg", "-c").stdout)
    assert seen == [f"{number:04}" for number in range(1000)], (len(seen), seen[:1])


def main():
    failed = 0
    for one in SCENES:
        try:
            reset()
            one()
            print(f"pass {one.__name__}", flush=True)
        except Exception:
            failed += 1
            print(f"FAIL {one.__name__}", flush=True)
            traceback.print_exc()
    print(f"{len(SCENES) - failed} of {len(SCENES)} pass")
    return failed != 0


sys.exit(main())
