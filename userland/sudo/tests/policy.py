"""Drive sudo and visudo with their privileges, as root, in a container.

The first argument is a directory of Linux builds: sudo, sudoedit, visudo, and
chpasswd.
The test replaces the account files and /etc/sudoers, so it runs only where
/.dockerenv exists. The container needs the SYS_RESOURCE capability, and a tmpfs
of 128 KiB at /small (docker run --tmpfs /small:size=128k,mode=755).
"""
import base64
import contextlib
import hashlib
import os
from pathlib import Path
import re
import resource
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "crates/bu-login/tests"))
from sessions import BINS, GOOD, Terminal, log, put, run_all, shadow, without_rules

ROOT_RULE = "root ALL=(ALL:ALL) ALL\n"
ASK = b"[sudo] password for ub: "
SUDO = "/usr/bin/sudo"


def policy(text, mode=0o440):
    Path("/etc/sudoers").unlink(missing_ok=True)
    shutil.rmtree("/etc/sudoers.d", ignore_errors=True)
    shutil.rmtree("/run/sudo", ignore_errors=True)
    put("/etc/sudoers", text, mode)


def install():
    without_rules()
    # A container without a network has no name for its own host.
    hosts = Path("/etc/hosts")
    if socket.gethostname() not in hosts.read_text():
        hosts.write_text(f"{hosts.read_text()}127.0.1.1 {socket.gethostname()}\n")
    for name, path, mode in (("sudo", SUDO, 0o4755), ("sudoedit", "/usr/bin/sudoedit", 0o4755),
                             ("visudo", "/usr/sbin/visudo", 0o755)):
        # Debian's sudoedit is a link to sudo.
        Path(path).unlink(missing_ok=True)
        shutil.copy(BINS / name, path)
        os.chown(path, 0, 0)
        os.chmod(path, mode)


def plain(*argv, uid=2001, groups=(2001,), env=None, **kw):
    """sudo without a terminal."""
    done = subprocess.run([SUDO, *argv], user=uid, group=uid or 0, extra_groups=groups, cwd="/",
                          start_new_session=True, capture_output=True, env={"PATH": "/bin", **(env or {})},
                          **({} if "input" in kw else {"stdin": subprocess.DEVNULL}), **kw)
    return done.returncode, done.stdout, done.stderr


def runs(pid):
    try:
        return "\nState:\tZ" not in Path(f"/proc/{pid}/status").read_text()
    except (FileNotFoundError, ProcessLookupError):
        return False


def last():
    return log().splitlines()[-1]


def test_password_and_cache():
    policy("%wheel ALL=(root) ALL\n")
    script = ("sudo id -u; sudo -n id -g; sudo -n -k id -u || echo fresh; sudo -k; sudo -n id -u || echo forgotten;"
              "sudo -N true; sudo -n true || echo unrecorded; sudo -v; sudo -n echo renewed; sudo -K; sudo -n -v || echo none")
    t = Terminal("/bin/sh", "-c", script, uid=2002)
    t.password(GOOD, ASK).expect(b"\r\n0\r\n0\r\n").expect(b"fresh").expect(b"forgotten")
    t.password(GOOD, ASK).expect(b"unrecorded").password(GOOD, ASK).expect(b"renewed").expect(b"none")
    assert t.end(0).count(ASK) == 3
    assert GOOD.decode() not in log() and "result=ok cmd=/usr/bin/id -u" in log(), log()
    # Another terminal asks again, and so does a timeout of 0 minutes.
    Terminal(SUDO, "true", uid=2002).password(GOOD, ASK).end(0)
    assert b"a password is required" in Terminal(SUDO, "-n", "true", uid=2002).end(1)
    assert "refused:password-required" in last()
    policy("Defaults timestamp_timeout=0\n%wheel ALL=(root) ALL\n")
    Terminal("/bin/sh", "-c", "sudo true; sudo true", uid=2002).password(GOOD, ASK).password(GOOD, ASK).end(0)
    for path in ("/run/sudo", "/run/sudo/sessions"):
        assert not Path(path).exists(), path


def test_records_are_private():
    policy("%wheel ALL=(root) ALL\n")
    hold = "sudo true; echo held; read x; sudo -n true && echo valid; echo over"
    t = Terminal("/bin/sh", "-c", hold, uid=2002).password(GOOD, ASK).expect(b"held")
    own = Path("/run/sudo/sessions/2002")
    assert [os.stat(p).st_mode & 0o777 for p in ("/run/sudo", "/run/sudo/sessions", own)] == [0o700] * 3
    record, = own.iterdir()
    assert os.stat(record).st_mode & 0o777 == 0o600 and os.stat(record).st_uid == 0
    # A record of another session with the same number.
    text = record.read_text().split()
    text[2] = str(int(text[2]) - 1)
    record.write_text(" ".join(text) + "\n")
    t.send(b"\n").expect(b"a password is required").expect(b"over").end(0)


def test_wrong_passwords():
    policy("Defaults passwd_tries=2\n%wheel ALL=(root) ALL\n")
    seen = Terminal(SUDO, "id", uid=2002).password(b"bad", ASK).password(b"", ASK).end(1)
    assert b"Sorry, try again.\r\n" in seen and b"sudo: 2 incorrect password attempts" in seen, seen
    assert b"uid=" not in seen and log().count("refused:password ") == 2, log()
    Terminal(SUDO, "true", uid=2002).password(b"bad", ASK).password(GOOD, ASK).end(0)
    # The record comes before the delay, and a limit does not prevent it.
    put("/etc/login.defs", "FAIL_DELAY 5\n")
    count = log().count("refused:password ")
    t = Terminal(SUDO, "true", uid=2002, limit=0).password(b"bad", ASK)
    end = time.monotonic() + 20
    while log().count("refused:password ") == count:
        assert t.child.poll() is None and time.monotonic() < end, t.seen
        t.pump(0.02)
    t.child.send_signal(signal.SIGINT)
    t.child.wait(20)
    t.end()
    assert log().count("refused:password ") == count + 1, log()


def test_a_guess_cannot_be_hidden():
    policy("%wheel ALL=(root) ALL\n")
    t = Terminal(SUDO, "true", uid=2002).expect(ASK)
    kill = subprocess.run(["/bin/sh", "-c", f"kill -KILL {t.child.pid}"], user=2002, group=2002, extra_groups=(),
                          capture_output=True)
    assert kill.returncode != 0 and t.child.poll() is None, kill
    t.send(GOOD + b"\n").end(0)


def test_a_signal_during_the_check_ends_sudo():
    policy("%wheel ALL=(root) ALL\n")
    t = Terminal(SUDO, "-k", "sh", "-c", "echo RAN", uid=2002).password(GOOD, ASK)
    # The echo comes back between the last byte of the password and the check.
    end = time.monotonic() + 20
    while not t.echo():
        assert t.child.poll() is None and time.monotonic() < end, t.seen
    t.child.send_signal(signal.SIGINT)
    assert b"RAN" not in t.end(-signal.SIGINT)


def test_a_password_that_must_be_changed():
    policy("%wheel ALL=(root) ALL\n")
    shadow("ub", 2, "0")
    seen = Terminal(SUDO, "id", uid=2002).password(GOOD, ASK).password(b"wrong", b"Current password: ").end(1)
    assert b"unable to change expired password" in seen and b"uid=" not in seen, seen
    t = Terminal(SUDO, "id", uid=2002).password(GOOD, ASK).password(GOOD, b"Current password: ")
    assert b"uid=0" in t.password(b"new-one-2", b"New password: ").password(b"new-one-2", b"new password: ").end(0)
    # A rule without a password does not look at the date.
    shadow("ub", 2, "0")
    policy("%wheel ALL=(root) NOPASSWD: ALL\n")
    assert plain("-n", "id", "-u", uid=2002, groups=(2002, 10))[:2] == (0, b"0\n")
    # A remembered password does, and so do root and a caller who stays the same.
    policy("Defaults timestamp_type=global\n" + ROOT_RULE + "%wheel ALL=(ALL) ALL\n")
    shadow("ub", 2, "20000")
    assert plain("-S", "-v", uid=2002, groups=(2002, 10), input=b"new-one-2\n")[0] == 0
    assert plain("-n", "id", "-u", uid=2002, groups=(2002, 10))[:2] == (0, b"0\n")
    shadow("ub", 2, "0")
    shadow("root", 2, "0")
    for uid, groups, user in ((2002, (2002, 10), "root"), (2002, (2002, 10), "ub"), (0, (), "root")):
        status, out, err = plain("-n", "-u", user, "id", uid=uid, groups=groups)
        assert status == 1 and b"uid=" not in out and b"unable to change expired password" in err, (uid, user, err)


def test_signals_restore_the_echo():
    policy("%wheel ALL=(root) ALL\n")
    t = Terminal(SUDO, "true", uid=2002).expect(ASK)
    assert not t.echo()
    t.send(b"\x03")
    t.child.wait(20)
    assert t.echo() and t.child.returncode == -signal.SIGINT
    t.end()


def test_stdin_and_prompts():
    policy("%wheel ALL=(root) ALL\n")
    status, out, err = plain("-S", "-p", "%u to %U %%:", "cat", uid=2002, groups=(2002, 10), input=GOOD + b"\nrest\n")
    assert (status, out, err) == (0, b"rest\n", b"ub to root %:"), (status, out, err)
    status, out, err = plain("-k", "true", uid=2002, groups=(2002, 10))
    assert status == 1 and b"a terminal is required" in err, err
    status, out, err = plain("-S", "-k", "true", uid=2002, groups=(2002, 10), input=b"")
    assert status == 1 and b"no password was provided" in err, err
    # What is typed at a terminal does not show with -S either.
    editing("ua ALL=(root) ALL\n")
    ask = b"for ua: "
    for argv in ((SUDO, "-S", "id"), (SUDO, "-v", "-S"), ("/usr/bin/sudoedit", "-S", "/srv/edit/a")):
        Terminal(SUDO, "-K", uid=2001).end(0)
        t = Terminal(*argv, uid=2001, env=editor("true\n")).password(b"bad", ask).expect(ask)
        assert not t.echo(), argv
        seen = t.send(GOOD + b"\n").end(0)
        assert GOOD not in seen and b"bad" not in seen, seen
    # What is there before the question counts, as in Debian.
    script = "sleep 1; sudo -k -S id -u"
    assert Terminal("/bin/sh", "-c", script, uid=2001).send(GOOD + b"\n").end(0).endswith(b"\r\n0\r\n")


def test_who_may_not():
    policy(ROOT_RULE + "ub ALL=(root) NOPASSWD: /bin/true, (ua) /usr/bin/id\n%#0 ALL=(root) NOPASSWD: ALL\n")
    t = Terminal(SUDO, "id", uid=2001).password(GOOD, b"for ua: ")
    assert b"ua is not in the sudoers file." in t.end(1)
    assert "refused:policy" in last()
    Terminal(SUDO, "true", uid=2002).end(0)
    seen = Terminal(SUDO, "-u", "ua", "/bin/true", uid=2002).password(GOOD, ASK).end(1)
    assert b"Sorry, user ub is not allowed to execute '/bin/true' as ua on " in seen, seen
    # What root alone can look at is for those with the password and a rule.
    os.chmod("/root", 0o700)
    policy(ROOT_RULE + "ua ALL=(root) ALL\nub ALL=(root) NOPASSWD: /bin/true\n")
    for path in ("/root/absent", "/root"):
        for argv in ((path,), ("-R", path, "id")):
            assert plain("-n", *argv) == (1, b"", b"sudo: a password is required\n"), argv
    assert plain("-S", "/root/absent", input=GOOD + b"\n")[2].endswith(b"sudo: /root/absent: command not found\n")
    # An account past its end has no rights to lend, and one whose shell is no login
    # shell has those of its rules, as in Debian.
    policy("ALL ALL=(root) NOPASSWD: ALL\n")
    assert plain("-n", "id", "-u")[:2] == (0, b"0\n")
    assert plain("-n", "id", "-u", uid=101, groups=())[:2] == (0, b"0\n")
    shadow("ua", 7, "1")
    status, out, err = plain("-n", "id", "-u")
    assert (status, out) == (1, b"") and b"account validation failure" in err, err
    # Without the password nobody hears about that end.
    policy("ALL ALL=(root) ALL\n")
    for guess, says in ((b"wrong", False), (GOOD, True)):
        status, out, err = plain("-S", "id", "-u", input=guess + b"\n")
        assert (status, out, b"account validation failure" in err) == (1, b"", says), err
    assert plain("-n", "id", uid=4242, groups=())[::2] == (1, b"sudo: you do not exist in the passwd database\n")


def test_a_mistake_costs_its_line():
    rule = ROOT_RULE + "ub ALL=(ALL:ALL) NOPASSWD: ALL\nua ALL=(root) NOPASSWD: /usr/bin/id\n"
    policy(rule + "Defaults nosuch, insults=1\nub ALL=(root) /bin/id :\n@includedir /etc/sudoers.d\n@include /etc/absent\n")
    put("/etc/sudoers.d/10-more", "Nonsense\nua ALL=(root) NOPASSWD: /usr/bin/id\n", 0o440)
    ids = {"uid": 2002, "groups": (2002,)}
    status, out, err = plain("-n", "id", "-u", **ids)
    for text in (b'/etc/sudoers:4:16: unknown defaults entry "nosuch"\n', b'/etc/sudoers:4:26: option "insults" does not take a value\n',
                 b"/etc/sudoers:5:24: syntax error\n",
                 b"/etc/sudoers.d/10-more:1:9: syntax error\nNonsense\n        ^\n",
                 b"sudo: unable to open /etc/absent: No such file or directory\n"):
        assert text in err, err
    # The lost line could have asked ub for a password.
    assert (status, out) == (1, b"") and err.endswith(b"sudo: a password is required\n"), err
    # The lines behind it count.
    assert plain("-n", "id", "-u")[:2] == (0, b"0\n")
    # A lost line that could restrict someone refuses the policy, and so does a
    # setting that ours cannot carry out. A comfort does not.
    for line in ("ub ALL=(root) !/bin/id :", "ub ALL=NOEXEC: bin/id", "Defaults log_subcmds",
                 "Defaults:ub env_reset=no", "ub ALL=(root) INTERCEPT: ALL"):
        policy(rule + line + "\n")
        for who in (ids, {"uid": 0, "groups": ()}):
            status, out, err = plain("-n", "id", **who)
            assert (status, out) == (1, b"") and b"/etc/sudoers:4:" in err, (line, err)
            assert err.endswith(b"sudo: no valid sudoers sources found, quitting\n"), err
    policy(rule + "Defaults set_utmp, ignore_unknown_defaults, nosuch\n")
    status, out, err = plain("-n", "id", "-u", **ids)
    assert (status, out) == (0, b"0\n") and b"set_utmp" in err and b"nosuch" not in err, err


def test_what_a_wrong_password_shows():
    rule = "ua ALL=(root) ALL\n"
    wrong = b"x\n" * 2
    policy("Defaults insults, passwd_tries=3\n" + rule)
    status, out, err = plain("-S", "id", "-u", input=wrong + GOOD + b"\n")
    asked = err.split(b"[sudo] password for ua: ")
    assert (status, out, len(asked)) == (0, b"0\n", 4) and b"Sorry" not in err, err
    assert all(len(text) > 10 and text.endswith(b"\n") for text in asked[1:3]), err
    policy('Defaults authfail_message="no %d of 100%%", passwd_tries=2\n' + rule)
    status, _, err = plain("-S", "id", input=wrong)
    assert status == 1 and err.endswith(b"sudo: no 2 of 100%\n"), err
    # A star for each byte, which its keys take back.
    policy("Defaults pwfeedback\n" + rule)
    t = Terminal(SUDO, "id", "-u", uid=2001).expect(b"password for ua: ")
    t.send(b"zz\x7f").expect(b"**\x08 \x08").send(b"\x15").expect(b"\x08 \x08").send(GOOD + b"\n")
    seen = t.expect(b"*" * len(GOOD) + b"\x08 \x08" * len(GOOD) + b"\r\n0\r\n").end(0)
    assert GOOD not in seen and t.seen.count(b"password for") == 1
    # Without a terminal, the password can come from the input all the same.
    policy(rule)
    assert b"a terminal is required" in plain("id", input=GOOD + b"\n")[2]
    policy("Defaults visiblepw\n" + rule)
    assert plain("id", "-u", input=GOOD + b"\n")[:2] == (0, b"0\n")


def test_time_limits():
    stubborn = ("sh", "-c", "trap '' HUP TERM; while :; do sleep 0.1; done")
    rule = "ua ALL=(root) NOPASSWD: ALL, TIMEOUT=1s /usr/bin/sleep, TIMEOUT=0 /usr/bin/echo\n"
    policy("Defaults command_timeout=1\n" + rule)
    start = time.monotonic()
    # A second, then two more until SIGKILL.
    done = plain("-n", *stubborn)
    assert done[0] == -signal.SIGKILL and 2.5 < time.monotonic() - start < 9, (done, time.monotonic() - start)
    Terminal(SUDO, *stubborn, uid=2001).end(-signal.SIGKILL)
    policy(rule)
    assert plain("-n", "sleep", "20")[0] == -signal.SIGHUP
    Terminal(SUDO, "sleep", "20", uid=2001).end(-signal.SIGHUP)
    status, _, err = plain("-n", "-T", "5", "true")
    assert (status, err) == (1, b"sudo: sorry, you are not allowed set a command timeout\n"), err
    policy("Defaults user_command_timeouts\n" + rule)
    # The shorter limit counts.
    for given in ("1", "9m"):
        assert plain("-n", "-T", given, "sleep", "20")[0] == -signal.SIGHUP
    assert plain("-n", "-T", "1", *stubborn[:2], "exec sleep 20")[0] == -signal.SIGHUP
    assert plain("-n", "-T", "1", "echo", "done")[:2] == (0, b"done\n")
    assert plain("-n", "-T", "x", "true")[2] == b"sudo: x: invalid timeout value\n"
    # The caller cannot stop the sudo that keeps the time.
    child = subprocess.Popen([SUDO, "-n", "-T", "2", "sleep", "20"], user=2001, group=2001, extra_groups=(),
                             start_new_session=True, stdin=subprocess.DEVNULL, env={"PATH": "/bin"})
    below = Path(f"/proc/{child.pid}/task/{child.pid}/children")
    end = time.monotonic() + 20
    while not below.read_text():
        assert child.poll() is None and time.monotonic() < end
        time.sleep(0.02)
    kill = subprocess.run(["/bin/sh", "-c", f"kill -STOP {child.pid} || kill -KILL {child.pid}"], user=2001, group=2001,
                          extra_groups=(), capture_output=True)
    assert kill.returncode != 0 and child.wait(20) == -signal.SIGHUP, kill
    # Nor can the terminal, where the command shares it: by a key, by a read of another program in a background job, or
    # when the caller continues the command without its sudo.
    policy("Defaults !use_pty, user_command_timeouts\n" + rule)
    for ignored, after, key, seen in (("TSTP", "", b"\x1a", b"Hangup"), ("TTIN", " | (sleep 1; cat /dev/tty) &", b"", b""),
                                      ("HUP TERM", "", b"\x1a", b"Stopped")):
        put("/srv/loop", f"trap '' {ignored}\necho ready $$. > /dev/tty\nwhile :; do sleep 0.1; done\n")
        t = Terminal("/bin/bash", "--norc", "-i", uid=2001, env={"PS1": "> "})
        t.send(f"sudo -n -T 2 sh /srv/loop{after}\n".encode()).expect(b"ready ").expect(b".")
        pid = int(t.seen.split(b"ready ")[1].split(b".")[0])
        if key:
            t.send(key).expect(seen)
        if seen == b"Stopped":
            t.send(f"kill -CONT {pid}\n".encode())
        end = time.monotonic() + 10
        while runs(pid):
            assert time.monotonic() < end, (ignored, "goes on after its time", t.seen)
            time.sleep(0.05)
        t.child.kill()
        t.end(-signal.SIGKILL)


def test_working_directories():
    policy("ua ALL=(root) NOPASSWD: /usr/bin/env, CWD=/tmp /usr/bin/pwd, CWD=* /usr/bin/ls, CWD=~ub/x /usr/bin/id, CWD=/n/a /bin/cat\n")
    done = plain("-n", "pwd")
    assert done == (0, b"/tmp\n", b""), done
    os.makedirs("/srv/dir/inner", exist_ok=True)
    assert plain("-n", "-D", "/srv/dir", "ls")[1] == b"inner\n"
    for argv in (("-D", "/tmp", "env"), ("-D", "/srv", "pwd")):
        status, out, err = plain("-n", *argv)
        assert (status, out) == (1, b"") and b"not permitted to use the -D option with /bin/" + argv[2].encode() in err, err
    assert plain("-n", "-D", "tmp", "ls")[2] == b"sudo: invalid working directory: tmp\n"
    for command, path in (("id", b"/home/ub/x"), ("cat", b"/n/a")):
        status, _, err = plain("-n", command)
        assert status == 1 and err == b"sudo: unable to change directory to " + path + b": No such file or directory\n", err
    policy("Defaults runcwd=~\nua ALL=(ALL) NOPASSWD: ALL\n")
    assert plain("-n", "-u", "ub", "pwd")[1] == b"/home/ub\n"
    policy("Defaults runcwd=*\nua ALL=(ALL) NOPASSWD: ALL\n")
    assert plain("-n", "pwd")[1] == b"/\n" and plain("-n", "-i", "pwd")[1] == b"/root\n"
    assert plain("-n", "-i", "-D", "/tmp", "pwd")[1] == b"/tmp\n"


def jail(path, *names):
    """Another root directory, with these commands and what they load."""
    shutil.rmtree(path, ignore_errors=True)
    os.makedirs(path + "/usr/bin")
    os.symlink("usr/bin", path + "/bin")
    for name in names:
        libraries = re.findall(rb"(/\S+) \(", subprocess.run(["ldd", name], capture_output=True).stdout)
        for file in (name, *map(os.fsdecode, libraries)):
            Path(path + file).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(file, path + file)
    put(path + "/mark", path + "\n")


def test_root_directories():
    log = Path("/var/log/sudo-roots.log")
    log.unlink(missing_ok=True)
    put("/mark", "/\n")
    for path in ("/srv/one", "/srv/two"):
        jail(path, "/usr/bin/cat", "/usr/bin/pwd", "/usr/bin/bash")
    os.rename("/srv/one/usr/bin/pwd", "/srv/one/usr/bin/only")
    os.makedirs("/srv/two/sub")
    rule = f"Defaults logfile={log}, loglinelen=0\nua ALL=(root) CHROOT=/srv/one NOPASSWD: ALL\n"
    policy(rule)
    done = plain("cat", "/mark")
    assert done == (0, b"/srv/one\n", b""), done
    # The command starts at the top, and it is one that is there.
    assert plain("only") == (0, b"/\n", b"") and plain("pwd")[::2] == (1, b"sudo: pwd: command not found\n")
    assert plain("-l", "only")[1] == b"/bin/only\n" and b"(root) CHROOT=/srv/one NOPASSWD: ALL" in plain("-l")[1]
    status, out, err = plain("-R", "/srv/two", "cat", "/mark")
    assert (status, out) == (1, b"") and b"not permitted to use the -R option with /bin/cat" in err, err
    lines = [line.split(" : ", 2)[2] for line in log.read_text().splitlines()]
    assert lines[0] == "CHROOT=/srv/one ; PWD=/ ; USER=root ; COMMAND=/bin/cat /mark", lines
    assert lines[-1].startswith("user not allowed to change root directory to /srv/two ; CHROOT=/srv/one ; "), lines
    # An exclusion below a root directory holds for the command there, and only there.
    policy("ua ALL=(root) NOPASSWD: ALL, CHROOT=/srv/one !/usr/bin/only\n")
    assert plain("only")[0] == 1 and plain("cat", "/mark")[1] == b"/\n"
    # With `*` the caller chooses.
    policy("ua ALL=(root) CHROOT=* CWD=* NOPASSWD: ALL\n")
    for argv, out in ((("cat", "/mark"), b"/\n"), (("-R", "/srv/two", "cat", "/mark"), b"/srv/two\n"),
                      (("-R", "/srv/two", "-D", "/sub", "pwd"), b"/sub\n"),
                      (("-R", "/srv/two", "-s", "pwd"), b"/\n")):
        assert plain(*argv, env={"SHELL": "/bin/bash" if argv[0] == "cat" else "/usr/bin/bash"})[:2] == (0, out), argv
    for path, why in (("srv", b"invalid chroot directory: srv"), ("/mark", b"unable to change root to /mark: Not a directory")):
        assert plain("-R", path, "cat", "/mark") == (1, b"", b"sudo: " + why + b"\n")
    assert plain("-R", "/srv/one", "-l")[2] == b"sudo: you are not permitted to use the -R option with list\n"
    # A setting for all commands, for one, and one that a rule replaces.
    every = "ua ALL=(root) NOPASSWD: ALL\n"
    for text, out in (("Defaults runchroot=/srv/one\n" + every, b"/srv/one\n"),
                      ("Defaults!/bin/cat runchroot=/srv/two\n" + every, b"/srv/two\n"),
                      ("Defaults!/bin/pwd runchroot=/srv/two\n" + every, b"/\n"),
                      ("Defaults runchroot=/srv/two\n" + rule, b"/srv/one\n")):
        policy(text)
        assert plain("cat", "/mark") == (0, out, b""), text
    # Where the command is another file there, for which the setting is not, there is no answer, for -l either.
    shutil.copy("/usr/bin/pwd", "/srv/two/usr/bin/moved")
    put("/srv/first/moved", "#!/bin/sh\n", 0o755)
    policy("Defaults secure_path=/srv/first:/usr/bin\nDefaults!/srv/first/moved runchroot=/srv/two\n" + every)
    unclear = b"sudo: the policy gives no single root directory for this command\n"
    for argv in (("moved",), ("-l", "moved"), ("-ll", "moved")):
        assert plain(*argv) == (1, b"", unclear), argv
    # Nothing in it helps with a file to edit or with a command that starts no other.
    policy(rule.replace("NOPASSWD:", "NOPASSWD: NOEXEC:"))
    assert plain("bash", "-c", "echo $0; /usr/bin/cat /mark || echo $?")[:2] == (0, b"bash\n126\n")
    done = subprocess.run(["/usr/bin/sudoedit", "/mark"], user=2001, group=2001, extra_groups=(), capture_output=True,
                          env={"EDITOR": "/bin/true"}, stdin=subprocess.DEVNULL)
    assert done.returncode == 1 and b"another root directory cannot be edited" in done.stderr, done
    policy("Defaults log_output, iolog_dir=/var/log/sudo-roots, iolog_file=one\n" + rule)
    assert plain("cat", "/mark")[0] == 0
    assert '\n    "runchroot": "/srv/one",\n' in Path("/var/log/sudo-roots/one/log.json").read_text()


def test_netgroups():
    # Who is in one: the tests of bu-sudoers. Here, that sudo looks.
    services = Path("/etc/nsswitch.conf")
    before = services.read_text()
    # That of Debian has NIS alone.
    services.write_text(before.replace("netgroup:", "netgroup: files #"))
    put("/etc/netgroup", "admins (,ua,)\n")
    for users, status in (("+admins", 0), ("+others", 1), ("ALL, !+admins", 1), ("ALL, !+others", 1)):
        policy(f"{users} ALL=(root) NOPASSWD: ALL\n")
        got, _, err = plain("-n", "true")
        assert got == status and (b"no netgroup \"others\"" in err) == ("others" in users), (users, err)
    # The rule for the unknown one could have asked for a password.
    policy("ua ALL=(root) NOPASSWD: ALL\nua +prod=(root) ALL\n")
    status, _, err = plain("-n", "true")
    assert status == 1 and b"no netgroup \"prod\"" in err and b"a password is required" in err, err
    # A setting for the caller alone, and one triple for the user and the host.
    host = os.uname().nodename
    put("/etc/netgroup", f"admins (,ua,)\nhere ({host},ua,)\naway (far,ua,)\n")
    for text, status in (("Defaults:ua !use_netgroups\n+admins", 1), ("Defaults:ub !use_netgroups\n+admins", 0),
                         ("+away", 0), ("Defaults netgroup_tuple\n+away", 1), ("Defaults netgroup_tuple\n+here", 0)):
        policy(f"{text} ALL=(root) NOPASSWD: ALL\n")
        assert plain("-n", "true")[0] == status, text
    # 10000 of them do not take more than their own room.
    many = "".join(f"u{n} ALL=(root) NOPASSWD: ALL\nu{n} +n{n}=(root) ALL\n" for n in range(10000))
    policy(many + "ua ALL=(root) NOPASSWD: ALL\n")
    room = lambda: resource.setrlimit(resource.RLIMIT_DATA, (100 << 20,) * 2)
    status, _, err = plain("-n", "true", preexec_fn=room)
    assert status == 0 and err.count(b"no netgroup") == 10000, err[-500:]
    os.unlink("/etc/netgroup")
    services.write_text(before)


def test_digests():
    script = b"#!/bin/sh\necho \"$0 $*\"\n"
    put("/srv/tool", script, 0o755)
    digest = hashlib.sha256(script)
    text = base64.b64encode(digest.digest()).decode()
    for own in (digest.hexdigest(), text, "0" * 64 + ", sha256:" + digest.hexdigest()):
        policy(f"ua ALL=(root) NOPASSWD: sha256:{own} /srv/tool\n")
        status, out, err = plain("-n", "/srv/tool", "a")
        # What runs is the file that was checked, whatever has its name.
        assert status == 0 and out.startswith(b"/dev/fd/") and out.endswith(b" a\n"), (out, err)
    put("/srv/tool", script + b"echo more\n", 0o755)
    status, out, err = plain("-n", "/srv/tool")
    assert (status, out) == (1, b""), (out, err)
    put("/srv/tool", script, 0o755)
    policy(f"Defaults fdexec=never\nua ALL=(root) NOPASSWD: sha256:{digest.hexdigest()} /srv/tool\n")
    assert plain("-n", "/srv/tool", "a")[1] == b"/srv/tool a\n"
    # Another root directory need not have /dev/fd.
    jail("/srv/one", "/usr/bin/cat")
    own = hashlib.sha256(Path("/srv/one/usr/bin/cat").read_bytes()).hexdigest()
    policy(f"ua ALL=(root) CHROOT=/srv/one NOPASSWD: sha256:{own} /usr/bin/cat\n")
    assert plain("-n", "cat", "/mark") == (0, b"/srv/one\n", b"")
    # Nor does another file run that takes its place at the question for the password.
    for rule in ("TOOL", f"sha256:{digest.hexdigest()} /srv/tool"):
        put("/srv/tool", script, 0o755)
        policy(f"Cmnd_Alias TOOL = sha256:{digest.hexdigest()} /srv/tool\nua ALL=(root) {rule}\n")
        t = Terminal(SUDO, "/srv/tool", uid=2001).expect(b"password for ua: ")
        put("/srv/tool", script + b"echo more\n", 0o755)
        seen = t.send(GOOD + b"\n").end(1)
        assert b"/srv/tool: the file has changed" in seen and b"more" not in seen, seen


def test_askpass():
    os.umask(0o027)
    put("/tmp/ask", "#!/bin/sh\n[ -z \"$BAD\" ] || { echo no; exit; }\n"
        "{ id -u; id -ru; id -G; umask; echo \"$@\"; } >&2\necho 'correct horse 1'\necho more\n".replace("correct horse 1", GOOD.decode()), 0o755)
    policy("Defaults !lecture\nua ALL=(root) ALL\n")
    seen = b"2001\n2001\n2001\n0027\nfor ua\n"
    ask = {"SUDO_ASKPASS": "/tmp/ask"}
    # The groups are those of the calling process, not all that the account has.
    assert plain("-Ak", "-p", "for %p", "id", "-u", env=ask) == (0, b"0\n", seen)
    assert plain("-k", "id", env=ask)[0] == 1
    assert plain("-Bk", "-p", "for %p", "id", "-u", env={**ask, "DISPLAY": ":0"}) == (0, b"0\n", seen)
    status, _, err = plain("-Ak", "id", env={**ask, "BAD": "1"})
    assert status == 1 and err.endswith(b"sudo: 3 incorrect password attempts\n"), err
    assert plain("-Ak", "id")[2] == b"sudo: no askpass program specified, try setting SUDO_ASKPASS\n"
    status, _, err = plain("-Ak", "id", env={"SUDO_ASKPASS": "/absent"})
    assert status == 1 and err.startswith(b"sudo: unable to run /absent: No such file or directory\n"), err
    # The file for all callers counts only if it is root's.
    for mode, status in ((0o644, 0), (0o646, 1)):
        put("/etc/sudo.conf", "# Path askpass /none\nPath askpass /tmp/ask\n", mode)
        assert plain("-Ak", "id")[0] == status, mode
    os.unlink("/etc/sudo.conf")
    # One that does not end holds sudo no longer than passwd_timeout, or a signal. Nor does a program that it
    # started, which has the standard error that is waited for here.
    policy("Defaults !lecture, passwd_timeout=0.02\nua ALL=(root) ALL\n")
    for first, status, says in ((f"echo '{GOOD.decode()}'; exec ", 0, b""), ("exec >&-; exec ", 1, b"no password was provided"),
                                ("exec ", 1, b"timed out reading password"), ("", 1, b"timed out reading password")):
        put("/tmp/ask", f"#!/bin/sh\necho $$ > /tmp/ask.pid\n{first}sleep 30\n:\n", 0o755)
        put("/tmp/ask.pid", "", 0o666)
        start = time.monotonic()
        done = plain("-Ak", "id", "-u", env=ask)
        assert done[0] == status and says in done[2] and time.monotonic() - start < 9, (first, done)
        pid = int(Path("/tmp/ask.pid").read_text())
        while runs(pid):
            assert time.monotonic() - start < 9, first
    policy("Defaults !lecture, passwd_timeout=0\nua ALL=(root) ALL\n")
    put("/tmp/ask.pid", "", 0o666)
    child = subprocess.Popen([SUDO, "-Ak", "id"], user=2001, group=2001, extra_groups=(), start_new_session=True,
                             stdin=subprocess.DEVNULL, env={"PATH": "/bin", **ask})
    while not Path("/tmp/ask.pid").read_text():
        time.sleep(0.02)
    child.send_signal(signal.SIGTERM)
    assert child.wait(9) == -signal.SIGTERM
    os.umask(0o022)


def test_environment_files():
    put("/srv/env", "# more\nexport ONE=1\nTWO=\"a b\"\nHOME=/n\nBAD\n")
    put("/srv/env2", "THREE=3\nEDITOR=x\n")
    rule = "ua ALL=(root) NOPASSWD: ALL\n"
    policy("Defaults env_file=/srv/env, restricted_env_file=/srv/env2, !set_logname, env_keep+=THREE\n" + rule)
    seen = plain("-n", "env")[1].splitlines()
    assert {b"ONE=1", b"TWO=a b", b"THREE=3", b"HOME=/root", b"USER=ua", b"LOGNAME=ua"} <= set(seen), seen
    assert b"EDITOR=x" not in seen and not any(line.startswith(b"BAD") for line in seen), seen
    # A TERM is there before the files are read.
    put("/srv/env2", "TERM=mine\nLANG=de\n")
    seen = plain("-n", "env")[1]
    assert b"TERM=unknown\n" in seen and b"LANG=de\n" in seen, seen
    # Someone else's file has no say in what root's commands get.
    os.chown("/srv/env", 2001, 2001)
    status, out, err = plain("-n", "env")
    assert status == 0 and b"ONE=1" not in out and b"/srv/env" in err, err


def test_more_settings():
    rule = "ua ALL=(ALL) NOPASSWD: /usr/bin/id, /usr/bin/ls\n"
    policy('Defaults cmddenial_message="Ask %u."\n' + rule)
    status, _, err = plain("-S", "env", input=GOOD + b"\n")
    assert status == 1 and b" is not allowed to execute '/bin/env' as root on " in err and err.endswith(b".\nAsk %u.\n"), err
    policy("Defaults runas_check_shell\n" + rule)
    assert plain("-n", "-u", "svc", "id")[2] == b"sudo: invalid shell for user svc: /sbin/nologin\n"
    assert plain("-n", "-u", "ub", "id", "-u")[1] == b"2002\n"
    # Who may not run it learns nothing about the file.
    policy("Defaults !path_info\n" + rule)
    assert b"is not allowed to execute 'absent' as root on " in plain("-S", "absent", input=GOOD + b"\n")[2]
    put("/odd-tool", "#!/bin/sh\necho odd\n", 0o755)
    allowed = "ua ALL=(root) NOPASSWD: ALL\n"
    try:
        for setting, status, text in (("", 0, b""), ("Defaults ignore_dot\n", 1, b"sudo: ignoring \"odd-tool\" found in '.'\n")):
            policy(setting + allowed)
            done = plain("-n", "odd-tool", env={"PATH": ".:/bin"})
            assert done[0] == status and done[2].startswith(text), done
    finally:
        os.unlink("/odd-tool")
    # What the caller wrote in LC_ALL does not lift what a rule forbids.
    policy("ua ALL=(root) NOPASSWD: ALL, !/usr/bin/echo /srv/?\n")
    for locale in ("C", "C.UTF-8"):
        done = plain("-n", "echo", "/srv/\u00e9", env={"LC_ALL": locale})
        assert done[:2] == (1, b""), (locale, done)
        assert plain("-n", "echo", "/srv/ab", env={"LC_ALL": locale})[0] == 0
    policy("Defaults rlimit_nofile=99, rlimit_core=default\n" + allowed)
    assert plain("-n", "sh", "-c", "ulimit -n")[1] == b"99\n"
    policy(allowed)
    assert plain("-n", "sh", "-c", "ulimit -c")[1] == b"0\n"
    # A bare sudo is a shell only for root, and only if the policy says so.
    policy("Defaults shell_noargs\n" + ROOT_RULE)
    assert plain(uid=0, groups=(), input=b"echo in $SUDO_USER\n")[:2] == (0, b"in root\n")
    assert plain()[0] == 1
    policy(ROOT_RULE)
    assert plain(uid=0, groups=(), input=b"echo in\n")[:2] == (1, b"")
    # The setting can be for a target, a shell, or a network. The one of the loopback has no part in it.
    for scope, argv, status in ((">ub", ("-u", "ub"), 0), (">ub", (), 1), (">root", ("-u", "ub"), 1), ("!/bin/sh", (), 0),
                                ("!/bin/id", (), 1), ("@127.0.0.0/8", (), 1)):
        policy(f"Defaults{scope} shell_noargs\nua ALL=(ALL) NOPASSWD: ALL\n")
        done = plain("-n", *argv, input=b"id -un\n", env={"SHELL": "/bin/sh"})
        assert done[:2] == (status, b"" if status else b"ub\n" if argv else b"root\n"), (scope, argv, done)
    assert plain("-u", "nobody-here")[2] == b"sudo: unknown user nobody-here\n"
    # The full name of the host comes from /etc/hosts.
    hosts, services = (Path(path).read_text() for path in ("/etc/hosts", "/etc/nsswitch.conf"))
    try:
        Path("/etc/hosts").write_text(f"192.0.2.7 box.example {socket.gethostname()}\n")
        policy("ua box.example=(root) NOPASSWD: ALL\n")
        assert plain("-n", "id")[0] == 0
        policy("Defaults !fqdn\nua box.example=(root) NOPASSWD: ALL\n")
        assert plain("-n", "id")[0] == 1
        # Without it, a rule that leaves out this host by that name allows nothing.
        name = socket.gethostname() + ".example"
        Path("/etc/hosts").write_text(f"192.0.2.7 {socket.gethostname()}\n")
        policy(f"ua ALL, !{name}=(root) NOPASSWD: ALL\n")
        status, out, err = plain("-n", "id")
        assert (status, out) == (1, b"") and err.startswith(b"sudo: /etc/hosts has no full name for ") and name.encode() in err, err
        # Two rules that both allow it do so together, and what each asks for counts.
        policy(f"ua ALL=(root) NOPASSWD: ALL\nua {name}=(root) NOPASSWD: !ALL, NOEXEC: ALL\n")
        assert plain("-n", "bash", "-c", "/bin/true || echo $?")[:2] == (0, b"126\n")
        policy(f"ua ALL=(root) NOPASSWD: ALL\nua {name}=(root) !/usr/bin/id\n")
        assert plain("-n", "id")[0] == 1 and plain("-n", "true")[0] == 0
        policy(f"ua ALL, !x{name}=(root) NOPASSWD: ALL\n")
        assert plain("-n", "id")[::2] == (0, b"")
        # A machine that cannot look up its own name is told so, and goes on.
        Path("/etc/hosts").write_text("127.0.0.1 localhost\n")
        lost = f"sudo: unable to resolve host {socket.gethostname()}: Name or service not known\n".encode()
        for source, err in (("files", lost), ("files myhostname", b"")):
            put("/etc/nsswitch.conf", f"hosts: {source}\n")
            assert plain("-n", "true") == (0, b"", err), source
            for option in ("-k", "-K", "-V"):
                status, _, said = plain(option)
                assert (status, said) == (0, err), (source, option)
        policy("Defaults !fqdn\nua ALL=(root) NOPASSWD: ALL\n")
        put("/etc/nsswitch.conf", "hosts: files\n")
        assert plain("-n", "true") == plain("-k") == (0, b"", b"")
    finally:
        Path("/etc/hosts").write_text(hosts)
        Path("/etc/nsswitch.conf").write_text(services)


def test_the_path_as_typed():
    # /bin is a link to /usr/bin. Each answer is Debian's, but for the last rule, which allows a command there.
    assert os.path.realpath("/bin") == "/usr/bin"
    free = "ua ALL=(root) NOPASSWD: ALL"
    for rule, allowed in ((free + ", !^/bin/(ba)?sh$", False), (free + ", !^/usr/bin/sh$", False), (free + ", !/b*/sh", False),
                          (free + ", !/*/sh", False), (free + ", !/b*/", False), (free + ", PASSWD: ^/bin/sh$", False),
                          ("Defaults !authenticate\nDefaults!^/bin/sh$ authenticate\nua ALL=(root) ALL", False),
                          (free + ", !^/bin/bash$", True), (free + ", !^/bin/sh$, ^/bin/.*$", True),
                          ("ua ALL=(root) NOPASSWD: ^/bin/sh$", False)):
        policy(rule + "\n")
        for word in ("/bin/sh", "sh"):
            done = plain("-n", word, "-c", "echo ran")
            assert done[:2] == ((0, b"ran\n") if allowed else (1, b"")), (rule, word, done)
    policy(free + ", !^/bin/(ba)?sh$\n")
    assert plain("-n", "/usr/bin/sh", "-c", "echo ran")[:2] == (0, b"ran\n")
    assert plain("-n", "-s", "echo", "ran", env={"SHELL": "/bin/sh"})[:2] == (1, b"")


def test_an_expression_without_an_answer():
    policy(ROOT_RULE + "ua ALL=(root) NOPASSWD: ALL, !/usr/bin/echo ^(a|aa)*(b*)\\2$\n")
    assert plain("-n", "echo", "aac")[:2] == (0, b"aac\n") and plain("-n", "echo", "aabb")[0] == 1
    for argv in (("-n",), ("-l",)):
        status, out, err = plain(*argv, "echo", "a" * 4000 + "c")
        assert (status, out) == (1, b"") and err.startswith(b"/etc/sudoers:2:") and b"no answer" in err, err
    assert "refused:policy" in last()


def test_what_is_logged():
    rule = "ua ALL=(root) NOPASSWD: /usr/bin/id\n"
    file = Path("/var/log/own.log")
    for setting, count in (("!log_allowed", 1), ("!log_denied", 1), ("log_allowed", 2), ("mail_badpass", 3)):
        file.unlink(missing_ok=True)
        policy(f"Defaults logfile={file}, {setting}\n" + rule)
        plain("-n", "id")
        plain("env")
        # As in the original, a question that -n forbids is no refusal of a command without mail_badpass.
        plain("-n", "env")
        assert file.read_text().count("COMMAND=") == count, (setting, file.read_text())
    assert "ua : command not allowed ; PWD=/" in file.read_text(), file.read_text()
    # The command as the caller named it, though the auth log has the file, and a login at home.
    file.unlink()
    policy(f"Defaults logfile={file}, loglinelen=0\nua ALL=(ub) NOPASSWD: ALL\n")
    os.symlink("/usr/bin/id", "/usr/local/bin/me")
    put("/etc/passwd", Path("/etc/passwd").read_text().replace("/home/ub:/bin/sh", "/home/ub:/bin/bash"))
    assert plain("-u", "ub", "/usr/local/bin/me", "-u")[1] == b"2002\n"
    os.unlink("/usr/local/bin/me")
    assert plain("-i", "-u", "ub", "shopt", "-q", "login_shell")[0] == 0
    first, second = file.read_text().splitlines()
    assert first.endswith("PWD=/ ; USER=ub ; COMMAND=/usr/local/bin/me -u"), first
    assert second.endswith("PWD=/home/ub ; USER=ub ; COMMAND=/bin/bash --login -c 'shopt -q login_shell'"), second
    # A rule for the same file by another name of its directory gives the record that name.
    policy(f"Defaults logfile={file}, loglinelen=0, secure_path=/usr/bin\n"
           "Cmnd_Alias LIST = /bin/l[s]\nua ALL=(root) NOPASSWD: /bin/id, CWD=/usr LIST, !/bin/env\n")
    file.unlink()
    for argv in (("id", "-u"), ("ls", "-d", "."), ("/usr/bin/env",)):
        plain("-n", *argv)
    assert [line.split(" : ", 2)[2] for line in file.read_text().splitlines()] == [
        "PWD=/ ; USER=root ; COMMAND=/bin/id -u", "PWD=/usr ; USER=root ; COMMAND=/bin/ls -d .",
        "command not allowed ; PWD=/ ; USER=root ; COMMAND=/bin/env"], file.read_text()
    assert "cmd=/usr/bin/ls -d ." in log(), log()
    # A relative path is not one from the directory where the command runs.
    policy(f"Defaults logfile={file}, loglinelen=0\nua ALL=(root) CWD=/usr NOPASSWD: ALL\n")
    assert plain("-n", "./usr/bin/id", "-u")[1] == b"0\n"
    assert file.read_text().splitlines()[-1].endswith("PWD=/usr ; USER=root ; COMMAND=/usr/bin/id -u"), file.read_text()
    policy(f"Defaults logfile={file}, loglinelen=0\nua ALL=(ub) NOPASSWD: ALL\n")
    # As in Debian, that is the home even if sudo has just said that it could not go there.
    put("/etc/passwd", Path("/etc/passwd").read_text().replace("/home/ub:", "/home/absent:"))
    lost = b"sudo: unable to change directory to /home/absent: No such file or directory\n"
    assert plain("-i", "-u", "ub", "pwd") == (0, b"/\n", lost)
    assert " : PWD=/home/absent ; USER=ub ; " in file.read_text().splitlines()[-1], file.read_text()
    policy("Defaults logfile=/absent/log\n" + rule)
    assert plain("-n", "id", "-u")[:2] == (0, b"0\n")
    policy("Defaults logfile=/absent/log, !ignore_logfile_errors\n" + rule)
    status, out, err = plain("-n", "id", "-u")
    assert (status, out) == (1, b"") and b"/absent/log" in err, err


def test_unsafe_policies_refuse_everyone():
    rule = ROOT_RULE + "ALL ALL=(ALL:ALL) NOPASSWD: ALL\n@includedir /etc/sudoers.d\n"

    def refused(text):
        for uid in (0, 2001):
            status, out, err = plain("-n", "id", uid=uid, groups=())
            assert (status, out) == (1, b"") and text in err, (uid, err)
            assert err.endswith(b"sudo: no valid sudoers sources found, quitting\n"), err

    policy(rule, 0o442)
    refused(b"is world writable")
    policy(rule, 0o460)
    assert plain("-n", "id")[0] == 0
    os.chown("/etc/sudoers", 0, 2001)
    refused(b"/etc/sudoers is ")
    policy(rule)
    os.chown("/etc/sudoers", 0, 2001)
    assert plain("-n", "id")[0] == 0
    os.chown("/etc/sudoers", 2001, 0)
    refused(b"is owned by uid 2001, should be 0")
    policy("")
    Path("/etc/sudoers").unlink()
    refused(b"unable to open /etc/sudoers: ")
    policy(rule)
    put("/etc/sudoers.d/10-more", "ua ALL=(root) !ALL\n", 0o440)
    put("/etc/sudoers.d/ignored.bak", "Nonsense\n", 0o440)
    assert plain("-n", "id", "-u", uid=2002, groups=())[0] == 0
    assert plain("-n", "id", "-u")[0] == 1
    # One file that others can write is left out, with its rules, and so is a directory.
    put("/etc/sudoers.d/20-more", "ua ALL=(root) NOPASSWD: /bin/id\n", 0o440)
    for mode, text, status in ((0o442, b"/etc/sudoers.d/20-more is world writable\n", 1), (0o440, b"", 0)):
        os.chmod("/etc/sudoers.d/20-more", mode)
        assert plain("-n", "id", "-u", uid=2002, groups=())[0] == 0
        got, _, err = plain("-n", "id", "-u")
        assert got == status and text in err, err
    os.chmod("/etc/sudoers.d", 0o777)
    got, out, err = plain("-n", "id", "-u")
    assert (got, out, err) == (0, b"0\n", b"sudo: /etc/sudoers.d is world writable\n"), err
    # The name in the message has its own bytes.
    odd = b"/etc/d\xff"
    os.mkdir(odd)
    os.chmod(odd, 0o777)
    try:
        policy(ROOT_RULE.encode() + b"@includedir " + odd + b"\n")
        assert odd + b" is world writable" in plain("-n", "id")[2]
    finally:
        os.rmdir(odd)


def test_identities():
    policy("ua ALL=(ub:extra) NOPASSWD: ALL, (:tty) NOPASSWD: ALL\n")
    show = ("sh", "-c", "id -u; id -g; id -G")
    assert plain("-n", "-u", "ub", *show)[1] == b"2002\n2002\n2002 10\n"
    assert plain("-n", "-u", "#2002", "-g", "extra", *show)[1].split()[:2] == [b"2002", b"2100"]
    out = plain("-n", "-g", "tty", *show)[1].split()
    assert out[:2] == [b"2001", b"5"] and b"0" not in out, out
    assert sorted(plain("-n", "-P", "-u", "ub", *show)[1].split()[2:]) == [b"2001", b"2002"]
    for argv in (("-u", "root"), ("-g", "root"), ("-u", "ub", "-g", "tty"), ()):
        assert plain("-n", *argv, "id")[:2] == (1, b""), argv
    assert plain("-u", "nobody-here", "id")[2] == b"sudo: unknown user nobody-here\n"
    assert plain("-g", "nogroup-here", "id")[2] == b"sudo: unknown group nogroup-here\n"


def test_first_use_of_an_administrator():
    policy("ALL ALL=(root) NOPASSWD: ALL\n")
    groups = Path("/etc/group").read_text()
    for name, made in (("sudo", True), ("other", False)):
        put("/etc/group", groups + f"{name}:x:27:ua\n")
        flag = Path("/home/ua/.sudo_as_admin_successful")
        assert plain("-n", "true")[0] == 0 and flag.exists() == made, name
        if made:
            assert flag.stat().st_uid == 2001 and flag.read_bytes() == b""
            flag.unlink()
    put("/etc/group", groups)


def test_environment_shells_and_limits():
    policy('Defaults secure_path="/usr/bin:/bin"\nua ALL=(ub) NOPASSWD: ALL, NOSETENV: /usr/bin/env\n')
    caller = {"PATH": "/home/ua:/bin", "LD_PRELOAD": "/x.so", "X": "leak", "TERM": "xterm", "HOME": "/home/ua",
              "XAUTHORITY": "/home/ua/.X"}
    got = dict(line.split("=", 1) for line in plain("-u", "ub", "env", env=caller)[1].decode().splitlines())
    assert got == {"PATH": "/usr/bin:/bin", "TERM": "xterm", "XAUTHORITY": "/home/ua/.X", "HOME": "/home/ub", "USER": "ub", "LOGNAME": "ub",
                   "MAIL": "/var/mail/ub", "SHELL": "/bin/sh", "SUDO_USER": "ua", "SUDO_UID": "2001", "SUDO_GID": "2001",
                   "SUDO_HOME": "/home/ua", "SUDO_COMMAND": "/usr/bin/env"}, got
    assert b"not allowed to preserve the environment" in plain("-E", "-u", "ub", "env", env=caller)[2]
    assert b"variables: X" in plain("-u", "ub", "X=1", "env", env=caller)[2]
    assert plain("-E", "-u", "ub", "sh", "-c", "echo $X $HOME", env=caller)[1] == b"leak /home/ua\n"
    # -i is a login shell at home, which expands the $ words, and -s is the caller's shell in place.
    script = "echo $0 $HOME; pwd; umask"
    # As in Debian, UMASK of login.defs is the umask, and a group of the user's own gets the owner's bits.
    assert plain("-i", "-u", "ub", "sh", "-c", script)[1] == b"-sh /home/ub\n/home/ub\n0007\n"
    assert plain("-i", "-u", "ub", input=b"echo $0\n")[1] == b"-sh\n"
    assert plain("-s", "-u", "ub", input=b"pwd; id -u\n", env={"SHELL": "/bin/sh"})[1] == b"/\n2002\n"
    words = ["a b", "$(id)", ";id", "", "l\nm", "'\"\\"]
    want = "".join(f"<{word}>" for word in words).encode()
    for shell in ("-i", "-s"):
        assert plain(shell, "-u", "ub", "printf", "<%s>", *words)[1] == want
    status, out, err = plain("-u", "ub", "sh", "-c", "umask; ls /proc/self/fd | wc -l", pass_fds=(0, 1, 2), umask=0o077)
    assert out.split()[0] == b"0007" and int(out.split()[1]) == 4, out
    # Any umask setting keeps UMASK of login.defs away, also one that leaves the caller's as it is.
    for own, mask in (("!umask", b"0077\n"), ("umask=0777", b"0077\n"), ("umask=0022", b"0077\n"),
                      ("umask=0022, umask_override", b"0022\n")):
        policy(f"Defaults {own}\nua ALL=(ub) NOPASSWD: ALL\n")
        assert plain("-u", "ub", "sh", "-c", "umask", umask=0o077)[1] == mask, own
    policy("ua ALL=(ub) NOPASSWD: ALL\n")
    out = Terminal(SUDO, "-u", "ub", "sh", "-c", "ulimit -f", uid=2001, limit=512 * 8).end(0)
    assert out.split()[-1] in (b"8", b"4"), out
    assert plain("-u", "ub", "sh", "-c", "exit 7")[0] == 7


def test_listing():
    policy('Defaults env_reset\n%wheel ALL=(root) ALL\n'
           'ub ALL=(root) NOPASSWD: /bin/true, PASSWD: /usr/bin/id "", (ua : tty) SETENV: /bin/ls /srv\n')
    status, out, err = plain("-l", uid=2002, groups=(2002, 10))
    assert status == 0, err
    out = out.decode()
    assert "(root) ALL\n" in out and 'NOPASSWD: /bin/true, PASSWD: /usr/bin/id ""\n' in out, out
    assert "(ua : tty) " in out and "SETENV: PASSWD: /bin/ls /srv\n" in out, out
    assert plain("-l", "true", uid=2002, groups=(2002, 10))[:2] == (0, b"/bin/true\n")
    assert plain("-l", "-U", "ub", "id", "-u", uid=0, groups=())[:2] == (0, b"/bin/id -u\n")
    assert b"not allowed to run sudo" in plain("-l", "-U", "ua", uid=0, groups=())[1]
    status, out, err = plain("-l", "-U", "root", "-n", uid=2002, groups=(2002, 10))
    assert status == 0 or b"not allowed to list" in err, err
    policy("ua ALL=(root) NOPASSWD: /bin/true\nub ALL=(root) ALL\n")
    status, out, err = plain("-l", "-U", "ub")
    assert (status, out) == (1, b"") and b"ua is not allowed to execute 'list' as ub on " in err, err


def test_aliases_and_settings_for_some():
    policy("User_Alias OPS = %wheel, ua\nRunas_Alias SVC = ub\nCmnd_Alias READ = /bin/id, /bin/cat, !/bin/cat /etc/shadow\n"
           "Host_Alias ELSEWHERE = nowhere, 10*x\nDefaults:ub umask=077, badpass_message=\"No.\", passprompt=\"key: \"\n"
           "Defaults!/bin/true !authenticate\nDefaults>SVC requiretty\nDefaults:ua env_keep+=X, always_set_home\n"
           "OPS ALL=(root, SVC) READ, /bin/sh, /bin/true : ELSEWHERE=NOPASSWD: ALL\n")
    # The last list belongs to another host.
    assert plain("-n", "id")[:2] == (1, b"") and plain("-n", "ls")[0] == 1
    assert plain("-n", "true")[0] == 0 and plain("-n", "true", uid=2002, groups=(2002, 10))[0] == 0
    assert b"you must have a tty" in plain("-n", "-u", "ub", "true")[2]
    t = Terminal(SUDO, "sh", "-c", "umask", uid=2002).password(b"wrong", b"key: ").expect(b"No.")
    assert b"0077" in t.password(GOOD, b"key: ").end(0)
    Terminal(SUDO, "cat", "/etc/shadow", uid=2001).password(GOOD, b"for ua: ").end(1)
    seen = Terminal("/bin/sh", "-c", f"X=kept HOME=/x {SUDO} sh -c 'echo $X $HOME'", uid=2001)
    assert b"kept /root" in seen.password(GOOD, b"for ua: ").end(0)
    policy("ua ALL=NOPASSWD: ALL, !SHELLS\n")
    status, out, err = plain("-n", "id")
    assert (status, out) == (1, b"") and b'Cmnd_Alias "SHELLS" referenced but not defined' in err, err
    # -g alone keeps the caller's own user, which the list has to name.
    policy("ua ALL=(ub : tty) NOPASSWD: ALL\n")
    assert plain("-n", "-g", "tty", "id")[:2] == (1, b"")


def test_whose_password_and_for_what():
    rule = "ua ALL=(ALL) ALL\n"
    # The password of the target is remembered for that target only.
    policy("Defaults targetpw\n" + rule)
    t = Terminal("/bin/sh", "-c", "sudo -u ub id -u; sudo -n -u ub id -u; sudo -n id -u || echo asks", uid=2001)
    assert b"2002\r\n2002\r\n" in t.password(GOOD, b"for ub: ").expect(b"asks").end(0)
    policy("Defaults rootpw, runas_default=ub\nua ALL=ALL\n")
    Terminal(SUDO, "id", "-u", uid=2001).expect(b"for root: ").send(b"\x03").end(-signal.SIGINT)
    policy("Defaults runas_default=ub, exempt_group=wheel\nua ALL=ALL\n")
    assert plain("-n", "id", "-u", groups=(2001,))[0] == 1
    assert b"2002" in Terminal(SUDO, "id", "-u", uid=2001).password(GOOD, b"for ua: ").end(0)
    policy("Defaults exempt_group=wheel\nub ALL=ALL\n")
    assert plain("-n", "id", "-u", uid=2002, groups=(2002, 10))[1] == b"0\n"
    # A record for every session goes with -k too.
    policy("Defaults timestamp_type=global\n" + rule)
    Terminal(SUDO, "true", uid=2001).password(GOOD, b"for ua: ").end(0)
    assert plain("-n", "true")[0] == 0 and plain("-k")[0] == 0 and plain("-n", "true")[0] == 1
    policy("Defaults timestamp_type=ppid\n" + rule)
    t = Terminal("/bin/sh", "-c", "sudo true; sudo -n echo same; sh -c 'sudo -n true; echo other $?'", uid=2001)
    t.password(GOOD, b"for ua: ").expect(b"same").expect(b"other 1").end(0)
    policy("Defaults passwd_timeout=0.02\n" + rule)
    Terminal(SUDO, "true", uid=2001).expect(b"timed out reading password").end(1)


def test_settings_for_one_command():
    """They count from the start: for the password, the record, and the target."""
    both = "ua ALL=(ALL) /bin/id, /bin/true\n"
    for setting, name in (("rootpw", b"root"), ("targetpw", b"ub"), ("runaspw, runas_default=ub", b"ub")):
        policy(f"Defaults!/bin/id {setting}\n" + both)
        for word, asked in (("id", name), ("true", b"ua")):
            Terminal(SUDO, "-u", "ub", word, uid=2001).expect(b"for " + asked + b": ").send(b"\x03")\
                .end(-signal.SIGINT)
    policy("Defaults!/bin/id timestamp_type=global\n" + both)
    Terminal(SUDO, "true", uid=2001).password(GOOD, b"for ua: ").end(0)
    assert plain("-n", "id")[0] == 1
    Terminal(SUDO, "id", uid=2001).password(GOOD, b"for ua: ").end(0)
    assert plain("-n", "id")[0] == 0 and plain("-n", "true")[0] == 1
    free = "ALL ALL=(ALL) NOPASSWD: /bin/id, /bin/true\n"
    tty = b"you must have a tty"
    policy("Defaults!/bin/id requiretty\n" + free)
    assert tty in plain("id")[2] and plain("true")[0] == 0 and plain("-l", "id")[0] == 0
    policy("Defaults requiretty\nDefaults!/bin/id !requiretty\n" + free)
    assert plain("id")[0] == 0 and tty in plain("true")[2] and tty in plain("-l", "id")[2]
    policy("Defaults!/bin/id !root_sudo\n" + free)
    assert plain("id", uid=0, groups=())[0] == 1 and plain("true", uid=0, groups=())[0] == 0
    policy("Defaults!/bin/id runas_default=ub\nua ALL=NOPASSWD: /bin/id, /bin/sh\n")
    assert plain("-n", "id", "-u")[1] == b"2002\n" and plain("-n", "sh", "-c", "id -u")[1] == b"0\n"
    assert plain("-n", "-u", "root", "id")[0] == 1


def test_validate_remembers_only_a_password():
    rule = "ua ALL=(ALL) ALL\n"
    free = "ua ALL=(ALL) NOPASSWD: /bin/true\n"
    script = "sudo -v; sudo -n id -u || echo asks"
    for text, uid in (("Defaults verifypw=any\n" + free + rule, 2001), ("Defaults verifypw=never\n" + rule, 2001),
                      ("Defaults exempt_group=wheel\nub ALL=(ALL) ALL\n", 2002)):
        policy(text)
        assert plain("-v", uid=uid, groups=(uid, 10))[0] == 0, text
        records = Path(f"/run/sudo/sessions/{uid}")
        assert not records.exists() or not list(records.iterdir()), text
    policy("Defaults verifypw=any\n" + free + rule)
    assert b"asks" in Terminal("/bin/sh", "-c", script, uid=2001).end(0)
    policy(rule)
    assert b"asks" not in Terminal("/bin/sh", "-c", script, uid=2001).password(GOOD, b"for ua: ").end(0)
    # Who may run nothing hears that at once.
    policy("ub ALL=(ALL) ALL\n")
    status, _, err = plain("-v")
    assert status == 1 and b"password" not in err and b"ua may not run sudo on " in err, err


def test_default_targets():
    """A rule without a list is for the account of runas_default, not for root."""
    rules = "ua ALL=NOPASSWD: /bin/id\n"
    for name in ('"#2002"', "\\#2002"):
        policy(f"Defaults runas_default={name}\n" + rules)
        assert plain("-n", "id", "-u")[:2] == (0, b"2002\n"), name
        assert plain("-n", "-u", "root", "id")[0] == 1
    policy("Defaults runas_default=webadmin\n" + rules)
    for argv in (("id",), ("-u", "root", "id"), ("-u", "ub", "id"), ("-l", "id")):
        assert plain("-n", *argv)[:2] == (1, b""), argv
    policy("Defaults runas_default=webadmin\nua ALL=(ALL) NOPASSWD: /bin/id\n")
    assert plain("-n", "id", "-u")[:2] == (0, b"0\n")
    policy('Defaults runas_default="#4711"\nua ALL=(ALL) NOPASSWD: /bin/id\n')
    assert plain("-n", "id") == (1, b"", b"sudo: unknown user #4711\n")
    assert plain("-n", "-u", "ub", "id", "-u")[1] == b"2002\n"
    # With -U the settings are the caller's own, as in the original.
    policy("Defaults:ua runas_default=ub\nua ALL=(ub) NOPASSWD: /bin/id\n" + ROOT_RULE)
    assert plain("-l", "-U", "ua", "id", uid=0, groups=())[:2] == (1, b"")
    policy("Defaults:ua runas_default=ub\nua ALL=NOPASSWD: /bin/id\n" + ROOT_RULE)
    assert plain("-l", "-U", "ua", uid=0, groups=())[1].endswith(b"\n    (root) NOPASSWD: /bin/id\n")
    assert plain("-l")[1].endswith(b"\n    (ub) NOPASSWD: /bin/id\n")
    policy("Defaults:ua runas_default=ub\nua ALL=(ub) NOPASSWD: /bin/id\n" + ROOT_RULE)
    assert plain("-l", "-U", "ua", "-u", "ub", "id", uid=0, groups=())[:2] == (0, b"/bin/id\n")


def test_limits_of_sessions():
    """limits.conf(5) counts for more than the caller, and the policy for more than both, as in Debian's."""
    put("/etc/security/limits.conf", "ub - nofile 77\nub - core 8\nub soft memlock 9\nua - nofile 66\n")
    show = "echo $(ulimit -n) $(ulimit -c) $(ulimit -l)"

    def callers():
        resource.setrlimit(resource.RLIMIT_NOFILE, (333, 444))
        resource.setrlimit(resource.RLIMIT_MEMLOCK, (5 << 10, 60 << 10))

    for settings, expected in (("!insults", b"77 0 9"), ("rlimit_core=default", b"77 16 9"), ("!rlimit_core", b"77 16 9"),
                               ("rlimit_nofile=user, rlimit_memlock=user", b"333 0 5"), ("rlimit_nofile=99, rlimit_memlock=2048", b"99 0 2")):
        policy(f"Defaults {settings}\nua ALL=(ub) NOPASSWD: ALL\n")
        done = plain("-u", "ub", "sh", "-c", show, preexec_fn=callers)
        assert done == (0, expected + b"\n", b""), (settings, done)
    # Without the right to raise a limit, the command runs with the lower one.
    unable = ["setpriv", "--bounding-set", "-sys_resource", "--reuid", "2001", "--regid", "2001", "--clear-groups"]
    refused = b"sudo: setrlimit(rlimit_nofile): Operation not permitted\n"
    for own, setting, expected, err in ((77, "user", b"77 77", refused), (999, "2000", b"444 444", b""),
                                        (999, '"300,infinity"', b"300 444", b"")):
        put("/etc/security/limits.conf", f"ub - nofile {own}\n")
        policy(f"Defaults rlimit_nofile={setting}\nua ALL=(ub) NOPASSWD: ALL\n")
        done = subprocess.run([*unable, SUDO, "-u", "ub", "sh", "-c", "echo $(ulimit -Sn) $(ulimit -Hn)"], preexec_fn=callers,
                              stdin=subprocess.DEVNULL, capture_output=True)
        assert (done.returncode, done.stdout, done.stderr) == (0, expected + b"\n", err), (setting, done)
    put("/etc/security/limits.conf", "ub - nofile 77\n")
    # The caller edits a file of ub's in a session of ub's.
    put("/srv/editor", "#!/bin/sh\nulimit -n > /srv/shown\n", 0o755)
    put("/srv/shown", "", 0o666)
    policy("ua ALL=(ub) NOPASSWD: ALL\n")
    assert plain("-u", "ub", "-e", "/home/ub/text", env={"EDITOR": "/srv/editor"})[0] == 0
    assert Path("/srv/shown").read_text() == "77\n"
    put("/etc/security/limits.conf", "ub - maxlogins 0\n")
    refused = (1, b"", b"There were too many logins for 'ub'.\nsudo: pam_open_session: Permission denied\n"
               b"sudo: policy plugin failed session initialization\n")
    assert plain("-u", "ub", "id") == refused and plain("-u", "root", "id")[0] == 1
    # As in the original, a command in the background is on its way before that.
    assert plain("-b", "-u", "ub", "id") == (0, *refused[1:])


def test_log_file():
    path = Path("/var/log/sudo-test.log")
    path.unlink(missing_ok=True)
    policy(f"Defaults logfile={path}, loglinelen=0\nua ALL=NOPASSWD:SETENV: ALL, PASSWD: /bin/id\n")
    assert plain("A=x y", "echo", "a b\nCOMMAND=c")[0] == 0 and plain("-n", "id")[0] == 1
    first, second = path.read_text().splitlines()
    assert first.split(" : ", 1)[1].startswith("ua : PWD=/ ; USER=root ; ENV='A=x y' ; COMMAND="), first
    assert first.endswith("/echo 'a b#012COMMAND=c'") and "ua : a password is required ; PWD=/" in second, second
    stat = path.stat()
    assert (stat.st_uid, stat.st_gid, stat.st_mode & 0o7777) == (0, 0, 0o600)
    # Nor does the reason of a refusal start another record.
    policy(f"Defaults logfile={path}, loglinelen=0\nua ALL=NOPASSWD: /bin/id\n")
    path.unlink()
    forged = "\nDec 24 12:00:00 : ub : COMMAND=x"
    assert plain("-D", "/x" + forged, "id")[0] == 1 and plain("A" + forged, "id")[0] == 1
    lines = path.read_text().splitlines()
    assert len(lines) == 2 and all(" : ua : " in line and "#012Dec 24" in line for line in lines), lines
    # The end of a command has its own setting, and the file also gets what is mailed.
    for settings, shown in (("log_exit_status, !log_allowed", [True]), ("mail_always", [False, True]),
                            ("mail_always, !syslog", [False]), ("mail_always, !log_allowed", [False, True])):
        path.unlink(missing_ok=True)
        policy(f"Defaults logfile={path}, loglinelen=0, mailerpath=/bin/true, {settings}\nua ALL=NOPASSWD: ALL\n")
        assert plain("true")[0] == 0
        ends = [line.endswith(" ; EXIT=0") for line in path.read_text().splitlines()]
        assert ends == shown, (settings, ends)
    # The record has the path of the member of an alias that decides.
    for members, shown in (("/usr/bin/id, sha256:" + "0" * 64 + " /bin/id", "/usr/bin/id"), ("/usr/bin/id, /bin/id", "/bin/id")):
        path.unlink(missing_ok=True)
        policy(f"Defaults logfile={path}, loglinelen=0\nCmnd_Alias ID = {members}\nua ALL=NOPASSWD: ID\n")
        assert plain("id")[0] == 0 and path.read_text().endswith(f"COMMAND={shown}\n"), path.read_text()
    # The auth log has the record that counts, so a command runs without this one.
    policy("Defaults logfile=/var/log/absent/log\nua ALL=NOPASSWD: ALL\n")
    status, _, err = plain("true")
    assert status == 0 and b"unable to open log file /var/log/absent/log" in err, err


def test_logs_on_a_full_disk():
    assert os.path.ismount("/small")
    for path in Path("/small").iterdir():
        path.unlink()
    logs, kept, kernel, device = Path("/var/log"), Path("/var/log.kept"), Path("/dev/kmsg"), Path("/dev/log")
    device.unlink(missing_ok=True)
    kernel.unlink()
    shutil.move(logs, kept)
    logs.symlink_to("/small")
    put("/var/log/auth.log", "", 0o640)
    with open("/var/log/auth.log", "ab", buffering=0) as file, contextlib.suppress(OSError):
        while file.write(b"x" * 1000):
            pass
    full = b"sudo: unable to write log file /var/log/auth.log: No space left on device\n"
    # The settings about syslogd are for another record.
    policy("Defaults !syslog, !log_allowed\nua ALL=NOPASSWD: ALL, !/bin/ls\n")
    try:
        # Nothing has the record, so nothing runs.
        assert plain("id", "-u") == (1, b"", full.replace(b"unable to write log file", b"auth log:")), plain("id", "-u")
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as heard:
            heard.bind(str(device))
            heard.settimeout(20)
            assert plain("id", "-u") == (0, b"0\n", full)
            record = heard.recv(4096)
            assert record.startswith(b"<85>") and record.endswith(b" result=ok cmd=/usr/bin/id -u"), record
            assert plain("-n", "ls")[0] == 1
            assert b" result=refused:" in heard.recv(4096)
        device.unlink()
        put("/dev/kmsg", "")
        assert plain("id", "-u") == (0, b"0\n", full)
        assert kernel.read_text().endswith(" result=ok cmd=/usr/bin/id -u\n"), kernel.read_text()
        # The other file has its own setting, as in the original.
        for setting, status, out in (("ignore_logfile_errors", 0, b"0\n"), ("!ignore_logfile_errors", 1, b"")):
            policy(f"Defaults logfile=/var/log/sudo.log, {setting}\nua ALL=NOPASSWD: ALL\n")
            err = full + full.replace(b"auth", b"sudo")
            assert plain("id", "-u") == (status, out, err), (setting, plain("id", "-u"))
    finally:
        device.unlink(missing_ok=True)
        logs.unlink()
        kept.rename(logs)


def test_bytes_pass_through():
    policy("ua ALL=(root) NOPASSWD: ALL, !/bin/printf b?d\n")
    bad = b"b\xffd"
    assert plain("printf", "%s", bad, "x")[1] == bad + b"x"
    # A byte that is no character is one for a wildcard.
    status, out, err = plain("-n", "printf", bad)
    assert (status, out) == (1, b""), (status, out, err)
    assert plain("-i", "printf", "%s", bad)[1] == bad
    for argv in (("-u", bad, "id"), ("-g", bad, "id"), (bad,), (b"--" + bad,), (b"A" + bad + b"=1",)):
        status, out, err = plain(*argv)
        assert status == 1 and (bad in err or argv[0].startswith(b"A")) and "\ufffd".encode() not in err, err
    put("/etc/sudoers", b"ua ALL=(root) NOPASSWD: /bin/echo " + bad + b"\n", 0o440)
    assert plain("-n", "echo", bad)[1] == bad + b"\n" and plain("-n", "echo", "bxd")[0] == 1
    assert bad in plain("-l")[1]


def test_background():
    policy("ua ALL=(root) NOPASSWD: ALL\n")
    read, write = os.pipe()
    child = subprocess.Popen([SUDO, "-b", "sh", "-c", "read x; echo $x"], user=2001, group=2001, extra_groups=(),
                             stdin=subprocess.PIPE, stdout=write, env={"PATH": "/bin"})
    os.close(write)
    assert child.wait(20) == 0
    child.stdin.write(b"later\n")
    child.stdin.close()
    assert os.read(read, 64) == b"later\n"
    os.close(read)


def test_commands_get_their_own_terminal():
    rule = "ua ALL=(root) NOPASSWD: ALL\n"
    policy("Defaults !use_pty\n" + rule)
    t = Terminal(SUDO, "tty", uid=2001)
    assert t.slave.encode() in t.end(0)
    policy(rule)
    # The command has another terminal of the same size, and a mode that it
    # changes does not leak. A pipe goes to the command as it is.
    t = Terminal("/bin/sh", "-c", "stty rows 33 cols 77; sudo tty; sudo stty size; sudo stty raw; stty -a | grep -o .icanon;"
                 "echo in | sudo sh -c 'cat; tty' | sed s/^/out:/", uid=2001)
    seen = t.end(0)
    assert b"/dev/pts/" in seen and t.slave.encode() + b"\r" not in seen, seen
    assert b"33 77\r\n" in seen and b" icanon\r\n" in seen and b"out:in\r\nout:not a tty\r\n" in seen, seen
    # Keys, the end of the input, and the interrupt character reach the command.
    Terminal(SUDO, "cat", uid=2001).send(b"typed\n").expect(b"typed\r\ntyped\r\n").send(b"\x04").end(0)
    Terminal(SUDO, "sh", "-c", "trap 'exit 3' INT; echo ready; while :; do sleep 0.1; done", uid=2001)\
        .expect(b"ready").send(b"\x03").end(3)
    # sudo ends as the command did, and passes a signal on.
    Terminal(SUDO, "sh", "-c", "kill -KILL $$", uid=2001).end(-signal.SIGKILL)
    t = Terminal(SUDO, "sh", "-c", "trap 'echo hangup; exit 5' HUP; echo ready; while :; do sleep 0.1; done", uid=2001)
    t.expect(b"ready").child.send_signal(signal.SIGHUP)
    assert b"hangup" in t.end(5)
    # Without its first process the command ends too.
    t = Terminal(SUDO, "sh", "-c", "echo ready $$.; sleep 100", uid=2001).expect(b"ready ").expect(b".")
    pid = int(t.seen.split(b"ready ")[1].split(b".")[0])
    t.child.kill()
    t.end(-signal.SIGKILL)
    end = time.monotonic() + 20
    while runs(pid):
        assert time.monotonic() < end, "the command goes on"
        time.sleep(0.05)


def test_a_stopped_command_is_a_job():
    policy("ua ALL=(root) NOPASSWD: ALL, PASSWD: /bin/sh\n")
    t = Terminal("/bin/bash", "--norc", "-i", uid=2001, env={"PS1": "> "})
    # At the question sudo itself stops, with the echo back on, and asks again later. The command
    # does not hear of that.
    t.send(b"sudo -k sh -c 'sleep 1; id -u'\n").expect(b"for ua: ").send(b"half\x1a").expect(b"Stopped")
    t.send(b"stty -a | grep -o ' echo '\n").expect(b"\r echo \r").send(b"fg\n").expect(b"for ua: ")
    t.send(GOOD + b"\n").expect(b"\n0\r\n").expect(b"> ")
    t.send(b"sudo cat\n").send(b"one\n").expect(b"one\r\none\r\n").send(b"\x1a").expect(b"Stopped")
    t.send(b"stty -a | grep -o .icanon\n").expect(b" icanon").send(b"fg\n").expect(b"sudo cat\r\n")
    t.send(b"two\n").expect(b"two\r\ntwo\r\n").send(b"\x04").expect(b"> ")
    # In the background a read stops the job, and in the foreground it goes on.
    t.send(b"sudo cat &\n").expect(b"> ").send(b"sleep 1; jobs\n").expect(b"Stopped").send(b"fg\n")
    t.expect(b"sudo cat\r\n").send(b"three\n").expect(b"three\r\nthree\r\n").send(b"\x04").expect(b"> ")
    t.send(b"exit 4\n").end(4)


def editing(rule, **files):
    """A policy, files of root's in /srv/edit, a directory of ua's, and no copies."""
    policy(rule)
    for path in ("/srv/edit", "/srv/own"):
        shutil.rmtree(path, ignore_errors=True)
        os.makedirs(path)
    os.chown("/srv/own", 2001, 2001)
    for name, text in {"a": "one\n", **files}.items():
        put(f"/srv/edit/{name}", text, 0o640)
    for copy in copies():
        copy.unlink()


def copies():
    return [path for path in Path("/var/tmp").iterdir() if path.is_symlink() or path.is_file()]


def editor(text):
    put("/srv/editor", "#!/bin/sh\n" + text, 0o755)
    return {"SUDO_EDITOR": "/srv/editor"}


def sudoedit(*files, env, uid=2001, **kw):
    done = subprocess.run(["/usr/bin/sudoedit", "-n", *files], user=uid, group=uid, extra_groups=(), cwd="/srv",
                          start_new_session=True, capture_output=True, env={"PATH": "/bin", **env},
                          stdin=subprocess.DEVNULL, **kw)
    return done.returncode, done.stdout, done.stderr


A = Path("/srv/edit/a")


def test_sudoedit():
    editing("ua ALL=(root) NOPASSWD: sudoedit /srv/edit/a /srv/edit/b.txt, sudoedit /srv/edit/a, sudoedit /srv/edit/*.new\n",
            **{"b.txt": "two\n"})
    show = editor("id -u; id -G; stat -c '%a %u' \"$@\"; echo $X; for f; do echo more >> $f; done; echo ${1%/*} ${2##*.}\n")
    status, out, err = sudoedit("edit/a", "edit/b.txt", env={**show, "X": "kept"})
    assert (status, err) == (0, b""), err
    assert out == b"2001\n2001\n600 2001\n600 2001\nkept\n/var/tmp txt\n", out
    assert A.read_text() == "one\nmore\n" and Path("/srv/edit/b.txt").read_text() == "two\nmore\n"
    assert (A.stat().st_uid, A.stat().st_mode & 0o7777) == (0, 0o640) and not copies()
    assert "result=ok cmd=/srv/editor -- /srv/edit/a /srv/edit/b.txt" in last(), last()
    # A file that is made has the target's IDs and the usual mode.
    assert sudoedit("/srv/edit/x.new", env=show)[0] == 0
    made = os.stat("/srv/edit/x.new")
    assert (made.st_uid, made.st_gid, made.st_mode & 0o7777) == (0, 0, 0o644)
    assert sudoedit("edit/a", env=editor(":\n"))[::2] == (0, b"sudoedit: /srv/edit/a unchanged\n")
    status, out, err = sudoedit("edit/b.txt", env=show)
    assert (status, out) == (1, b"") and b"a password is required" in err, err
    # The status is the editor's, and what it changed counts.
    assert sudoedit("edit/a", env=editor("echo last > $1; exit 7\n"))[0] == 7 and A.read_text() == "last\n"
    # An empty copy needs a word, and here nobody gives it.
    assert b"not overwriting /srv/edit/a" in sudoedit("edit/a", env=editor(": > $1\n"))[2] and A.read_text() == "last\n"
    # An editor that a signal ended, itself or below a shell, can have left half a file.
    for how, code in (("kill -XFSZ $$", -signal.SIGXFSZ), ("sh -c 'kill -XFSZ $$'", 128 + signal.SIGXFSZ)):
        status, out, err = sudoedit("edit/a", env=editor(f"printf half > $1; {how}\n"))
        assert status == code and b"/srv/edit/a left unmodified\n" in err and A.read_text() == "last\n", err
        kept, = copies()
        assert kept.read_text() == "half" and str(kept).encode() in err
        kept.unlink()
    assert b"a unchanged\n" in sudoedit("edit/a", env=editor("kill -INT $$\n"))[2] and not copies()
    # So can one that its time limit ends, whatever it makes of the signals. The original writes the half back.
    policy("Defaults user_command_timeouts\nua ALL=(root) NOPASSWD: ALL\n")
    for code in (0, 1):
        catch = editor(f"trap 'printf half > $1; exit {code}' HUP TERM\nwhile :; do sleep 0.1; done\n")
        status, out, err = sudoedit("-T", "1", "edit/a", env=catch)
        assert status == 1 and b"/srv/edit/a left unmodified\n" in err and A.read_text() == "last\n", err
        copies()[0].unlink()
    # The editor has the umask of a command, and so has a new file.
    for own, mask, mode in (("umask=0022", b"0077", 0o600), ("umask=0022, umask_override", b"0022", 0o644),
                            ("umask=0, umask_override", b"0000", 0o644), ("umask=0777", b"0077", 0o600)):
        policy(f"Defaults {own}\nua ALL=(root) NOPASSWD: ALL\n")
        Path("/srv/edit/x.new").unlink(missing_ok=True)
        assert sudoedit("edit/x.new", env=editor("umask; echo new > $1\n"), umask=0o077)[:2] == (0, mask + b"\n")
        assert os.stat("/srv/edit/x.new").st_mode & 0o7777 == mode, own
    policy("ua ALL=(root) NOPASSWD: /bin/id, NOEXEC: sudoedit\n")
    assert b"Permission denied" in sudoedit("edit/a", env=editor("/bin/true; echo $? >> $1\n"))[2]
    assert A.read_text() == "last\n126\n"


def test_sudoedit_cannot_be_led_elsewhere():
    more = editor("for f; do echo more >> $f; done\n")
    editing("ua ALL=(root) NOPASSWD: ALL\n")
    A.with_name("link").symlink_to("a")
    Path("/srv/own/link").symlink_to("/srv/edit/a")
    Path("/srv/own/way").symlink_to("/srv/edit")
    Path("/srv/edit/out").symlink_to("/srv/own/way/a")
    writable = b"editing files in a writable directory is not permitted"
    links = b"editing symbolic links is not permitted"
    for path, why in (("edit/link", links), ("edit/out", links), ("own/file", writable), ("own/link", writable),
                      ("own/way/a", b"Not a directory"), ("edit", b"not a regular file"), ("/dev/null", b"not a regular file"),
                      ("edit/none/a", b"No such file or directory")):
        status, out, err = sudoedit(path, env=more)
        assert status == 1 and why in err, (path, err)
    # The caller can give the owner of a directory the right to write again.
    os.chmod("/srv/own", 0o555)
    for path, why in (("own/file", writable), ("own/way/a", b"Not a directory")):
        status, out, err = sudoedit(path, env=more)
        assert status == 1 and why in err, (path, err)
    os.chmod("/srv/own", 0o755)
    policy("ua ALL=(root) NOPASSWD: FOLLOW: ALL\n")
    assert sudoedit("edit/link", env=more)[0] == 0 and A.read_text() == "one\nmore\n"
    for path, why in (("own/link", writable), ("edit/out", b"Not a directory"), ("own/way/a", b"Not a directory")):
        status, out, err = sudoedit(path, env=more)
        assert status == 1 and why in err, (path, err)
    assert A.read_text() == "one\nmore\n" and not copies()
    # The copy is the caller's to replace, but not by a file that sudoedit alone can read.
    status, out, err = sudoedit("edit/a", env=editor("rm $1; ln -s /etc/shadow $1\n"))
    assert status == 1 and b"/srv/edit/a left unmodified" in err and A.read_text() == "one\nmore\n", err
    copies()[0].unlink()
    os.mkfifo("/srv/pipe")
    os.chown("/srv/pipe", 2001, 2001)
    try:
        # Someone else changes the file during the edit.
        wait = editor("echo mine >> $1; echo > /srv/pipe; read x < /srv/pipe\n")
        child = subprocess.Popen(["/usr/bin/sudoedit", "edit/a"], user=2001, group=2001, extra_groups=(), cwd="/srv",
                                 env={"PATH": "/bin", **wait}, stdin=subprocess.DEVNULL, stderr=subprocess.PIPE)
        Path("/srv/pipe").read_bytes()
        put(A, "theirs\n")
        Path("/srv/pipe").write_text("go\n")
        err = child.communicate(timeout=20)[1]
    finally:
        os.unlink("/srv/pipe")
    assert child.returncode == 1 and b"has changed since the edit began" in err and A.read_text() == "theirs\n", err
    kept, = copies()
    assert kept.read_text() == "one\nmore\nmine\n" and str(kept).encode() in err
    kept.unlink()


def test_sudoedit_sees_a_change_while_it_saves():
    # Copying this takes long enough for somebody to save the file meanwhile.
    size = 100 << 20
    copying = "while ! ls -A | grep -q '^.big'; do :; done; "
    ways = (copying + "echo theirs >> big", copying + "cp big new; echo theirs >> new; mv new big",
            # The file has no blocks until the last write, that into the file itself, begins.
            f"truncate -s {size} new; echo theirs >> new; while [ $(stat -c %b big) = 0 ]; do :; done; mv new big",
            # The same with the directory, before that write and during it.
            "cp -r . ../new; echo theirs >> ../new/big; " + copying + "mv ../edit ../old; mv ../new ../edit",
            "cp -r . ../new; echo theirs >> ../new/big; while [ $(stat -c %b big) = 0 ]; do :; done; "
            "mv ../edit ../old; mv ../new ../edit")
    for way in ways:
        shutil.rmtree("/srv/old", ignore_errors=True)
        editing("ua ALL=(root) NOPASSWD: ALL\n", big="")
        os.truncate("/srv/edit/big", size)
        other = subprocess.Popen(["sh", "-c", way], cwd="/srv/edit")
        status, out, err = sudoedit("edit/big", env=editor("echo mine >> $1\n"))
        assert other.wait(timeout=20) == 0
        assert status == 1 and b"has changed since the edit began" in err, (way, err)
        with open("/srv/edit/big", "rb") as file:
            file.seek(size)
            assert file.read() == b"theirs\n", way
        assert sorted(os.listdir("/srv/edit")) == ["a", "big"], way
        for copy in copies():
            copy.unlink()


def test_sudoedit_sees_a_change_during_the_last_walk():
    # A path so long that the walk along it takes most of the time.
    path = "edit"
    editing("ua ALL=(root) NOPASSWD: ALL\n", late="old\n")
    for number in range(38):
        os.symlink("../edit/" * 500, f"/srv/edit/l{number}")
        path += f"/l{number}"
    # Both copies next to the file are there before that walk begins.
    way = "while [ $(ls -A | grep -c '^.late') -lt 2 ]; do :; done; sleep 0.02; echo theirs > late"
    other = subprocess.Popen(["sh", "-c", way], cwd="/srv/edit")
    status, out, err = sudoedit(f"{path}/late", env=editor("echo mine >> $1\n"))
    assert other.wait(timeout=20) == 0
    assert status == 1 and b"has changed since the edit began" in err, err
    assert Path("/srv/edit/late").read_text() == "theirs\n"
    for copy in copies():
        copy.unlink()


def test_sudoedit_on_a_full_disk():
    editing("ua ALL=(root, ub) NOPASSWD: ALL\n")
    assert os.path.ismount("/small")
    file, other, rest = Path("/small/file"), Path("/small/other"), Path("/small/rest")
    page = 4096

    def edit(old, new, used, *args):
        """Give a file of some pages new contents, on a disk of 32 pages."""
        for path in [*Path("/small").iterdir(), *copies()]:
            path.unlink()
        rest.write_bytes(b"x" * used * page)
        # Nobody has written these pages yet, so that a write to them needs room, as
        # any write does where a file system copies on write.
        file.touch()
        os.truncate(file, old * page)
        os.chown(file, 2002, 2002)
        file.chmod(0o604)
        os.link(file, other)
        env = editor(f"head -c {new * page} /dev/zero | tr '\\0' y > $1\n")
        before = file.stat().st_ino
        status, out, err = sudoedit(*args, str(file), env=env)
        stat = file.stat()
        assert (stat.st_uid, stat.st_gid, stat.st_mode & 0o7777) == (2002, 2002, 0o604)
        full = b"unable to write to /small/file: No space left on device\n" in err
        return status, full, file.read_bytes(), stat.st_ino == before, err

    def left():
        return sorted(path.name for path in Path("/small").iterdir())

    assert edit(10, 10, 0) == (0, False, b"y" * 10 * page, True, b"")
    assert left() == ["file", "other", "rest"] and not copies() and other.read_bytes() == file.read_bytes()
    # No room for the new contents next to the old ones, or for neither.
    for used in (10, 20, 31):
        status, full, text, same, err = edit(12, 12, used)
        assert (status, full, text, same) == (1, True, bytes(12 * page), True) and b"old contents" not in err, err
        assert left() == ["file", "other", "rest"]
    # The file itself has no room for them, and then has for the old ones.
    status, full, text, same, err = edit(12, 12, 0)
    assert (status, full, text, same) == (1, True, bytes(12 * page), True) and b"old contents" not in err, err
    assert left() == ["file", "other", "rest"]
    # It has not for all of them, and needs none for what was never written. The same
    # holds where the other user cannot make files, and the old ones are elsewhere.
    for case in ((25, 4, 0), (10, 10, 27, "-u", "ub")):
        status, full, text, same, err = edit(*case)
        assert (status, full, text, same) == (1, True, bytes(case[0] * page), True) and b"old contents" not in err, err
        assert left() == ["file", "other", "rest"] and not [path for path in copies() if path.name.startswith(".")]
    for path in copies():
        path.unlink()


def test_sudoedit_and_the_terminal():
    editing("ua ALL=(root) NOPASSWD: ALL\n")
    env = editor("trap 'echo typed >> $1' INT; echo ready; while ! grep -q typed $1; do sleep 0.1; done; echo over\n")
    t = Terminal("/usr/bin/sudoedit", "/srv/edit/a", uid=2001, env=env).expect(b"ready").send(b"\x03")
    t.expect(b"over").end(0)
    assert A.read_text() == "one\ntyped\n"
    env = editor("echo ready; read x; echo $x >> $1\n")
    t = Terminal("/bin/bash", "--norc", "-i", uid=2001, env={"PS1": "> ", **env})
    t.send(b"sudoedit /srv/edit/a\n").expect(b"ready").send(b"\x1a").expect(b"Stopped").send(b"fg\n")
    t.expect(b"sudoedit /srv/edit/a\r\n").send(b"word\n").expect(b"> ").send(b"exit 4\n").end(4)
    assert A.read_text() == "one\ntyped\nword\n" and not copies()
    # The end of sudoedit is not the end of the edit.
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGQUIT):
        t = Terminal("/usr/bin/sudoedit", "/srv/edit/a", uid=2001, env=editor("echo half >> $1; echo ready; exec sleep 100\n"))
        t.expect(b"ready").child.send_signal(sig)
        assert b"contents of edit session left in /var/tmp/a." in t.end(-sig)
        kept, = copies()
        assert A.read_text() == "one\ntyped\nword\n" and kept.read_text().endswith("half\n")
        kept.unlink()
    # Without a terminal too, and what the editor sends does not end sudoedit.
    child = subprocess.Popen(["/usr/bin/sudoedit", "edit/a"], user=2001, group=2001, extra_groups=(), cwd="/srv",
                             start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             env={"PATH": "/bin", **editor("echo half >> $1; echo ready; exec sleep 100\n")})
    assert child.stdout.readline() == b"ready\n"
    child.send_signal(signal.SIGINT)
    assert child.wait(20) == -signal.SIGINT and A.read_text() == "one\ntyped\nword\n"
    copies()[0].unlink()
    assert sudoedit("edit/a", env=editor("trap : TERM; kill -TERM $PPID; echo own >> $1\n"))[0] == 0
    assert A.read_text().endswith("word\nown\n")


def test_a_wait_that_fails_ends_the_command():
    editing("Defaults !use_pty, command_timeout=1m\nua ALL=(root) NOPASSWD: ALL\n")
    put("/srv/loop", "echo ready $$. > /dev/tty\nwhile :; do sleep 0.1; done\n")
    env = editor("echo mine >> $1; echo ready $$.; exec sleep 100\n")
    for command, says in (("sudo sh /srv/loop", b"sudo: run the command: "), ("sudoedit /srv/edit/a", b"sudoedit: run the editor: ")):
        t = Terminal("/bin/bash", "--norc", "-i", uid=2001, env={"PS1": "> ", **env})
        t.send(command.encode() + b"\n").expect(b"ready ").expect(b".")
        pid = int(t.seen.split(b"ready ")[1].split(b".")[0])
        done = threading.Event()
        crowd = []
        try:
            # The container has a limit, and nothing new starts at it.
            while True:
                crowd.append(threading.Thread(target=done.wait))
                crowd[-1].start()
        except RuntimeError:
            crowd.pop()
        try:
            t.send(b"\x1a").expect(says + b"Resource temporarily unavailable\r\n")
        finally:
            done.set()
            for thread in crowd:
                thread.join()
        end = time.monotonic() + 10
        while runs(pid):
            assert time.monotonic() < end, t.seen
            time.sleep(0.05)
        if says.startswith(b"sudoedit"):
            t.expect(b"sudoedit: contents of edit session left in /var/tmp/a.")
            kept, = copies()
            assert kept.read_text() == "one\nmine\n" and A.read_text() == "one\n"
            kept.unlink()
        t.send(b"exit 4\n").end(4)


def test_noexec():
    put("/srv/script", "echo script\n", 0o755)
    policy("ua ALL=(root) NOPASSWD: NOEXEC: ALL, EXEC: /bin/dash\n")
    # The command itself runs, also as a script for /bin/sh, and nothing after it.
    assert plain("id", "-u")[:2] == (0, b"0\n") and plain("/srv/script")[:2] == (0, b"script\n")
    script = "/bin/true || echo $?; (/bin/true || echo $?); echo over"
    assert plain("bash", "-c", script)[:2] == (0, b"126\n126\nover\n")
    assert b"126\r\nover" in Terminal(SUDO, "bash", "-c", script, uid=2001).end(0)
    assert plain("dash", "-c", script)[:2] == (0, b"over\n")
    # A program of static linkage has no library to stop it.
    done = subprocess.run([SUDO, "-n", str(BINS / "visudo"), "-f", "/etc/sudoers"], user=2001, group=2001, extra_groups=(),
                          env={"PATH": "/bin"}, stdin=subprocess.DEVNULL, capture_output=True)
    assert done.returncode == 1 and b"Permission denied" in done.stderr, done
    policy("Defaults noexec\nua ALL=(root) NOPASSWD: ALL\n")
    assert plain("bash", "-c", script)[1] == b"126\n126\nover\n"


def test_descriptors():
    read, write = os.pipe()
    count = ("sh", "-c", "ls /proc/$$/fd")
    kw = {"pass_fds": (read, write)}
    rule = "ua ALL=(root) NOPASSWD: ALL\n"
    policy(rule)
    assert plain(*count, **kw)[1] == b"0\n1\n2\n"
    assert plain("-C", str(write + 1), *count, **kw)[::2] == (1, b"sudo: you are not permitted to use the -C option\n")
    policy(f"Defaults closefrom_override, closefrom={write}\n" + rule)
    assert plain(*count, **kw)[1].split() == [b"0", b"1", b"2", b"%d" % read]
    assert plain("-C", str(write + 1), *count, **kw)[1].split() == [b"0", b"1", b"2", b"%d" % read, b"%d" % write]
    assert plain("-C", "2", "true")[0] == 1
    os.close(read)
    os.close(write)


def test_lecture():
    shutil.rmtree("/var/lib/sudo", ignore_errors=True)
    policy("Defaults lecture\n%wheel ALL=(root) ALL\n")
    text = b"with the rights of another user"
    # It comes again until the password is right.
    assert text in Terminal(SUDO, "true", uid=2002).password(b"bad", ASK).expect(ASK).send(b"\x03").end(-signal.SIGINT)
    seen = Terminal(SUDO, "true", uid=2002).password(b"bad", ASK).password(GOOD, ASK).end(0)
    assert seen.count(text) == 1, seen
    note = Path("/var/lib/sudo/lectured/2002")
    assert [(p.stat().st_uid, p.stat().st_mode & 0o777) for p in (note, note.parent)] == [(0, 0o600), (0, 0o700)]
    assert text not in Terminal(SUDO, "-k", "true", uid=2002).password(GOOD, ASK).end(0)
    put("/srv/lecture", "Mind the gap.\n")
    policy("Defaults lecture=always, lecture_file=/srv/lecture\n%wheel ALL=(root) ALL\n")
    assert b"Mind the gap." in Terminal(SUDO, "true", uid=2002).password(GOOD, ASK).end(0)
    # sudo writes nothing where someone else could have put a link.
    note.unlink()
    os.chmod(note.parent, 0o777)
    assert b"lecture not noted: " in Terminal(SUDO, "-k", "true", uid=2002).password(GOOD, ASK).end(0)
    assert not note.exists()


def test_syslog_and_mail():
    Path("/dev/log").unlink(missing_ok=True)
    heard = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
    heard.bind("/dev/log")
    heard.settimeout(20)
    os.chmod("/dev/log", 0o666)
    shutil.rmtree("/srv/mail", ignore_errors=True)
    os.mkdir("/srv/mail")
    os.chmod("/srv/mail", 0o1777)
    put("/srv/mailer", "#!/bin/sh\n(id -u; pwd; echo \"$X$*\"; cat) > /srv/mail/new\nmv /srv/mail/new /srv/mail/done\n", 0o755)

    def mail():
        path, end = Path("/srv/mail/done"), time.monotonic() + 20
        while not path.exists():
            assert time.monotonic() < end, "no mail"
            time.sleep(0.02)
        text = path.read_text()
        path.unlink()
        return text

    rules = "Defaults mailerpath=/srv/mailer, mailto=ops, mailsub=\"%h: %u\"\nub ALL=(root) NOPASSWD: ALL\n"
    policy(rules + "Defaults log_exit_status, syslog_pid, syslog_goodpri=info\n")
    try:
        # authpriv.info, and then authpriv.alert. The PATH has no other command.
        assert plain("true", uid=2002)[0] == 0
        first, second = heard.recv(4096), heard.recv(4096)
        assert first.startswith(b"<86>") and first.endswith(b"      ub : PWD=/ ; USER=root ; COMMAND=/bin/true"), first
        assert b" sudo[" in first and second == first + b" ; EXIT=0", second
        plain("sh", "-c", "kill -TERM $$", uid=2002)
        assert heard.recv(4096) and heard.recv(4096).endswith(b" ; SIGNAL=TERM ; EXIT=143")
        # A terminal does not change that.
        Terminal(SUDO, "sh", "-c", "exit 3", uid=2002).end(3)
        assert heard.recv(4096) and heard.recv(4096).endswith(b" ; EXIT=3")
        t = Terminal(SUDO, "id", uid=2001, env={"X": "leak"}).password(GOOD, b"for ua: ")
        assert b"This incident has been reported to the administrator." in t.end(1)
        assert heard.recv(4096).startswith(b"<81>")
        uid, where, words, rest = mail().split("\n", 3)
        assert (uid, where, words) == ("2001", "/", "-t"), (uid, where, words)
        host = os.uname().nodename.split(".")[0]
        assert rest.startswith(f"To: ops\nFrom: ua\nAuto-Submitted: auto-generated\nSubject: {host}: ua\n\n{host} : "), rest
        assert " : ua : user NOT in sudoers ; TTY=" in rest and rest.endswith(" ; COMMAND=/bin/id\n\n"), rest
        # Tags decide for the calls of their rule. !syslog is silence.
        policy("Defaults !syslog, mailerpath=/srv/mailer\nua ALL=(root) NOPASSWD: ALL, MAIL: /bin/id, !/bin/ls\n")
        assert plain("true")[0] == 0 and plain("id")[0] == 0
        assert "COMMAND=/bin/id\n" in mail()
        assert b"reported to the administrator" in plain("-n", "ls")[2] and "command not allowed" in mail()
        # The host of -l -h is the caller's to choose, but not the lines of the mail.
        policy("Defaults !syslog, mailerpath=/srv/mailer, mail_no_perms, !authenticate\nua box = ALL\n")
        assert plain("-l", "-h", "x\nBcc: ub", input=b"")[0] == 1
        assert "\nSubject: *** SECURITY information for xBcc: ub ***\n\nxBcc: ub : " in mail()
        # A host without an address is news for the administrator, whatever the mail is for.
        hosts, services = (Path(path).read_text() for path in ("/etc/hosts", "/etc/nsswitch.conf"))
        try:
            put("/etc/hosts", "127.0.0.1 localhost\n")
            put("/etc/nsswitch.conf", "hosts: files\n")
            policy("Defaults mailerpath=/srv/mailer, !mail_no_user, !log_denied\n")
            lost = f"unable to resolve host {socket.gethostname()}: Name or service not known"
            assert plain("-k")[0] == 0
            first = heard.recv(4096)
            assert first.startswith(b"<81>") and first.endswith(f"      ua : {lost}".encode()), first
            assert mail().endswith(f" : ua : problem parsing sudoers\n{lost}\n\n")
        finally:
            Path("/etc/hosts").write_text(hosts)
            Path("/etc/nsswitch.conf").write_text(services)
        # A mistake in the policy is too, also for a call that needs none.
        policy("Defaults mailerpath=/srv/mailer, !fqdn, nosuch\n")
        wrong = '/etc/sudoers:1:47: unknown defaults entry "nosuch"'
        assert plain("-k") == (0, b"", wrong.encode() + b"\n")
        assert heard.recv(4096).endswith(f"      ua : {wrong}".encode())
        assert mail().endswith(f" : ua : problem parsing sudoers\n{wrong}\n\n")
        # Nobody waits for the mailer, not even for the end of what sudo prints.
        put("/srv/mailer", "#!/bin/sh\nsleep 30; exec cat > /srv/mail/late\n", 0o755)
        policy("Defaults !syslog, mailerpath=/srv/mailer, mail_always\nua ALL=(root) NOPASSWD: ALL\n")
        start = time.monotonic()
        assert plain("id", "-u")[:2] == (0, b"0\n") and time.monotonic() - start < 10
        heard.setblocking(False)
        try:
            raise AssertionError(heard.recv(4096))
        except BlockingIOError:
            pass
    finally:
        heard.close()
        os.unlink("/dev/log")


def address():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        # No packet goes out. The system picks the address that one would come from.
        probe.connect(("192.0.2.1", 9))
        return probe.getsockname()[0]


def test_host_addresses():
    own = address()
    for hosts, allowed in ((own, True), (own + "/24", True), (own + "/255.255.0.0", True), ("127.0.0.1", False),
                           ("192.0.2.0/24", False), (f"ALL, !{own}", False)):
        policy(f"ua {hosts} = (root) NOPASSWD: ALL\n")
        assert plain("-n", "true")[0] == (0 if allowed else 1), hosts
    # The settings for a network hold for a call without a command too.
    for network, status in ((own + "/24", 0), ("192.0.2.0/24", 1)):
        policy(f"Defaults@{network} shell_noargs\nua ALL=(root) NOPASSWD: ALL\n")
        assert plain("-n", input=b"id -un\n", env={"SHELL": "/bin/sh"})[0] == status, network


def test_listing_sudoedit():
    # As in the original, -l looks for a command of that name, and a rule for
    # sudoedit is none.
    policy("ua ALL=(root) NOPASSWD: sudoedit /etc/hosts\n")
    assert plain("-l", "sudoedit", "/etc/hosts") == (1, b"", b"")
    assert b"NOPASSWD: sudoedit /etc/hosts\n" in plain("-l")[1]
    policy("ua ALL=(root) NOPASSWD: ALL\n")
    assert plain("-l", "sudoedit", "/etc/hosts") == (0, b"/bin/sudoedit /etc/hosts\n", b"")


def test_visudo():
    policy(ROOT_RULE)
    put("/tmp/edit", "#!/bin/sh\ncat /tmp/new > \"$1\"\n", 0o755)

    def visudo(text, answer=b""):
        put("/tmp/new", text)
        done = subprocess.run(["/usr/sbin/visudo"], env={"EDITOR": "/tmp/edit"}, input=answer, capture_output=True)
        return done.returncode, done.stderr

    os.chmod("/etc/sudoers", 0o644)
    assert subprocess.run(["/usr/sbin/visudo", "-c"], capture_output=True).returncode == 1
    # An included file has the right mode too, although sudo reads this one.
    policy(ROOT_RULE + "@includedir /etc/sudoers.d\n")
    put("/etc/sudoers.d/open", ROOT_RULE, 0o644)
    done = subprocess.run(["/usr/sbin/visudo", "-c"], capture_output=True)
    assert (done.returncode, done.stdout) == (1, b"/etc/sudoers: parsed OK\n"), done
    assert done.stderr == b"/etc/sudoers.d/open: bad permissions, should be mode 0440\n", done
    policy(ROOT_RULE)
    good = ROOT_RULE + "ua ALL=(root) NOPASSWD: /usr/bin/id\n"
    assert visudo(good) == (0, b"")
    assert Path("/etc/sudoers").read_text() == good and os.stat("/etc/sudoers").st_mode & 0o7777 == 0o440
    assert plain("-n", "id", "-u")[1] == b"0\n"
    status, err = visudo(good + "ua ALL=(root\n", b"x\n")
    assert b"/etc/sudoers:3:" in err and b"What now? " in err, err
    assert Path("/etc/sudoers").read_text() == good and not Path("/etc/sudoers.tmp").exists()
    # An include that sudo would refuse is an error, not a lockout.
    put("/etc/sudoers.extra", "", 0o666)
    os.makedirs("/etc/sudoers.more", exist_ok=True)
    os.chmod("/etc/sudoers.more", 0o777)
    for line, name in (("@include /etc/sudoers.extra\n", b"/etc/sudoers.extra"),
                       ("@includedir /etc/sudoers.more\n", b"/etc/sudoers.more")):
        status, err = visudo(good + line, b"x\n")
        assert name + b" is world writable" in err and b"What now? " in err, err
        assert Path("/etc/sudoers").read_text() == good
        assert plain("-n", "id", "-u")[1] == b"0\n"
    # The settings for this host's network hold for visudo too.
    put("/srv/marked", "#!/bin/sh\necho marked\n", 0o755)
    for network, out in ((address() + "/24", b"marked\n"), ("192.0.2.0/24", b"")):
        policy(f"Defaults !env_editor, editor=/bin/true\nDefaults@{network} editor=/srv/marked\n" + ROOT_RULE)
        done = subprocess.run(["/usr/sbin/visudo"], capture_output=True, stdin=subprocess.DEVNULL)
        assert (done.returncode, done.stdout) == (0, out), (network, done)
    policy(good)
    done = subprocess.run(["/usr/sbin/visudo"], user=2001, group=2001, extra_groups=(), capture_output=True,
                          env={"EDITOR": "/tmp/edit"})
    assert done.returncode == 1 and Path("/etc/sudoers").read_text() == good, done


install()
run_all(globals())
