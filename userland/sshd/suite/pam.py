#!/usr/bin/env python3
"""Log in to one sshd under rules of /etc/pam.d, and print what a client sees and what the modules
are asked.

    python3 pam.py SSHD [SCENE ...] > transcript

It runs like logins.py, whose accounts and clients it has, in a container of its own with Debian's
openssh-server, openssh-client, passwd, and libpam-modules: once with /usr/sbin/sshd and once with
ours. Where the two transcripts are meant to differ, sshd(8) says so.
"""
import os
import re
import signal
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

import logins
from logins import HOME, KEYS, PORT, Lab, clean, reset, sh

SCENES = []
SEEN = HOME / "seen"
# Each call of a module leaves a line, and those with a program show who runs it and where.
SHOW = """#!/bin/sh
echo "  $PAM_TYPE $1 as $(id -ru):$(id -u) umask $(umask) nofile $(ulimit -n) ssh $(env | grep -c ^SSH_)" >> %s
""" % SEEN
AUTH = "auth required pam_warn.so\nauth required pam_unix.so nodelay{unix}\n"
ACCOUNT = "account required pam_warn.so\naccount required pam_unix.so\n"
SESSION = "session required pam_warn.so\nsession required pam_exec.so quiet %s/show\n" % HOME
PASSWORD = "password required pam_warn.so\npassword required pam_unix.so sha512\n"


def rules(auth=AUTH.format(unix=""), account=ACCOUNT, session=SESSION, password=PASSWORD):
    return auth + account + session + password


def scene(function):
    SCENES.append(function)
    return function


class Log:
    """Stands in for syslogd, and keeps what modules say."""
    def __init__(self):
        Path("/dev/log").unlink(missing_ok=True)
        self.socket = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.socket.bind("/dev/log")
        os.chmod("/dev/log", 0o666)
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        while True:
            line = self.socket.recv(65536).split(b">", 1)[-1][16:].rstrip(b"\n\0").decode(errors="replace")
            if "pam_warn" in line or "module" in line:
                line = re.sub(r"^\S+?\[\d+\]: ", "", line)
                line = line.replace("pam_warn(sshd:", "(").replace("function=[pam_sm_", "[")
                with open(SEEN, "a") as file:
                    file.write("  " + line + "\n")


class Place(Lab):
    def __init__(self, sshd):
        super().__init__(sshd)
        (HOME / "show").write_text(SHOW)
        (HOME / "show").chmod(0o755)
        SEEN.write_text("")
        SEEN.chmod(0o666)
        Log()

    def rules(self, text, service="sshd"):
        Path(f"/etc/pam.d/{service}").write_text(text)

    def serve(self, *lines, **more):
        super().serve(*lines, **{"pam": True, **more})
        SEEN.write_text("")

    def shell(self, user):
        """A login shell, which begins with what the server has to say."""
        command = ["ssh", "-tt", "-F", "none", "-p", str(PORT), "-l", user, "-o", "IdentitiesOnly=yes", "-i", str(KEYS / "one"),
                   "-o", f"UserKnownHostsFile={HOME}/known", "127.0.0.1"]
        done = subprocess.run(command, input=b"PS1= PS2=; exit 3\n", stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=20)
        print("$", user, "with a login shell")
        for line in done.stdout.decode(errors="replace").splitlines():
            line = clean(line)
            print("  ", re.sub(r"\w{3} \w{3} .\d \d\d:\d\d:\d\d( \w+)? \d{4}", "DATE", line) if "exit 3" not in line else "...")
        print("  =", done.returncode)
        self.seen()

    def seen(self):
        """What the modules were asked since the last time."""
        time.sleep(0.4)
        for line in SEEN.read_text(errors="replace").splitlines():
            print("  |", clean(line.strip()))
        SEEN.write_text("")

    def run(self, *args, **more):
        status = super().run(*args, **more)
        self.seen()
        return status


ONE = ["NumberOfPasswordPrompts=1"]


@scene
def ways(lab):
    """The calls for each way of logging in."""
    lab.rules(rules())
    lab.serve()
    for tty in (False, True):
        lab.run("una", keys=["one"], tty=tty)
        lab.run("una", answers=["una-pw"], method="password", tty=tty)
        lab.run("una", answers=["una-pw"], method="keyboard-interactive", tty=tty)
    lab.run("una", method="none")
    lab.run("una", answers=["wrong", "una-pw"], method="password")
    lab.run("una", answers=["wrong", "una-pw"], method="keyboard-interactive")
    lab.run("una", answers=["wrong"] * 3, method="password")
    lab.run("una", answers=["wrong"] * 3, method="keyboard-interactive")
    lab.run("una", answers=[""] * 3, method="password")
    lab.run("nobody-here", answers=["una-pw"] * 3, method="password")
    lab.run("nobody-here", answers=["una-pw"] * 3, method="keyboard-interactive")
    lab.run("nobody-here", keys=["one"])
    lab.run("root", answers=["root-pw"], method="password", options=ONE)
    lab.run("root", answers=["root-pw"], method="keyboard-interactive", options=ONE)
    lab.run("root", keys=["one"])
    lab.said(*logins.LOG)
    lab.serve("PermitRootLogin yes")
    lab.run("root", answers=["root-pw"], method="password", options=ONE)
    lab.run("root", answers=["root-pw"], method="keyboard-interactive", options=ONE)


@scene
def accounts(lab):
    """What is special about an account, by the modules and by the server's own rules."""
    lab.rules(rules())
    lab.serve()
    for user in ("shut", "bare", "none", "gone", "late"):
        lab.run(user, answers=[f"{user}-pw"], method="password", options=ONE)
        lab.run(user, answers=[f"{user}-pw"], method="keyboard-interactive", options=ONE)
        lab.run(user, keys=["one"])
    lab.said(*logins.LOG)
    for lines in (["DenyUsers una"], ["PasswordAuthentication no"], ["KbdInteractiveAuthentication no"],
                  ["PermitEmptyPasswords yes"]):
        lab.serve(*lines)
        for user in ("una", "bare"):
            lab.run(user, method="none")
            lab.run(user, answers=[f"{user}-pw"], method="password", options=ONE)
            lab.run(user, answers=[""], method="password", options=ONE)
            lab.run(user, answers=[f"{user}-pw"], method="keyboard-interactive", options=ONE)
            lab.run(user, keys=["one"])
        lab.said(*logins.LOG)


@scene
def expired(lab):
    lab.rules(rules())
    lab.serve()
    for method in ("password", "keyboard-interactive"):
        for answers in (["old-pw", "old-pw", "New-secret-7", "New-secret-7"], ["old-pw", "wrong", "x", "y"],
                        ["old-pw", "old-pw", "a", "b", "a", "a"]):
            reset("old")
            lab.run("old", answers=answers, method=method, options=ONE)
            lab.run("old", answers=["New-secret-7"], method="password", options=ONE)
    reset("old")
    lab.run("old", keys=["one"])
    lab.run("old", keys=["one"], options=["LocalForward=2399 127.0.0.1:2322", "SessionType=none", "ExitOnForwardFailure=yes",
                                          "ForkAfterAuthentication=no"], limit=3)
    lab.types("old", "old-pw", "New-secret-7", "New-secret-7", keys=["one"])
    lab.seen()
    lab.run("old", answers=["New-secret-7"], method="password", options=ONE)
    reset("old")
    lab.types("old", "old-pw", "old-pw", "New-secret-7", "New-secret-7")
    lab.seen()
    lab.run("old", answers=["New-secret-7"], method="password", options=ONE)
    reset("old")
    lab.said(*logins.LOG)


REFUSALS = {"auth": "auth_err perm_denied user_unknown maxtries abort authinfo_unavail cred_insufficient acct_expired success",
            "cred": "cred_err cred_unavail perm_denied",
            "acct": "perm_denied acct_expired authtok_expired user_unknown auth_err new_authtok_reqd",
            "open_session": "session_err perm_denied", "close_session": "session_err"}


@scene
def refusals(lab):
    """Each part of the rules says no by itself."""
    kinds = {"auth": "auth", "cred": "auth", "acct": "account", "open_session": "session", "close_session": "session"}
    for part, words in REFUSALS.items():
        for word in words.split():
            more = {kind: f"{kind} required pam_debug.so" for kind in ("auth", "account", "session")}
            usual = {"auth": " auth=success cred=success", "acct": " acct=success"}
            kind = kinds[part]
            texts = dict(auth="auth required pam_debug.so auth=success cred=success\n",
                         account="account required pam_debug.so acct=success\n",
                         session="session required pam_debug.so open_session=success close_session=success\n",
                         password="password required pam_debug.so prechauthtok=success chauthtok=success\n")
            texts[kind] = texts[kind].replace(f"{part}=success", f"{part}={word}")
            warn = "".join(f"{kind} required pam_warn.so\n" for kind in texts)
            lab.rules(warn + "".join(texts.values()))
            lab.serve()
            print(f"  {part} {word}")
            lab.run("una", keys=["one"])
            lab.run("una", answers=["any"], method="password", options=ONE)
            lab.run("una", method="keyboard-interactive", options=ONE)
            if kind == "session":
                lab.run("una", keys=["one"], tty=True)
            lab.said(*logins.LOG)


@scene
def damaged(lab):
    """Rules that are damaged, or missing, keep everybody out."""
    path = Path("/etc/pam.d/sshd")
    good = rules()
    other = Path("/etc/pam.d/other").read_text()
    deny = "".join(f"{kind} required pam_deny.so\n" for kind in ("auth", "account", "session", "password"))
    try:
        for name, text, rest in (("half a line", good + "auth required\n", other), ("an unknown module", "auth required pam_nope.so\n" + good, other),
                                 ("an unknown session module", "session required pam_nope.so\n" + good, other),
                                 ("an unknown account module", "account required pam_nope.so\n" + good, other),
                                 ("a missing include", "@include nowhere\n" + good, other), ("empty", "", other), ("empty, and other denies", "", deny),
                                 ("no file", None, other), ("no file, and other denies", None, deny), ("no session rules", rules(session=""), deny),
                                 ("no account rules", rules(account=""), deny), ("no auth rules", rules(auth=""), deny), ("neither file", None, None)):
            print("\n ", name)
            for file, content in ((path, text), (Path("/etc/pam.d/other"), rest)):
                if content is None:
                    file.unlink(missing_ok=True)
                else:
                    file.write_text(content)
            lab.serve()
            lab.run("una", keys=["one"])
            lab.run("una", answers=["una-pw"], method="password", options=ONE)
            lab.run("una", answers=["una-pw"], method="keyboard-interactive", options=ONE)
            lab.said(*logins.LOG)
    finally:
        Path("/etc/pam.d/other").write_text(other)


@scene
def questions(lab):
    """Modules that ask more, and that show a text."""
    (HOME / "text").write_text("Two lines\nof a text for %u\n")
    echo = "pam_echo.so"
    twice = AUTH.format(unix="") + "auth required pam_unix.so nodelay\n"
    lab.serve()
    for name, text in (
            ("twice", rules(auth=twice)),
            ("a text before", rules(auth=f"auth optional {echo} hello %u from %H\n" + AUTH.format(unix=""))),
            ("a text after", rules(auth=AUTH.format(unix="") + f"auth optional {echo} good day\n")),
            ("two texts around", rules(auth=f"auth optional {echo} hello\nauth optional {echo} file={HOME}/text\n" + AUTH.format(unix="") + f"auth optional {echo} good day\n")),
            ("a text of the account", rules(account=f"account optional {echo} account text\n" + ACCOUNT)),
            ("a text of a refusing account", rules(account=f"account optional {echo} account text\naccount required pam_deny.so\n")),
            ("a text of the session", rules(session=f"session optional {echo} session text\n" + SESSION)),
            ("a text of a program", rules(session=f"session optional pam_exec.so stdout {HOME}/say\n" + SESSION)),
            ("no question", rules(auth="auth required pam_permit.so\n"))):
        (HOME / "say").write_text("#!/bin/sh\necho said by $PAM_TYPE of $PAM_USER at $PAM_TTY; echo and more >&2\n")
        (HOME / "say").chmod(0o755)
        lab.rules(text)
        print("\n ", name)
        lab.run("una", keys=["one"])
        lab.run("una", keys=["one"], tty=True)
        lab.run("una", answers=["una-pw", "una-pw"], method="password", options=ONE)
        lab.run("una", answers=["una-pw", "una-pw"], method="keyboard-interactive", options=ONE)
        lab.run("una", answers=["una-pw", "wrong"], method="keyboard-interactive", options=ONE)
        lab.run("una", answers=["wrong", "una-pw"], method="keyboard-interactive", options=ONE)
        lab.run("una", keys=["one"], options=["SessionType=none", "LocalForward=2399 127.0.0.1:2322"], limit=2)
        lab.shell("una")
    lab.said(*logins.LOG)


@scene
def variables(lab):
    """What a session has from the modules, from its client, and from the server."""
    lab.rules(rules(session=f"session required pam_env.so conffile={HOME}/env envfile={HOME}/environment\n"))
    names = "PATH HOME SHELL USER LOGNAME MAIL TERM LANG TZ SSH_TTY SSH_CLIENT SSH_CONNECTION SSH_AUTH_SOCK SSH_USER_AUTH SSH_ORIGINAL_COMMAND LD_PRELOAD MINE SUDO_USER AA BB CC KRB5CCNAME".split()
    (HOME / "environment").write_text("".join(f"{name}=/pam-{name}\n" for name in names if name not in ("PATH", "LD_PRELOAD")) + "PATH=/pam:/usr/bin:/bin\nLD_PRELOAD=\n")
    (HOME / "env").write_text("DD DEFAULT=@{PAM_USER}-@{PAM_RHOST}-@{PAM_TTY}\n")
    folder = lab.home("una") / ".ssh"
    (folder / "environment").write_text("BB=user\nPATH=/user:/usr/bin:/bin\n")
    show = r"env | sort | sed -e 's/\(SSH_C[A-Z]*\)=[0-9.]* [0-9]*/\1=/' -e 's/sshauth.*/sshauth/'"
    try:
        for lines in ([], ["AcceptEnv *"], ["SetEnv CC=server PATH=/server:/usr/bin:/bin"], ["PermitUserEnvironment yes"], ["ExposeAuthInfo yes"]):
            lab.serve(*lines)
            lab.run("una", show, keys=["one"], options=["SetEnv=AA=client LANG=client"])
            lab.run("una", show, keys=["one"], tty=True)
        lab.run("una", show, answers=["una-pw"], method="password")
        lab.run("una", show, answers=["una-pw"], method="keyboard-interactive")
        (HOME / "environment").write_text("")
        lab.serve()
        lab.run("una", show, keys=["one"])
        lab.rules(rules(auth=f"auth required pam_env.so conffile={HOME}/env envfile={HOME}/environment\n" + AUTH.format(unix=""), session=""  "session required pam_permit.so\n"))
        (HOME / "environment").write_text("AA=of-auth\n")
        lab.run("una", show, keys=["one"])
        lab.run("una", show, answers=["una-pw"], method="password")
        lab.run("una", show, answers=["una-pw"], method="keyboard-interactive")
    finally:
        (folder / "environment").unlink()


@scene
def own_file(lab):
    """What a user writes is for the session, and a program of the rules gets nothing of it."""
    more = "{} required pam_env.so conffile=%s/env envfile=%s/environment user_readenv=1\n" % (HOME, HOME)
    lab.rules(rules(auth=more.format("auth") + AUTH.format(unix=""), session=more.format("session") + f"session required pam_exec.so quiet {HOME}/got\n"))
    names = "PATH LD_PRELOAD MINE AA"
    (HOME / "env").write_text("")
    (HOME / "environment").write_text("AA=ours\nPATH=/ours:/usr/bin:/bin\n")
    (HOME / "got").write_text(f'#!/bin/sh\necho "  $PAM_TYPE $(id -u) gets $PATH, $LD_PRELOAD, $MINE, $AA" >> {SEEN}\n')
    (HOME / "got").chmod(0o755)
    own = lab.home("una") / ".pam_environment"
    own.write_text("LD_PRELOAD=/none/own.so\nPATH=/own:/usr/bin:/bin\nMINE=own\n")
    try:
        lab.serve()
        show = 'echo "$PATH, $LD_PRELOAD, $MINE, $AA"'
        lab.run("una", show, keys=["one"])
        lab.run("una", show, answers=["una-pw"], method="password", options=ONE)
        lab.run("una", show, answers=["una-pw"], method="keyboard-interactive", options=ONE)
    finally:
        own.unlink()


@scene
def credentials(lab):
    """A module that cannot give its groups, with the rules of Debian's package and with others."""
    groups = Path("/etc/security/group.conf")
    before = groups.read_text()
    try:
        for kind in ("a file", "a folder"):
            groups.unlink()
            groups.write_text("sshd;*;una;Al0000-2400;games\n") if kind == "a file" else groups.mkdir()
            for name, text in (("the package's", lab.usual), ("ours", rules())):
                for control in ("required", "optional"):
                    lab.rules(f"auth {control} pam_group.so\n" + text)
                    lab.serve()
                    print("\n ", kind, name, control)
                    lab.run("una", "id", keys=["one"])
                    lab.run("una", "id", answers=["una-pw"], method="password", options=ONE)
                    lab.run("una", "id", answers=["una-pw"], method="keyboard-interactive", options=ONE)
                    lab.said(*logins.LOG)
    finally:
        if groups.is_dir():
            groups.rmdir()
        groups.write_text(before)


@scene
def revoked(lab):
    """An account that is closed between the steps of one login."""
    flag = HOME / "closed"
    (HOME / "closes").write_text(f"#!/bin/sh\n[ $PAM_TYPE = account ] && [ ! -e {flag} ] && touch {flag}\n")
    (HOME / "closes").chmod(0o755)
    text = "account optional pam_echo.so seen by the account step\n"
    for name, account in (("stays open", text + ACCOUNT), ("closes", text + f"account required pam_exec.so quiet {HOME}/closes\n" + ACCOUNT)):
        lab.rules(rules(account=account))
        for methods in ("keyboard-interactive,publickey", "keyboard-interactive,password", "publickey,keyboard-interactive"):
            flag.unlink(missing_ok=True)
            lab.serve(f"AuthenticationMethods {methods}")
            print("\n ", name)
            lab.run("una", keys=["one"], answers=["una-pw", "una-pw"], options=ONE)
    flag.unlink(missing_ok=True)


@scene
def packaged(lab):
    """The rules of Debian's package."""
    Path("/etc/pam.d/sshd").write_text(lab.usual)
    Path("/etc/motd").write_text("the news\n")
    Path("/etc/environment").write_text("AA=1\nPATH=/x:/usr/bin:/bin\n")
    Path("/etc/default/locale").write_text("LANG=C.UTF-8\n")
    Path("/var/mail/una").write_text("From x\n")
    Path("/etc/security/limits.conf").write_text("una - nofile 77\nben - maxlogins 0\n")
    show = "id; umask; ulimit -n; env | sort | grep -v -e ^SSH -e ^_; cat /proc/self/loginuid; echo"
    try:
        for lines in (["KbdInteractiveAuthentication no"], ["PasswordAuthentication no"], ["PrintMotd yes"]):
            lab.serve(*lines)
            lab.run("una", show, keys=["one"])
            lab.run("una", show, keys=["one"], tty=True)
            lab.run("una", show, answers=["una-pw"], options=ONE)
            lab.run("una", show, answers=["wrong"], options=ONE)
            lab.run("ben", show, keys=["one"])
            lab.run("ben", show, keys=["one"], tty=True)
            lab.run("gone", show, keys=["one"])
            lab.shell("una")
            lab.said(*logins.LOG)
        Path("/etc/nologin").write_text("Closed for the night.\n")
        lab.serve("PermitRootLogin yes")
        lab.run("una", keys=["one"])
        lab.run("una", answers=["una-pw"], method="password", options=ONE)
        lab.run("una", answers=["una-pw"], method="keyboard-interactive", options=ONE)
        lab.run("root", keys=["one"])
        lab.said(*logins.LOG)
    finally:
        Path("/etc/nologin").unlink(missing_ok=True)
        for file in ("/etc/motd", "/etc/environment", "/etc/default/locale", "/etc/security/limits.conf"):
            Path(file).write_text("")
        Path("/var/mail/una").unlink()


@scene
def steps(lab):
    """AuthenticationMethods with several steps, and what the modules are asked once or twice."""
    lab.rules(rules())
    good = dict(answers=["una-pw", "una-pw", "una-pw"], options=ONE)
    for methods in ("publickey,password", "publickey,keyboard-interactive", "publickey,keyboard-interactive:pam", "keyboard-interactive,password",
                    "password,keyboard-interactive", "keyboard-interactive,publickey", "publickey,publickey", "keyboard-interactive:bsdauth", "keyboard-interactive,keyboard-interactive"):
        lab.serve(f"AuthenticationMethods {methods}")
        lab.run("una", keys=["one", "two"], **good)
        lab.run("una", keys=["one"], answers=["wrong", "wrong"], options=ONE)
        lab.said(*logins.LOG)


@scene
def proven(lab):
    """What modules learn of the steps before, and what becomes of a login whose module takes forever."""
    (HOME / "info").write_text(f'#!/bin/sh\n{{ echo "  $PAM_TYPE [$SSH_AUTH_INFO_0]"; echo "  $SSH_CONNECTION" | cut -d " " -f 1-3; }} >> {SEEN}\n')
    (HOME / "info").chmod(0o755)
    (HOME / "slow").write_text("#!/bin/sh\nexec sleep 20\n")
    (HOME / "slow").chmod(0o755)
    line = f"{{}} optional pam_exec.so quiet {HOME}/info\n"
    lab.rules("".join(line.format(kind) for kind in ("auth", "account", "session")) + rules())
    for methods in ("any", "publickey,password", "publickey,keyboard-interactive", "keyboard-interactive,publickey", "publickey,publickey"):
        lab.serve(f"AuthenticationMethods {methods}")
        lab.run("una", keys=["one", "two"], answers=["una-pw"], options=ONE)
    lab.run("una", answers=["una-pw"], method="password", options=ONE)
    for kind in ("auth", "account"):
        lab.rules(f"{kind} optional pam_exec.so quiet {HOME}/slow\n" + rules())
        lab.serve("LoginGraceTime 3")
        lab.run("una", **(dict(keys=["one"]) if kind == "account" else dict(answers=["una-pw"], method="password", options=ONE)))
        print("  soon:", lab.took < 8)


@scene
def service(lab):
    """The rules of another name."""
    lab.rules(rules())
    lab.rules("auth required pam_deny.so\naccount required pam_warn.so\naccount required pam_deny.so\nsession required pam_deny.so\n", "strict")
    lab.rules("auth required pam_permit.so\naccount required pam_warn.so\naccount required pam_permit.so\nsession required pam_permit.so\n", "loose")
    try:
        lab.serve("PAMServiceName strict")
        lab.run("una", keys=["one"])
        lab.run("una", answers=["una-pw"], method="password", options=ONE)
        for last in (["Match User una", "PAMServiceName strict"], ["Match User ben", "PAMServiceName loose"]):
            lab.serve(last=last)
            for user in ("una", "ben"):
                lab.run(user, keys=["one"])
                lab.run(user, answers=["any"], method="password", options=ONE)
        for name in ("missing", "../pam.d/loose", "loose/x", '""'):
            lab.serve(f"PAMServiceName {name}")
            lab.run("una", keys=["one"])
    finally:
        Path("/etc/pam.d/strict").unlink()
        Path("/etc/pam.d/loose").unlink()


@scene
def ends(lab):
    """The session is closed once, after the last program, whatever ends the connection."""
    lab.rules(rules())
    lab.serve("ClientAliveInterval 1", "ClientAliveCountMax 2", "MaxSessions 5", "Subsystem sftp internal-sftp")
    base = ["ssh", "-F", "none", "-p", str(PORT), "-l", "una", "-o", "IdentitiesOnly=yes", "-i", str(KEYS / "one"),
            "-o", f"UserKnownHostsFile={HOME}/known"]
    note = f'echo "  $1" >> {SEEN}'
    (HOME / "note").write_text(f"#!/bin/sh\n{note}\n")
    (HOME / "note").chmod(0o755)

    def end(name, words, act):
        print("$", name)
        with subprocess.Popen([*base, *words], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as client:
            time.sleep(1.2)
            act(client)
            try:
                client.wait(timeout=8)
            except subprocess.TimeoutExpired:
                print("  goes on")
                client.kill()
        time.sleep(0.6)
        lab.seen()
        time.sleep(1.5)
        lab.seen()

    long = f"{HOME}/note begins; trap '{HOME}/note HUP' HUP; sleep 2.5; {HOME}/note ends"
    end("the program ends", ["127.0.0.1", long], lambda c: None)
    end("the client is killed", ["127.0.0.1", long], lambda c: c.kill())
    end("the client is killed, on a terminal", ["-tt", "127.0.0.1", long], lambda c: c.kill())
    end("the client is terminated", ["127.0.0.1", long], lambda c: c.terminate())
    end("the client goes silent", ["127.0.0.1", long], lambda c: c.send_signal(signal.SIGSTOP))

    def kill(client):
        for pid in logins.children(lab.server.pid):
            if b"sshd" in Path(f"/proc/{pid}/cmdline").read_bytes():
                os.kill(pid, signal.SIGTERM)
                break
    end("the server's process is terminated", ["127.0.0.1", long], kill)
    end("something is left behind", ["127.0.0.1", f"(sleep 2; {HOME}/note later) >/dev/null 2>&1 </dev/null & {HOME}/note first"], lambda c: None)
    # Several programs over one connection.
    master = ["-M", "-S", f"{HOME}/mux", "-N", "127.0.0.1"]

    def several(client):
        for text in ("a", "b"):
            out = subprocess.run([*base, "-S", f"{HOME}/mux", "127.0.0.1", f"{HOME}/note {text}; echo {text}"], capture_output=True)
            print("  ", out.stdout, out.returncode)
        out = subprocess.run([*base, "-S", f"{HOME}/mux", "-tt", "127.0.0.1", f"{HOME}/note tty"], capture_output=True, stdin=subprocess.DEVNULL)
        print("  ", out.stdout, out.returncode)
        lab.seen()
        subprocess.run([*base, "-S", f"{HOME}/mux", "-O", "exit", "127.0.0.1"], capture_output=True)
    end("several programs", master, several)
    print("$ sftp")
    done = subprocess.run(["sftp", "-q", "-b", "-", "-F", "none", "-P", str(PORT), "-i", str(KEYS / "one"), "-o", f"UserKnownHostsFile={HOME}/known", "una@127.0.0.1"],
                          input=b"pwd\n", capture_output=True)
    print("  ", done.stdout, done.stderr, done.returncode)
    lab.seen()
    left = [pid for pid in logins.children(lab.server.pid) if logins.lives(pid)]
    print("  left:", len(left))


@scene
def without(lab):
    """UsePAM no asks no module."""
    lab.rules("".join(f"{kind} required pam_warn.so\n{kind} required pam_deny.so\n" for kind in ("auth", "account", "session", "password")))
    lab.serve(pam=False)
    lab.run("una", keys=["one"])
    lab.run("una", answers=["una-pw"], method="password", options=ONE)


if __name__ == "__main__":
    if len(sys.argv) < 2 or os.geteuid() != 0 or not Path("/.dockerenv").exists():
        sys.exit(__doc__)
    sys.stdout.reconfigure(line_buffering=True)
    wanted = sys.argv[2:]
    usual = Path("/etc/pam.d/sshd").read_text()
    place = Place(sys.argv[1])
    place.usual = usual
    try:
        for step in SCENES:
            if not wanted or step.__name__ in wanted:
                print(f"\n==== {step.__name__}")
                step(place)
    finally:
        place.close()
