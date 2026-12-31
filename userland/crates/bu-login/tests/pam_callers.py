#!/usr/bin/env python3
"""What a caller or a user can do to our programs that ask modules, and to /run/user/UID.

Run it as root in a throwaway Debian 13 container that may mount and trace, with openssh-client, strace,
libpam-oath, and libpam-google-authenticator (only their folders count):

    python3 pam_callers.py OURS [PART OF A NAME]...      OURS is a folder with our programs, and examples/pamtry."""
import base64, fcntl, hashlib, hmac, os, pty, re, select, shutil, signal, struct, subprocess, sys, time

OURS = sys.argv[1]
HASH = subprocess.run(["perl", "-e", "print crypt('good-secret', '$6$salt')"], capture_output=True, text=True).stdout
KEY, LETTERS = "3132333435363738393031323334353637383930", "JBSWY3DPEHPK3PXPJBSWY3DPEH"
FOLDER, KEPT = "/run/user/1000", "/run/user-sessions"
SETUID = ("su", "sudo", "passwd", "chsh", "chfn", "newgrp")
WRONG = []


def put(path, text, mode=0o644, uid=0):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as file:
        file.write(text)
    os.chmod(path, mode)
    os.chown(path, uid, uid)


def run(text, **more):
    return subprocess.run(["bash", "-c", text], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=90, **more).stdout


def expect(what, is_good, found=""):
    print(("ok   " if is_good else "WRONG") + f" {what}" + ("" if is_good else f"\n{found}"))
    if not is_good:
        WRONG.append(what)


def code(key, count, digits=6):
    d = hmac.new(key, struct.pack(">Q", count), "sha1").digest()
    at = d[-1] & 15
    return str((struct.unpack(">I", d[at:at + 4])[0] & 0x7fffffff) % 10 ** digits).zfill(digits)


class Terminal:
    """A program of a user at a terminal of its own."""
    def __init__(self, args, uid=1000, **env):
        self.said = ""
        self.pid, self.end = pty.fork()
        if self.pid == 0:
            os.setgroups([])
            os.setresgid(uid, uid, uid)
            os.setresuid(uid, uid, uid)
            os.chdir("/")
            os.execvpe(args[0], args, {"PATH": "/t/bin:/usr/bin:/bin", "TERM": "dumb", "PS1": "", "HOME": "/", **env})
    def wait(self, text, seconds=15):
        """Read until the terminal has shown this, and take it."""
        end = time.time() + seconds
        while text not in self.said and time.time() < end:
            if select.select([self.end], [], [], 0.1)[0]:
                try:
                    self.said += os.read(self.end, 65536).decode(errors="replace")
                except OSError:
                    break
        found, self.said = self.said.partition(text)[::2] if text in self.said else (None, self.said)
        return found is not None
    def send(self, text):
        os.write(self.end, text.encode())
    def status(self):
        self.wait("\0", 3)
        return os.waitstatus_to_exitcode(os.waitpid(self.pid, 0)[1])


def prepare():
    put("/etc/passwd", f"root:x:0:0::/root:/bin/sh\nann:x:1000:1000::/home/ann:/bin/sh\nbob:x:1001:1001::/home/bob:/bin/bash\ndaemon:x:1:1::/:/usr/sbin/nologin\nsshd:x:101:65534::/run/sshd:/usr/sbin/nologin\n")
    put("/etc/group", "root:x:0:\nann:x:1000:\nbob:x:1001:\ntty:x:5:\nutmp:x:43:\nshadow:x:42:\nnogroup:x:65534:\nclub:x:900:\n")
    put("/etc/gshadow", "".join(f"{name}:*::\n" for name in ("root", "ann", "bob", "tty", "utmp", "shadow", "nogroup")) + f"club:{HASH}::\n", 0o600)
    put("/etc/shadow", "".join(f"{name}:{HASH}:20000:0:99999:7:::\n" for name in ("root", "ann", "bob")), 0o600)
    put("/etc/sudoers", "Defaults !lecture\nroot ALL=(ALL:ALL) ALL\nann ALL=(ALL:ALL) ALL\nbob ALL=(ALL:ALL) NOPASSWD: ALL\n", 0o440)
    put("/etc/shells", "/bin/sh\n/bin/bash\n")
    for name, uid in ("ann", 1000), ("bob", 1001):
        os.makedirs(f"/home/{name}", exist_ok=True)
        os.chown(f"/home/{name}", uid, uid)
    os.makedirs("/t/bin", exist_ok=True)
    for name in SETUID:
        shutil.copy(f"{OURS}/{name}", f"/t/bin/{name}")
        os.chmod(f"/t/bin/{name}", 0o4755)
    shutil.rmtree("/etc/pam.d", ignore_errors=True)
    rules("auth required pam_unix.so\naccount required pam_unix.so\nsession optional pam_unix.so\npassword required pam_unix.so\n")


def rules(text, service="other"):
    for name in (*SETUID, "su-l", "sudo-i", "login", "sshd"):
        path = f"/etc/pam.d/{name}"
        if os.path.exists(path):
            os.unlink(path)
    put(f"/etc/pam.d/{service}", text)


# A module that finds out whether the caller can send signals to the program that asks it.
ASKS = """#!/bin/sh
as=; [ $(id -u) = 0 ] && as="setpriv --reuid $1 --regid $1 --clear-groups"
$as true && $as sh -c 'kill -0 $$' || { echo "$PAM_SERVICE: this test cannot be the caller, and can say nothing" >> /t/seen; exit 0; }
for signal in 0 STOP; do
    [ $signal = STOP ] && [ "$PAM_TYPE" != auth ] && continue
    if $as kill -$signal $PPID 2>/dev/null; then can=can; else can=cannot; fi
    $as kill -CONT $PPID 2>/dev/null
    echo "$PAM_SERVICE $PAM_TYPE $signal $can ruser=$PAM_RUSER uid=$(id -ru)" >> /t/seen
done
"""


def callers():
    """No program runs a module while its caller can send it signals."""
    put("/t/asks", ASKS, 0o755)
    for uid, name, args, answers in (
        (1000, "su", ["bob", "-c", "true"], [("assword: ", "good-secret")]), (1000, "sudo", ["true"], [("ann: ", "good-secret")]), (1001, "sudo", ["true"], []),
        (1000, "passwd", [], [("urrent password: ", "good-secret"), ("ew password: ", "Other-secret-7"), ("ew password: ", "Other-secret-7")]),
        (1000, "chsh", ["-s", "/bin/bash"], [("assword: ", "Other-secret-7")]), (1000, "chfn", ["-h", "12"], [("assword: ", "Other-secret-7")])):
        ask = "".join(f"{kind} optional pam_exec.so quiet /t/asks {uid}\n" for kind in ("auth", "account", "password", "session"))
        rules(ask + "auth sufficient pam_rootok.so\nauth required pam_unix.so\naccount required pam_unix.so\nsession optional pam_unix.so\npassword required pam_unix.so\n", name)
        put("/t/seen", "", 0o666)
        terminal = Terminal([name, *args], uid)
        for question, answer in answers:
            terminal.wait(question)
            terminal.send(answer + "\n")
        status = terminal.status()
        seen = open("/t/seen").read()
        expect(f"{name} by {uid} is out of reach, and still knows who calls", status == 0 and " cannot " in seen and " can " not in seen and (name not in ("su", "sudo") or "ruser=" + ("ann" if uid == 1000 else "bob") in seen), f"{status}\n{seen}{terminal.said}")
    # It asks no module.
    terminal = Terminal(["newgrp", "club"])
    is_asked = terminal.wait("Password: ")
    can = run(f"setpriv --reuid 1000 --regid 1000 --clear-groups kill -0 {terminal.pid} && echo can")
    terminal.send("good-secret\n")
    time.sleep(0.5)
    terminal.send("id -gn; id -ru; exit\n")
    expect("newgrp is out of reach too, and its shell is the caller's", is_asked and "can\n" not in can and terminal.wait("club\r\n1000\r\n"), can + terminal.said)
    # The lock of all accounts, which this test has, is not for whoever has still to answer.
    rules("auth required pam_unix.so\naccount required pam_unix.so\npassword required pam_unix.so\n")
    with open("/etc/.pwd.lock", "a") as lock:
        fcntl.lockf(lock, fcntl.LOCK_EX)
        for args, question in (["passwd"], "urrent password: "), (["chsh", "-s", "/bin/sh"], "assword: "), (["chfn", "-h", "13"], "assword: "), (["newgrp", "club"], "Password: "):
            terminal = Terminal(args)
            is_asked = terminal.wait(question, 5)
            expect(f"{args[0]} asks without the lock of the accounts", is_asked, terminal.said)
            os.kill(terminal.pid, signal.SIGKILL)
            terminal.status()
    rules("auth sufficient pam_rootok.so\nauth required pam_unix.so\naccount required pam_unix.so\nsession optional pam_unix.so\n")
    terminal = Terminal(["su", "bob", "-c", "id -un"])
    is_asked = terminal.wait("assword: ")
    terminal.send("no\n")
    expect("pam_rootok does not take a caller of su for root", is_asked and terminal.status() == 1, terminal.said)


def refusals():
    """sudo runs nothing if a required module of the session fails, whatever its answer is."""
    good = "auth required pam_permit.so\naccount required pam_permit.so\nsession required pam_permit.so\n"
    if os.path.exists("/etc/security/namespace.conf"):
        os.unlink("/etc/security/namespace.conf")
    for what, rule, runs in (
        ("session_err", "session required pam_debug.so open_session=session_err", False), ("perm_denied", "session required pam_debug.so open_session=perm_denied", False),
        ("pam_namespace without its file", "session required pam_namespace.so", False), ("session_err of an optional module", "session optional pam_debug.so open_session=session_err", True),
        ("cred_err", "auth required pam_debug.so auth=success cred=cred_err", True)):
        rules(good + rule + "\n", "sudo")
        if os.path.exists("/t/ran"):
            os.unlink("/t/ran")
        terminal = Terminal(["sudo", "touch", "/t/ran"], 1001)
        status = terminal.status()
        expect(f"sudo {'runs' if runs else 'does not run'} the command after {what}", (status, os.path.exists("/t/ran")) == ((0, True) if runs else (1, False)), f"{status}\n{terminal.said}")


def jobs():
    """The shell that su started can be stopped, and goes on."""
    rules("auth required pam_unix.so\naccount required pam_unix.so\nsession optional pam_unix.so\n")
    terminal = Terminal(["bash", "--norc", "-i"])
    terminal.send("PS1='ann> '\n")
    terminal.wait("ann> '"), terminal.wait("ann> ")
    terminal.send("su bob\n")
    terminal.wait("assword: ")
    terminal.send("good-secret\n")
    time.sleep(0.5)
    terminal.send("PS1='bob> '\n")
    steps = [terminal.wait("bob> '"), terminal.wait("bob> ")]
    terminal.send("sleep 50\n")
    time.sleep(0.5)
    terminal.send("\x1a")
    steps += [terminal.wait("Stopped"), terminal.wait("bob> ")]
    terminal.send("suspend\n")
    steps += [terminal.wait("ann> ")]
    terminal.send("jobs; fg\n")
    steps += [terminal.wait("su bob")]
    time.sleep(0.5)
    terminal.send("id -un; jobs\n")
    steps += [terminal.wait("\r\nbob\r\n"), terminal.wait("sleep 50")]
    terminal.send("kill -9 %1; sleep 0.3; exit\n")
    steps += [terminal.wait("ann> ")]
    expect("a job and the shell of su stop, and go on", all(steps), f"{steps}\n{terminal.said}")
    os.close(terminal.end)


def ends():
    """However a login ends, its shell ends, and the modules close the session, once."""
    put("/t/note", '#!/bin/sh\necho "$PAM_TYPE" >> /t/seen\n', 0o755)
    rules("auth required pam_permit.so\naccount required pam_permit.so\nsession required pam_exec.so /t/note\n")
    for how in ("exit", "hang-up", signal.SIGTERM, signal.SIGHUP):
        put("/t/seen", "")
        terminal = Terminal([f"{OURS}/login", "-f", "ann"], 0)
        time.sleep(0.5)
        terminal.send("stty -echo; echo pid=$$.\n")
        terminal.wait("pid=", 5)
        terminal.wait("pid=", 5)
        shell = int(re.match(r"(\d+)?", terminal.said)[0] or 0)
        terminal.send("exit\n" if how == "exit" else "sleep 48\n")
        time.sleep(0.5)
        if how == "hang-up":
            os.close(terminal.end)
        elif how != "exit":
            os.kill(terminal.pid, how)
        status = os.waitstatus_to_exitcode(os.waitpid(terminal.pid, 0)[1])
        time.sleep(0.2)
        left = run("pgrep -f 'sleep 48'").strip()
        seen = open("/t/seen").read()
        is_good = status == 0 and shell and not os.path.exists(f"/proc/{shell}") and not left and seen == "open_session\nclose_session\n"
        expect(f"a login that ends by {how} closes its session", is_good, f"{status} {shell} {left}\n{seen}{terminal.said}")


def codes():
    """What is on the disk, and when, and who waits for whom."""
    put("/w0/users", f"HOTP/E ann + {KEY}\nHOTP/E bob + {KEY}\n", 0o600)
    file = "/home/ann/.google_authenticator"
    rules("auth required pam_oath.so usersfile=/w0/users\naccount required pam_permit.so\nsession required pam_permit.so\n", "su")
    first = code(bytes.fromhex(KEY), 0)
    waits = Terminal(["su", "bob", "-c", "true"])
    is_asked = waits.wait("`bob': ")
    begun = time.time()
    other = Terminal(["su", "ann", "-c", "true"], 1001)
    other.wait("`ann': ")
    other.send(first + "\n")
    status = other.status()
    expect("nobody waits for a question to somebody else", is_asked and status == 0 and time.time() - begun < 4, f"{status} {other.said}")
    waits.send(first + "\n")
    expect("and the one who was slow gets in too", waits.status() == 0, waits.said)
    again = Terminal(["su", "ann", "-c", "true"], 1001)
    again.wait("`ann': ")
    again.send(first + "\n")
    expect("a code is good once", again.status() == 1, again.said)

    def trace(rule, answer, user="ann"):
        put("/etc/pam.d/t", f"auth required {rule}\n")
        text = run(f"printf 'start t {user}\\nanswer {answer}\\ncall a\\n' | strace -f -y -o /t/trace -e trace=fsync,fdatasync,rename,renameat,renameat2,write,flock {OURS}/examples/pamtry; cat /t/trace")
        found = []
        for line in text.splitlines():
            m = re.search(r"\b(fsync|fdatasync|rename\w*|write)\((.*)\) += (-?\d+)", line)
            if m and m[1] == "write" and re.match(r'1<[^>]*>, "a=', m[2]):
                found.append("answer")
            elif m and m[1].startswith("rename"):
                found.append("rename")
            elif m and m[1].endswith("sync"):
                path = re.search(r"<([^>]*)>", m[2])[1]
                found.append("sync folder" if path in ("/w0", "/home/ann") else "sync file")
        return found, text
    whole = ["sync file", "rename", "sync folder"]
    now = lambda far=0: code(base64.b32decode(LETTERS + "======"), int(time.time()) // 30 + far)
    for name, rule, answers in (("pam_oath", "pam_oath.so usersfile=/w0/users", (code(bytes.fromhex(KEY), 1), "000000")), ("pam_google_authenticator", "pam_google_authenticator.so", (now(), "000000"))):
        put(file, f'{LETTERS}\n" RATE_LIMIT 3 30\n" DISALLOW_REUSE\n" TOTP_AUTH\n', 0o600, 1000)
        right, wrong = [trace(rule, answer) for answer in answers]
        count = 1 if name == "pam_oath" else 2
        steps = [[step for step in found if step != "answer"] for found, _ in (right, wrong)]
        expect(f"{name}: a used code is on the disk before the answer", steps[0] == whole * count and right[0][-1] == "answer" and "a=0" in right[1], right[1])
        expect(f"{name}: a wrong code has the same steps", "a=7" in wrong[1] and [step for step in steps[1] if step != "rename"] == [step for step in whole * count if step != "rename"], wrong[1])

    for user, what in ("ann", "a wrong code"), ("daemon", "a name without a line"):
        text = trace("pam_oath.so usersfile=/w0/users", "000000", user)[1]
        expect(f"pam_oath: {what} never has the lock of the file for all", "a=" in text and "fsync" in text and "flock" not in text, text)

    # Many logins at once, each with a password that is no code, which the rule before has taken. Each
    # one waits a moment before it opens the file again, so all of them have seen it without an attempt.
    slow = ["strace", "-f", "-o", "/dev/null", "-P", file, "-e", "trace=openat", "-e", "inject=openat:delay_enter=300000:when=2+"]
    put(file, f'{LETTERS}\n" RATE_LIMIT 3 30\n" HOTP_COUNTER 1\n', 0o600, 1000)
    put("/etc/pam.d/t", "auth optional pam_unix.so\nauth required pam_google_authenticator.so try_first_pass\n")
    logins = [subprocess.Popen([*slow, f"{OURS}/examples/pamtry"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) for _ in range(50)]
    for login in logins:
        login.stdin.write("start t ann\nanswer no-secret\nanswer 000000\n")
        login.stdin.flush()
    time.sleep(1)
    for login in logins:
        login.stdin.write("call a\n")
        login.stdin.flush()
    said = [login.communicate(timeout=90)[0] for login in logins]
    # Each code that is looked at counts.
    looked = int(re.search(r"HOTP_COUNTER (\d+)", open(file).read())[1]) - 1
    expect("of 50 logins at once no more than the limit have a code looked at", 1 <= looked <= 3 and not any("a=0 " in one for one in said), f"{looked}\n{open(file).read()}{said[0]}")

    # Whoever kills the program has used up the attempt.
    put("/etc/pam.d/t", "auth required pam_google_authenticator.so\n")
    for at in range(1, 5):
        put(file, f'{LETTERS}\n" RATE_LIMIT 3 30\n" DISALLOW_REUSE\n" TOTP_AUTH\n', 0o600, 1000)
        run(f"printf 'start t ann\\nanswer 000000\\ncall a\\n' | strace -f -o /t/trace -e trace=fsync -e inject=fsync:signal=KILL:when={at} {OURS}/examples/pamtry")
        # The first two are those of the note, and its folder.
        noted = re.search(r"RATE_LIMIT 3 30( \d+)?\n", open(file).read())
        expect(f"killed at the sync number {at}, the attempt {'may count' if at == 1 else 'counts'}, and the file is whole", noted and (at == 1 or noted[1]) and "TOTP_AUTH" in open(file).read(), open(file).read())
    said = run(f"printf 'start t ann\\nanswer {now()}\\ncall a\\n' | {OURS}/examples/pamtry")
    expect("the next login works after that", "a=0 " in said, said + open(file).read())


LOGIN = "auth required pam_permit.so\naccount required pam_permit.so\nsession required pam_permit.so\n"


def session(text, prefix="", seconds=3):
    """A login of ann, who runs this text as a script."""
    put("/t/script", text + "\n", 0o755)
    return run(f"(sleep 1; echo 'sh /t/script'; sleep {seconds}; echo exit; sleep 1) | timeout 40 script -qec '{prefix} {OURS}/login -p -f ann' /dev/null").replace("\r", "")


NO_MOUNTS = "setpriv --bounding-set -sys_admin"


def is_gone():
    time.sleep(0.5)
    return not os.path.lexists(FOLDER)


def folders():
    """/run/user/UID as logind(8) has it."""
    rules(LOGIN)
    os.makedirs("/run/sshd", exist_ok=True)
    total = int(re.search(r"MemTotal: +(\d+)", open("/proc/meminfo").read())[1]) // 40 * 4096
    said = session("findmnt -rno FSTYPE,OPTIONS -M $XDG_RUNTIME_DIR; stat -c '%a %u:%g' $XDG_RUNTIME_DIR; df -B1 --output=size,itotal $XDG_RUNTIME_DIR | tail -1")
    row = re.search(r"tmpfs +(\S+)", said)
    is_good = row and {"nosuid", "nodev", "rw"} <= set(row[1].split(",")) and "\n700 1000:1000\n" in said and re.search(rf"\n *{total} +{total // 4096}\n", said)
    expect("it is a file system with a tenth of the memory, and goes", is_good and is_gone(), said)
    said = session("id > $XDG_RUNTIME_DIR/x; ls $XDG_RUNTIME_DIR; findmnt -n -M $XDG_RUNTIME_DIR || echo plain; stat -c '%a %u:%g' $XDG_RUNTIME_DIR", NO_MOUNTS)
    expect("without the right to mount it is a plain folder, and goes", "\nx\n" in said and "\nplain\n700 1000:1000\n" in said and is_gone(), said)

    for prefix, name in (NO_MOUNTS, "a plain folder"), ("", "a file system"):
        run("mkdir -p /run/keep; echo mine > /run/keep/file")
        back = subprocess.Popen(["bash", "-c", f"sleep 2; mkdir {FOLDER}/m && mount --bind /run/keep {FOLDER}/m; mkdir {FOLDER}/away && echo x > {FOLDER}/away/x"])
        said = session("sleep 2; ls $XDG_RUNTIME_DIR/m", prefix, 4)
        back.wait()
        time.sleep(0.5)
        left = run(f"cat /run/keep/file; find {FOLDER}")
        want = "mine\n" + (f"{FOLDER}\n{FOLDER}/m\n{FOLDER}/m/file\n" if prefix else "")
        expect(f"what is mounted in {name} from the same device keeps its files", "\nfile\n" in said and left.replace(f"find: ‘{FOLDER}’: No such file or directory\n", "") == want, said + left)
        run(f"umount {FOLDER}/m; true")
        said = session("ls -A $XDG_RUNTIME_DIR; echo empty")
        expect(f"and the next session has a new one after {name}", "\nempty\n" in said and is_gone(), said + run(f"find {FOLDER}"))

    # Modules that give a session mounts of its own.
    put("/etc/security/namespace.conf", "/p/tmp /p/inst/ user root\n")
    run("mkdir -p /p/tmp; chmod 1777 /p/tmp; mkdir -p /p/inst; chmod 0 /p/inst; mount -t tmpfs p /mnt")
    for rule in ("session required pam_namespace.so", "session required pam_namespace.so mount_private"):
        rules(LOGIN + rule + "\n")
        said = session("touch /p/tmp/x $XDG_RUNTIME_DIR/x; readlink /proc/self/ns/mnt; findmnt -no FSTYPE -M $XDG_RUNTIME_DIR")
        is_own = os.readlink("/proc/self/ns/mnt") not in said and "mnt:[" in said and "\ntmpfs\n" in said
        expect(f"it goes too where a session has mounts of its own: {rule[17:]}", is_own and is_gone() and not os.path.exists("/p/tmp/x"), said + run("findmnt -rn | grep run"))
    rules(LOGIN)

    # Killed after each step.
    os.makedirs(KEPT, exist_ok=True)
    for name, text in (("the folder is there", f"mkdir -m 700 {FOLDER}"), ("the file system is there", f"mkdir -m 700 {FOLDER}; mount -t tmpfs -o mode=700,uid=1000,gid=1000 t {FOLDER}; echo > {FOLDER}/old"), ("nothing is there", "true")):
        run(f"touch {KEPT}/1000; chmod 700 {KEPT}/1000; {text}")
        said = session("echo \"[$(ls -A $XDG_RUNTIME_DIR)]\"; findmnt -no FSTYPE -M $XDG_RUNTIME_DIR")
        expect(f"after a session that was killed when {name}", "\n[]\ntmpfs\n" in said and is_gone(), said + run(f"find {FOLDER}"))

    # A /run without room.
    run("mount -t tmpfs -o size=64k,mode=755 small /run; cat /dev/zero > /run/full")
    said = session("echo ok > $XDG_RUNTIME_DIR/x; cat $XDG_RUNTIME_DIR/x")
    room = os.statvfs("/run").f_bavail
    expect("a /run that is full stops nobody", room == 0 and "\nok\n" in said and is_gone(), said)
    said = session("ls -d $XDG_RUNTIME_DIR", NO_MOUNTS)
    expect("nor a plain folder in it", f"\n{FOLDER}\n" in said and is_gone(), said)
    run("rm /run/full")
    said = session("cat /dev/zero > $XDG_RUNTIME_DIR/x & sleep 1; kill %1; echo; df --output=avail /run | tail -1", seconds=4)
    expect("and a user does not fill it", re.search(r"\n +[1-9]\d*\n", said) and is_gone(), said)
    run("umount -l /run")


def main():
    if not os.path.exists("/.dockerenv"):
        sys.exit(__doc__)
    sys.stdout.reconfigure(line_buffering=True)
    prepare()
    for part in (callers, refusals, jobs, ends, codes, folders):
        if not sys.argv[2:] or part.__name__ in sys.argv[2:]:
            part()
    print(f"{len(WRONG)} wrong")
    return len(WRONG) > 0


if __name__ == "__main__":
    sys.exit(main())
