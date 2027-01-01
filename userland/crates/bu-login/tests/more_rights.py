"""What a caller can give to the programs that run with more rights than the
caller: variables, limits, and a umask.

Run as root in a throwaway container of Debian, with the directory of the
standalone binaries as the first argument.
"""
import os
from pathlib import Path
import resource
import shutil
import subprocess
import sys
import tempfile

bins = Path(sys.argv[1]).resolve()
assert os.geteuid() == 0, "this needs root"
etc = [Path("/etc", name) for name in ("passwd", "shadow", "group", "gshadow")]
kept = {path: path.read_bytes() for path in etc}
jobs, tables, queue = Path("/var/spool/cron/atjobs"), Path("/var/spool/cron/crontabs"), Path("/var/spool/mqueue-client")
installed = {"su": ("root", 0o4755), "passwd": ("root", 0o4755), "chsh": ("root", 0o4755), "crontab": ("root", 0o4755),
             "mount": ("root", 0o4755), "at": ("daemon", 0o2755), "sendmail": ("mail", 0o2755)}
for folder, group, mode in ((jobs, "daemon", 0o1770), (tables, "root", 0o700), (queue, "mail", 0o2770)):
    if not folder.exists():
        folder.mkdir(parents=True)
        shutil.chown(folder, group=group)
        folder.chmod(mode)
# An image can have the queue already, with a group of its own.
installed["sendmail"] = (queue.stat().st_gid, 0o2755)
# Without this file only root has at.
Path("/etc/at.deny").touch()
# What steers a loader or a library, and one that stays.
steer = dict.fromkeys(("LD_PRELOAD", "LD_X", "GCONV_PATH", "GLIBC_TUNABLES", "LOCPATH", "NLSPATH", "TMPDIR", "TZDIR"), "/x")

with tempfile.TemporaryDirectory(dir="/") as temp:
    Path(temp).chmod(0o755)
    for tool, (group, mode) in installed.items():
        shutil.copy(bins / tool, temp)
        shutil.chown(f"{temp}/{tool}", group=group)
        Path(temp, tool).chmod(mode)

    def run(tool, *args, says=b"", limits=(), umask=0o22, env=None):
        """Run the tool as the user, with the limits, the umask, and the variables."""
        def prepare():
            os.setgroups([])
            os.setgid(4243)
            os.setuid(4243)
            os.umask(umask)
            for what, value in limits:
                resource.setrlimit(what, (value, value))
        env = {"PATH": "/usr/bin:/bin", "HOME": "/", **(env or {})}
        return subprocess.run([f"{temp}/{tool}", *args], input=says, capture_output=True, cwd="/", env=env,
                              preexec_fn=prepare, timeout=60)

    def names(folder):
        return sorted(path.name for path in folder.iterdir())

    try:
        subprocess.run([bins / "useradd", "-u", "4243", "-s", "/bin/sh", "strict"], check=True)
        subprocess.run([bins / "chpasswd"], input=b"strict:Pass9word\n", check=True)

        shown = run("su", "strict", "-c", "env", says=b"Pass9word\n", env={**steer, "KEPT": "1"}).stdout.decode()
        given = {line.split("=")[0] for line in shown.splitlines()}
        assert "KEPT" in given and not given & steer.keys(), shown

        # A table of root's own, which only root can read.
        fstab = Path(temp, "fstab")
        fstab.write_text("none /mnt tmpfs user,noauto 0 0\n")
        fstab.chmod(0o600)
        refused = run("mount", "-T", fstab, "/mnt")
        assert refused.returncode == 1 and b"Permission denied" in refused.stderr, refused

        # An account file is whole, or as it was, and no lock or copy stays.
        files = {path: len(path.read_bytes().splitlines()) for path in etc}
        before, spool = names(Path("/etc")), names(tables)
        tight = [[(resource.RLIMIT_FSIZE, size)] for size in (0, 1, 600)] + [[(resource.RLIMIT_NOFILE, count)] for count in (4, 6)]
        for limits in tight:
            run("passwd", says=b"Pass9word\nOther9word\nOther9word\n", limits=limits)
            run("passwd", says=b"Other9word\nPass9word\nPass9word\n", limits=limits)
            run("chsh", "-s", "/bin/bash", says=b"Pass9word\n", limits=limits)
            run("crontab", "-", says=b"# a table that is longer than the limit\n" * 40, limits=limits)
            assert {path: len(path.read_bytes().splitlines()) for path in etc} == files, limits
            # The file before the change, NAME-, may come.
            assert [name for name in names(Path("/etc")) if not name.endswith("-")] == [name for name in before if not name.endswith("-")]
            assert set(names(tables)) <= {*spool, "strict"}, names(tables)
            run("crontab", "-r")

        # A job that has no room leaves nothing behind.
        waiting = names(jobs)
        result = run("at", "now", "+", "1", "day", says=b"true\n", limits=[(resource.RLIMIT_FSIZE, 0)])
        assert result.returncode > 0 and names(jobs) == waiting, result

        # The one who sends the queue later can read what waits there, whatever the umask was.
        waiting = names(queue)
        result = run("sendmail", "-oi", "-odq", "nobody@example.invalid", says=b"Subject: x\n\nx\n", umask=0o777)
        new = [queue / name for name in names(queue) if name not in waiting]
        assert result.returncode == 0 and new and all(path.stat().st_mode & 0o600 == 0o600 for path in new), (result, new)
        for path in new:
            path.unlink()
    finally:
        for path, data in kept.items():
            path.write_bytes(data)
        (tables / "strict").unlink(missing_ok=True)
print("ok")
