"""What useradd, usermod, and userdel do outside /etc, which only root can see.

Run as root in a throwaway container, with the directory of the standalone
binaries as the first argument.
"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

bins = Path(sys.argv[1]).resolve()
assert os.geteuid() == 0, "this needs root"


def ids(path):
    status = os.lstat(path)
    return status.st_uid, status.st_gid


with tempfile.TemporaryDirectory(dir="/") as temp:
    root = Path(temp)
    root.chmod(0o755)

    def put(name, data, owner=(0, 0), mode=0o644):
        path = root / name
        for part in reversed(path.parents):
            if not part.exists():
                part.mkdir()
                part.chmod(0o755)
        path.write_bytes(data)
        os.chown(path, *owner)
        path.chmod(mode)
        return path

    def run(tool, *args, status=0, says=b""):
        result = subprocess.run([bins / tool, "-R", root, *args], capture_output=True, check=False)
        assert result.returncode == status, (tool, args, result)
        assert says in result.stderr, (tool, args, result)

    put("etc/passwd", b"root:x:0:0::/root:/bin/sh\n")
    put("etc/shadow", b"root:*:1::::::\n", mode=0o600)
    put("etc/group", b"root:x:0:\nmail:x:8:\ncrew:x:1500:\n")
    put("etc/gshadow", b"root:*::\nmail:*::\ncrew:!::\n", mode=0o600)
    put("etc/subuid", b"# kept\nother:100000:65536\n")
    put("etc/subgid", b"")
    put("etc/default/useradd", b"CREATE_MAIL_SPOOL=yes\n")
    put("bin/sh", b"", mode=0o755)
    (root / "var/mail").mkdir(parents=True)
    os.chown(root / "var/mail", 0, 8)
    (root / "var/mail").chmod(0o2775)
    failures = put("var/log/faillog", b"\1" * 32 * 1003)

    # A skeleton of files, a link of its own, and a link into itself.
    put("skel/dir/file", b"text")
    os.symlink("dir/file", root / "skel/near")
    os.symlink("/skel/dir", root / "skel/far")
    run("useradd", "-m", "-k", "/skel", "-b", "/srv/people", "-u", "1000", "u")
    home = root / "srv/people/u"
    assert (home / "dir/file").read_bytes() == b"text"
    assert os.readlink(home / "near") == "dir/file"
    assert os.readlink(home / "far") == "/srv/people/u/dir"
    assert ids(home / "far") == ids(home) == (1000, 1000)
    assert ids(home.parent) == (0, 0) and home.stat().st_mode & 0o777 == 0o700
    mailbox = root / "var/mail/u"
    assert ids(mailbox) == (1000, 8) and mailbox.stat().st_mode & 0o777 == 0o660
    assert (root / "etc/subuid").read_bytes() == b"# kept\nother:100000:65536\nu:165536:65536\n"
    assert (root / "etc/subgid").read_bytes() == b"u:100000:65536\n"
    entry = 32 * 1000
    assert failures.read_bytes() == b"\1" * entry + bytes(32) + b"\1" * 64
    run("useradd", "-l", "-u", "1001", "keeps")
    assert failures.read_bytes().count(0) == 32

    # New IDs reach the files of the old ones, and nothing through a link.
    outside = put("outside", b"", owner=(1000, 1000))
    os.symlink(outside, home / "out")
    os.symlink(root / "etc/shadow", home / "dir/shadow")
    os.lchown(home / "dir/shadow", 1000, 1000)
    foreign = put("srv/people/u/dir/foreign", b"", owner=(0, 1000))
    run("usermod", "-u", "1700", "-g", "crew", "u")
    for path in (home, home / "dir", home / "dir/file", home / "dir/shadow"):
        assert ids(path) == (1700, 1500), path
    assert ids(foreign) == (0, 1500) and ids(outside) == (1000, 1000)
    assert ids(root / "etc/shadow") == (0, 0) and ids(mailbox) == (1700, 8)
    assert home.stat().st_mode & 0o777 == 0o700
    # A home that is not the user's stays as it is.
    os.chown(home, 1234, 1500)
    run("usermod", "-u", "1701", "u")
    assert ids(home / "dir") == (1700, 1500) and ids(home) == (1234, 1500)
    os.chown(home, 1701, 1500)

    run("usermod", "-l", "v", "u")
    assert not mailbox.exists() and (root / "var/mail/v").exists()
    (root / "etc/subuid").write_bytes(b"other:100000:65536\nv:165536:65536")
    run("usermod", "-V", "165540-165549", "-v", "300000-300009", "v")
    split = b"other:100000:65536\nv:165536:4\nv:165550:65522\nv:300000:10\n"
    assert (root / "etc/subuid").read_bytes() == split
    run("userdel", "-r", "v")
    assert (root / "etc/subuid").read_bytes() == b"other:100000:65536\n"
    assert not home.exists() and not (root / "var/mail/v").exists()

    # A mailbox name that somebody else took is not given away.
    os.symlink(root / "etc/shadow", root / "var/mail/w")
    run("useradd", "-u", "1002", "w")
    run("usermod", "-u", "1003", "w", says=b"mailbox did not change")
    assert ids(root / "etc/shadow") == (0, 0)
print("ok")
