"""What chfn and chsh ask a user about the own account, on a terminal, and what
chage and expiry tell that user.

Run as root in a throwaway container, with the directory of the standalone
binaries as the first argument. The answers are those of the original there.
"""
import os
from pathlib import Path
import pty
import shutil
import subprocess
import sys
import tempfile

bins = Path(sys.argv[1]).resolve()
assert os.geteuid() == 0, "this needs root"
passwd, defs = Path("/etc/passwd"), Path("/etc/login.defs")
kept = {path: path.read_bytes() for path in (passwd, defs, Path("/etc/shadow"), Path("/etc/group"), Path("/etc/gshadow"))}

with tempfile.TemporaryDirectory(dir="/") as temp:
    Path(temp).chmod(0o755)
    for tool in ("chfn", "chsh", "chage"):
        shutil.copy(bins / tool, temp)
        Path(temp, tool).chmod(0o4755)

    def ask(tool, *args, says=()):
        """Run the tool as the user, and answer each question in turn."""
        child, terminal = pty.fork()
        if child == 0:
            os.setgid(4242)
            os.setgroups([])
            os.setuid(4242)
            os.execl(f"{temp}/{tool}", tool, *args)
        seen, answers = b"", [b"Pass9word", *says]
        while True:
            try:
                data = os.read(terminal, 4096)
            except OSError:
                data = b""
            if not data:
                break
            seen += data
            if answers and seen.endswith(b": "):
                os.write(terminal, answers.pop(0) + b"\n")
        os.close(terminal)
        return os.waitstatus_to_exitcode(os.waitpid(child, 0)[1]), seen

    def restrict(fields):
        lines = [line for line in kept[defs].splitlines() if not line.startswith(b"CHFN_RESTRICT")]
        defs.write_bytes(b"\n".join([*lines, b"CHFN_RESTRICT " + fields]) + b"\n")

    def account(profile, shell):
        lines = [line for line in passwd.read_bytes().splitlines(True) if not line.startswith(b"asked:")]
        passwd.write_bytes(b"".join(lines) + b"asked:x:4242:4242:%s:/:%s\n" % (profile, shell))

    def row():
        own, = [line for line in passwd.read_bytes().splitlines() if line.startswith(b"asked:")]
        return own.split(b":")[4], own.split(b":")[6]

    try:
        subprocess.run([bins / "useradd", "-u", "4242", "asked"], check=True)
        subprocess.run([bins / "chpasswd"], input=b"asked:Pass9word\n", check=True)
        for fields, answers, profile, shown in (
            (b"frwh", [b"A", b"", b" ", b"4"], b"A,R,,4,O,P", b"Full Name [N]: "),
            (b"rwh", [b"", b"3", b"4"], b"N,R,3,4,O,P", b"Full Name: N\r\n"),
            (b"yes", [b"9", b"", b""], b"N,9,W,H,O,P", b"Full Name: N\r\n"),
            (b"h", [b"5"], b"N,R,W,5,O,P", b"Work Phone: W\r\n\tHome Phone [H]: "),
        ):
            restrict(fields)
            account(b"N,R,W,H,O,P", b"/bin/sh")
            status, seen = ask("chfn", says=answers)
            assert status == 0 and shown in seen and b"Other" not in seen, seen
            assert row() == (profile, b"/bin/sh"), (fields, row())
        restrict(b"rwh")
        for refused in (["-f", "X"], ["-o", "X"]):
            before = passwd.read_bytes()
            status, seen = ask("chfn", *refused)
            assert status == 1 and b"Permission denied." in seen and passwd.read_bytes() == before, seen

        # Set-user-ID root first, and then set-group-ID shadow, as Debian installs them.
        for tool in ("root", "shadow"):
            if tool == "shadow":
                for name in ("chage", "expiry"):
                    shutil.copy(bins / name, temp)
                    shutil.chown(f"{temp}/{name}", group="shadow")
                    Path(temp, name).chmod(0o2755)
                shutil.chown("/etc/shadow", group="shadow")
                Path("/etc/shadow").chmod(0o640)
            for args, status, said in (
                (["-l", "asked"], 0, b"Password expires"),
                (["-l", "root"], 1, b"chage: Permission denied."),
                (["-l", "nobody-here"], 1, b"user 'nobody-here' does not exist in /etc/passwd"),
                (["-E", "1", "asked"], 1, b"chage: "),
            ):
                result, seen = ask("chage", *args)
                assert result == status and said in seen, (tool, args, seen)
        # Root can name another tree through the set-group-ID program too.
        subprocess.run([f"{temp}/chage", "-R", "/", "-l", "asked"], check=True, stdout=subprocess.DEVNULL)
        for change, status in ((["-M", "99999"], 0), (["-d", "0"], 1), (["-d", "1", "-M", "9", "-I", "9"], 2), (["-E", "1"], 3)):
            subprocess.run([bins / "chage", *change, "asked"], check=True)
            assert ask("expiry", "-c")[0] == status, change
        # The rules of chsh in pam.d(5) let nobody in whose account has expired.
        subprocess.run([bins / "chage", "-E", "-1", "-I", "-1", "-M", "99999", "-d", "20000", "asked"], check=True)

        for shell, answer, status, after, shown in (
            (b"/bin/sh", b"/bin/bash", 0, b"/bin/bash", b"Login Shell [/bin/sh]: "),
            (b"/bin/bash", b"", 0, b"/bin/bash", b"Login Shell [/bin/bash]: "),
            (b"/bin/sh", b"/bin/nope", 1, b"/bin/sh", b"/bin/nope is an invalid shell"),
            (b"/bin/odd", b"/bin/bash", 1, b"/bin/odd", b"You may not change the shell for 'asked'."),
        ):
            account(b"", shell)
            result, seen = ask("chsh", says=[answer])
            assert result == status and shown in seen, seen
            assert row() == (b"", after), row()
    finally:
        for path, data in kept.items():
            path.write_bytes(data)
print("ok")
