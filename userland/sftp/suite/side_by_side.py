#!/usr/bin/env python3
"""sftp, scp, sftp-server, ssh-copy-id, and ssh-keyscan: ours among Debian's, and Debian's among ours.

    python3 side_by_side.py FOLDER-OF-OURS

Run this as root in a container that you can throw away: it makes an account, keys, and a server.
It does the same with Debian's programs, then with each of ours in the place of Debian's, and then
with ours alone, and prints where a transcript differs from the first one. A transcript has what the
programs say and which files are there at the end, with their rights, sizes, and times. The folder
needs ssh and sshd too. It needs openssh-client and openssh-server.
"""

import difflib
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

WORK = Path("/work/files-side-by-side")
HOME = Path("/home/una")
PORT = 2298
CLIENTS = ("sftp", "scp", "ssh", "ssh-copy-id", "ssh-keyscan")
THEIRS = {name: f"/usr/bin/{name}" for name in CLIENTS}
THEIRS |= {"sshd": "/usr/sbin/sshd", "sftp-server": "/usr/lib/openssh/sftp-server", "scp at the server": "/usr/bin/scp"}
OLD = "2001-02-03 04:05:06"

BATCH = """\
version
pwd
lpwd
ls
ls -l t
ls -1a t
ls "t/b c"
ls t/[ab]*
cd t
get a
get "b c" new
get b\\ c
get [ab]* .
-get none
-get d
get -r d
get -rp d kept
get -R d kept
put x
put -p "y z"
put x other
-put none
put -r here
put -r here/. there
reput large
reget big
mkdir m
-mkdir m
rename x m/x
-rename none m
ln other hard
ln -s other soft
chmod 600 other
-chmod 9 other
rm hard
-rm none
-rmdir d
rm m/*
rmdir m
lcd here
lpwd
get a
lcd
@pwd
-@cd none
!echo shell
-!false
-nonsense
-ls "a
# a comment
bye
pwd
"""


def sh(*command, **more):
    return subprocess.run([str(word) for word in command], check=True, **more)


class Lab:
    def __init__(self, programs):
        self.programs = programs
        self.said = []
        shutil.rmtree(WORK / "bin", ignore_errors=True)
        (WORK / "bin").mkdir()
        for name in CLIENTS:
            (WORK / "bin" / name).symlink_to(programs[name])
        # What a login finds.
        shutil.rmtree(WORK / "there", ignore_errors=True)
        (WORK / "there").mkdir()
        (WORK / "there/scp").symlink_to(programs["scp at the server"])
        (WORK / "there/ssh").symlink_to(programs["ssh"])
        self.server = subprocess.Popen(
            [programs["sshd"], "-D", "-f", WORK / "sshd_config", "-o", f"Subsystem sftp {programs['sftp-server']}"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        time.sleep(0.5)

    def end(self):
        self.server.terminate()
        self.server.wait()

    def fresh(self):
        """The same files at both ends."""
        for place in (WORK / "here", HOME / "t", HOME / "o"):
            shutil.rmtree(place, ignore_errors=True)
        there, here = HOME / "t", WORK / "here"
        (there / "d/sub").mkdir(parents=True)
        (here / "here/sub").mkdir(parents=True)
        for path, text in (("a", "a\n"), ("b c", "blank\n"), ("*x", "star\n"), ("d/1", "1\n"), ("d/sub/s", "s\n"), ("no", "no\n"), ("large", "x" * 1000)):
            (there / path).write_text(text)
        for path, text in (("x", "x\n"), ("y z", "y\n"), ("here/1", "one\n"), ("here/sub/2", "two\n"), ("big", "\0" * 1000)):
            (here / path).write_text(text)
        (there / "big").write_bytes(bytes(3_000_000))
        (here / "large").write_text("x" * 2_000_000)
        (there / "d/ln").symlink_to("1")
        (here / "here/ln").symlink_to("1")
        (there / "d/1").chmod(0o640)
        (there / "d/sub").chmod(0o500)
        (here / "y z").chmod(0o751)
        sh("chown", "-R", "una:", there)
        sh("chown", "root:", there / "no")
        (there / "no").chmod(0o600)
        for path in [*there.rglob("*"), *here.rglob("*")]:
            sh("touch", "-h", "-d", OLD, path)

    def run(self, name, *words, text="", config=True):
        done = subprocess.run(
            [name, *(["-F", str(WORK / "config")] if config else []), *words],
            cwd=WORK / "here",
            env={"PATH": f"{WORK}/bin:/usr/bin:/bin", "HOME": "/root", "TZ": "UTC"},
            input=text,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            errors="backslashreplace",
        )
        self.said += [f"$ {name} {' '.join(words)}", *done.stdout.splitlines(), f"= {done.returncode}"]

    def files(self):
        for place in (WORK / "here", HOME / "t", HOME / "o"):
            for path in sorted(place.rglob("*")) if place.exists() else []:
                state = path.lstat()
                when = "old" if state.st_mtime < 1_000_000_000 else "new"
                self.said.append(f"{path} {state.st_mode:o} {state.st_uid} {0 if path.is_dir() else state.st_size} {when}")


def copies(lab):
    lab.fresh()
    (HOME / "o").mkdir()
    sh("chown", "una:", HOME / "o")
    for words in (
        ["h:t/a", "."], ["h:t/a", "h:t/big", "."], ["h:t/b c", "one"], ["h:t/\\*x", "."], ["h:t/[ab]*", "into"],
        ["-r", "h:t/d", "."], ["-rp", "h:t/d", "exact"], ["-r", "h:t/d/.", "exact"], ["h:t/none", "h:t/a", "."],
        ["h:t/no", "."], ["h:~/t/a", "two"], ["h:~una/t/a", "three"], ["x", "h:o"], ["-p", "y z", "h:o/named"],
        ["x", "y z", "h:o"], ["x", "y z", "h:o/made"], ["-r", "here", "h:o"], ["-rp", "here", "h:o/exact"],
        ["-r", "here/.", "h:o"], ["none", "h:o"], ["h:t/a", "h:o/copy"], ["-3", "-r", "h:t/d", "h:o/tree"],
        ["-q", "-l", "100000", "-C", "large", "h:o"], ["x", "h:o/large"], ["scp://una@h:2298/t/b%20c", "four"],
        ["x", "local"], ["x", "x"], ["-r", "here", "copied"], ["x", "x", "none"],
    ):  # fmt: skip
        lab.run("scp", *words)
    lab.files()


def older_copies(lab):
    lab.fresh()
    (HOME / "o").mkdir()
    sh("chown", "una:", HOME / "o")
    for words in (
        ["h:t/a", "."], ["-p", "h:t/a", "h:t/big", "."], ["h:t/b\\ c", "one"], ["h:t/[ab]*", "."], ["h:t/{a,no,b*}", "."],
        ["-r", "h:t/d", "."], ["-rp", "h:t/d", "exact"], ["-r", "h:t/d", "exact"], ["-r", "h:t/d/.", "exact"],
        ["h:t/none", "h:t/a", "."], ["h:t/d", "."], ["h:~/t/a", "two"], ["h:~una/t/a", "x"], ["h:t/a", "h:t/big", "none"],
        ["x", "h:o"], ["-p", "y z", "h:o/named"], ["x", "y z", "h:o"], ["x", "y z", "h:o/none"], ["-r", "here", "h:o"],
        ["-rp", "here", "h:o/exact"], ["-r", "here/.", "h:o"], ["here", "h:o"], ["none", "h:o"], ["none", "x", "h:o"],
        ["x", "h:o/none/x"], ["-d", "x", "h:o/x"], ["h:t/a", "h:o/copy"], ["-3", "-r", "h:t/d", "h:o/tree"], ["h:t/none", "h:o/copy"],
        ["-q", "-l", "100000", "-C", "large", "h:o"], ["x", "h:o/large"], ["scp://una@h:2298/t/b%5C%20c", "four"],
    ):  # fmt: skip
        lab.run("scp", "-O", *words)
    for words in (
        ["h:t/a", "h:o/across"], ["-rp", "h:t/d", "h:t/b", "h:o"], ["-r", "h:t/d", "h:t/a", "h:o"], ["h:t/none", "h:o"],
        ["h:t/a", "h:"], ["-O", "h:t/a", "h:o/old"], ["h:t/a", "scp://h:22/o"], ["h:t/a", "five"], ["x", "h:o/six"],
    ):  # fmt: skip
        lab.run("scp", "-R", *words)
    lab.files()


def commands(lab):
    lab.fresh()
    lab.run("sftp", "-b", "-", "h", text=BATCH)
    lab.files()
    lab.fresh()
    lab.run("sftp", "h", text="get t/a\nget t/none\nput x t/x\nrm t/x\ncd t\ncd none\n")
    lab.run("sftp", "h:t/a")
    lab.run("sftp", "-r", "h:t/d", "tree")
    lab.run("sftp", "h:t/none")
    lab.run("sftp", "-b", "-", "h", text="pwd\nget none\npwd\n")
    lab.run("sftp", "-q", "-D", lab.programs["sftp-server"], text="ls\n")
    lab.files()


def copied_keys(lab):
    """The first of them finds the key there. With one that is not there, ours differs: the key that
    logs in is in the configuration, and Debian's takes that for the other one."""
    lab.fresh()
    own = HOME / ".ssh/authorized_keys"
    first = own.read_bytes()
    new = str(WORK / "new")
    for words in (
        ["-i", str(WORK / "key"), "h"], ["-n", "-f", "-i", new, "h"], ["-f", "-i", new, "h"], ["-sf", "-i", new, "h"],
        ["-t", "o/a b/keys", "-f", "-i", new, "h"], ["-t", "o/keys", "-sf", "-i", new, "h"],
        ["-p", str(PORT), "-sf", "-i", new, "h"],
    ):  # fmt: skip
        # Neither file ends its last line.
        own.write_bytes(first.strip())
        start = len(lab.said)
        lab.run("ssh-copy-id", *words)
        # Debian's shows what its sftp does, leaves the key out of its advice with -f, and names the port first.
        shown = [line for line in lab.said[start:] if not re.match(r'sftp> |File "|remote mkdir', line)]
        shown = [re.sub(r"^(Now try .*) -i (/\S+ )?", r"\1 ", line) for line in shown]
        lab.said[start:] = [re.sub(r"(-F \S+) (-P \S+)", r"\2 \1", line) for line in shown]
        lab.said += own.read_text().splitlines()
    lab.files()
    own.write_bytes(first)


def host_keys(lab):
    for words in (
        ["127.0.0.1"], ["127.0.0.1/32"], ["127.0.0.1 a,b"], ["-t", "ed25519", "127.0.0.1"], ["-t", "rsa", "127.0.0.1"], ["-D", "127.0.0.1"],
        ["-c", "-t", "ed25519", "127.0.0.1"], ["none.invalid,127.0.0.1"],
    ):  # fmt: skip
        start = len(lab.said) + 1
        lab.run("ssh-keyscan", "-p", str(PORT), *words, config=False)
        # Debian's says the same for each kind of key, in the order in which the answers came.
        lab.said[start:] = sorted(set(lab.said[start:]))


def clean(line):
    """What differs by its words or by its time alone, and not by what was done."""
    line = re.sub(r"\b[A-Z][a-z]{2} [ 0-9]\d (\d\d:\d\d| \d{4})", "DATE", line)
    line = re.sub(r"\r", "", line).replace(str(HOME) + "/", "")
    line = re.sub(r"SSH-2\.0-.*", "SSH-2.0", re.sub(r"^/\S+/(ssh-copy-id: )", r"\1", line))
    failed = re.search(r"No such file|not found|Permission denied|not a regular file|no such user|Failure|same file|Not a dir", line)
    if failed and not line.startswith("/"):
        return "FAILED"
    return re.sub(r"^(Entering .*)/$", r"\1", line)


def transcript(programs):
    lab = Lab(programs)
    try:
        copies(lab)
        older_copies(lab)
        commands(lab)
        copied_keys(lab)
        host_keys(lab)
    finally:
        lab.end()
    lines = [clean(line) for line in lab.said]
    # One program has a second line for the same failure.
    return [line for at, line in enumerate(lines) if not (line == "FAILED" and at and lines[at - 1] == "FAILED") and not line.startswith("scp: failed to upload")]


def main():
    ours = Path(sys.argv[1]).resolve()
    ours = {name: str(ours / name.split()[0]) for name in THEIRS}
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    Path("/run/sshd").mkdir(exist_ok=True)
    if subprocess.run(["id", "una"], capture_output=True).returncode:
        sh("useradd", "-m", "una")
    sh("usermod", "-p", "*", "una")
    for name in ("host", "key", "new"):
        sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", WORK / name)
    (HOME / ".ssh").mkdir(mode=0o700, exist_ok=True)
    shutil.copy(WORK / "key.pub", HOME / ".ssh/authorized_keys")
    sh("chown", "-R", "una:", HOME)
    kind, key, *_ = (WORK / "host.pub").read_text().split()
    (WORK / "known").write_text(f"[127.0.0.1]:{PORT} {kind} {key}\n")
    (WORK / "config").write_text(
        f"Host h\n HostName 127.0.0.1\n Port {PORT}\n User una\n IdentityFile {WORK}/key\n IdentitiesOnly yes\n UserKnownHostsFile {WORK}/known\n"
    )
    # The account reaches its own computer too, for -R.
    shutil.copy(WORK / "key", HOME / ".ssh/key")
    (HOME / ".ssh/config").write_text((WORK / "config").read_text().replace(f"{WORK}/key", str(HOME / ".ssh/key")))
    sh("chown", "-R", "una:", HOME / ".ssh")
    (WORK / "sshd_config").write_text(f"Port {PORT}\nListenAddress 127.0.0.1\nHostKey {WORK}/host\nPidFile none\nPasswordAuthentication no\nPerSourcePenalties no\nSetEnv PATH={WORK}/there:/usr/bin:/bin\n")
    first = transcript(THEIRS)
    print(f"Debian's: {len(first)} lines")
    different = False
    for name, programs in [*((name, THEIRS | {name: ours[name]}) for name in THEIRS), ("all", ours)]:
        lines = list(difflib.unified_diff(first, transcript(programs), "Debian's", f"ours: {name}", lineterm="", n=2))
        print("\n".join(lines) if lines else f"ours: {name}: the same")
        different |= bool(lines)
    return different


if __name__ == "__main__":
    sys.exit(main())
