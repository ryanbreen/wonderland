#!/usr/bin/env python3
"""Log in to one sshd in every way, and print what a client of it sees.

    python3 logins.py SSHD [SCENE ...] > transcript

This runs by hand, as root, in a container that is used for nothing else, with Debian's
openssh-server, openssh-client, and passwd: it makes accounts, their keys and passwords, and
servers on port 2322 of the loopback interface, all of which are for the tests alone. Run it once
with /usr/sbin/sshd and once with ours, and compare the two transcripts. Where they are meant to
differ, sshd(8) says so.

The passwords go to the client through a program of SSH_ASKPASS, which reads them from a file.
"""
import os
import re
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path

HOME = Path("/tmp/logins")
PORT = 2322
KEYS = HOME / "keys"
SCENES = []
# The accounts, with their passwords. What is special about each comes after they are made.
USERS = {"una": "una-pw", "ben": "ben-pw", "shut": "shut-pw", "bare": None, "none": None,
         "old": "old-pw", "gone": "gone-pw", "late": "late-pw", "root": "root-pw"}


def scene(function):
    SCENES.append(function)
    return function


def sh(*words, **more):
    return subprocess.run([str(w) for w in words], check=True, capture_output=True, **more).stdout


def reset(user):
    """The account as it is at the start of a scene."""
    if USERS[user]:
        # A kind that both can check. Debian's own is yescrypt.
        sh("chpasswd", "-c", "SHA512", input=f"{user}:{USERS[user]}\n".encode())
    if user == "bare":
        sh("passwd", "-d", user)
    if user == "none":
        sh("usermod", "-p", "*", user)
    if user == "shut":
        sh("usermod", "-L", user)
    if user == "old":
        sh("chage", "-d", "0", user)
    if user == "gone":
        sh("chage", "-E", "1", user)
    if user == "late":
        sh("chage", "-d", "10000", "-M", "10", "-I", "5", user)


class Lab:
    def __init__(self, sshd):
        self.sshd = sshd
        self.server = None
        shutil.rmtree(HOME, ignore_errors=True)
        KEYS.mkdir(parents=True)
        HOME.chmod(0o755)
        for name in ("host", "one", "two", "ca", "signed"):
            sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", name, "-f", KEYS / name)
        for user in USERS:
            if user != "root":
                subprocess.run(["userdel", "-r", user], capture_output=True)
                sh("useradd", "-m", "-s", "/bin/bash", user)
            reset(user)
            self.lets(user, *((KEYS / f"{key}.pub").read_text() for key in ("one", "two")))
        ask = HOME / "ask"
        ask.write_text('#!/bin/sh\nprintf "%s\\n" "$1" >> ' + f"{HOME}/asked\n"
                       + f"head -n 1 {HOME}/answers\nsed -i 1d {HOME}/answers\n")
        ask.chmod(0o755)
        key = (KEYS / "host.pub").read_text().rsplit(" ", 1)[0]
        (HOME / "known").write_text(f"[127.0.0.1]:{PORT} {key}\n")
        Path("/run/sshd").mkdir(exist_ok=True)

    def home(self, user):
        return Path("/root" if user == "root" else f"/home/{user}")

    def lets(self, user, *lines, file="authorized_keys", mode=0o600):
        """Write a file in the .ssh folder of the user."""
        folder = self.home(user) / ".ssh"
        folder.mkdir(mode=0o700, exist_ok=True)
        (folder / file).write_text("".join(lines))
        (folder / file).chmod(mode)
        sh("chown", "-R", user, folder)

    def serve(self, *lines, last=(), options=(), pam=False, owner=None):
        """Start a server with these lines ahead of the usual ones, and others after them."""
        self.close()
        print("\n--", "; ".join([*lines, *last, *options, *(["with PAM"] if pam else []), *([f"run by {owner}"] if owner else [])]))
        text = [*lines, f"Port {PORT}", "ListenAddress 127.0.0.1", f"UsePAM {'yes' if pam else 'no'}",
                "PidFile none", "PerSourcePenalties no", "PrintMotd no", "PrintLastLog no",
                f"HostKey {KEYS}/host", *last]
        (HOME / "config").write_text("\n".join(text) + "\n")
        self.log = HOME / "log"
        words = [self.sshd, "-D", "-e", "-f", str(HOME / "config"), *options]
        if owner:
            # It can read no key but its own.
            shutil.copy(KEYS / "host", KEYS / "own")
            sh("chown", owner, KEYS / "own")
            (HOME / "config").write_text("\n".join(text).replace(f"{KEYS}/host", f"{KEYS}/own") + "\n")
            words = ["setpriv", "--reuid", owner, "--regid", owner, "--init-groups", *words]
        with open(self.log, "wb") as log:
            self.server = subprocess.Popen(words, stderr=log, stdout=log, stdin=subprocess.DEVNULL)
        for _ in range(200):
            if self.server.poll() is not None:
                self.said()
                self.server = None
                return
            try:
                socket.create_connection(("127.0.0.1", PORT)).close()
                return
            except OSError:
                time.sleep(0.02)
        raise SystemExit("no server: " + self.log.read_text())

    def said(self, *patterns):
        """The lines of the server's log that match, or all of them."""
        time.sleep(0.2)
        for line in self.log.read_text(errors="replace").splitlines():
            if not patterns or any(re.search(p, line) for p in patterns):
                print("  log:", clean(line))

    def run(self, user, *words, answers=(), method=None, options=(), keys=(), tty=False, input=b"", limit=40,
            show=()):
        """Log in, and print the methods that the server has at each step, what it asks for, and
        what came of it."""
        if self.server is None:
            return
        (HOME / "answers").write_text("".join(f"{a}\n" for a in answers))
        (HOME / "asked").write_text("")
        command = ["ssh", "-v", "-F", "none", "-p", str(PORT), "-l", user, "-o", "IdentitiesOnly=yes",
                   "-o", f"UserKnownHostsFile={HOME}/known"]
        for key in keys:
            command += ["-i", str(KEYS / key)]
        if not keys:
            command += ["-o", "PubkeyAuthentication=no"]
        if method:
            command += ["-o", f"PreferredAuthentications={method}"]
        for option in options:
            command += ["-o", option]
        command += ["-tt"] if tty else []
        words = words or ("echo in",)
        env = {"PATH": os.environ["PATH"], "HOME": "/root", "SSH_ASKPASS": str(HOME / "ask"),
               "SSH_ASKPASS_REQUIRE": "force", "TERM": "vt100"}
        begin = time.monotonic()
        try:
            done = subprocess.run([*command, "127.0.0.1", *words], input=input, env=env, capture_output=True,
                                  timeout=limit, start_new_session=True)
            status, out, err = done.returncode, done.stdout, done.stderr
        except subprocess.TimeoutExpired as late:
            status, out, err = "too late", late.stdout or b"", late.stderr or b""
        self.took = time.monotonic() - begin
        about = [f"{len(answers)} answers"] if answers else []
        print("$", user, *about, method or "", *keys, *options, *(["-tt"] if tty else []), "|", *words)
        for line in (HOME / "asked").read_text().splitlines():
            print("  asked:", line)
        for line in err.decode(errors="replace").splitlines():
            line = line.rstrip("\r")
            if line.startswith("debug"):
                found = re.search(r"(Authentications that can continue.*|Authenticated using.*|partial success.*|Remote: .*)", line)
                if found:
                    print("  ~", clean(found[1]))
                elif any(re.search(p, line) for p in show):
                    print("  ~", clean(line))
            elif not re.match(r"Authenticated to|Transferred: |Bytes per second|OpenSSH_", line):
                print("  !", clean(line))
        for line in out.decode(errors="replace").splitlines():
            print("  ", clean(line))
        print("  =", status)
        return status

    def types(self, user, *answers, keys=()):
        """Log in at a terminal, and type each answer once the program there asks for it."""
        (HOME / "answers").write_text(f"{USERS[user]}\n")
        command = ["ssh", "-tt", "-F", "none", "-p", str(PORT), "-l", user, "-o", "IdentitiesOnly=yes",
                   "-o", f"UserKnownHostsFile={HOME}/known", "-o", "NumberOfPasswordPrompts=1"]
        for key in keys:
            command += ["-i", str(KEYS / key)]
        command += [] if keys else ["-o", "PreferredAuthentications=password"]
        env = {"PATH": os.environ["PATH"], "HOME": "/root", "SSH_ASKPASS": str(HOME / "ask"),
               "SSH_ASKPASS_REQUIRE": "force", "TERM": "vt100"}
        print("$", user, *keys, f"{len(answers)} answers at the terminal")
        with subprocess.Popen([*command, "127.0.0.1"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, start_new_session=True) as client:
            text, seen, left = b"", 0, list(answers)
            while part := client.stdout.read1(4096):
                text += part
                if left and text.endswith(b"assword: ") and len(text) > seen:
                    seen = len(text)
                    # The program drops what came before its question.
                    time.sleep(0.3)
                    client.stdin.write(left.pop(0).encode() + b"\r")
                    client.stdin.flush()
        for line in text.decode(errors="replace").splitlines():
            print("  ", clean(line))
        print("  =", client.returncode)

    def close(self):
        if self.server:
            self.server.terminate()
            self.server.wait()
            self.server = None


def clean(text):
    text = re.sub(r"SHA256:[A-Za-z0-9+/]{43}", "SHA256:X", text)
    text = re.sub(r"port \d+", "port N", text)
    text = re.sub(r"(127\.0\.0\.1):\d+", r"\1:N", text)
    text = re.sub(r"\[\d+\]", "[N]", text)
    return re.sub(r"pid \d+", "pid N", text)


LOG = (r"^(Accepted|Failed|Postponed|Partial|Invalid|error|User|Too|ROOT|fatal|root|pam|Disconn|Connection|Received)", r"[Pp]assword")


@scene
def passwords(lab):
    """What a password lets in, and what the client sees when it does not."""
    for pam in (False, True):
        lab.serve("KbdInteractiveAuthentication no", pam=pam)
        lab.run("una", answers=["una-pw"], method="password")
        lab.run("una", answers=["wrong", "una-pw"], method="password")
        lab.run("una", answers=["wrong", "wrong", "wrong"], method="password")
        lab.run("una", answers=["", "", ""], method="password")
        lab.run("nobody-here", answers=["una-pw", "x", "y"], method="password")
        lab.run("una", method="none")
        for user in ("shut", "bare", "none", "gone", "late"):
            lab.run(user, answers=[f"{user}-pw", "", ""], method="password")
        lab.run("una", keys=["one"])
        for user in ("shut", "bare", "none", "gone", "late", "old"):
            lab.run(user, keys=["one"])
        lab.said(*LOG)


@scene
def interactive(lab):
    for pam in (False, True):
        lab.serve("PasswordAuthentication no", pam=pam)
        lab.run("una", answers=["una-pw"])
        lab.run("una", answers=["wrong", "una-pw"])
        lab.run("una", answers=["wrong", "wrong", "wrong"])
        lab.run("nobody-here", answers=["una-pw", "x", "y"])
        for user in ("shut", "bare", "none", "gone", "late"):
            lab.run(user, answers=[f"{user}-pw", "", ""])
        lab.said(*LOG)


@scene
def empty(lab):
    for pam in (False, True):
        lab.serve("PermitEmptyPasswords yes", pam=pam)
        lab.run("bare")
        lab.run("bare", answers=["", "", ""], method="password")
        lab.run("bare", answers=["x", "y", "z"], method="password")
        lab.run("bare", answers=["", "", ""], method="keyboard-interactive")
        lab.run("una", answers=["", "", ""], method="password")
        lab.run("none", answers=["", "", ""], method="password")
        lab.said(*LOG)
        lab.serve("PermitEmptyPasswords yes", "PasswordAuthentication no", pam=pam)
        lab.run("bare")
        lab.serve("PermitEmptyPasswords yes", "KbdInteractiveAuthentication no", pam=pam)
        lab.run("bare")


@scene
def expired(lab):
    """A password that has to be changed."""
    for pam in (False, True):
        lab.serve(pam=pam)
        for method in ("password", "keyboard-interactive"):
            for answers in (["old-pw", "New-secret-7", "New-secret-7"], ["old-pw", "old-pw", "New-secret-7", "New-secret-7"],
                            ["old-pw", "a", "b", "a", "a"], ["wrong", "x", "y"]):
                reset("old")
                lab.run("old", answers=answers, method=method)
                lab.run("old", answers=["New-secret-7"], method="password", options=["NumberOfPasswordPrompts=1"])
        reset("old")
        lab.run("old", keys=["one"])
        if not pam and "/usr/sbin" in lab.sshd:
            # Without PAM the original does not look at the age of a password here.
            continue
        lab.types("old", "wrong", keys=["one"])
        lab.types("old", "old-pw", "New-secret-7", "another", keys=["one"])
        lab.types("old", "old-pw", "New-secret-7", "New-secret-7")
        lab.run("old", answers=["New-secret-7"], method="password", options=["NumberOfPasswordPrompts=1"])
        lab.said(*LOG)
    reset("old")


@scene
def tries(lab):
    for most in (1, 2, 3, 6):
        lab.serve(f"MaxAuthTries {most}")
        lab.run("una", answers=["x"] * 9, method="password", options=["NumberOfPasswordPrompts=9"])
        lab.run("una", answers=["x"] * 9, method="keyboard-interactive", options=["NumberOfPasswordPrompts=9"])
        lab.run("una", answers=["x"] * 9, keys=["signed"], options=["NumberOfPasswordPrompts=9"])
        lab.said(*LOG)


@scene
def steps(lab):
    """AuthenticationMethods with several steps."""
    good = dict(answers=["una-pw", "una-pw", "una-pw"], options=["NumberOfPasswordPrompts=1"])
    for methods in ("publickey,password", "password,publickey", "publickey,password publickey,keyboard-interactive",
                    "publickey,publickey", "keyboard-interactive,password", "password,password", "publickey,none", "none",
                    "any", "publickey,password,keyboard-interactive", "password publickey",
                    "keyboard-interactive:pam", "keyboard-interactive:bsdauth", "publickey,keyboard-interactive:pam",
                    "publickey,hostbased", "hostbased", "gssapi-with-mic password"):
        for pam in (False, True) if "keyboard" in methods else (False,):
            lab.serve(f"AuthenticationMethods {methods}", pam=pam)
            lab.run("una", keys=["one"], **good)
            lab.run("una", keys=["one", "two"], **good)
            lab.run("una", **good)
            lab.run("una", keys=["one"])
            lab.run("nobody-here", keys=["one"], **good)
            lab.said(*LOG)
    lab.serve("PasswordAuthentication no", "AuthenticationMethods publickey,password")
    lab.serve("PasswordAuthentication no", "AuthenticationMethods publickey,password publickey")
    lab.run("una", keys=["one"])
    lab.serve("PasswordAuthentication no", "AuthenticationMethods any password")
    lab.serve("PasswordAuthentication no", "AuthenticationMethods publickey",
              last=["Match User una", "AuthenticationMethods password"])
    lab.run("una", keys=["one"], **good)
    lab.run("ben", keys=["one"], **good)
    lab.serve("PubkeyAuthentication no")
    lab.run("una", keys=["one"], **good)
    lab.serve("PubkeyAuthentication no", "PasswordAuthentication no", "KbdInteractiveAuthentication no")
    lab.run("una", keys=["one"], **good)


@scene
def limits(lab):
    """The limits of a key that was a step hold on, also when the key after it cannot be one."""
    one, two, last = ((KEYS / f"{key}.pub").read_text() for key in ("one", "two", "signed"))
    lab.lets("una", 'command="echo mine",restrict ', one, 'command="echo other" ', two, last)
    lab.serve("AuthenticationMethods publickey,publickey", "MaxAuthTries 20")
    for keys in (["one", "signed"], ["signed", "one"], ["one", "two"], ["one", "two", "signed"], ["two", "one", "signed"]):
        lab.run("una", keys=keys)
        lab.run("una", keys=keys, tty=True)
    lab.lets("una", one, two)


@scene
def hangup(lab):
    """A client that goes away while it has to change a password leaves nothing behind."""
    for pam in (False, True):
        if not pam and "/usr/sbin" in lab.sshd:
            continue
        lab.serve(pam=pam)
        reset("old")
        command = ["ssh", "-tt", "-F", "none", "-p", str(PORT), "-l", "old", "-o", "IdentitiesOnly=yes", "-i",
                   str(KEYS / "one"), "-o", f"UserKnownHostsFile={HOME}/known", "127.0.0.1"]
        with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as client:
            text = b""
            while b"assword: " not in text and (part := client.stdout.read1(4096)):
                text += part
            before = children(lab.server.pid)
            client.kill()
        time.sleep(2)
        # The parent of a process that is left is not the server any more.
        left = [pid for pid in before if lives(pid)]
        print("$ old one, and then no more\n  processes:", len(before) > 0, len(left))


def children(pid):
    """The processes below this one."""
    found = [int(word) for word in Path(f"/proc/{pid}/task/{pid}/children").read_text().split()]
    return found + [below for child in found for below in children(child)]


def lives(pid):
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except OSError:
        return False


@scene
def root(lab):
    for rule in ("yes", "prohibit-password", "without-password", "forced-commands-only", "no", None):
        for more in ((), ("ForceCommand echo forced",)):
            if more and rule != "forced-commands-only":
                continue
            lab.serve(*([f"PermitRootLogin {rule}"] if rule else ["#"]), *more)
            line = (KEYS / "one.pub").read_text()
            lab.lets("root", line)
            lab.run("root", answers=["root-pw"], method="password", options=["NumberOfPasswordPrompts=1"])
            lab.run("root", answers=["root-pw"], method="keyboard-interactive", options=["NumberOfPasswordPrompts=1"])
            lab.run("root", keys=["one"])
            lab.lets("root", 'command="echo mine" ', line)
            lab.run("root", keys=["one"])
            sh("ssh-keygen", "-q", "-s", KEYS / "ca", "-I", "r", "-n", "root", "-O", "force-command=echo signed", KEYS / "signed.pub")
            lab.lets("root", "cert-authority ", (KEYS / "ca.pub").read_text())
            lab.run("root", keys=["signed"])
            (KEYS / "signed-cert.pub").unlink()
            lab.said(*LOG)
    lab.serve("PermitRootLogin forced-commands-only", "AuthenticationMethods publickey,password")
    lab.lets("root", 'command="echo mine" ', (KEYS / "one.pub").read_text())
    lab.run("root", keys=["one"], answers=["root-pw"], options=["NumberOfPasswordPrompts=1"])
    lab.serve("PermitRootLogin prohibit-password", "AuthenticationMethods publickey,password")
    lab.run("root", keys=["one"], answers=["root-pw"], options=["NumberOfPasswordPrompts=1"])


@scene
def kept_out(lab):
    """Rules about users say nothing to a client, whatever it has."""
    lab.serve("DenyUsers una", "PermitRootLogin yes")
    lab.run("una", answers=["una-pw", "x", "y"], method="password")
    lab.run("una", answers=["una-pw", "x", "y"], method="keyboard-interactive")
    lab.run("una", keys=["one"], method="publickey")
    lab.said(*LOG)
    Path("/etc/nologin").write_text("Closed for the night.\n")
    try:
        for pam in (False, True):
            lab.serve("PermitRootLogin yes", pam=pam)
            lab.run("una", answers=["una-pw", "x", "y"], method="password")
            lab.run("una", answers=["una-pw", "x", "y"], method="keyboard-interactive")
            lab.run("una", keys=["one"], method="publickey")
            lab.run("root", answers=["root-pw", "x", "y"], method="password")
            lab.said(*LOG)
    finally:
        Path("/etc/nologin").unlink()


@scene
def exposed(lab):
    """What a session is told about how its user logged in."""
    sh("ssh-keygen", "-q", "-s", KEYS / "ca", "-I", "una", "-n", "una", KEYS / "signed.pub")
    lab.lets("una", (KEYS / "one.pub").read_text(), "cert-authority ", (KEYS / "ca.pub").read_text())
    look = ('echo "${SSH_USER_AUTH%.*}"; cat "$SSH_USER_AUTH" | cut -c 1-70; stat -c "%a %U" "$SSH_USER_AUTH"',)
    lab.serve("ExposeAuthInfo yes")
    lab.run("una", *look, keys=["one"])
    lab.run("una", *look, keys=["one"], tty=True)
    lab.run("una", *look, keys=["signed"])
    lab.run("una", *look, answers=["wrong", "una-pw"], method="password")
    lab.serve("ExposeAuthInfo yes", "AuthenticationMethods publickey,password")
    lab.run("una", *look, keys=["one"], answers=["una-pw"])
    lab.serve("ExposeAuthInfo yes", "ForceCommand cat $SSH_USER_AUTH | wc -l")
    lab.run("una", keys=["one"])
    lab.serve("ExposeAuthInfo yes", last=["Match User una", "ExposeAuthInfo no"])
    lab.run("una", 'echo "$SSH_USER_AUTH"', keys=["one"])
    time.sleep(0.5)
    print("  left:", len(list(Path("/tmp").glob("sshauth.*"))))
    (KEYS / "signed-cert.pub").unlink()
    lab.lets("una", *((KEYS / f"{key}.pub").read_text() for key in ("one", "two")))


@scene
def own_server(lab):
    """A server that an ordinary user runs, which lets that user in and nobody else."""
    for owner in ("una", "gone", "old", "none"):
        lab.serve("ExposeAuthInfo yes", owner=owner)
        lab.run(owner, "id -un; pwd; cat $SSH_USER_AUTH | cut -c 1-20", keys=["one"])
        lab.run(owner, "tty | tr -d 0-9; stat -c %U $(tty)", keys=["one"], tty=True)
    for user in ("ben", "root", "nobody-here"):
        lab.run(user, keys=["one"])
    lab.serve(owner="una")
    lab.run("una", answers=["una-pw", "x", "y"], method="password")


@scene
def files(lab):
    """Who gets files over SFTP: the shell of the account decides, but not about internal-sftp."""
    def ask(user):
        words = ["sftp", "-q", "-b", "-", "-F", "none", "-P", PORT, "-o", "IdentitiesOnly=yes", "-i", KEYS / "one",
                 "-o", f"UserKnownHostsFile={HOME}/known", f"{user}@127.0.0.1"]
        done = subprocess.run([str(word) for word in words], input=b"pwd\n", capture_output=True, timeout=40)
        print("$ sftp", user)
        for line in (done.stdout + done.stderr).decode(errors="replace").splitlines():
            print("  ", clean(line))
        print("  =", done.returncode)

    server = "/usr/lib/openssh/sftp-server"
    lab.lets("root", (KEYS / "one.pub").read_text())
    try:
        for rule in (server, "internal-sftp"):
            lab.serve(f"Subsystem sftp {rule}", "PermitRootLogin yes")
            for shell in ("/bin/bash", "/usr/sbin/nologin"):
                sh("usermod", "-s", shell, "una")
                print("  shell", shell)
                ask("una")
            ask("root")
        # Nothing in this directory can run, and every part of the way there is root's.
        Path("/srv/files").mkdir(exist_ok=True)
        lab.serve(f"Subsystem sftp {server}", last=["Match User una", "ChrootDirectory /srv/files", "ForceCommand internal-sftp"])
        ask("una")
        lab.run("una", keys=["one"])
        # A program that begins in another folder than the usual server, at a path and on the PATH,
        # first here and then in a directory that has a shell too.
        jail = Path("/srv/jail")
        for file in ("/bin/bash", server):
            libraries = re.findall(r"(/\S+) \(", sh("ldd", file).decode())
            for name in (file, *libraries):
                to = jail / name[1:]
                to.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(name, to)
        # Debian's server wants both of these.
        for folder in ("etc", "dev"):
            (jail / folder).mkdir(exist_ok=True)
        shutil.copy("/etc/passwd", jail / "etc")
        sh("cp", "-a", "/dev/null", jail / "dev")
        for root, last in (Path("/"), []), (jail, ["Match User una", f"ChrootDirectory {jail}"]):
            for folder, rule in ("opt/inside", "/opt/inside/sftp-server"), ("usr/local/bin", "sftp-server"):
                program = root / folder / "sftp-server"
                program.parent.mkdir(parents=True, exist_ok=True)
                program.write_text(f"#!/bin/bash\nexec {server} -d /usr\n")
                program.chmod(0o755)
                sh("usermod", "-s", "/bin/bash", "una")
                lab.serve(f"Subsystem sftp {rule}", last=last)
                ask("una")
                print("  closed to the account")
                program.chmod(0o700)
                ask("una")
                program.unlink()
                # Not in the directory, ours would use its own server here when there is a shell.
                shell = "/bin/bash" if last else "/usr/sbin/nologin"
                sh("usermod", "-s", shell, "una")
                print("  gone, and the shell is", shell)
                ask("una")
    finally:
        sh("usermod", "-s", "/bin/bash", "una")


@scene
def shared(lab):
    """Who else may write to authorized_keys and to the folder that has it: the user's own group, as
    after a umask of 002, while nobody else is in it."""
    lab.serve()
    folder = lab.home("una") / ".ssh"
    lab.lets("una", (KEYS / "one.pub").read_text())
    sh("chown", "-R", "una:una", folder)
    for inside, outside in (0o664, 0o700), (0o664, 0o775), (0o666, 0o700), (0o600, 0o777):
        (folder / "authorized_keys").chmod(inside)
        folder.chmod(outside)
        print(f"  file {inside:o}, folder {outside:o}")
        lab.run("una", keys=["one"])
    folder.chmod(0o775)
    (folder / "authorized_keys").chmod(0o664)
    for more, less in (["usermod", "-aG", "una", "ben"], ["gpasswd", "-d", "ben", "una"]), (["chgrp", "-R", "users", folder], None):
        sh(*more)
        print("  after", *more[:-1])
        lab.run("una", keys=["one"])
        if less:
            sh(*less)


@scene
def times(lab):
    """How long a refusal takes, which must not say whether there is such an account."""
    lab.serve()
    for method in ("password", "keyboard-interactive"):
        for user in ("una", "nobody-here", "none", "shut", "bare", "gone"):
            spent = []
            for _ in range(5):
                sys.stdout, out = open(os.devnull, "w"), sys.stdout
                lab.run(user, answers=["x"], method=method, options=["NumberOfPasswordPrompts=1"])
                sys.stdout = out
                spent.append(lab.took)
            print(f"  {method} {user}", *(f"{t:.2f}" for t in spent), file=sys.stderr)


if __name__ == "__main__":
    if len(sys.argv) < 2 or os.geteuid() != 0 or not Path("/.dockerenv").exists():
        sys.exit(__doc__)
    sys.stdout.reconfigure(line_buffering=True)
    wanted = sys.argv[2:]
    place = Lab(sys.argv[1])
    try:
        for step in SCENES:
            if not wanted or step.__name__ in wanted:
                print(f"\n==== {step.__name__}")
                step(place)
    finally:
        place.close()
