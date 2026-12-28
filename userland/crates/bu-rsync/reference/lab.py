"""Folders for two rsync programs to copy, and a run of them through relay.py."""
import os
import shutil
import stat
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
WHEN = 1_000_000_000
USERS = {"first": 1001, "second": 1002}


def f(data=b"", mode=0o644, t=WHEN, uid=0, gid=0, ns=0, x=None, acl=None):
    return dict(kind="f", data=data.encode() if isinstance(data, str) else data, mode=mode, t=t, uid=uid,
                gid=gid, ns=ns, x=x, acl=acl)


def d(mode=0o755, t=WHEN, uid=0, gid=0, ns=0, x=None, acl=None):
    return dict(kind="d", mode=mode, t=t, uid=uid, gid=gid, ns=ns, x=x, acl=acl)


def l(target, t=WHEN, uid=0, gid=0, ns=0):
    return dict(kind="l", target=target, t=t, uid=uid, gid=gid, ns=ns)


def h(target):
    return dict(kind="h", target=target)


def node(kind, major=0, minor=0, mode=0o644, t=WHEN, uid=0, gid=0, ns=0):
    return dict(kind=kind, dev=os.makedev(major, minor), mode=mode, t=t, uid=uid, gid=gid, ns=ns)


def build(root, tree):
    """Make the folder `root` hold exactly `tree`, a dict of path to one of the above."""
    if os.path.lexists(root):
        shutil.rmtree(root)
    os.makedirs(root)
    tree = {os.fsencode(k): v for k, v in tree.items()}
    base = os.fsencode(root)
    for name, e in tree.items():
        path = os.path.join(base, name) if name != b"." else base
        os.makedirs(os.path.dirname(path) if name != b"." else base, exist_ok=True)
        kind = e["kind"]
        if kind == "f":
            with open(path, "wb") as out:
                if isinstance(e["data"], int):
                    out.truncate(e["data"])
                else:
                    out.write(e["data"])
        elif kind == "d":
            os.makedirs(path, exist_ok=True)
        elif kind == "l":
            os.symlink(e["target"], path)
        elif kind == "h":
            os.link(os.path.join(base, os.fsencode(e["target"])), path)
            continue
        else:
            flag = {"c": stat.S_IFCHR, "b": stat.S_IFBLK, "p": stat.S_IFIFO, "s": stat.S_IFSOCK}[kind]
            os.mknod(path, flag | 0o600, e["dev"])
        os.chown(path, e["uid"], e["gid"], follow_symlinks=False)
        if kind != "l":
            os.chmod(path, e["mode"])
        for key, value in (e.get("x") or {}).items():
            os.setxattr(path, key, value)
        if e.get("acl"):
            subprocess.run(["setfacl", "-m", e["acl"], path], check=True)
    for name, e in sorted(tree.items(), reverse=True):
        if e["kind"] != "h":
            path = os.path.join(base, name) if name != b"." else base
            ns = e["t"] * 10**9 + e["ns"]
            os.utime(path, ns=(ns, ns), follow_symlinks=False)
    if b"." not in tree:
        os.utime(base, (WHEN, WHEN))


def users():
    text = open("/etc/passwd").read()
    for name, number in USERS.items():
        if name + ":" not in text:
            subprocess.run(["groupadd", "-g", str(number), name], check=True)
            subprocess.run(["useradd", "-M", "-u", str(number), "-g", str(number), name], check=True)


def rsync(out, options, way="push", paths=None, env=None, cwd=".", limit=60):
    """Run rsync over the relay, from src/ to dst/. way: push (we send) or pull."""
    shell = f"python3 {HERE}/relay.py {out}"
    if paths is None:
        paths = ["src/", "lab:dst/"] if way == "push" else ["lab:src/", "dst/"]
    command = ["rsync", "-e", shell, *(options.split() if isinstance(options, str) else options), *paths]
    return subprocess.run(command, cwd=cwd, env={**os.environ, "TZ": "UTC", "LC_ALL": "C.UTF-8", **(env or {})},
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          timeout=limit)
