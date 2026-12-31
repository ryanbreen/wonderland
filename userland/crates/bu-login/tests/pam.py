#!/usr/bin/env python3
"""su, runuser, sudo, and login under rules of /etc/pam.d, each case with Debian's program and with ours.

Run it as root in a throwaway Debian 13 container with sudo and gcc's libc: it writes accounts and rules.
usage: pam.py OURS [--show] [NAME]...      OURS is a folder with our programs."""
import fcntl, os, pty, re, select, shutil, signal, subprocess, sys, termios, time

HASH = subprocess.run(["perl", "-e", "print crypt('good-secret', '$6$salt')"], capture_output=True, text=True).stdout
USERS = {"root": (0, HASH, "::::::"), "ann": (1000, HASH, ":20000:0:99999:7:::"), "bob": (1001, HASH, ":20000:0:99999:7:::"),
         "old": (1002, HASH, ":10000:0:10:7:::"), "gone": (1003, HASH, ":20000:0:99999:7::1:"), "must": (1004, HASH, ":0:0:99999:7:::"),
         "free": (1005, "", ":20000:0:99999:7:::")}
# Every call of a module shows itself: what it was asked, and for whom.
TRACE = """auth required pam_debug.so auth=success cred=success
auth required pam_exec.so stdout /t/show
account required pam_debug.so acct=success
account required pam_exec.so stdout /t/show
session required pam_debug.so open_session=success close_session=success
session required pam_exec.so stdout /t/show
password required pam_debug.so prechauthtok=success chauthtok=success
"""
SHOW = '#!/bin/sh\necho "$PAM_TYPE user=$PAM_USER tty=$PAM_TTY ruser=$PAM_RUSER rhost=$PAM_RHOST service=$PAM_SERVICE as $(id -u)"\n'
SERVICES = "su su-l runuser runuser-l sudo sudo-i login other"


def put(path, text, mode=0o644):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as file:
        file.write(text)
    os.chmod(path, mode)


def reset(rules, files):
    """The accounts, and the rules of the case over those of the package."""
    put("/etc/passwd", "".join(f"{name}:x:{uid}:{uid}::{'/root' if not uid else '/home/' + name}:/bin/sh\n" for name, (uid, *_) in USERS.items()) + "daemon:x:1:1::/:/usr/sbin/nologin\n")
    put("/etc/group", "".join(f"{name}:x:{uid}:\n" for name, (uid, *_) in USERS.items()) + "tty:x:5:\nutmp:x:43:\nshadow:x:42:\nsudo:x:27:ann\nextra:x:900:\nmore:x:901:\nplus:x:902:bob\n")
    put("/etc/shadow", "".join(f"{name}:{hashed}{rest}\n" for name, (_, hashed, rest) in USERS.items()) + "daemon:*:20000::::::\n", 0o600)
    for name, (uid, *_) in USERS.items():
        home = "/root" if not uid else f"/home/{name}"
        os.makedirs(home, exist_ok=True)
        if os.path.exists(f"{home}/.pam_environment"):
            os.unlink(f"{home}/.pam_environment")
        os.chown(home, uid, uid)
    shutil.rmtree("/etc/pam.d", ignore_errors=True)
    shutil.copytree("/t/pam.d", "/etc/pam.d")
    put("/etc/pam.d/other", "auth required pam_deny.so\naccount required pam_deny.so\nsession required pam_deny.so\npassword required pam_deny.so\n")
    put("/t/show", SHOW, 0o755)
    put("/etc/sudoers", "Defaults !lecture\n@includedir /etc/sudoers.d\nroot ALL=(ALL:ALL) ALL\nann ALL=(ALL:ALL) ALL\nbob ALL=(ALL) NOPASSWD: ALL\n", 0o440)
    for path in ("/etc/environment", "/etc/security/limits.conf", "/etc/security/group.conf", "/etc/security/opasswd", "/etc/default/locale", "/etc/motd", "/etc/security/access.conf", "/etc/security/time.conf"):
        put(path, "")
    for path in ("/run/faillock", "/run/sudo", "/run/motd.dynamic", "/etc/nologin", "/var/mail/ann", "/var/log/lastlog", "/var/lib/lastlog/lastlog2.db"):
        os.system(f"rm -rf {path}")
    shutil.rmtree("/usr/lib/pam.d", ignore_errors=True)
    if os.path.exists("/etc/pam.conf"):
        os.unlink("/etc/pam.conf")
    if None in rules:
        shutil.rmtree("/etc/pam.d")
        rules = {}
    for service, text in rules.items():
        for name in service.split():
            if text is None:
                os.unlink(f"/etc/pam.d/{name}")
            else:
                put(f"/etc/pam.d/{name}", text)
    shutil.rmtree("/etc/sudoers.d", ignore_errors=True)
    os.makedirs("/etc/sudoers.d")
    for path, text in files.items():
        put(path, text, 0o440 if "sudoers" in path else 0o755 if text.startswith("#!") else 0o644)


def play(argv, uid, steps, env):
    """Run a program on a terminal of its own. A step waits for a text, and then types one, or sends a signal."""
    master, slave = pty.openpty()
    settings = termios.tcgetattr(slave)
    settings[1] &= ~termios.ONLCR
    termios.tcsetattr(slave, termios.TCSANOW, settings)
    child = os.fork()
    if not child:
        os.setsid()
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
        for fd in range(3):
            os.dup2(slave, fd)
        os.closerange(3, 64)
        if uid:
            os.setgroups([uid]); os.setresgid(uid, uid, uid); os.setresuid(uid, uid, uid)
        os.chdir("/")
        try:
            os.execve(argv[0], argv, env)
        finally:
            os._exit(99)
    os.close(slave)
    said, seen, status, steps, ends = b"", 0, None, list(steps), time.time() + 25
    while time.time() < ends:
        # A step can wait for one of two texts, with an answer for each.
        step = steps[0] if steps else ()
        ready = [(text, what) for text, what in zip(step[::2], step[1::2]) if text.encode() in said[seen:]]
        if ready:
            wanted, what = ready[0]
            steps.pop(0)
            seen = said.index(wanted.encode(), seen) + len(wanted)
            time.sleep(0.15)
            if isinstance(what, int):
                os.kill(child, what)
            elif what.startswith("$"):
                subprocess.run(["sh", "-c", what[1:].replace("PID", str(child))])
            else:
                os.write(master, what.encode())
            continue
        ready, *_ = select.select([master], [], [], 0.05)
        if ready:
            try:
                more = os.read(master, 65536)
            except OSError:
                more = b""
            said += more
            if more:
                continue
        if status is None:
            pid, found = os.waitpid(child, os.WNOHANG)
            status = found if pid else None
            if status is not None:
                ends = min(ends, time.time() + 0.6)
        elif not ready:
            pass
    if status is None:
        os.kill(child, signal.SIGKILL)
        os.waitpid(child, 0)
        status = -1
    os.close(master)
    how = "never ended" if status == -1 else f"signal {os.WTERMSIG(status)}" if os.WIFSIGNALED(status) else f"exit {os.WEXITSTATUS(status)}"
    return said.decode("utf-8", "backslashreplace"), how


CASES = []
def case(name, argv, uid=0, steps=(), rules=None, files=None, look=(), env=None):
    CASES.append(dict(name=name, argv=argv, uid=uid, steps=steps, rules=rules or {}, files=files or {}, look=look, env=env or {}))


ALL = {SERVICES: TRACE}
WHO = "id; umask; ulimit -n; echo at $PWD"
STAY = "echo here; sleep 20; echo not here"
for name, argv, uid, steps in (
    ("su by root", ["su", "ann", "-c", WHO], 0, ()),
    ("su session command", ["su", "ann", "--session-command", WHO], 0, ()),
    ("su by ann", ["su", "bob", "-c", WHO], 1000, ()),
    ("su to root", ["su", "-c", WHO], 1000, ()),
    ("su login", ["su", "-", "bob", "-c", WHO], 1000, ()),
    ("su pty", ["su", "-P", "bob", "-c", WHO], 1000, ()),
    ("su unknown", ["su", "nobody-here"], 1000, ()),
    ("su unknown by root", ["su", "nobody-here"], 0, ()),
    ("su group", ["su", "-g", "extra", "-G", "more", "bob", "-c", WHO], 0, ()),
    ("su status", ["su", "bob", "-c", "exit 7"], 0, ()),
    ("su killed inside", ["su", "bob", "-c", "kill -9 $$"], 0, ()),
    ("su killed inside session command", ["su", "bob", "--session-command", "kill -SEGV $$"], 0, ()),
    ("su TERM", ["su", "bob", "-c", STAY], 0, (("here", signal.SIGTERM),)),
    ("su TERM session command", ["su", "bob", "--session-command", STAY], 0, (("here", signal.SIGTERM),)),
    ("su HUP", ["su", "bob", "-c", STAY], 0, (("here", signal.SIGHUP),)),
    ("su INT key", ["su", "bob", "--session-command", STAY], 0, (("here", "\x03"),)),
    ("su INT key new session", ["su", "bob", "-c", STAY], 0, (("here", "\x03"),)),
    ("su shell", ["su", "bob"], 0, (("$ ", "id -un; tty | cut -c1-9\n"), ("$ ", "exit 3\n"))),
    ("su stops", ["su", "bob", "--session-command", "echo here; kill -STOP $$; echo again"], 0, (("here", "$sleep 0.5; kill -CONT PID"),)),
    ("runuser", ["runuser", "-u", "bob", "--", "sh", "-c", WHO], 0, ()),
    ("runuser command", ["runuser", "bob", "-c", WHO], 0, ()),
    ("runuser login", ["runuser", "-l", "bob", "-c", WHO], 0, ()),
    ("runuser unknown", ["runuser", "-u", "nobody-here", "id"], 0, ()),
    ("runuser TERM", ["runuser", "-u", "bob", "sleep", "20"], 0, (("open_session user", signal.SIGTERM),)),
    ("sudo by ann", ["sudo", "sh", "-c", WHO], 1000, ()),
    ("sudo without a password", ["sudo", "sh", "-c", WHO], 1001, ()),
    ("sudo by root", ["sudo", "id"], 0, ()),
    ("sudo as bob", ["sudo", "-u", "bob", "sh", "-c", WHO], 1000, ()),
    ("sudo login", ["sudo", "-i", "-u", "bob", "id"], 1000, ()),
    ("sudo validate", ["sudo", "-v"], 1000, ()),
    ("sudo list", ["sudo", "-l"], 1000, ()),
    ("sudo never", ["sudo", "-n", "id"], 1000, ()),
    ("sudo status", ["sudo", "sh", "-c", "exit 7"], 1001, ()),
    ("sudo killed inside", ["sudo", "sh", "-c", "kill -9 $$"], 1001, ()),
    ("sudo TERM", ["sudo", "sh", "-c", STAY], 1001, (("here", "$kill -TERM PID"),)),
    ("sudo HUP", ["sudo", "sh", "-c", STAY], 1001, (("here", "$kill -HUP PID"),)),
    ("sudo group", ["sudo", "-g", "extra", "id"], 1000, ()),
    ("sudo stdin", ["sudo", "-S", "id"], 1000, ()),
    ("sudo missing", ["sudo", "/none"], 1000, ()),
    ("login", ["login", "ann"], 0, (("$ ", "id; umask; tty | cut -c1-9; echo $HOME $MAIL\n"), ("$ ", "exit 3\n"))),
    ("login forced", ["login", "-f", "ann"], 0, (("$ ", "exit\n"),)),
    ("login from a host", ["login", "-h", "far.example", "ann"], 0, (("$ ", "exit\n"),)),
    ("login prompt", ["login", "-H"], 0, (("login: ", "ann\n"), ("$ ", "exit\n"))),
    ("login killed inside", ["login", "ann"], 0, (("$ ", "kill -9 $$\n"),)),
    ("login HUP", ["login", "ann"], 0, (("$ ", signal.SIGHUP),)),
    ("login TERM", ["login", "ann"], 0, (("$ ", signal.SIGTERM),)),
    ("login unknown", ["login", "nobody-here"], 0, ()),
):
    case(name, argv, uid, steps, ALL)

# Each part of the rules says no by itself, with some of the answers that it can give.
for program, argv, uid in (("su", ["su", "bob", "-c", "id"], 1000), ("su by root", ["su", "bob", "-c", "id"], 0), ("runuser", ["runuser", "-u", "bob", "id"], 0), ("sudo", ["sudo", "id"], 1000), ("sudo without a password", ["sudo", "id"], 1001), ("login", ["login", "ann"], 0), ("login forced", ["login", "-f", "ann"], 0)):
    for part, words in (("auth=success", "auth_err perm_denied user_unknown maxtries abort authinfo_unavail cred_insufficient"), ("cred=success", "cred_err cred_unavail"), ("acct=success", "perm_denied acct_expired authtok_expired new_authtok_reqd user_unknown auth_err"), ("open_session=success", "session_err perm_denied"), ("close_session=success", "session_err")):
        for word in words.split():
            text = TRACE.replace(part, part.split("=")[0] + "=" + word)
            steps = (("$ ", "exit\n", "login: ", "\x04"),) if program.startswith("login") else ()
            case(f"{program} {part.split('=')[0]} {word}", argv, uid, steps, {SERVICES: text})
    steps = (("$ ", "exit\n", "login: ", "\x04"),) if program.startswith("login") else ()
    case(f"{program} chauthtok refused", argv, uid, steps, {SERVICES: TRACE.replace("acct=success", "acct=new_authtok_reqd").replace(" chauthtok=success", " chauthtok=authtok_err")})
    for name, text in (("no rules", None), ("damaged", TRACE + "auth required\n"), ("unknown module", "auth required pam_nope.so\n" + TRACE), ("missing include", "@include nowhere\n" + TRACE), ("empty", ""), ("a folder's worth", "session required pam_nope.so\n" + TRACE)):
        case(f"{program} {name}", argv, uid, steps, {SERVICES if text is not None else SERVICES[:-6]: text})

# The packaged rules, as they are.
SECRET = ("assword", "good-secret\n")
WRONG = ("assword", "bad\n")
for name, argv, uid, steps, files in (
    ("su", ["su", "bob", "-c", WHO], 1000, (SECRET,), {}), ("su wrong", ["su", "bob", "-c", WHO], 1000, (WRONG,), {}), ("su nobody", ["su", "nobody-here"], 1000, (SECRET,), {}),
    ("su end of input", ["su", "bob"], 1000, (("assword", "\x04"),), {}), ("su INT at the password", ["su", "bob"], 1000, (("assword", "\x03"),), {}), ("su HUP at the password", ["su", "bob"], 1000, (("assword", "$kill -HUP PID"),), {}),
    ("su gone", ["su", "gone", "-c", "id"], 1000, (SECRET,), {}), ("su old", ["su", "old", "-c", "id"], 1000, (SECRET, ("urrent", "good-secret\n"), ("New", "Newer-word-9\n"), ("etype", "Newer-word-9\n")), {}),
    ("su must", ["su", "must", "-c", "id"], 1000, (SECRET, ("urrent", "good-secret\n"), ("New", "x\n")), {}), ("su by root to gone", ["su", "gone", "-c", "id"], 0, (), {}), ("su by root to must", ["su", "must", "-c", "id"], 0, (("urrent", "\x04"),), {}),
    ("su without a password", ["su", "free", "-c", "id"], 1000, (), {}), ("su environment", ["su", "bob", "-c", "env | sort"], 0, (), {"/etc/environment": "AA=1\nPATH=/x:/bin:/usr/bin\nHOME=/x\n", "/etc/default/locale": "LANG=C.UTF-8\n"}),
    ("su login environment", ["su", "-", "bob", "-c", "env | sort"], 0, (), {"/etc/environment": "AA=1\nPATH=/x:/bin:/usr/bin\n", "/etc/default/locale": "LANG=C.UTF-8\n"}),
    ("su limits", ["su", "bob", "-c", WHO], 0, (), {"/etc/security/limits.conf": "bob - nofile 77\n"}), ("su login limits", ["su", "-", "bob", "-c", WHO], 0, (), {"/etc/security/limits.conf": "bob - nofile 77\n"}),
    ("runuser", ["runuser", "-u", "bob", "sh", "-c", WHO], 0, (), {"/etc/security/limits.conf": "bob - nofile 77\n"}),
    ("sudo", ["sudo", "sh", "-c", WHO], 1000, (SECRET,), {}), ("sudo wrong", ["sudo", "id"], 1000, (WRONG, WRONG, WRONG), {}), ("sudo wrong once", ["sudo", "id"], 1000, (WRONG, SECRET), {}), ("sudo end of input", ["sudo", "id"], 1000, (("assword", "\x04"),), {}),
    ("sudo INT at the password", ["sudo", "id"], 1000, (("assword", "\x03"),), {}), ("sudo limits", ["sudo", "sh", "-c", WHO], 1001, (), {"/etc/security/limits.conf": "root - nofile 77\nbob - nofile 88\n"}),
    ("sudo environment", ["sudo", "env"], 1001, (), {"/etc/environment": "AA=1\nHOME=/x\n", "/etc/default/locale": "LANG=C.UTF-8\n"}), ("sudo login", ["sudo", "-i", "-u", "ann", "id"], 1001, (), {}),
    ("login", ["login"], 0, (("login: ", "ann\n"), SECRET, ("$ ", "id; umask; ulimit -n; echo $MAIL $LANG\n"), ("$ ", "exit\n")), {"/etc/motd": "hello\n", "/etc/default/locale": "LANG=C.UTF-8\n", "/var/mail/ann": "From x\n"}),
    ("login wrong", ["login", "ann"], 0, (WRONG, ("login: ", "ann\n"), SECRET, ("$ ", "exit\n")), {}), ("login wrong three times", ["login", "ann"], 0, (WRONG, ("login: ", "ann\n"), WRONG, ("login: ", "ann\n"), WRONG, ("login: ", "ann\n"), WRONG, ("login: ", "ann\n"), WRONG), {}),
    ("login nobody", ["login", "nobody-here"], 0, (SECRET, ("login: ", "\x04")), {}), ("login gone", ["login", "gone"], 0, (SECRET,), {}), ("login closed", ["login", "ann"], 0, (SECRET,), {"/etc/nologin": "Closed today.\n"}),
    ("login closed root", ["login", "root"], 0, (SECRET, ("# ", "exit\n")), {"/etc/nologin": "Closed today.\n"}), ("login must", ["login", "must"], 0, (SECRET, ("urrent", "good-secret\n"), ("New", "Newer-word-9\n"), ("etype", "Newer-word-9\n"), ("$ ", "exit\n")), {}),
    ("login limits", ["login", "-f", "ann"], 0, (("$ ", "ulimit -n\n"), ("$ ", "exit\n")), {"/etc/security/limits.conf": "ann - nofile 77\n"}), ("login too many", ["login", "-f", "ann"], 0, (), {"/etc/security/limits.conf": "ann - maxlogins 0\n"}),
):
    case("packaged " + name, argv, uid, steps, files=files)
MORE = {"/etc/environment": "AA=1\nPATH=/x:/bin:/usr/bin\nHOME=/home\nMAIL=/x\nTERM=vt100\n"}
case("packaged su too many", ["su", "bob", "-c", "id"], 0, (), files={"/etc/security/limits.conf": "bob - maxlogins 0\n"})
case("packaged su login mail", ["su", "-", "bob"], 0, (("$ ", "exit\n"),), files={"/var/mail/bob": "From x\n"})
case("packaged login environment", ["login", "-f", "ann"], 0, (("$ ", "env | sort\n"), ("$ ", "exit\n")), files=MORE)
case("packaged sudo login environment", ["sudo", "-i", "-u", "ann", "env"], 1001, (), files=MORE)
case("packaged sudo too many", ["sudo", "-u", "ann", "id"], 1001, (), files={"/etc/security/limits.conf": "ann - maxlogins 0\n"})
case("packaged sudo must", ["sudo", "id"], 1004, (("assword", "good-secret\n"),), files={"/etc/sudoers.d/must": "must ALL=ALL\n"})
case("packaged sudo gone", ["sudo", "id"], 1003, (("assword", "good-secret\n"),), files={"/etc/sudoers.d/must": "gone ALL=ALL\n"})
EXTRA = {"su": "auth sufficient pam_rootok.so\nauth required pam_deny.so\nauth optional pam_group.so\nsession required pam_permit.so\naccount required pam_permit.so\n"}
case("groups of the rules", ["su", "bob", "-c", "id"], 0, (), {"su": "auth optional pam_group.so\n" + EXTRA["su"]}, {"/etc/security/group.conf": "su;*;bob;Al0000-2400;more\n"})
case("groups of the rules and of the call", ["su", "-G", "extra", "bob", "-c", "id"], 0, (), {"su": "auth optional pam_group.so\n" + EXTRA["su"]}, {"/etc/security/group.conf": "su;*;bob;Al0000-2400;more\n"})
case("umask of the rules", ["su", "bob", "-c", "umask"], 0, (), {"su": EXTRA["su"] + "session required pam_umask.so umask=0027\n"})
ENVS = {"/etc/environment": "AA=1\nHOME=/x\nPATH=/evil:/bin:/usr/bin\nTERM=tt\nLANG=xx\nMAIL=/m\nUSER=uu\nLD_PRELOAD=\nSUDO_USER=me\nSUDO_COMMAND=c\nCC=c\n"}
UNIX = "auth required pam_unix.so\naccount required pam_permit.so\nsession required pam_permit.so\n"
for _name, _argv in (("sudo", ["sudo", "env"]), ("sudo -i", ["sudo", "-i", "env"]), ("sudo with values", ["sudo", "CC=mine", "AA=own", "env"])):
    case(f"variables of the rules, {_name}", _argv, 0, (), {"sudo": UNIX + "session required pam_env.so readenv=1\n", "sudo-i": UNIX + "session required pam_env.so readenv=1\n"}, ENVS)
# What the policy sets for the command, and what the caller may keep, against the variables of the rules.
for _name, _policy, _argv in (("secure_path", "secure_path=/safe:/usr/bin", ["env"]), ("secure_path, a PATH of the caller", "secure_path=/safe:/usr/bin", ["PATH=/mine:/usr/bin", "env"]), ("env_keep", 'env_keep="HOME USER CC"', ["env"]),
                              ("no env_reset", "!env_reset", ["env"]), ("no env_reset, secure_path", "!env_reset, secure_path=/safe:/usr/bin", ["env"]), ("-E", "secure_path=/safe:/usr/bin", ["-E", "env"]), ("-H", "!env_reset", ["-H", "env"]),
                              ("env_file", "env_file=/etc/more", ["env"]), ("-s", "secure_path=/safe:/usr/bin", ["-s", "env"]), ("-i, secure_path", "secure_path=/safe:/usr/bin", ["-i", "env"])):
    case(f"variables of the rules, sudo with {_name}", ["sudo", *_argv], 0, (), {"sudo": UNIX + "session required pam_env.so readenv=1\n", "sudo-i": UNIX + "session required pam_env.so readenv=1\n"},
         {**ENVS, "/etc/environment": ENVS["/etc/environment"] + "SHELL=/evil\nLOGNAME=ll\nSUDO_TTY=/dev/x\nSUDO_ASKPASS=/a\n", "/etc/sudoers.d/path": f"Defaults {_policy}\n", "/etc/more": "CC=file\nBB=file\nHOME=/file\n"}, env={"CC": "caller", "SHELL": "/bin/dash", "USER": "me", "LOGNAME": "me"})
# Rules in the package's folder alone, or in the file, are rules too.
for _name, _argv, _uid, _steps in (("su", ["su", "bob", "-c", "id"], 1000, ()), ("runuser", ["runuser", "-u", "bob", "id"], 0, ()), ("sudo", ["sudo", "id"], 1001, ()), ("login", ["login", "-f", "ann"], 0, (("$ ", "exit\n"),))):
    for _what, _rules in (("yes", TRACE), ("no", TRACE.replace("acct=success", "acct=perm_denied"))):
        _service = _argv[0]
        case(f"places, {_name}, usr/lib, {_what}", _argv, _uid, _steps, {None: None}, {f"/usr/lib/pam.d/{_service}": _rules})
        case(f"places, {_name}, pam.conf, {_what}", _argv, _uid, _steps, {None: None}, {"/etc/pam.conf": "".join(f"{_service} {line}\n" for line in _rules.splitlines())})
    case(f"places, {_name}, usr/lib, another service", _argv, _uid, (), {None: None}, {"/usr/lib/pam.d/cron": TRACE})
# Somebody guesses the password of bob, who runs sudo without one, while root uses su and cron would.
LOCK = "auth sufficient pam_rootok.so\nauth required pam_faillock.so preauth deny=3\nauth [success=1 default=bad] pam_unix.so nodelay\nauth [default=die] pam_faillock.so authfail deny=3\nauth required pam_permit.so\naccount required pam_faillock.so\naccount required pam_unix.so\nsession required pam_permit.so\n"
AS = "ann() { setpriv --reuid 1000 --regid 1000 --clear-groups $D\"$@\"; }; bob() { setpriv --reuid 1001 --regid 1001 --clear-groups $D\"$@\"; }; "
TELL = "; wc -c < /run/faillock/bob"
BAD, GOOD = ("assword", "bad\n"), ("assword", "good-secret\n")
for _name, _script, _steps in (
    ("sudo in between", "ann su bob -c id; bob sudo id; " * 3 + "ann su bob -c id", (BAD,) * 3 + (GOOD,)), ("su by root in between", "ann su bob -c id; ${D}su bob -c id; " * 3 + "ann su bob -c id", (BAD,) * 3 + (GOOD,)),
    ("runuser in between", "ann su bob -c id; ${D}runuser -u bob id; " * 3 + "ann su bob -c id", (BAD,) * 3 + (GOOD,)), ("sudo -v in between", "ann su bob -c id; bob sudo -v; " * 3 + "ann su bob -c id", (BAD,) * 3 + (GOOD,)),
    ("a password in between", "ann su bob -c id; ann su bob -c id; ann su bob -c id; ann su bob -c id; ann su bob -c id", (BAD, BAD, GOOD, BAD, GOOD)),
    ("a password of sudo", "ann su ann -c id; ann su ann -c id; ann sudo id; ann su ann -c id; ann su ann -c id; ann su ann -c id; wc -c < /run/faillock/ann", (BAD, BAD, GOOD, BAD, BAD, GOOD)),
    ("a ticket of sudo", "ann sudo true; ann su ann -c id; ann sudo id; ann su ann -c id; ann sudo id; wc -c < /run/faillock/ann", (GOOD, BAD, BAD)),
):
    case(f"guesses, {_name}", ["sh", "-c", AS + _script + TELL], 0, _steps, {"su runuser sudo": LOCK}, {"/etc/sudoers.d/ticket": "Defaults timestamp_type=global\n"})
# What differs on purpose, why, and what ours has to say then.
OWN = "\n".join(f"{name}=root" for name in ("LOGNAME", "USER", "SUDO_USER")).split("\n")
def sets(*more):
    return "what the policy sets, and what the caller may keep, stays", *OWN, "SUDO_UID=0", "SUDO_GID=0", "CC=", *more
RESET = ["HOME=/root", "MAIL=/var/mail/root", "CC=c\n"]
MEANT = {
    "variables of the rules, sudo": sets(*RESET, "SUDO_COMMAND=env", "AA=1"),
    "variables of the rules, sudo with values": sets(*RESET, "SUDO_COMMAND=env", "AA=1"),
    "variables of the rules, sudo -i": sets(*RESET, "SUDO_COMMAND=sh -c env", "AA=1"),
    **{f"variables of the rules, sudo with {name}": sets("SUDO_ASKPASS=/a", "SUDO_TTY=/dev/pts/N", *more) for name, more in {
        "secure_path": [*RESET, "PATH=/safe:/usr/bin\n", "SHELL=/bin/sh"], "secure_path, a PATH of the caller": [*RESET, "PATH=/mine:/usr/bin\n"], "env_file": [*RESET, "BB=file"],
        "no env_reset": ["HOME=/\n", "MAIL=/m\n", "CC=caller"], "no env_reset, secure_path": ["PATH=/safe:/usr/bin\n", "CC=caller"], "-E": ["PATH=/safe:/usr/bin\n", "CC=caller"], "-H": ["HOME=/root", "CC=caller"],
        "-s": [*RESET, "PATH=/safe:/usr/bin\n", "SHELL=/bin/dash"], "-i, secure_path": [*RESET, "SHELL=/bin/sh"]}.items()},
    "variables of the rules, sudo with env_keep": ("what the policy sets, and what the caller may keep, stays", "HOME=/\n", "USER=me", "LOGNAME=me", "SUDO_USER=root", "CC=caller", "MAIL=/var/mail/root", "SHELL=/bin/sh", "PATH=/evil"),
    **{f"guesses, {name} in between": ("only a password takes the failures away", "Authentication failure\n192\n") for name in ("sudo", "su by root", "runuser", "sudo -v")},
    "guesses, a ticket of sudo": ("only a password takes the failures away", "\n128\n"),
}
case("umask of the rules, sudo", ["sudo", "sh", "-c", "umask"], 1001, (), {"sudo": UNIX + "session required pam_umask.so umask=0077\n"})
case("umask of the rules, laxer, sudo", ["sudo", "sh", "-c", "umask"], 1001, (), {"sudo": UNIX + "session required pam_umask.so umask=0002\n"})
case("groups of the rules, sudo", ["sudo", "-u", "bob", "id"], 0, (), {"sudo": "auth optional pam_group.so\n" + UNIX}, {"/etc/security/group.conf": "sudo;*;bob;Al0000-2400;more\n"})
case("a text of the rules, sudo", ["sudo", "id"], 1000, (("ann: ", "good-secret\n"),), {"sudo": "auth required pam_echo.so hello auth\naccount required pam_echo.so hello account\nsession required pam_echo.so hello session\n" + UNIX})
case("a second question of the rules, sudo", ["sudo", "id"], 1000, (("ann: ", "good-secret\n"), (":", "good-secret\n")), {"sudo": UNIX + UNIX})
# What a user writes is for the session alone, and not for a program that the rules start.
OWN_FILE = "LD_PRELOAD=/none/own.so\nPATH=/own:/usr/bin:/bin\nMINE=own\n"
OWN_RULES = "auth required pam_env.so user_readenv=1\nsession required pam_env.so user_readenv=1\nsession required pam_exec.so /t/env\n"
OWN_FILES = {"/t/env": '#!/bin/sh\necho "program: $PATH, $LD_PRELOAD, $MINE, $OURS" >> /t/got\n', "/t/got": "", "/home/bob/.pam_environment": OWN_FILE, "/etc/environment": "PATH=/usr/bin:/bin\nOURS=1\n"}
OWN_SHOW = 'echo "session: $PATH, $LD_PRELOAD, $MINE, $OURS"; cat /t/got'
for _name, _argv, _steps in (("su", ["su", "bob", "-c", OWN_SHOW], ()), ("su login", ["su", "-", "bob", "-c", OWN_SHOW], ()), ("sudo", ["sudo", "-u", "bob", "sh", "-c", OWN_SHOW], ()),
                             ("login", ["login", "-f", "bob"], (("$ ", OWN_SHOW + "\n"), ("$ ", "exit\n")))):
    case(f"a user's file, {_name}", _argv, 0, _steps, {"su su-l sudo login": OWN_RULES + "auth sufficient pam_permit.so\naccount required pam_permit.so\nsession required pam_permit.so\n"}, OWN_FILES)
    MEANT[f"a user's file, {_name}"] = ("a program of the rules gets nothing that a user wrote", "program: /usr/bin:/bin, , , 1\n", ", own, 1\n" if _name == "sudo" else "/none/own.so, own, 1\n")
# The files of the caller and of the target, read before the user of the rules changes, after that, and both. Each is for a session of its own user.
_env, _yes = "{} required pam_env.so user_readenv=1\n", "auth sufficient pam_permit.so\naccount required pam_permit.so\nsession required pam_permit.so\n"
TWO_RULES = {"before": _env.format("auth") + _yes, "after": _yes + _env.format("session"), "both": _env.format("auth") + _yes + _env.format("session")}
TWO_FILES = {f"/home/{user}/.pam_environment": f"LD_PRELOAD=/none/{user}.so\nPATH=/{user}:/usr/bin:/bin\n{user.upper()}=own\n" for user in ("ann", "bob")}
TWO_FILES |= {"/etc/environment": "PATH=/usr/bin:/bin\nOURS=1\n", "/t/edit": '#!/bin/sh\necho "editor: $PATH, $LD_PRELOAD, $ANN, $BOB, $OURS"\n', "/t/text": "x\n", "/etc/sudoers.d/ann": "Defaults:ann env_editor\n"}
TWO_SHOW = 'echo "session: $PATH, $LD_PRELOAD, ann=$ANN, bob=$BOB, $OURS"'
TWO_SUDO = "nothing of the names that sudo takes out comes in, and an editor gets the variables of the caller alone"
for _when, _rules in TWO_RULES.items():
    for _name, _argv, _uid, _steps, _meant in (
            ("su", ["su", "bob", "-c", TWO_SHOW], 1000, (), None), ("su login", ["su", "-", "bob", "-c", TWO_SHOW], 1000, (), None), ("runuser", ["runuser", "-u", "bob", "--", "sh", "-c", TWO_SHOW], 0, (), None),
            ("login", ["login", "-f", "bob"], 0, (("$ ", TWO_SHOW + "\n"), ("$ ", "exit\n")), None),
            ("sudo", ["sudo", "-u", "bob", "sh", "-c", TWO_SHOW], 1000, (), ", , ann=, bob=own, 1\n"), ("sudo to root", ["sudo", "sh", "-c", TWO_SHOW], 1000, (), ", , ann=, bob=, 1\n"),
            ("sudo -i", ["sudo", "-i", "-u", "bob", "sh", "-c", TWO_SHOW], 1000, (), ", , ann=, bob=own, 1\n"), ("sudo to oneself", ["sudo", "-u", "ann", "sh", "-c", TWO_SHOW], 1000, (), ", , ann=own, bob=, 1\n"),
            ("sudo -g", ["sudo", "-g", "extra", "sh", "-c", TWO_SHOW], 1000, (), ", , ann=, bob=, 1\n"), ("sudoedit", ["sudo", "-e", "/t/text"], 1000, (), ", , , , \n")):
        case(f"two files, {_when}, {_name}", _argv, _uid, _steps, {SERVICES: _rules}, TWO_FILES, env={"EDITOR": "/t/edit"})
        if _meant:
            MEANT[f"two files, {_when}, {_name}"] = (TWO_SUDO, _meant)
case("no umask in the rules", ["su", "bob", "-c", "umask"], 0, (), EXTRA)


# What the pages say of each program, and the ends that cannot be the same.
NO_NEWS = "the programs in /etc/update-motd.d do not run"
MEANT |= {
    **{name: ("login asks for the name before the modules, and its end is the end of the input", text) for name, text in {
        "login prompt": "login: ann\nauth=success\n", "login no rules": "Login incorrect\n", "packaged login nobody": "Login incorrect\n",
        **{f"login auth {code}": f"auth={code}\n" for code in ("auth_err", "user_unknown", "authinfo_unavail", "cred_insufficient")}}.items()},
    **{f"packaged login{name}": (NO_NEWS, *texts) for name, *texts in (
        ("", "hello\nYou have mail.\n", "uid=1000(ann)", "/var/mail/ann C.UTF-8"), (" wrong", "Login incorrect\n", "$ exit"), (" must", "Retype new password: ", "$ exit"),
        (" limits", "\n77\n"), (" too many", "too many logins for 'ann'.\n", "Permission denied"), (" environment", "MOTD_SHOWN=pam", "XDG_RUNTIME_DIR=/run/user/1000", "TERM=vt100"))},
    "su unknown": ("su does not tell who exists", "auth user=nobody-here", "su: Authentication failure"),
    "packaged su nobody": ("su does not tell who exists", "Password: ", "su: Authentication failure"),
    **{f"packaged su {signal} at the password": ("a signal first ends the line of the question", "Password: \n") for signal in ("INT", "HUP")},
    "packaged sudo INT at the password": ("sudo ends by the signal, without a word", "[sudo] password for ann: "),
    "packaged sudo environment": ("sudo names the terminal and the whole path of the command", "SUDO_TTY=/dev/pts/N", "SUDO_COMMAND=env"),
    "packaged sudo login environment": ("sudo names the terminal and the whole path of the command", "SUDO_TTY=/dev/pts/N", "SUDO_COMMAND=sh -c env"),
    **{f"sudo {name}": ("sudo refuses, says why, takes the credentials away, and ends with 1", *texts) for name, *texts in (
        # Whatever its code, a required module of the session that fails keeps the command from running.
        ("open_session session_err", "open_session=session_err", "cred=success\nsudo: pam_open_session: Cannot make/remove an entry for the specified session\n"),
        ("without a password open_session session_err", "open_session=session_err", "cred=success\nsudo: pam_open_session: Cannot make/remove an entry for the specified session\n"),
        ("open_session perm_denied", "open_session=perm_denied", "cred=success\nsudo: pam_open_session: Permission denied\n"),
        ("without a password open_session perm_denied", "open_session=perm_denied", "cred=success\nsudo: pam_open_session: Permission denied\n"),
        ("a folder's worth", "cred=success\nsudo: pam_open_session: Module is unknown\n"), ("without a password a folder's worth", "cred=success\nsudo: pam_open_session: Module is unknown\n"))},
    "packaged sudo too many": ("sudo refuses, says why, takes the credentials away, and ends with 1", "too many logins for 'ann'.\nsudo: pam_open_session: Permission denied\n"),
}


def clean(text, folder):
    """What may differ: times, process IDs, terminals, and the folder of the program."""
    text = text.replace("\r", "").replace(folder, "/usr/bin/").replace("/usr/sbin/", "/usr/bin/").replace("/usr/bin/", "")
    text = re.sub(r"sudo: unable to resolve host .*\n", "", text)
    text = re.sub(r"/dev/pts/\d+", "/dev/pts/N", text)
    text = re.sub(r"\bpts/\d+", "pts/N", text)
    text = re.sub(r"on \w+ \w+ +\d+ [\d:]+ (\w+ )?20\d\d|\w\w\w \w\w\w +\d+ [\d:]+ (\w+ )?20\d\d", "DATE", text)
    text = re.sub(r"^\w+ login: ", "HOST login: ", text, flags=re.M)
    return text


def main():
    args = [arg for arg in sys.argv[1:] if arg != "--show"]
    ours, names = args[0], args[1:]
    os.makedirs("/t", exist_ok=True)
    if not os.path.exists("/t/pam.d"):
        shutil.copytree("/etc/pam.d", "/t/pam.d")
    os.makedirs("/ours", exist_ok=True)
    for name in ("su", "runuser", "sudo", "login"):
        if os.path.exists(f"{ours}/{name}"):
            shutil.copy(f"{ours}/{name}", f"/ours/{name}")
            os.chmod(f"/ours/{name}", 0o4755 if name in ("su", "sudo") else 0o755)
    wrong = many = meant = 0
    for one in CASES:
        if names and not any(one["name"].startswith(name) for name in names):
            continue
        many += 1
        found = []
        for folder in ("/usr/bin/", "/ours/") if "--show" not in sys.argv else ("/usr/bin/",):
            reset(one["rules"], one["files"])
            path = folder + one["argv"][0]
            if not os.path.exists(path):
                path = next(there for there in ("/usr/sbin/" + one["argv"][0], "/usr/bin/" + one["argv"][0]) if os.path.exists(there))
            env = {"D": folder, "PATH": "/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/", "TERM": "dumb", "PS1": "$ ", "LANG": "C", **one["env"]}
            said, how = play([path, *one["argv"][1:]], one["uid"], one["steps"], env)
            found.append((clean(said, folder), how))
        if "--show" in sys.argv:
            print(f"## {one['name']}: {found[0][1]}\n" + "\n".join("   " + line for line in found[0][0].split("\n")))
        elif found[0] != found[1]:
            if one["name"] in MEANT and all(text in found[1][0] for text in MEANT[one["name"]][1:]):
                meant += 1
                continue
            wrong += 1
            print(f"## {one['name']}")
            for who, (said, how) in zip(("Debian", "ours"), found):
                print(f"   {who}: {how}\n" + "\n".join("      " + line for line in said.split("\n")))
    print(f"{many} cases, {wrong} differ, and {meant} on purpose")


if __name__ == "__main__":
    main()
