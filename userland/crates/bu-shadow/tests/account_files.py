"""What useradd, adduser, usermod, and userdel do outside /etc, which only root
can see.

Run as root in a throwaway container that has the LINUX_IMMUTABLE and SYS_ADMIN
capabilities and can use a loop device, with the directory of the standalone
binaries as the first argument.
"""
import contextlib
import fcntl
import os
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import sys
import tempfile

bins = Path(sys.argv[1]).resolve()
assert os.geteuid() == 0, "this needs root"


def ids(path):
    status = os.lstat(path)
    return status.st_uid, status.st_gid


def immutable(path, on):
    """Set or clear the flag that chattr(1) calls i."""
    get, change, flag = 0x80086601, 0x40086602, 0x10
    with path.open("rb") as file:
        flags, = struct.unpack("i4x", fcntl.ioctl(file, get, bytes(8)))
        fcntl.ioctl(file, change, struct.pack("i4x", flags | flag if on else flags & ~flag))


# Swap a directory of the home for a link to another place, over and over.
SWAP = """
import os
while True:
    for old, new in (("inner", "aside"), ("link", "inner"), ("inner", "link"), ("aside", "inner")):
        try:
            os.rename(old, new)
        except OSError:
            pass
"""


@contextlib.contextmanager
def swapping(user, group, folder):
    with subprocess.Popen([sys.executable, "-c", SWAP], user=user, group=group, extra_groups=(), cwd=folder) as swap:
        try:
            yield swap
        finally:
            swap.kill()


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
        result = subprocess.run([bins / tool, "-R", root, *args], capture_output=True, check=False,
                                stdin=subprocess.DEVNULL, start_new_session=True)
        assert result.returncode == status, (tool, args, result)
        assert says in result.stderr, (tool, args, result)
        return result.stderr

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

    # A file that cannot change is named, the others change, and the account has
    # its new IDs.
    run("useradd", "-m", "-k", "/skel", "-u", "1100", "x")
    home = root / "home/x"
    immutable(home / "dir/file", True)
    try:
        run("usermod", "-u", "1101", "x", status=12, says=b"/home/x/dir/file: ")
    finally:
        immutable(home / "dir/file", False)
    assert ids(home / "dir/file") == (1100, 1100)
    for path in (home, home / "dir", home / "far", home / "near"):
        assert ids(path) == (1101, 1100), path
    assert home.stat().st_mode & 0o777 == 0o700
    assert b"\nx:x:1101:1100:" in (root / "etc/passwd").read_bytes()

    # A process of the user cannot lead the change to files outside the home.
    prey = put("prey/file", b"", owner=(0, 1500))
    os.symlink(prey.parent, home / "link")
    os.lchown(home / "link", 1101, 1100)
    (home / "inner").mkdir()
    for path in (home / "inner", *(put(f"home/x/inner/{name}", b"") for name in ("file", "more"))):
        os.chown(path, 1101, 1100)
    for part in (root, root / "home"):
        assert part.stat().st_mode & 0o7777 == 0o755
    with swapping(1101, 1100, home) as swap:
        for _ in range(40):
            run("usermod", "-g", "crew", "x")
            os.chown(prey, 0, 1500)
            run("usermod", "-g", "x", "x")
            assert ids(prey) == (0, 1500) and swap.poll() is None

    # A usermod that is killed while it changes the files leaves a home that opens.
    many = home / "many"
    many.mkdir()
    for path in (many, *(many / str(name) for name in range(3000))):
        path.touch()
        os.chown(path, 1101, 1100)
    with subprocess.Popen([bins / "usermod", "-R", root, "-u", "1102", "x"], stdin=subprocess.DEVNULL) as killed:
        while ids(home)[0] == 1101:
            assert killed.poll() is None
        killed.kill()
    owners = {ids(path)[0] for path in (home, many, *many.iterdir())}
    assert owners == {1101, 1102} and home.stat().st_mode & 0o777 == 0o700, owners
    assert b"\nx:x:1102:1100:" in (root / "etc/passwd").read_bytes()

    # A home below a link of root is as good as another.
    (root / "srv/homes").mkdir()
    os.symlink("/srv/homes", root / "linked")
    run("useradd", "-m", "-k", "/skel", "-b", "/linked", "-u", "1300", "l")
    home = root / "srv/homes/l"
    assert (home / "dir/file").read_bytes() == b"text"
    run("usermod", "-u", "1301", "-g", "crew", "l")
    for path in (home, home / "dir", home / "dir/file", home / "near"):
        assert ids(path) == (1301, 1500), path
    # So is one below a directory of the user, or one that all can write.
    for number, (owner, mode) in enumerate(((1301, 0o755), (0, 0o777)), 1302):
        os.chown(home.parent, owner, 0)
        home.parent.chmod(mode)
        run("usermod", "-u", str(number), "l")
        assert ids(home / "dir/file") == ids(home) == (number, 1500)
    os.chown(home.parent, 0, 0)
    home.parent.chmod(0o755)
    # The original changes nothing in a home that is a link itself, and says so.
    os.symlink("l", home.parent / "link")
    run("usermod", "-d", "/linked/link", "l")
    run("usermod", "-u", "1310", "l", status=12, says=b"/srv/homes/link: not a directory")
    assert ids(home) == (1303, 1500)
    run("usermod", "-u", "1303", "-d", "/linked/l", "l")

    # The user of the directory above cannot put another place in that of the home.
    space = root / "space"
    (space / "inner").mkdir(parents=True)
    os.symlink(prey.parent, space / "link")
    for path in (prey.parent, space, space / "inner"):
        os.chown(path, 1303, 1500)
    run("usermod", "-d", "/space/inner", "l")
    with swapping(1303, 1500, space) as swap:
        for _ in range(40):
            for group in ("x", "crew"):
                done = subprocess.run([bins / "usermod", "-R", root, "-g", group, "l"], capture_output=True, check=False)
                assert done.returncode in (0, 12), done
            assert ids(prey) == (0, 1500) and swap.poll() is None
    run("usermod", "-d", "/linked/l", "-g", "crew", "l")

    # usermod -m copies a home to another file system, and removes the old one.
    run("useradd", "-u", "1320", "-g", "crew", "-m", "-k", "/skel", "-d", "/srv/homes/m", "m")
    far = root / "far"
    far.mkdir()
    # Not each tmpfs has ACLs.
    disk = root / "disk"
    with disk.open("wb") as file:
        file.truncate(3 << 20)
    subprocess.run(["mkfs.ext2", "-q", "-F", disk], check=True, capture_output=True)
    subprocess.run(["mount", "-o", "loop", disk, far], check=True)
    (far / "lost+found").rmdir()
    try:
        old = root / "srv/homes/m"
        os.link(old / "dir/file", old / "again")
        os.setxattr(old / "dir/file", "trusted.kind", b"v")
        os.setxattr(old / "dir", "trusted.kind", b"v")
        # An ACL that lets the group 8 read.
        rows = ((1, 6, -1), (4, 4, -1), (8, 4, 8), (16, 4, -1), (32, 0, -1))
        rules = struct.pack("<I", 2) + b"".join(struct.pack("<HHi", *row) for row in rows)
        os.setxattr(old / "dir/file", "system.posix_acl_access", rules)
        os.mkfifo(old / "pipe", 0o620)
        with socket.socket(socket.AF_UNIX) as made:
            made.bind(str(old / "socket"))
        os.mknod(old / "null", 0o020666, os.makedev(1, 3))
        os.symlink(root / "etc/shadow", old / "away")
        put("srv/homes/m/tool", b"text", owner=(1320, 0), mode=0o6755)
        for path in (old / "pipe", old / "away", old / "again"):
            os.lchown(path, 1320, 1500)
        for number, path in enumerate(sorted(old.rglob("*"), reverse=True) + [old]):
            os.utime(path, (number, 10**9 + number), follow_symlinks=False)

        def tree(top):
            """Everything about each file below a directory that a copy keeps."""
            found = {}
            for path in [top, *top.rglob("*")]:
                status = path.lstat()
                text = os.readlink(path) if path.is_symlink() else path.read_bytes() if path.is_file() else None
                names = [name for name in os.listxattr(path, follow_symlinks=False) if name != "security.selinux"]
                more = {name: os.getxattr(path, name, follow_symlinks=False) for name in names}
                links = 0 if path.is_dir() else status.st_nlink
                found[path.relative_to(top)] = (status.st_mode, status.st_uid, status.st_gid, status.st_mtime_ns,
                                                status.st_rdev, links, text, more)
            return found

        def homes():
            return [line.split(b":")[5] for line in (root / "etc/passwd").read_bytes().splitlines()
                    if line.startswith(b"m:")]

        before = tree(old)
        assert len(before[Path("dir/file")][-1]) == 2 and before[Path("tool")][0] & 0o7777 == 0o6755
        # Without room for all of it, everything stays as it was.
        big = put("srv/homes/m/big", b"\1" * (4 << 20))
        run("usermod", "-m", "-d", "/far/m", "m", status=12, says=b"big: No space left on device")
        assert not list(far.iterdir()) and homes() == [b"/srv/homes/m"]
        big.unlink()
        os.utime(old, (1, before[Path(".")][3] / 10**9))
        assert tree(old) == before
        # What is mounted in it does not move.
        subprocess.run(["mount", "--bind", prey.parent, old / "dir"], check=True)
        try:
            run("usermod", "-m", "-d", "/far/m", "m", status=12, says=b"/srv/homes/m/dir is a mount point")
            # Without /proc nobody knows that.
            script = 'umount -l /proc && exec "$@"'
            result = subprocess.run(["unshare", "-m", "sh", "-c", script, "sh", bins / "usermod", "-R", root, "-m",
                                     "-d", "/far/m", "m"], capture_output=True, check=False)
            assert result.returncode == 12 and b"cannot tell what is mounted in " in result.stderr, result
            assert prey.exists() and not list(far.iterdir()) and homes() == [b"/srv/homes/m"]
        finally:
            subprocess.run(["umount", old / "dir"], check=True)
        assert tree(old) == before and prey.exists() and not list(far.iterdir())
        # New IDs and a new name go with it. An ACL that the new place gives to
        # everything in it does not.
        given = struct.pack("<I", 2) + b"".join(struct.pack("<HHi", *row) for row in (
            (1, 7, -1), (4, 0, -1), (8, 7, 8), (16, 7, -1), (32, 0, -1)))
        os.setxattr(far, "system.posix_acl_default", given)
        run("usermod", "-m", "-d", "/far/n", "-l", "n", "m")
        os.removexattr(far, "system.posix_acl_default")
        assert not old.exists() and tree(root / "far/n") == before
        run("usermod", "-m", "-d", "/srv/homes/m", "-l", "m", "-u", "1321", "n")
        after = {name: (entry[0], {1320: 1321}.get(entry[1], entry[1]), *entry[2:]) for name, entry in before.items()}
        now = tree(old)
        assert not list(far.iterdir()) and now.keys() == after.keys()
        for name in now:
            # The new owner takes the set-ID bits away.
            assert now[name][1:] == after[name][1:], (name, now[name], after[name])
        # A file that cannot go stays, and the account has its new home.
        immutable(old / "again", True)
        try:
            run("usermod", "-m", "-d", "/far/m", "m", says=b"m/again: Operation not permitted")
        finally:
            immutable(old / "again", False)
        assert homes() == [b"/far/m"] and (far / "m/again").read_bytes() == b"text"
        assert sorted(path.name for path in old.iterdir()) == ["again", "dir"] and ids(old) == (1321, 1500)
        run("userdel", "-r", "m")
    finally:
        subprocess.run(["umount", far], check=True)

    # userdel -r and deluser --remove-home leave what is somebody else's by a
    # bind mount, whose names say nothing. The account and its mailbox stay too.
    run("useradd", "-u", "1400", "-d", "/other", "other")
    (home / "deep/er").mkdir(parents=True)
    (home / "deep/er/precious").touch()
    (root / "other").mkdir()
    (root / "other/precious").touch()
    for source, target in ((home, "other"), (home / "deep/er", "other"), (root / "other", "srv/homes/l/deep/er")):
        subprocess.run(["mount", "--bind", source, root / target], check=True)
        try:
            run("userdel", "-r", "l", status=1, says=b"shared home: user 'other' has a home in ")
            run("deluser", "--remove-home", "l", status=82, says=b"shared home: user 'other' has a home in ")
        finally:
            subprocess.run(["umount", root / target], check=True)
        assert (home / "deep/er/precious").exists() and (root / "other/precious").exists()
        assert (root / "var/mail/l").exists() and b"\nl:" in (root / "etc/passwd").read_bytes()
    # Any other directory that has another name too stays as well, in the home and in
    # its place.
    (root / "other/part").mkdir()
    (root / "other/part/precious").touch()
    os.chown(root / "other/part", 1303, 1500)
    for target in ("srv/homes/l/deep/er", "srv/homes/l"):
        subprocess.run(["mount", "--bind", root / "other/part", root / target], check=True)
        try:
            run("userdel", "-r", "l", status=1, says=b"%s is a mount point" % bytes(root / target))
        finally:
            subprocess.run(["umount", root / target], check=True)
        assert (root / "other/part/precious").exists() and b"\nl:" in (root / "etc/passwd").read_bytes()
    # So does a whole file system that is mounted elsewhere first.
    data = root / "srv/data"
    data.mkdir()
    subprocess.run(["mount", "-t", "tmpfs", "-o", "uid=1303", "none", data], check=True)
    subprocess.run(["mount", "--bind", data, home], check=True)
    try:
        (data / "precious").touch()
        for tool, option, status in (("userdel", "-r", 1), ("deluser", "--remove-home", 82)):
            run(tool, option, "l", status=status, says=b"%s is a mount point" % bytes(home))
        run("usermod", "-m", "-d", "/srv/homes/moved", "l", status=12, says=b"busy")
        assert (data / "precious").exists() and b"\nl:" in (root / "etc/passwd").read_bytes()
    finally:
        subprocess.run(["umount", home], check=True)
        subprocess.run(["umount", data], check=True)
    # From inside another root directory, only the list of the first process has the
    # other place. In a mount namespace of its own nothing tells, so no home that is a
    # file system goes there.
    (root / "proc").mkdir(exist_ok=True)
    beyond = Path(f"{root}-beyond")
    beyond.mkdir()
    tools = put("tools/userdel", (bins / "userdel").read_bytes(), mode=0o755).relative_to(root)
    script = 'mount -t proc proc "$0/proc" && chroot "$0" "$@"; status=$?; umount "$0/proc"; exit $status'
    for prefix, shared in (((), True), (("unshare", "-m"), True), (("unshare", "-m"), False)):
        place = beyond if shared else home
        subprocess.run(["mount", "-t", "tmpfs", "-o", "uid=1303", "none", place], check=True)
        if shared:
            subprocess.run(["mount", "--bind", beyond, home], check=True)
        try:
            (home / "precious").touch()
            done = subprocess.run([*prefix, "sh", "-c", script, root, f"/{tools}", "-r", "l"], capture_output=True,
                                  check=False, stdin=subprocess.DEVNULL)
            assert done.returncode == 1 and b"shared home: /srv/homes/l is a mount point" in done.stderr, done
            assert (home / "precious").exists() and b"\nl:" in (root / "etc/passwd").read_bytes()
        finally:
            for path in (home, beyond) if shared else (home,):
                subprocess.run(["umount", path], check=True)
    beyond.rmdir()
    # A file system of the home alone is emptied, and stays, as in the original. In a
    # container with processes of its own nobody knows whether it has a place outside.
    known = os.readlink("/proc/self/ns/pid") == "pid:[4026531836]"
    subprocess.run(["mount", "-t", "tmpfs", "-o", "uid=1303", "none", home], check=True)
    try:
        (home / "file").touch()
        run("userdel", "-r", "l", status=12 if known else 1,
            says=b"error removing directory" if known else b"%s is a mount point" % bytes(home))
        left = (home / "file").exists(), b"\nl:" in (root / "etc/passwd").read_bytes()
        assert left == (not known, not known), left
    finally:
        subprocess.run(["umount", home], check=True)

    # The root directory is never removed, but no account stays for it, neither one
    # that has it as its home nor one with a home of its own beside such an account.
    # An empty home is none. What userdel says and its status are the original's.
    accounts = root / "etc/passwd"

    def gone(user):
        return not any(line.startswith(user + b":") for line in accounts.read_bytes().splitlines())

    os.symlink("/", root / "top")
    run("useradd", "-u", "1401", "-d", "/", "slash")
    run("useradd", "-u", "1402", "empty")
    run("usermod", "-d", "", "empty")
    for tool, option, status in (("userdel", "-r", 12), ("deluser", "--remove-home", 82)):
        run("useradd", "-m", "-u", "1403", "plain")
        run(tool, option, "plain")
        assert gone(b"plain") and not (root / "home/plain").exists() and not (root / "var/mail/plain").exists()
        for home in (b"/", b"//", b"/home/..", b"/top", b""):
            run("useradd", "-u", "1404", "svc")
            accounts.write_bytes(accounts.read_bytes().replace(b":/home/svc:", b":%s:" % home))
            if home:
                run(tool, option, "svc", status=status, says=b"%s not owned by svc, not removing" % bytes(root))
            else:
                # Debian's deluser says nothing of a home that is not there.
                result = run(tool, option, "svc")
                assert (b"svc home directory () not found" in result) == (tool == "userdel"), result
            assert gone(b"svc") and not (root / "var/mail/svc").exists() and (root / "etc/shadow").exists()

    # A mailbox that is a link goes, and what it leads to stays. If that is not the
    # user's, the link stays with userdel, as in the original. A link that leads to
    # nothing is no mailbox.
    box = root / "var/mail/linked"
    for tool, option in (("userdel", "-r"), ("deluser", "--remove-home")):
        for owner, name in ((1405, "letters"), (0, "letters"), (1405, "folder"), (0, "nothing")):
            run("useradd", "-m", "-u", "1405", "linked")
            box.unlink()
            os.symlink(f"/{name}", box)
            if name == "folder":
                (root / name).mkdir(exist_ok=True)
                os.chown(root / name, owner, 0)
            elif name == "letters":
                put(name, b"mail", owner=(owner, 0))
            stays = tool == "userdel" and name == "letters" and owner == 0
            absent = tool == "userdel" and name == "nothing"
            says = b"not owned by linked" if stays else b"mail spool" if absent else b""
            run(tool, option, "linked", status=12 if stays else 0, says=says)
            assert os.path.lexists(box) == (stays or name == "nothing"), (tool, owner, name)
            assert gone(b"linked") and not (root / "home/linked").exists()
            assert name == "nothing" or (root / name).exists()
            box.unlink(missing_ok=True)

    # Neither goes a home or a mailbox of another user, and nothing but a directory
    # as a home. The account goes all the same, also when others share such a home.
    # Of a link, deluser takes the link. What userdel says and its status are the
    # original's.
    run("useradd", "-u", "1407", "-d", "/srv/taken", "neighbor")
    box, home = root / "var/mail/taken", root / "srv/taken"
    not_owned = b"/srv/taken not owned by taken, not removing"
    no_directory = b"error removing directory %s/srv/taken" % bytes(root)
    for tool, option, status in (("userdel", "-r", 12), ("deluser", "--remove-home", 82)):
        for kind, owner, says in (("directory", 1407, not_owned), ("directory", 0, not_owned), ("file", 1407, not_owned),
                                  ("file", 1406, no_directory), ("link", 1406, no_directory), ("link", 1407, not_owned)):
            run("useradd", "-u", "1406", "-d", "/srv/taken", "taken")
            file = put("srv/letters/mail", b"mail", owner=(owner, 0))
            os.chown(file.parent, owner, 0)
            if kind == "directory":
                home.mkdir()
                (home / "file").touch()
                os.chown(home, owner, 0)
            elif kind == "file":
                put("srv/taken", b"text", owner=(owner, 0))
            else:
                home.symlink_to("letters")
            os.chown(box, owner, 0)
            unlinks = tool == "deluser" and kind == "link"
            if unlinks:
                run("usermod", "-d", "/srv/other", "neighbor")
            run(tool, option, "taken", status=0 if unlinks and owner == 1406 else status, says=b"" if unlinks else says)
            assert gone(b"taken") and file.exists() and box.exists() == (owner != 1406), (tool, kind, owner)
            assert os.path.lexists(home) != unlinks and (kind != "directory" or (home / "file").exists())
            run("usermod", "-d", "/srv/taken", "neighbor")
            box.unlink(missing_ok=True)
            if kind == "directory":
                (home / "file").unlink()
                home.rmdir()
            else:
                home.unlink(missing_ok=True)
    # A mailbox with a second name loses this one.
    run("useradd", "-u", "1406", "taken")
    os.link(box, root / "srv/copy")
    run("userdel", "-r", "taken", says=b"home directory")
    assert not box.exists() and (root / "srv/copy").exists()

    # The options for the group exclude each other for a system user too.
    for group in ("--gid", "--ingroup"):
        run("adduser", "--system", "--group", group, "8", "svc", status=53, says=b"mutually exclusive")
    # adduser that gets no password leaves nothing behind, and returns what the
    # original's manual has for that.
    failures.write_bytes(b"\1" * 32 * 1300)
    before = {name: (root / "etc" / name).read_bytes() for name in ("passwd", "shadow", "group", "gshadow", "subuid")}
    run("adduser", "--uid", "1200", "--home", "/srv/people/y", "y", status=61, says=b"was not created")
    assert not (root / "var/mail/y").exists() and not (root / "srv/people/y").exists()
    assert failures.read_bytes().count(0) == 0
    assert before == {name: (root / "etc" / name).read_bytes() for name in before}
    run("adduser", "--uid", "1200", "--home", "/srv/people/y", "--disabled-password", "y")
    assert ids(root / "var/mail/y") == (1200, 8) and ids(root / "srv/people/y")[0] == 1200
    assert failures.read_bytes().count(0) == 32
    # An answer that the files cannot hold brings the questions again, and so does an n.
    lines = [b"Z:Z", b"", b"", b"", b"", b"Z", b"1", b"", b"", b"", b"n", b"Zed", b"", b"", b"", b"x", b"y"]
    asked = subprocess.run([bins / "adduser", "-R", root, "--disabled-password", "zed"], check=True, capture_output=True,
                           input=b"".join(line + b"\n" for line in lines))
    assert asked.stdout.count(b"Full Name [") == 3 and b"invalid name: 'Z:Z'" in asked.stderr, asked
    assert b":Zed,1,,,x:/home/zed:" in (root / "etc/passwd").read_bytes()

    # What has the name of a new home stays, with its owner, and gets no files.
    other = root / "srv/other-home"
    other.mkdir()
    os.chown(other, 1234, 1234)
    (root / "srv/way").symlink_to("other-home")
    run("useradd", "-m", "-d", "/srv/way", "late", says=b"the home directory /srv/way already exists")
    assert ids(other) == (1234, 1234) and not list(other.iterdir())
    (root / "srv/lost").symlink_to("/nowhere")
    run("useradd", "-m", "-d", "/srv/lost", "lost", status=12, says=b"cannot create directory /srv/lost")
    assert gone(b"lost")

    # A link leads to the tree of -R only if it is root's.
    way = Path(f"{root}.way")
    way.symlink_to(root)
    try:
        for owner, status in ((1000, 1), (0, 0)):
            os.lchown(way, owner, owner)
            done = subprocess.run([bins / "groupadd", "-R", way, "behind"], capture_output=True, check=False)
            assert done.returncode == status, (owner, done)
    finally:
        way.unlink()
    assert b"\nbehind:" in (root / "etc/group").read_bytes()

    # date(1) takes a letter for a time zone.
    run("useradd", "-e", "x", "letter", status=3, says=b"invalid date")
    # addgroup takes such a name only when told to.
    run("addgroup", "1abc", status=31, says=b"NAME_REGEX")
    run("addgroup", "--allow-bad-names", "1abc")

    # The settings of adduser.conf(5). A file that is not understood stops everything.
    put("etc/pool", b"pat:2100:Pat:/srv/pat:/bin/sh\nquinn:2000\n")
    put("etc/skel2/keep", b"k")
    put("etc/skel2/not.this", b"n")
    put("etc/adduser.conf", b"""# by hand
QUOTAUSER=u
DHOME = "/srv/u"
first_uid=2000
UID_POOL=/etc/pool
LETTERHOMES=yes
DIR_MODE=0750 # for the web server
SKEL='/etc/skel2'
SKEL_IGNORE_REGEX=^\\./not
NAME_REGEX=^(?!adm)\\w+$
EXTRA_GROUPS="staff"
ADD_EXTRA_GROUPS=1
""")
    run("groupadd", "-g", "1777", "staff")
    run("adduser", "--disabled-password", "--comment", "", "rob")
    entry = b"\nrob:x:2001:2001::/srv/u/r/rob:"
    assert entry in (root / "etc/passwd").read_bytes(), "the pool keeps 2000 for quinn"
    home = root / "srv/u/r/rob"
    assert home.stat().st_mode & 0o7777 == 0o750 and [file.name for file in home.iterdir()] == ["keep"]
    assert b"\nstaff:x:1777:rob\n" in (root / "etc/group").read_bytes()
    run("adduser", "--disabled-password", "pat")
    assert b"\npat:x:2100:2100:Pat:/srv/pat:/bin/sh\n" in (root / "etc/passwd").read_bytes()
    run("adduser", "--disabled-password", "--comment", "", "admx", status=31, says=b"NAME_REGEX")
    conf = root / "etc/adduser.conf"
    for line in (b"DHOME /srv\n", b"DHOMES=/srv\n", b"FIRST_UID=x\n", b"NAME_REGEX=(\n"):
        conf.write_bytes(line)
        run("adduser", "--disabled-password", "--comment", "", "sue", status=72)
    # The group of a service gets the ID that the pool has for it.
    put("etc/pool", b"mailer:350\n")
    conf.write_bytes(b"GID_POOL=/etc/pool\n")
    run("adduser", "--system", "--group", "mailer")
    assert b"\nmailer:x:350:\n" in (root / "etc/group").read_bytes()
    # The pool is the one of the tree by any path, and not one of the caller.
    (root / "etc/link").symlink_to("/etc")
    for name, gid, place in (("near", 351, b"etc/pool"), ("far", 352, b"/etc/link/pool"), ("folder", 353, b"/etc/link/pools")):
        put("etc/pool" if name != "folder" else "etc/pools/a.conf", b"%s:%d\n" % (name.encode(), gid))
        conf.write_bytes(b"GID_POOL=%s\n" % place)
        run("adduser", "--system", "--group", name)
        assert b"\n%s:x:%d:\n" % (name.encode(), gid) in (root / "etc/group").read_bytes(), name
    conf.unlink()

    # What deluser removes, it backs up before anything changes.
    backup = root / "backup"
    backup.mkdir()
    saved = backup / "rob.tar.gz"
    doomed = ("--remove-home", "--backup-to", backup, "rob")
    saved.write_bytes(b"of an earlier rob")
    run("deluser", *doomed, status=82, says=b"File exists")
    run("deluser", "--remove-home", "--backup-to", home, "rob", status=82, says=b"removed as well")
    assert entry in (root / "etc/passwd").read_bytes() and (home / "keep").exists()
    assert saved.read_bytes() == b"of an earlier rob"
    saved.unlink()
    put("var/spool/cron/crontabs/rob", b"")
    run("deluser", *doomed)
    assert gone(b"rob") and not home.exists() and not (root / "var/spool/cron/crontabs/rob").exists()
    listed = subprocess.run(["tar", "-tvzf", saved], check=True, capture_output=True).stdout
    assert b"drwxr-x--- 2001/2001" in listed and b" srv/u/r/rob/keep\n" in listed, listed
    assert saved.stat().st_mode & 0o7777 == 0o600

    # Everything that a user owns goes, except in the places that stay.
    run("useradd", "-m", "-u", "2200", "tom")
    for name, owner in (("opt/a b\n", 2200), ("opt/theirs", 0), ("opt/stays/x", 2200), ("opt/dir/theirs", 0)):
        put(name, b"x", owner=(owner, 0))
    os.chown(root / "opt/dir", 2200, 2200)
    (root / "opt/link").symlink_to("theirs")
    os.chown(root / "opt/link", 2200, 2200, follow_symlinks=False)
    put("home/tom/theirs", b"x")
    put("etc/deluser.conf", b"NO_DEL_PATHS='^/etc$ ^/opt/stays$'\n")
    run("deluser", "--remove-all-files", "tom", says=b"Not backing up/removing `/opt/stays', it matches ^/opt/stays$.")
    left = sorted(str(file.relative_to(root)) for top in ("opt", "home/tom") for file in (root / top).rglob("*"))
    assert left == ["home/tom/theirs", "opt/dir", "opt/dir/theirs", "opt/stays", "opt/stays/x", "opt/theirs"], left
    assert gone(b"tom") and not (root / "var/mail/tom").exists()

    # A setting that is off stays off with a comment or a stray mark behind it.
    settings = root / "etc/deluser.conf"
    for line in (b'"0" # keep homes', b"'0' # keep", b"0 # keep", b"0#keep", b"# keep homes", b"", b'"0', b"no", b'"1', b"2"):
        run("useradd", "-m", "-u", "2200", "tom")
        settings.write_bytes(b"REMOVE_HOME = %s\n" % line)
        run("deluser", "tom")
        assert (root / "home/tom").exists(), line
        shutil.rmtree(root / "home/tom")
        (root / "var/mail/tom").unlink()
    # What is below a protected directory stays, also when a link leads there, or the
    # pattern has a backslash as in Debian's file. Without a setting, the mail goes.
    (root / "data").mkdir()
    (root / "homes").symlink_to("data")
    for pattern, base in ((b"^/home$", "home"), (b"^/home\\$", "home"), (b"^/homes$", "homes"), (b"^/data$", "homes")):
        for option in ("--remove-home", "--remove-all-files"):
            run("useradd", "-m", "-b", f"/{base}", "-u", "2200", "tom")
            settings.write_bytes(b'NO_DEL_PATHS = "%s"\n' % pattern)
            put(f"{base}/tom/file", b"x", owner=(2200, 2200))
            run("deluser", option, "tom", says=b"Not backing up/removing")
            assert (root / base / "tom/file").exists() and not (root / "var/mail/tom").exists(), (pattern, option)
            shutil.rmtree(root / base / "tom")
    settings.unlink()
    # So does what is below a file system that is not searched.
    home = root / "home"
    subprocess.run(["mount", "-t", "tmpfs", "-o", "mode=755", "none", home], check=True)
    try:
        run("useradd", "-m", "-u", "2200", "tom")
        settings.write_bytes(b"EXCLUDE_FSTYPES = tmpfs\n")
        run("deluser", "--remove-all-files", "tom", says=b"its file system is of the type tmpfs")
        assert (home / "tom").exists()
    finally:
        subprocess.run(["umount", home], check=True)
        settings.unlink()

    # Whatever leads to a file, NO_DEL_PATHS and EXCLUDE_FSTYPES are asked about it. Each row
    # has the pattern, the options, the links, the home, a mount (a new file
    # system, or a directory in another place), the files that stay, and those that go
    # beside the mailbox and the crontab. A row is run with the tree by its
    # whole path, by a relative one, and as the root directory itself.
    slow, table = "a" * 60, "var/spool/cron/crontabs/tom"
    protected = (
        ("^/home/tom/keep$", "h", {}, "home/tom", "", ["home/tom/keep/x"], ["home/tom/x"]),
        ("^/home/tom/keep$", "ha", {"home": "data"}, "home/tom", "", ["data/tom/keep/x"], ["data/tom/x"]),
        ("^/data/tom/keep$", "ha", {"home": "data"}, "home/tom", "", ["data/tom/keep/x"], ["data/tom/x"]),
        ("^/step/tom/keep$", "ha", {"home": "/step", "step": "/data"}, "home/tom", "", ["data/tom/keep/x"], ["data/tom/x"]),
        ("^/home/tom/keep$", "a", {"home/tom": "/data/tom"}, "home/tom", "", ["data/tom/keep/x"], ["data/tom/x"]),
        ("^/home/shared$", "a", {"home": "data"}, "srv/tom", "", ["data/shared/x"], ["data/x", "srv/tom/x"]),
        ("^/(people|x)/shared$", "a", {"people": "data"}, "srv/tom", "", ["data/shared/x"], ["data/x", "srv/tom/x"]),
        ("^/srv/.*/keep$", "h", {"srv/homes": "/data"}, "data/tom", "", ["data/tom/keep/x"], ["data/tom/x"]),
        ("^/home$", "ha", {"home": "data"}, "home/tom", "", ["data/tom/keep/x", "data/tom/x"], []),
        ("^/var$", "ha", {}, "home/tom", "", ["var/mail/tom", table], ["home/tom/x"]),
        ("^/$", "ha", {}, "home/tom", "", ["home/tom/x", "var/mail/tom", table], []),
        (r"^/home/tom/(a+)+\1[bc]$", "ha", {}, "home/tom", "", [f"home/tom/{slow}"], ["home/tom/x"]),
        ("^/etc$", "a", {}, "home/tom", "home/tom/box", ["home/tom/box/x"], ["home/tom/x"]),
        ("^/etc$", "a", {"home": "data"}, "home/tom", "data/tom/box", ["data/tom/box/x"], ["data/tom/x"]),
        ("^/etc$", "ha", {}, "home/tom", "home", ["home/tom/x"], []),
        ("^/data/tom/keep$", "ha", {}, "home/tom", "home=data", ["data/tom/keep/x"], ["data/tom/x"]),
        ("^/way/tom/keep$", "h", {"way": "data"}, "home/tom", "home=data", ["data/tom/keep/x"], ["data/tom/x"]),
        ("^/home$", "a", {}, "home/tom", "home=data", ["data/tom/x"], []),
    )
    (root / "proc").mkdir(exist_ok=True)
    (root / "ours").mkdir()
    shutil.copy2(bins / "deluser", root / "ours/deluser")
    shutil.move(root / "home", root / "home.before")
    subprocess.run(["mount", "--rbind", "/proc", root / "proc"], check=True)

    def fresh(names):
        for name in names:
            path = root / name
            path.unlink() if path.is_symlink() or path.is_file() else shutil.rmtree(path, ignore_errors=True)

    places = ("data", "home", "srv", "people", "step", "way", "var/mail/tom", table)
    try:
        for (pattern, options, links, base, mount, stay, go), option, how in (
                (row, option, how) for row in protected for option in row[1] for how in ("whole", "relative", "chroot")):
            fresh(places)
            mount, _, source = mount.partition("=")
            for name, target in links.items():
                (root / name).parent.mkdir(exist_ok=True)
                (root / name).symlink_to(target)
            if mount:
                (root / mount).mkdir(parents=True)
                (root / source).mkdir(exist_ok=True)
                what = ("--bind", root / source) if source else ("-t", "tmpfs", "-o", "mode=755", "none")
                subprocess.run(["mount", *what, root / mount], check=True)
            try:
                go = [name for name in (*go, "var/mail/tom", table) if name not in stay]
                run("useradd", "-M", "-d", f"/{base}", "-u", "2200", "tom")
                for name in (*stay, *go):
                    for above in put(name, b"x", owner=(2200, 2200)).parents:
                        if above.name in ("tom", "keep", "shared", "box"):
                            os.chown(above, 2200, 2200)
                for name in links:
                    os.chown(root / name, 2200 if name == base else 0, 0, follow_symlinks=False)
                settings.write_text(f"NO_DEL_PATHS = {pattern}\nEXCLUDE_FSTYPES = {'^proc$' if source else 'tmpfs'}\n")
                tool, cwd = {"whole": ([bins / "deluser", "-R", root], "/"),
                             "relative": ([bins / "deluser", "-R", root.name], root.parent),
                             "chroot": (["chroot", root, "/ours/deluser"], "/")}[how]
                option = {"h": "--remove-home", "a": "--remove-all-files"}[option]
                done = subprocess.run([*tool, option, "tom"], cwd=cwd, capture_output=True, check=False)
                case = (pattern, links, option, how, mount, done)
                assert done.returncode == (82 if slow in stay[0] else 0) and gone(b"tom"), case
                assert b"Not " in done.stderr and all((root / name).is_file() for name in stay), case
                assert not any((root / name).exists() for name in go), case
            finally:
                if mount:
                    subprocess.run(["umount", root / mount], check=True)
    finally:
        subprocess.run(["umount", "-R", "-l", root / "proc"], check=True)
    fresh(places)
    (root / "srv").mkdir()
    shutil.move(root / "home.before", root / "home")
    settings.unlink()

    # A backup has every file that goes, whatever the caller's variables say, and a file
    # that comes during the backup stays.
    run("useradd", "-m", "-u", "2200", "tom")
    put("home/tom/data.sql", b"x", owner=(2200, 2200))
    put("home/tom/box/new/1", os.urandom(1 << 25), owner=(2200, 2200))
    env = {**os.environ, "TAR_OPTIONS": "--exclude=*.sql"}
    with subprocess.Popen([bins / "deluser", "-R", root, "--remove-home", "--backup-to", backup, "tom"],
                          stderr=subprocess.PIPE, env=env) as busy:
        while not (backup / "tom.tar.gz").exists():
            assert busy.poll() is None
        put("home/tom/box/new/2", b"late", owner=(2200, 2200))
        said = busy.stderr.read()
    assert busy.returncode == 82 and b"/home/tom/box/new': Directory not empty" in said, said
    listed = subprocess.run(["tar", "-tzf", backup / "tom.tar.gz"], check=True, capture_output=True).stdout
    left = [str(file.relative_to(home)) for file in home.glob("tom/**/*")]
    assert b"home/tom/data.sql\n" in listed and sorted(left) == ["tom/box", "tom/box/new", "tom/box/new/2"], (listed, left)
    shutil.rmtree(home / "tom")

    # A second account with the same ID or the same home keeps its files.
    run("useradd", "-m", "-u", "2200", "tom")
    for more in (("-o", "-u", "2200"), ("-u", "2201", "-d", "/home/tom")):
        run("useradd", *more, "alias")
        run("deluser", "--remove-all-files", "alias" if "-o" in more else "tom", status=82, says=b"shared ")
        assert not gone(b"alias") and not gone(b"tom") and (home / "tom").exists()
        run("deluser", "alias")
    # A home of somebody else stays, and deluser says so with a setting too.
    settings.write_bytes(b"NO_DEL_PATHS = ^/etc$\n")
    os.chown(home / "tom", 1234, 1234)
    run("deluser", "--remove-home", "tom", status=82, says=b"/home/tom not owned by tom, not removing")
    assert gone(b"tom") and (home / "tom").exists()

    # A link in the tree of -R does not lead to a crontab of this system.
    shutil.rmtree(root / "var/spool/cron/crontabs")
    outside = Path(f"{root}.crontabs")
    outside.mkdir()
    try:
        (outside / "tom").touch()
        (root / "var/spool/cron/crontabs").symlink_to(outside)
        run("useradd", "-u", "2200", "tom")
        run("deluser", "tom")
        assert (outside / "tom").exists()
        inside = root / outside.relative_to("/")
        inside.mkdir(parents=True)
        (inside / "tom").touch()
        run("useradd", "-u", "2200", "tom")
        run("deluser", "tom")
        assert (outside / "tom").exists() and not (inside / "tom").exists()
    finally:
        shutil.rmtree(outside)
print("ok")
