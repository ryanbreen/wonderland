#!/usr/bin/env python3
"""Log in to our sshd on FreeBSD in every way, with the system's own ssh and sftp.

    python3 freebsd.py DIRECTORY --throwaway [SCENE...]

DIRECTORY has FreeBSD builds of ssh, sshd, and sftp-server, in a place that every account can read. This runs as root and by hand: it makes
accounts with passwords of their own, a server on port 2222, and changes /etc/login.conf and
/usr/local/etc/rc.d, so it is only for a machine that is thrown away afterward. The system's sshd
goes on beside it.
"""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import pty
import re
import select
import shutil
import socket
import subprocess
import sys
import threading
import time
import traceback

if len(sys.argv) < 3 or sys.argv[2] != "--throwaway" or os.uname().sysname != "FreeBSD" or os.getuid():
    sys.exit(__doc__)
BINS = Path(sys.argv[1]).resolve()
HERE = Path(__file__).resolve().parent
HOME = Path("/tmp/sshd-test")
PORT = 2222
LOG = HOME / "log"
USERS = ("una", "ben", "shut", "gone", "due", "star", "nosh")
SCENES = []


def scene(function):
    SCENES.append(function)
    return function


def sh(*words, check=True, **more):
    done = subprocess.run([str(w) for w in words], capture_output=True, text=True, timeout=60, **more)
    assert not check or done.returncode == 0, (words, done)
    return done


def reset():
    Path("/var/run/nologin").unlink(missing_ok=True)
    for user in USERS:
        if sh("pw", "usershow", user, check=False).returncode:
            sh("pw", "useradd", user, "-m")
        sh("pw", "usermod", user, "-h", "0", "-s", "/bin/sh", "-L", "", "-e", "0", "-p", "0", "-c", user, "-G", "",
           input=f"{user}-pw\n")
        folder = Path("/home", user, ".ssh")
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(mode=0o700)
        # The one of the system asks the terminal for its size, and throws away what was typed.
        for name in (".profile", ".hushlogin"):
            Path("/home", user, name).unlink(missing_ok=True)
        shutil.copy(HOME / "key.pub", folder / "authorized_keys")
        sh("chown", "-R", user, folder)
    yesterday = str(int(time.time()) - 86400)
    sh("pw", "lock", "shut")
    sh("pw", "usermod", "gone", "-e", yesterday)
    sh("pw", "usermod", "due", "-p", yesterday)
    sh("pw", "usermod", "star", "-w", "no")
    sh("pw", "usermod", "nosh", "-s", "/usr/sbin/nologin")
    folder = Path("/root/.ssh")
    folder.mkdir(mode=0o700, exist_ok=True)
    file = folder / "authorized_keys"
    text = file.read_text() if file.exists() else ""
    own = (HOME / "key.pub").read_text()
    if own not in text:
        file.write_text(text + own)


class Server:
    """Our sshd with these lines of configuration, in the foreground."""

    def __init__(self, *lines):
        text = [f"Port {PORT}", "ListenAddress 127.0.0.1", "PidFile none", "PerSourcePenalties no",
                f"HostKey {HOME}/host", *lines, "UsePAM no"]
        (HOME / "config").write_text("\n".join(text) + "\n")
        with open(LOG, "wb") as log:
            self.process = subprocess.Popen([BINS / "sshd", "-D", "-e", "-f", HOME / "config"], stderr=log,
                                            stdin=subprocess.DEVNULL)

    def __enter__(self):
        listening()
        return self

    def __exit__(self, *_):
        self.process.terminate()
        assert self.process.wait(10) == 0


def listening():
    for _ in range(300):
        try:
            socket.create_connection(("127.0.0.1", PORT)).close()
            return
        except OSError:
            time.sleep(0.02)
    raise AssertionError("no server: " + LOG.read_text())


OPTIONS = ("-F", "none", "-o", "StrictHostKeyChecking=yes", "-o", f"UserKnownHostsFile={HOME}/known",
           "-o", "LogLevel=INFO", "-o", "NumberOfPasswordPrompts=1")
KEY = ("-o", "IdentitiesOnly=yes", "-i", str(HOME / "key"), "-o", "PreferredAuthentications=publickey")


def ssh(user, *words, answers=None, options=(), method="password,keyboard-interactive", **more):
    """The system's ssh, with the key, or with answers to the questions instead."""
    environment = dict(os.environ)
    way = KEY
    if answers is not None:
        # Several can ask at the same time.
        file = HOME / f"answers-{threading.get_ident()}"
        file.write_text("".join(f"{a}\n" for a in answers))
        environment |= {"SSH_ASKPASS": str(HOME / "ask"), "SSH_ASKPASS_REQUIRE": "force", "ANSWERS": str(file)}
        way = ("-o", "PubkeyAuthentication=no", "-o", f"PreferredAuthentications={method}")
    more = {"input": "", **more}
    return sh("ssh", *OPTIONS, *way, *options, "-p", PORT, f"{user}@127.0.0.1", *words, check=False,
              env=environment, **more)


def inside(done, user):
    assert done.returncode == 0 and f"it is {user}" in done.stdout, (done, LOG.read_text())


def outside(done):
    assert done.returncode == 255 and "it is" not in done.stdout, (done, LOG.read_text())


WHO = "echo it is $(id -un)"


def on_a_terminal(user, answers, *words):
    """What a login by password shows on a terminal, where each of the words answers a question."""
    (HOME / "answers").write_text("".join(f"{a}\n" for a in answers))
    pid, fd = pty.fork()
    if pid == 0:
        os.environ.update(SSH_ASKPASS=str(HOME / "ask"), SSH_ASKPASS_REQUIRE="force", ANSWERS=str(HOME / "answers"))
        os.execvp("ssh", ["ssh", *OPTIONS, "-o", "PubkeyAuthentication=no", "-tt", "-p", str(PORT), f"{user}@127.0.0.1"])
    seen, words, end = "", list(words), time.monotonic() + 20
    while time.monotonic() < end and select.select([fd], [], [], 10)[0]:
        try:
            new = os.read(fd, 4096).decode()
        except OSError:
            break
        if not new:
            break
        seen += new
        if words and seen.endswith(": "):
            os.write(fd, (words.pop(0) + "\n").encode())
    os.close(fd)
    os.waitpid(pid, 0)
    return seen


@scene
def keys():
    with Server():
        for user in ("una", "star"):
            inside(ssh(user, WHO), user)
        # A lock and an end keep keys out too, and what the shell says is the shell's.
        outside(ssh("shut", WHO))
        done = ssh("gone", WHO)
        outside(done)
        assert "account has expired" in done.stderr, done
        done = ssh("nosh", WHO)
        assert done.returncode == 1 and "not available" in done.stdout, done
        done = ssh("due", WHO)
        assert done.returncode == 1 and "Password change required but no TTY available" in done.stderr, done
        # root is kept out, as at the system's sshd.
        outside(ssh("root", WHO))
        done = ssh("una", "id -Gn; umask; echo $PATH; ps -o user= -o class= -p $$; pwd")
        assert done.stdout == ("una\n0022\n/sbin:/bin:/usr/sbin:/usr/bin:/usr/local/sbin:/usr/local/bin:/home/una/bin\n"
                               "una default\n/home/una\n"), done
    with Server("PermitRootLogin prohibit-password"):
        inside(ssh("root", WHO), "root")
        outside(ssh("root", WHO, answers=["root-pw"]))


@scene
def passwords():
    with Server("PasswordAuthentication yes"):
        inside(ssh("una", WHO, answers=["una-pw"]), "una")
        outside(ssh("una", WHO, answers=["ben-pw"]))
        # The other way asks nothing without PAM.
        outside(ssh("una", WHO, answers=["una-pw"], method="keyboard-interactive"))
        for user in ("shut", "gone", "star", "nobody", "not-there"):
            outside(ssh(user, WHO, answers=[f"{user}-pw"]))
            outside(ssh(user, WHO, answers=[""]))
        # A password that is too old is changed on the terminal of the session, which then ends.
        done = ssh("due", WHO, answers=["due-pw"])
        assert done.returncode == 1 and "Password change required but no TTY available" in done.stderr, done
        seen = on_a_terminal("due", ["due-pw"], "due-pw", "brand-new", "brand-new")
        assert "updated successfully" in seen, seen
        assert sh("pw", "usershow", "due").stdout.split(":")[5] == "0"
        inside(ssh("due", WHO, answers=["brand-new"]), "due")
        outside(ssh("due", WHO, answers=["due-pw"]))
    # Without a line about passwords there are none.
    with Server():
        outside(ssh("una", WHO, answers=["una-pw"]))


@scene
def the_class_and_nologin():
    conf = Path("/etc/login.conf")
    before = conf.read_text()
    try:
        conf.write_text(before + "\nnear:\\\n\t:host.allow=192.0.2.*:\\\n\t:tc=default:\n"
                        "\nfew:\\\n\t:openfiles=77:\\\n\t:umask=027:\\\n\t:setenv=FEW=yes:\\\n\t:tc=default:\n")
        sh("cap_mkdb", conf)
        with Server():
            sh("pw", "usermod", "una", "-L", "near")
            outside(ssh("una", WHO))
            sh("pw", "usermod", "una", "-L", "few")
            done = ssh("una", "echo $(ulimit -n) $(umask) $FEW $(ps -o class= -p $$)")
            assert done.stdout == "77 0027 yes few\n", done
            Path("/var/run/nologin").write_text("Closed for the night.\n")
            done = ssh("una", WHO)
            outside(done)
            assert "Closed for the night." in done.stderr, done
    finally:
        Path("/var/run/nologin").unlink(missing_ok=True)
        conf.write_text(before)
        sh("cap_mkdb", conf)


@scene
def terminals_and_records():
    with Server():
        done = ssh("una", options=("-tt",), input="tty; ls -l $(tty); who; echo it is $LOGNAME; sleep 0.2; exit\n")
        inside(done, "una")
        line = re.search(r"/dev/(pts/\d+)", done.stdout)[1]
        assert re.search(rf"crw--w----\s+1 una\s+tty .*{line}", done.stdout), done
        assert re.search(rf"una\s+{line}\s.*127\.0\.0\.1", done.stdout), done
        time.sleep(0.3)
        assert "una" not in sh("who").stdout
        assert re.search(rf"^una\s+{line}\s+127\.0\.0\.1 .* - ", sh("last", "una").stdout, re.M)
        assert re.search(rf"una\s+{line}\s+127\.0\.0\.1", sh("lastlogin", "una").stdout)
        # The next one hears of it, and a size that the client has is that of the terminal.
        done = ssh("una", options=("-tt",), input="exit\n")
        assert "Last login: " in done.stdout and "from 127.0.0.1" in done.stdout, done
        # A program that the client leaves behind gets a hangup.
        client = subprocess.Popen(["ssh", *OPTIONS, *KEY, "-tt", "-p", str(PORT), "una@127.0.0.1", "sleep 987"],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        lives = lambda: re.search(r"^una .* sleep 987$", processes(), re.M)
        until(lives)
        client.kill()
        client.wait()
        until(lambda: not lives())


class Client:
    """The system's ssh on a terminal of its own, whose modes stty(1) sets first."""

    def __init__(self, *modes):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            subprocess.run(["stty", *modes], check=True)
            print(subprocess.run(["stty", "-a"], capture_output=True, text=True).stdout + "=ssh=", flush=True)
            os.execvp("ssh", ["ssh", *OPTIONS, *KEY, "-tt", "-p", str(PORT), "una@127.0.0.1",
                               # A shell that edits lines sets the keys itself, and this one does not.
                               "PS1='<@> ' exec sh +E +V -i"])
        self.seen, self.at = "", 0
        self.here = self.until("=ssh=")
        self.until("<@> ")

    def keys(self, text):
        os.write(self.fd, text.encode())
        return self

    def pump(self, seconds):
        if select.select([self.fd], [], [], seconds)[0]:
            try:
                self.seen += os.read(self.fd, 4096).decode().replace("\r", "")
            except OSError:
                time.sleep(seconds)

    def until(self, text, seconds=10):
        end = time.monotonic() + seconds
        while text not in self.seen[self.at:]:
            assert time.monotonic() < end, (text, self.seen)
            self.pump(0.2)
        start, self.at = self.at, self.seen.index(text, self.at) + len(text)
        return self.seen[start:self.at - len(text)]

    def quiet(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            self.pump(0.1)
        return self.seen[self.at:]

    def end(self):
        self.keys("exit\n").until("closed.")
        # The end of ssh waits until somebody has read all of it.
        while (done := os.waitpid(self.pid, os.WNOHANG)) == (0, 0):
            self.quiet(0.1)
        assert done[1] == 0, self.seen
        os.close(self.fd)


def modes(text):
    """What stty -a says, without the speed and the size, which are no modes."""
    return sorted(re.split(r"[\s;]+(?!=|[^\s;]+;)", text[text.index("lflags"):].replace(" = ", "=")))


@scene
def the_keys_of_the_terminal():
    with Server():
        # The usual keys, as people press them.
        client = Client("sane")
        client.keys("cat\n").until("cat\n")
        client.keys("abc\x7fd\n").until("\nabd\n")
        client.keys("\x04").until("<@> ")
        client.keys("sleep 987\n").until("987\n")
        time.sleep(0.3)
        client.keys("\x03").until("<@> ")
        client.keys("echo $?\n").until("\n130\n")
        client.until("<@> ")
        client.keys("sleep 986\n").until("986\n")
        time.sleep(0.3)
        client.keys("\x1a").until("<@> ")
        client.keys("jobs\n").until("uspended")
        client.until("<@> ")
        client.keys("kill -KILL %1; wait\n").until("<@> ")
        client.keys("sleep 0.5; echo on$((1 + 1))\n").until("))\n")
        client.keys("\x13")
        assert "on2" not in client.quiet(1.5)
        client.keys("\x11").until("on2")
        client.end()
        # Each mode of the client's terminal is that of the session, changed ones too.
        for changed in (["sane"],
                        ["sane", "intr", "^X", "quit", "undef", "erase", "^H", "status", "undef", "dsusp", "^P"],
                        ["sane", "noflsh", "tostop", "-ixon", "ixoff", "-echoctl", "-echoke"],
                        ["sane", "-iexten", "-echoe", "-echok", "-ixany", "-imaxbel", "eol", "^A", "min", "1"]):
            client = Client(*changed)
            there = client.keys("stty -a; echo =end=\n").until("\n=end=")
            assert modes(client.here) == modes(there), (changed, client.here, there)
            client.end()


@scene
def rules_of_pam():
    # PAM decides, with the line that says so and without one, as at the system's sshd.
    config = HOME / "config"
    for line in ("UsePAM yes", "#UsePAM no", ""):
        config.write_text(f"Port {PORT}\nHostKey {HOME}/host\nPidFile none\n{line}\n")
        done = sh(BINS / "sshd", "-t", "-f", config)
        assert done.stdout + done.stderr == "", (line, done)
    rules, access = Path("/etc/pam.d/sshd"), Path("/etc/login.access")
    before = rules.read_text(), access.read_text() if access.exists() else ""
    closed = Path("/var/run/nologin")
    try:
        with Server("UsePAM yes"):
            for user in ("una", "star"):
                inside(ssh(user, WHO), user)
            for user in ("shut", "gone"):
                outside(ssh(user, WHO))
            inside(ssh("una", WHO, answers=["una-pw"], method="keyboard-interactive"), "una")
            for user, word in (("una", "ben-pw"), ("una", ""), ("shut", "shut-pw"), ("gone", "gone-pw"), ("star", "star-pw"),
                               ("not-there", "una-pw")):
                outside(ssh(user, WHO, answers=[word], method="keyboard-interactive"))
            # The class of the user still sets the limits and the mask.
            done = ssh("una", "umask; ps -o class= -p $$")
            assert done.stdout == "0022\ndefault\n", done
            closed.write_text("closed for today\n")
            outside(ssh("una", WHO))
            closed.unlink()
            access.write_text("-:una:127.0.0.1\n")
            outside(ssh("una", WHO))
            inside(ssh("ben", WHO), "ben")
            access.write_text(before[1])
            # What is not here lets nobody in.
            rules.write_text(before[0] + "account required pam_not_here.so\n")
            outside(ssh("una", WHO))
            rules.write_text(before[0] + "account requird pam_permit.so\n")
            outside(ssh("una", WHO))
            rules.write_text(before[0])
            inside(ssh("una", WHO), "una")
    finally:
        closed.unlink(missing_ok=True)
        rules.write_text(before[0])
        access.write_text(before[1])


def processes():
    return sh("ps", "-axww", "-o", "user=", "-o", "pid=", "-o", "ppid=", "-o", "command=").stdout


def until(done):
    for _ in range(200):
        if done():
            return
        time.sleep(0.05)
    raise AssertionError(processes())


@scene
def many_sessions_and_their_rights():
    with Server() as server:
        control = ("-o", f"ControlPath={HOME}/mux")
        master = subprocess.Popen(["ssh", *OPTIONS, *KEY, *control, "-M", "-N", "-p", str(PORT), "una@127.0.0.1"])
        try:
            until((HOME / "mux").exists)
            runs = [subprocess.Popen(["ssh", *OPTIONS, *control, "-p", str(PORT), "una@127.0.0.1",
                                      f"read go; echo {n}; exit {n}"],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
                    for n in range(8)]
            until(lambda: processes().count(" sh -c read go; echo") == 8)
            # What the user runs is the user's, and nothing of it is the child of another connection.
            rows = [row for row in (row.split(None, 3) for row in processes().splitlines()) if len(row) == 4]
            own = [row for row in rows if row[3].startswith("sh -c read go; echo")]
            assert len(own) == 8 and {row[0] for row in own} == {"una"}, rows
            parents = {row[2] for row in own}
            assert len(parents) == 1 and [row[2] for row in rows if row[1] in parents] == [str(server.process.pid)]
            for n, run in enumerate(runs):
                assert (run.communicate("\n", timeout=20)[0], run.returncode) == (f"{n}\n", n)
            # Its output ends before it does, and then the client closes the session.
            for end, status in (("exit 7", 7), ("kill -TERM $$", 255)):
                done = ssh("una", f"echo out; exec >&- 2>&-; sleep 0.5; {end}", options=control)
                assert (done.stdout, done.returncode) == ("out\n", status), done
        finally:
            master.terminate()
            master.wait()
        # Neither a log, a key, nor a descriptor of the server is there for a session.
        done = ssh("una", f"cat {HOME}/host; procstat -h -f $$; true")
        assert "Permission denied" in done.stderr and "PRIVATE" not in done.stdout, done
        assert {line.split()[2] for line in done.stdout.splitlines()} == {"0", "1", "2", "cwd", "root", "text"}, done
        # Setting the IDs back fails.
        code = "import os\ntry:\n os.setuid(0)\nexcept OSError: print('no', os.getresuid(), os.getresgid())"
        uid, gid = [int(sh("id", option, "una").stdout) for option in ("-u", "-g")]
        done = ssh("una", f"{sys.executable} -", input=code)
        assert done.stdout == f"no {(uid,) * 3} {(gid,) * 3}\n", done


@scene
def files():
    big = HOME / "big"
    big.write_bytes(os.urandom(3 << 20))
    for lines in ((), ("Subsystem sftp internal-sftp",), (f"Subsystem sftp {BINS}/sftp-server",),
                  ("Subsystem sftp /usr/libexec/sftp-server",)):
        with Server(*lines):
            back = HOME / "back"
            back.unlink(missing_ok=True)
            batch = f"put {big} there\nchmod 600 there\nrename there here\nget here {back}\nls -l\nrm here\n"
            done = sh("sftp", "-q", *OPTIONS, *KEY, "-P", PORT, "-b", "-", "una@127.0.0.1", input=batch)
            assert back.read_bytes() == big.read_bytes() and re.search(r"-rw------- .* una +una +3145728 ", done.stdout), done
            back.unlink()
            sh("scp", "-q", *OPTIONS, *KEY, "-P", PORT, big, "una@127.0.0.1:copy")
            info = Path("/home/una/copy").stat()
            assert (info.st_size, info.st_uid) == (3 << 20, int(sh("id", "-u", "una").stdout))
            done = sh("sftp", "-q", *OPTIONS, *KEY, "-P", PORT, "-b", "-", "una@127.0.0.1", check=False,
                      input="get /etc/master.passwd /tmp/sshd-test/no\n")
            assert done.returncode and not (HOME / "no").exists(), done
    jail = Path("/var/sshd-jail")
    (jail / "in").mkdir(parents=True, exist_ok=True)
    shutil.chown(jail / "in", "una")
    with Server(f"ChrootDirectory {jail}", "Subsystem sftp internal-sftp", "ForceCommand internal-sftp"):
        done = sh("sftp", "-q", *OPTIONS, *KEY, "-P", PORT, "-b", "-", "una@127.0.0.1",
                  input=f"ls /\nput {big} /in/x\nls -l /in\n")
        assert "/in" in done.stdout and "etc" not in done.stdout and (jail / "in/x").stat().st_size == 3 << 20, done
    shutil.rmtree(jail)


@scene
def forwarding():
    echo = socket.create_server(("127.0.0.1", 0))
    there = echo.getsockname()[1]

    def answer():
        while True:
            try:
                end, _ = echo.accept()
            except OSError:
                return
            while data := end.recv(65536):
                end.sendall(data.upper())
            end.close()
    threading.Thread(target=answer, daemon=True).start()
    text = b"abc" * 100000

    def through(address):
        kind = socket.AF_UNIX if isinstance(address, str) else socket.AF_INET
        with socket.socket(kind) as end:
            end.settimeout(20)
            end.connect(address)
            threading.Thread(target=lambda: (end.sendall(text), end.shutdown(socket.SHUT_WR)), daemon=True).start()
            seen = b""
            while data := end.recv(65536):
                seen += data
        assert seen == text.upper(), len(seen)
    with Server():
        near, far, own = HOME / "near", "/home/una/far", "/home/una/own"
        words = ["-L", f"5601:127.0.0.1:{there}", "-L", f"{near}:127.0.0.1:{there}", "-R", f"5602:127.0.0.1:{there}",
                 "-R", f"{far}:127.0.0.1:{there}", "-o", "ExitOnForwardFailure=yes"]
        client = subprocess.Popen(["ssh", *OPTIONS, *KEY, *words, "-N", "-p", str(PORT), "una@127.0.0.1"])
        try:
            until(lambda: Path(far).exists() and near.exists())
            for address in (("127.0.0.1", 5601), str(near), ("127.0.0.1", 5602), far):
                through(address)
            info = Path(far).stat()
            assert (info.st_uid, info.st_mode & 0o777) == (int(sh("id", "-u", "una").stdout), 0o600)
        finally:
            client.terminate()
            client.wait()
        Path(far).unlink(missing_ok=True)
        # The server listens as the user, who may have no port below 1024 and no file of root's.
        for place in ("99", "/etc/no-such-socket"):
            outside(ssh("una", WHO, options=("-o", "ExitOnForwardFailure=yes", "-R", f"{place}:127.0.0.1:{there}")))
        # The agent of the client, in a folder of the user's own.
        agent = sh("ssh-agent", "-s").stdout
        settings = dict(re.findall(r"(SSH_\w+)=([^;]+);", agent))
        os.environ.update(settings)
        try:
            sh("ssh-add", HOME / "key")
            done = ssh("una", "ssh-add -l; ls -ln $SSH_AUTH_SOCK", options=("-A",))
            assert "ED25519" in done.stdout and f" {info.st_uid} " in done.stdout, done
        finally:
            sh("ssh-agent", "-k")
            for name in settings:
                del os.environ[name]
    with Server("AllowTcpForwarding no"):
        done = ssh("una", options=("-W", f"127.0.0.1:{there}"))
        assert done.returncode and "prohibited" in done.stderr, done
    echo.close()


class Theirs(Server):
    """The system's own sshd in the place of ours."""

    def __init__(self, *lines):
        config = HOME / "theirs"
        text = [f"Port {PORT}", "ListenAddress 127.0.0.1", "PidFile none", "PerSourcePenalties no", f"HostKey {HOME}/host", *lines]
        config.write_text("\n".join(text) + "\n")
        with open(LOG, "wb") as log:
            self.process = subprocess.Popen(["/usr/sbin/sshd", "-D", "-e", "-f", config], stderr=log, stdin=subprocess.DEVNULL)

    def __exit__(self, *_):
        self.process.terminate()
        self.process.wait(10)


RULES = {
    "groups": "auth required pam_unix.so\naccount requisite pam_group.so group=wheel luser\naccount required pam_unix.so\n"
              "session required pam_permit.so\n",
    "not that group": "auth required pam_unix.so\naccount requisite pam_group.so group=wheel luser deny\naccount required pam_unix.so\n"
                      "session required pam_permit.so\n",
    "a password is enough": "auth sufficient pam_unix.so\nauth required pam_deny.so\naccount required pam_unix.so\n"
                            "session required pam_permit.so\n",
    "nobody": "auth required pam_unix.so\naccount required pam_deny.so\nsession required pam_permit.so\n",
    "no session": "auth required pam_unix.so\naccount required pam_permit.so\nsession required pam_deny.so\n",
    "binding": "auth binding pam_permit.so\nauth required pam_deny.so\naccount binding pam_permit.so\naccount required pam_deny.so\n"
               "session required pam_permit.so\n",
    "optional": "auth required pam_unix.so\naccount optional pam_deny.so\naccount required pam_permit.so\nsession optional pam_deny.so\n"
                "session required pam_permit.so\n",
    "a failure at the end that is optional": "auth required pam_unix.so\nauth optional pam_deny.so\n"
                                             "account required pam_unix.so\naccount optional pam_deny.so\n"
                                             "session required pam_permit.so\nsession optional pam_deny.so\n",
    "a failure behind what is enough": "auth sufficient pam_permit.so\nauth required pam_deny.so\naccount required pam_unix.so\n"
                                       "session required pam_permit.so\n",
    "a failure alone": "auth required pam_deny.so\naccount required pam_unix.so\nsession required pam_permit.so\n",
    "the same for the account": "auth required pam_unix.so\naccount sufficient pam_permit.so\naccount required pam_deny.so\n"
                                "session required pam_permit.so\n",
    "the same for the session": "auth required pam_unix.so\naccount required pam_unix.so\nsession sufficient pam_permit.so\n"
                                "session required pam_deny.so\n",
    "credentials": "auth sufficient pam_unix.so\nauth required pam_permit.so\naccount required pam_unix.so\n"
                   "session required pam_permit.so\n",
    "a dash": "-auth required pam_not_here.so\n-auth include not-here\nauth required pam_unix.so\n-account required pam_not_here.so\n"
              "account required pam_unix.so\n-session required pam_not_here.so\nsession required pam_permit.so\n",
    "only a dash": "auth required pam_unix.so\n-account required pam_not_here.so\nsession required pam_permit.so\n",
    "itself": "auth sufficient pam_self.so no_warn\nauth required pam_unix.so\naccount required pam_unix.so\nsession required pam_permit.so\n",
    "root": "auth sufficient pam_rootok.so no_warn\nauth required pam_unix.so\naccount required pam_unix.so\nsession required pam_permit.so\n",
    "included": "auth include system\naccount include system\nsession include system\npassword include system\n",
    "the last login": "auth required pam_unix.so\naccount required pam_login_access.so\naccount required pam_unix.so\n"
                      "session required pam_lastlog.so no_fail\n",
}


@scene
def rules_as_the_system_reads_them():
    """The same accounts get in by the same rules at the system's sshd and at ours, with a key and with a password."""
    rules, conf = Path("/etc/pam.d/sshd"), Path("/etc/pam.conf")
    before, there = rules.read_text(), conf.exists()
    sh("pw", "groupmod", "wheel", "-m", "ben")
    users = ("una", "ben", "shut", "gone", "star", "nosh", "not-there")

    def ways(user):
        yield (user, "key"), ssh(user, "true").returncode < 254
        for word in (f"{user}-pw", "wrong", ""):
            yield (user, word), ssh(user, "true", answers=[word], method="keyboard-interactive").returncode < 254

    def who():
        # A wrong password takes a while, and the users do not wait for each other.
        with ThreadPoolExecutor(len(users)) as pool:
            return dict(way for ways in pool.map(lambda user: list(ways(user)), users) for way in ways)
    wrong = []
    try:
        for name, text in RULES.items():
            rules.write_text(text)
            with Theirs("UsePAM yes", "KbdInteractiveAuthentication yes"):
                theirs = who()
            with Server("UsePAM yes", "KbdInteractiveAuthentication yes"):
                ours = who()
            other = {key: (ours[key], theirs[key]) for key in ours if ours[key] != theirs[key]}
            print("  ", name, sum(theirs.values()), "of", len(theirs), "in", other or "", flush=True)
            wrong += [name] * bool(other)
        assert not wrong, wrong
        # A password that is too old is changed on the way in, by the rules for passwords.
        rules.write_text(before)
        for server, new in ((Theirs, "brand-new-1"), (Server, "other-new-2")):
            reset()
            with server("UsePAM yes", "KbdInteractiveAuthentication yes"):
                asked = lambda *answers: ssh("due", WHO, answers=answers, method="keyboard-interactive")
                inside(asked("due-pw", new, new), "due")
                inside(asked(new), "due")
                outside(asked("due-pw"))
        # The folder of a session is there for all of them, those of the system's sshd too.
        rules.write_text(RULES["included"])
        show = "echo $XDG_RUNTIME_DIR; ls -ld $XDG_RUNTIME_DIR | cut -c 1-17,25-34"
        folder = Path("/var/run/xdg/una")
        seen = []
        for server in (Theirs, Server):
            with server("UsePAM yes"):
                first = subprocess.Popen(["ssh", *OPTIONS, *KEY, "-p", str(PORT), "una@127.0.0.1", "cat; mkdir $XDG_RUNTIME_DIR/more"],
                                         stdin=subprocess.PIPE)
                until(lambda: (folder / "xdg_session.0").exists())
                seen.append(ssh("una", show).stdout)
                until(lambda: not (folder / "xdg_session.1").exists())
                assert folder.exists()
                first.stdin.close()
                assert first.wait(20) == 0
                until(lambda: not folder.exists())
        assert seen[0] == seen[1] and str(folder) in seen[0], seen
        # The rules in one file for all, when the service has none of its own.
        rules.rename("/etc/pam.d/sshd.away")
        conf.write_text("".join(f"sshd {line}\n" for line in RULES["nobody"].splitlines()))
        for server in (Theirs, Server):
            with server("UsePAM yes", "KbdInteractiveAuthentication yes"):
                outside(ssh("una", WHO))
        conf.write_text("".join(f"sshd {line}\n" for line in RULES["credentials"].splitlines()))
        for server in (Theirs, Server):
            with server("UsePAM yes", "KbdInteractiveAuthentication yes"):
                inside(ssh("una", WHO), "una")
                inside(ssh("una", WHO, answers=["una-pw"], method="keyboard-interactive"), "una")
    finally:
        Path("/etc/pam.d/sshd.away").unlink(missing_ok=True)
        rules.write_text(before)
        if not there:
            conf.unlink(missing_ok=True)
        sh("pw", "groupmod", "wheel", "-d", "ben")


@scene
def the_folder_of_a_session():
    """What is mounted on the folder of a session, or in it, loses nothing, and no login waits for another user."""
    rules = Path("/etc/pam.d/sshd")
    before = rules.read_text()
    folder, low = Path("/var/run/xdg/una"), HOME / "low"
    files = ("one", "xdg_session.0", "d/two", "d/e/three")
    hold = ("import fcntl, os, sys, time; f = os.open(sys.argv[1], int(sys.argv[2])); fcntl.flock(f, fcntl.LOCK_EX); "
            "print('held', flush=True); time.sleep(60)")

    def held(path, flags, **more):
        holder = subprocess.Popen([sys.executable, "-c", hold, path, str(flags)], stdout=subprocess.PIPE, text=True, **more)
        assert holder.stdout.readline() == "held\n"
        return holder

    def took(user):
        since = time.monotonic()
        done = ssh(user, WHO + "; echo folder=$XDG_RUNTIME_DIR")
        inside(done, user)
        return done.stdout.split("folder=")[1].strip(), time.monotonic() - since
    try:
        rules.write_text(RULES["included"])
        for place in ("", "m", "a/b/m"):
            shutil.rmtree(low, ignore_errors=True)
            for name in files:
                (low / name).parent.mkdir(parents=True, exist_ok=True)
                (low / name).write_text(name)
            sh("chown", "-R", "una", low)
            with Server("UsePAM yes") as server:
                session = subprocess.Popen(["ssh", *OPTIONS, *KEY, "-p", str(PORT), "una@127.0.0.1", "mkdir -p $XDG_RUNTIME_DIR/a/b/m $XDG_RUNTIME_DIR/m; cat"],
                                           stdin=subprocess.PIPE)
                until((folder / "m").exists)
                sh("mount_nullfs", low, folder / place)
                try:
                    session.stdin.close()
                    assert session.wait(20) == 0
                    until(lambda: str(server.process.pid) not in [row.split()[2] for row in processes().splitlines()])
                    for name in files:
                        assert (low / name).read_text() == (folder / place / name).read_text() == name, (place, name)
                    if place:
                        rest = {str(path.relative_to(folder)) for path in folder.rglob("*") if folder / place not in path.parents}
                        assert rest == {"m"} if place == "m" else rest == {"a", "a/b", "a/b/m"}, rest
                finally:
                    sh("umount", folder / place)
                if place:
                    # The next session finds nothing in its way.
                    assert took("una")[0] == str(folder)
                    until(lambda: not folder.exists())
                else:
                    shutil.rmtree(folder)
        with Server("UsePAM yes"):
            ben, una = [int(sh("id", "-u", user).stdout) for user in ("ben", "una")]
            search = 0x40000
            holder = held("/var/run/xdg", search | os.O_DIRECTORY, user=ben)
            try:
                for user in ("una", "ben"):
                    where, time_ = took(user)
                    assert where == f"/var/run/xdg/{user}" and time_ < 10, (user, where, time_)
            finally:
                holder.terminate()
                holder.wait()
            locks = Path("/var/run/user-sessions")
            assert (locks.stat().st_uid, locks.stat().st_mode & 0o7777) == (0, 0o700)
            # A session of the same user that does not get on: the login goes on without the folder.
            holder = held(locks / f"{una}.lock", os.O_RDWR)
            try:
                where, time_ = took("una")
                assert where == "" and 14 < time_ < 25, (where, time_)
                where, time_ = took("ben")
                assert where == "/var/run/xdg/ben" and time_ < 10, (where, time_)
            finally:
                holder.terminate()
                holder.wait()
    finally:
        rules.write_text(before)


def interfaces():
    return {name for name in sh("ifconfig", "-l").stdout.split() if re.match(r"(tun|tap)\d+$", name)}


def no_interfaces():
    for name in interfaces():
        sh("ifconfig", name, "destroy")


def tunnel(program, *words, user="root", key=HOME / "key", **more):
    """A client of a tunnel, which goes on while it is open, whatever its program does."""
    here = (program, *OPTIONS, "-o", "IdentitiesOnly=yes", "-i", key, "-p", PORT, *words, f"{user}@127.0.0.1")
    return subprocess.Popen([str(word) for word in here], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            text=True, **more)


def ran(client):
    """Whether the client runs a program there, and what it says when it does not."""
    try:
        print("echo in", file=client.stdin, flush=True)
    except BrokenPipeError:
        client.stdin = None
    there = client.stdout.readline() == "in\n"
    client.terminate()
    return there, client.communicate(timeout=20)[1]


@scene
def tunnels():
    """A device at each end, one of them in a jail with a network of its own, and packets of all sizes through both."""
    yes = ("PermitRootLogin yes", "PermitTunnel yes")
    sh("jail", "-c", "name=far", "vnet", "persist", "path=/")
    ours = BINS / "ssh"
    try:
        for program, server in ((ours, Server), ("ssh", Server), (ours, Theirs)):
            for kind, layer in (("tun", "point-to-point"), ("tap", "ethernet")):
                # The number that "any" gives is that of the ssh of the system.
                for units, near, far in (("3:4", 3, 4), ("any", 100, 99), ("5:any", 5, 100)):
                    no_interfaces()
                    near, far = f"{kind}{near}", f"{kind}{far}"
                    with server(*yes):
                        client = tunnel(program, "-o", f"Tunnel={layer}", "-o", "ExitOnForwardFailure=yes", "-w", units)
                        try:
                            print("echo $SSH_TUNNEL ready; exec cat", file=client.stdin, flush=True)
                            line = client.stdout.readline()
                            assert line.endswith("ready\n"), (line, LOG.read_text())
                            until(lambda: {near, far} <= interfaces())
                            if server is Server:
                                assert line == f"{far} ready\n", line
                            # The end of the system's sshd stays where it was made, and the other one moves.
                            here, there = (near, far) if server is Server else (far, near)
                            sh("ifconfig", there, "vnet", "far")
                            ends = [(["ifconfig", here], "1", "2"), (["jexec", "far", "ifconfig", there], "2", "1")]
                            for words, own, other in ends:
                                if kind == "tun":
                                    sh(*words, "inet", f"10.78.0.{own}", f"10.78.0.{other}", "netmask", "255.255.255.255", "up")
                                else:
                                    sh(*words, "inet", f"10.78.0.{own}/24", "up")
                                sh(*words, "inet6", f"fd00:78::{own}/64", "-ifdisabled", "no_dad", "up")
                            for way, address in (("ping", "10.78.0.2"), ("ping6", "fd00:78::2")):
                                sh(way, "-o", "-c", "8", address)
                            for size in (16, 1400, 6000):
                                for way in ("ping", "ping6"):
                                    address = "fd00:78::2" if way == "ping6" else "10.78.0.2"
                                    done = sh(way, "-c", "3", "-i", "0.1", "-s", size, address, check=False)
                                    assert " 0.0% packet loss" in done.stdout, (program, server, kind, units, size, done)
                        finally:
                            # An open tunnel keeps a client whose program has ended.
                            client.terminate()
                            client.wait(20)
                    print("  ", "ours" if program == ours else "theirs", server.__name__, kind, units, flush=True)
                    sh("ifconfig", there, "-vnet", "far", check=False)
        no_interfaces()
        for line, layer, there in (("no", "point-to-point", False), ("ethernet", "point-to-point", False),
                                   ("ethernet", "ethernet", True), ("point-to-point", "ethernet", False)):
            with Server("PermitRootLogin yes", f"PermitTunnel {line}"):
                client = tunnel(ours, "-o", f"Tunnel={layer}", "-o", "ExitOnForwardFailure=yes", "-w", "3:4")
                time.sleep(0.5)
                assert ran(client)[0] == there, (line, layer)
        no_interfaces()
        # A device that somebody else uses.
        strict = ("-o", "ExitOnForwardFailure=yes", "-w")
        with Server(*yes):
            with open("/dev/tun3", "r+b", buffering=0):
                there, why = ran(tunnel(ours, *strict, "3:4"))
                assert not there and "/dev/tun3" in why and "busy" in why, why
        # Only root makes one, and an owner of one needs nothing else.
        una = [int(sh("id", option, "una").stdout) for option in ("-u", "-g")]
        key = Path("/home/una/key")
        key.write_bytes((HOME / "key").read_bytes())
        key.chmod(0o600)
        os.chown(key, *una)
        as_una = {"key": key, "user": "una", "preexec_fn": lambda: (os.setgid(una[1]), os.setuid(una[0]))}
        with Server(*yes):
            for owned in (False, True):
                no_interfaces()
                if owned:
                    for unit in (6, 7):
                        sh("ifconfig", f"tun{unit}", "create")
                        os.chown(f"/dev/tun{unit}", *una)
                for units in ("any:any", "6:any", "any:6", "6:7"):
                    there, why = ran(tunnel(ours, *strict, units, **as_una))
                    assert there == owned and ("/dev/tun" in why) != owned, (units, why, LOG.read_text())
    finally:
        Path("/home/una/key").unlink(missing_ok=True)
        sh("jail", "-r", "far", check=False)
        no_interfaces()


@scene
def the_service():
    """The rc.d script, beside the system's sshd, which goes on."""
    script = Path("/usr/local/etc/rc.d/wonderland_sshd")
    script.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy(HERE / "wonderland_sshd" if (HERE / "wonderland_sshd").exists() else HERE.parent / "rc.d/wonderland_sshd",
                script)
    script.chmod(0o755)
    before = Path("/var/run/sshd.pid").read_text()
    config = HOME / "service"
    config.write_text(f"Port 22\nListenAddress 127.0.0.1:22\nPidFile /var/run/sshd.pid\nHostKey {HOME}/host\nPerSourcePenalties no\n"
                      "UsePAM no\n")
    # It does not start by itself.
    assert sh("service", "wonderland_sshd", "start", check=False).stdout.startswith("Cannot 'start'")
    sh("sysrc", "wonderland_sshd_enable=YES", f"wonderland_sshd_program={BINS}/sshd", f"wonderland_sshd_config={config}")
    pid = Path("/var/run/wonderland_sshd.pid")
    try:
        sh("service", "wonderland_sshd", "start")
        listening()
        inside(ssh("una", WHO), "una")
        first = pid.read_text()
        assert "is running" in sh("service", "wonderland_sshd", "status").stdout
        sh("service", "wonderland_sshd", "reload")
        time.sleep(0.5)
        assert pid.read_text() == first
        inside(ssh("una", WHO), "una")
        config.write_text("UsePAM no\nNonsense yes\n")
        for word in ("configtest", "restart", "reload"):
            done = sh("service", "wonderland_sshd", word, check=False)
            assert done.returncode and "Nonsense" in done.stderr, (word, done)
        # The one with the old configuration goes on.
        assert pid.read_text() == first
        inside(ssh("una", WHO), "una")
        # The configuration, which can be the system's too, stays as it is with the line in rc.conf.
        config.write_text(f"HostKey {HOME}/host\nPerSourcePenalties no\nPort {PORT}\n")
        sh("sysrc", "wonderland_sshd_flags=-o UsePAM=no")
        sh("service", "wonderland_sshd", "configtest")
        sh("service", "wonderland_sshd", "restart")
        listening()
        assert pid.read_text() != first
        sh("service", "wonderland_sshd", "stop")
        assert not pid.exists()
        assert Path("/var/run/sshd.pid").read_text() == before
        os.kill(int(before), 0)
    finally:
        sh("service", "wonderland_sshd", "forcestop", check=False)
        sh("sysrc", "-x", "wonderland_sshd_enable", "wonderland_sshd_program", "wonderland_sshd_config",
           "wonderland_sshd_flags", check=False)
        script.unlink()


def main():
    shutil.rmtree(HOME, ignore_errors=True)
    HOME.mkdir(mode=0o755)
    for name in ("host", "key"):
        sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", name, "-f", HOME / name)
    (HOME / "known").write_text(f"[127.0.0.1]:{PORT} " + (HOME / "host.pub").read_text())
    ask = HOME / "ask"
    ask.write_text("#!/bin/sh\nhead -n 1 $ANSWERS\nsed -i '' 1d $ANSWERS\n")
    ask.chmod(0o755)
    failed = 0
    names = sys.argv[3:]
    for one in [one for one in SCENES if not names or one.__name__ in names]:
        reset()
        try:
            one()
            print("pass", one.__name__, flush=True)
        except Exception:
            failed += 1
            print("FAIL", one.__name__, flush=True)
            traceback.print_exc(file=sys.stdout)
    count = len(names or SCENES)
    print(f"{count - failed} of {count} pass")
    return failed != 0


if __name__ == "__main__":
    sys.exit(main())
