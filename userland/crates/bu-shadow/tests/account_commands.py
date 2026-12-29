"""Run against standalone binaries in the directory given as the first argument."""
import os
import fcntl
from pathlib import Path
import pty
import struct
import subprocess
import sys
import tempfile

bins = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(dir=".") as temp:
    etc = Path(temp).resolve() / "etc"
    etc.mkdir(mode=0o755)
    def put(name, data, mode=0o644):
        path = etc / name
        path.write_bytes(data)
        path.chmod(mode)

    def run(tool, *args, data=b"", success=True, editor=None, says=b""):
        env = os.environ.copy()
        if editor:
            env.update(VISUAL=str(editor), EDITOR=str(editor))
        result = subprocess.run([bins / tool, "--root", etc.parent, *args],
                                input=data, capture_output=True, env=env, check=False)
        assert result.returncode >= 0 and (result.returncode == 0) == success, (tool, result)
        assert says in result.stderr, (tool, result)
        return result.stdout

    put("passwd", b"a:x:1000:1000::/home/a:/bin/sh\nb:x:1001:1000::/:/bin/sh\n")
    put("shadow", b"a:!:1:0:99999:7:::\nb:!:1:0:99999:7:::\n", 0o600)
    put("group", b"staff:x:1000:\nwheel:x:10:\nusers:x:100:a\n")
    # Recreate the links left by a writer and cleaner that both exited.
    child = subprocess.Popen([sys.executable, "-c", "pass"])
    assert child.wait() == 0
    stale = etc / f".account-edit-{child.pid}"
    stale.mkdir(mode=0o700)
    marker = stale / "pid"
    marker.write_text(f"{child.pid}\n")
    marker.chmod(0o600)
    for name in ("passwd", "shadow", "group", "gshadow"):
        os.link(marker, etc / (name + ".lock"))
    # Without its state file the journal stays, and the command names it.
    run("chfn", "-f", "After", "a", success=False, says=os.fsencode(stale))
    assert marker.exists() and (etc / "passwd.lock").exists()
    (stale / "editing").touch(mode=0o600)
    run("chfn", "-f", "After", "a")
    assert not stale.exists() and not (etc / "passwd.lock").exists()

    before = (etc / "passwd").read_bytes()
    run("chfn", "-f", "x" * 600, "-r", "y" * 420, "a", success=False)
    assert (etc / "passwd").read_bytes() == before

    def passwd_status(*args):
        return subprocess.run([bins / "passwd", "--root", etc.parent, *args],
                              capture_output=True, check=False).returncode

    codes = [passwd_status("-S", "absent"), passwd_status("-n", "abc", "a"),
             passwd_status("--unknown"), passwd_status("-u", "a")]
    put("shadow.lock", f"{os.getpid()}\n".encode(), 0o600)
    codes.append(passwd_status("-e", "a"))
    assert codes == [1, 6, 6, 3, 5], codes
    (etc / "shadow.lock").unlink()

    run("chfn", "-f", b"A\xff", "-r", "9", "-w", "123", "a")
    before = (etc / "passwd").read_bytes()
    assert b":A\xff,9,123,:" in before
    run("chfn", "-f", "A:0:0", "a", success=False)
    assert (etc / "passwd").read_bytes() == before
    run("gpasswd", "-A", "a", "-M", "b", "wheel")
    assert b"wheel:!:a:b\n" in (etc / "gshadow").read_bytes()
    run("gpasswd", "-a", "a", "wheel")
    run("gpasswd", "-d", "b", "wheel")
    assert b"wheel:x:10:a\n" in (etc / "group").read_bytes()
    assert b"wheel:!:a:a\n" in (etc / "gshadow").read_bytes()
    run("adduser", "--disabled-password", "--gecos", "A Demo,,,", "--no-create-home", "demo")
    assert b":A Demo,,,:/home/demo:" in (etc / "passwd").read_bytes()
    assert b"users:x:100:a,demo\n" in (etc / "group").read_bytes()
    assert b"users:!::a,demo\n" in (etc / "gshadow").read_bytes()
    run("adduser", "--system", "--home", "/service", "service")
    assert (etc.parent / "service").stat().st_mode & 0o777 == 0o755

    run("adduser", "--system", "--group", "daemonx")
    assert b":/nonexistent:/usr/sbin/nologin\n" in (etc / "passwd").read_bytes()
    # Each method that the original has, but for the clear text.
    has_yescrypt = Path("/usr/libexec/yescrypt-hash").exists()
    if not has_yescrypt:
        run("chpasswd", "-c", "YESCRYPT", data=b"a:secret22\n", success=False, says=b"/usr/libexec/yescrypt-hash is missing")
    for args, start in (
        *([(("-c", "YESCRYPT"), b"$y$j9T$"), (("-c", "YESCRYPT", "-s", "3"), b"$y$j7T$")] if has_yescrypt else []),
        (("-c", "SHA256", "-s", "999"), b"$5$rounds=1000$"), (("-c", "MD5"), b"$1$"), (("-m",), b"$1$"),
        (("-c", "DES"), b""), (("-c", "SHA512", "-s", "2000"), b"$6$rounds=2000$"),
    ):
        run("chpasswd", *args, data=b"a:secret22\n")
        run("chgpasswd", *args, data=b"staff:secret22\n")
        for name in ("shadow", "gshadow"):
            field = next(row for row in (etc / name).read_bytes().splitlines() if row[:2] in (b"a:", b"st")).split(b":")[1]
            assert field.startswith(start) and (start or len(field) == 13), (args, field)
    before = (etc / "shadow").read_bytes()
    for method in ("NONE", "BCRYPT", "sha512"):
        run("chpasswd", "-c", method, data=b"a:secret22\n", success=False,
            says=b"unsupported crypt method: " + method.encode())
        run("chgpasswd", "-c", method, data=b"staff:secret22\n", success=False)
    assert (etc / "shadow").read_bytes() == before
    # An offline tree has the method of its own login.defs, and SHA512 without one.
    run("newusers", data=b"batch:secret22::batchers:::\n")
    assert b"\nbatch:$6$rounds=" in (etc / "shadow").read_bytes()
    assert b"batchers:*::\n" in (etc / "gshadow").read_bytes()
    run("userdel", "batch")
    run("groupdel", "batchers")
    (etc / "default").mkdir()
    put("default/useradd", b"SHELL=/bin/sh\n")
    run("useradd", "-D", "-b", "/people")
    assert (etc / "default/useradd-").read_bytes() == b"SHELL=/bin/sh\n"
    for file in (etc / "default").iterdir():
        file.unlink()
    (etc / "default").rmdir()

    shadow = etc / "shadow"
    before = shadow.read_bytes()
    run("chpasswd", "-c", "SHA256", data=b"a:secret\xff1\nabsent:secret22\n", success=False)
    assert shadow.read_bytes() == before
    run("chpasswd", "-c", "SHA512", data=b"a:secret\xff1\nb:secret\xff1\n")
    hashes = [row.split(b":")[1] for row in shadow.read_bytes().splitlines()[:2]]
    assert all(h.startswith(b"$6$rounds=500000$") for h in hashes) and hashes[0] != hashes[1]
    # Without a terminal, the new password comes from standard input.
    run("passwd", "b", data=b"abc\nabc\n")
    assert b"b:" + hashes[1] not in shadow.read_bytes()
    before = shadow.read_bytes()
    run("passwd", "b", data=b"abc\nabd\n", success=False)
    run("passwd", "-s", "b", data=b"\n", success=False)
    assert shadow.read_bytes() == before
    run("passwd", "--stdin", "b", data=b"abc\nabd\n")
    assert shadow.read_bytes() != before
    # That is also so where it is a terminal, but not the one that controls passwd.
    before = shadow.read_bytes()
    master, slave = pty.openpty()
    os.write(master, b"abc\n")
    result = subprocess.run([bins / "passwd", "--root", etc.parent, "-s", "b"], stdin=slave, capture_output=True,
                            start_new_session=True, timeout=60, check=False)
    assert result.returncode == 0 and shadow.read_bytes() != before, result
    os.close(master)
    os.close(slave)
    run("passwd", "-l", "a")
    assert b"a:!" + hashes[0] in shadow.read_bytes()
    run("passwd", "-u", "a")
    run("passwd", "-e", "a")
    assert b"a:" + hashes[0] + b":0:" in shadow.read_bytes()
    run("passwd", "-d", "a")
    assert run("passwd", "-S", "a").startswith(b"a NP ")
    before = shadow.read_bytes()
    editor = etc.parent / "editor"
    editor.write_text('#!/bin/sh\nprintf "bad\\n" > "$1"\n')
    editor.chmod(0o700)
    run("vipw", "-s", editor=editor, success=False)
    assert shadow.read_bytes() == before
    # What was edited stays.
    assert (etc / "shadow.edited").read_bytes() == b"bad\n"
    (etc / "shadow.edited").unlink()
    # The shell reads the value, as the original's does, and its status counts.
    editor.write_text('#!/bin/sh\nprintf "<%s>" "$@" >&2\nexit "$1"\n')
    run("vipw", "-s", editor=f"{editor} 7 'a b'", success=False,
        says=b"<7><a b><shadow>vipw: " + os.fsencode(editor) + b" 7 'a b' returned with status 7\n"
             b"vipw: /etc/shadow is unchanged\n")
    assert {p.name.rstrip("-") for p in etc.iterdir()} == {".pwd.lock", "group", "gshadow", "passwd", "shadow"}
    foreign = etc / "group.lock"
    foreign.write_bytes(b"busy")
    # The staged file belongs to the holder of that lock.
    staged = etc / "group+"
    staged.write_bytes(b"staged")
    run("gpasswd", "-a", "b", "wheel", success=False)
    assert foreign.read_bytes() == b"busy" and not (etc / "passwd.lock").exists()
    assert staged.read_bytes() == b"staged"
    staged.unlink()
    foreign.unlink()

    # Of each file that an edit replaces, the old one stays, and one with a password
    # is for root alone. A link in its place goes.
    group, kept = etc / "group", etc / "group-"
    old = group.read_bytes()
    group.write_bytes(old.replace(b"wheel:x:", b"wheel:" + hashes[0] + b":"))
    kept.unlink(missing_ok=True)
    kept.symlink_to("/dev/null")
    run("groupadd", "later")
    assert kept.read_bytes().count(hashes[0]) == 1 and kept.lstat().st_mode & 0o7777 == 0o600
    group.write_bytes(old)
    (etc / "gshadow").write_bytes((etc / "gshadow-").read_bytes())
    run("groupadd", "later")
    assert kept.read_bytes() == old and kept.stat().st_mode & 0o7777 == 0o644
    assert (etc / "gshadow-").stat().st_mode & 0o7777 == 0o600

    # The editor announces readiness only after the private copy exists.
    editor.write_text('#!/bin/sh\nprintf "ready\\n"\nread end\n')
    writer = subprocess.Popen([bins / "vipw", "-s", "--root", etc.parent],
                              env=dict(os.environ, VISUAL=str(editor)),
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    assert writer.stdout.readline() == b"ready\n"
    assert all((etc / (n + ".lock")).exists() for n in ("passwd", "group", "shadow", "gshadow"))
    with (etc / ".pwd.lock").open("r+") as lock:
        try:
            fcntl.lockf(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            pass
        else:
            raise AssertionError("editor ran without the shared password lock")
        writer.kill()
        writer.communicate(timeout=10)
        assert writer.returncode == -9
        fcntl.lockf(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    assert shadow.read_bytes() == before
    assert {p.name.rstrip("-") for p in etc.iterdir()} == {".pwd.lock", "group", "gshadow", "passwd", "shadow"}

    # The files can disagree, and then the edit of one account still works. What it
    # needs in a protected file is made, and what an earlier account left there goes.
    hashed = b"$6$salt$" + b"h" * 86
    put("passwd", b"a:x:1000:1000::/home/a:/bin/sh\nx:" + hashed + b":1005:1000::/:/bin/sh\nn:x:1001:1000::/:/bin/sh\n"
                  b"t:x:1002:1000::/:/bin/sh\nt:x:1003:1000::/:/bin/sh\n")
    put("shadow", b"a:!:1:0:99999:7:::\nleft:!:1::::::\nt:!:1:0:99999:7:::\n", 0o600)
    put("group", b"staff:x:1000:\nwheel:x:10:a\nold:x:11:gone\n")
    put("gshadow", b"staff:!::a\nleft:!::\n", 0o600)
    def files():
        return {name: (etc / name).read_bytes().splitlines() for name in ("passwd", "shadow", "group", "gshadow")}
    before = files()
    run("usermod", "-c", "Ann", "a")
    assert files() == before | {"passwd": [b"a:x:1000:1000:Ann:/home/a:/bin/sh", *before["passwd"][1:]]}
    assert run("passwd", "-S", "n") == b"n P\n" and run("passwd", "-S", "x") == b"x P\n"
    run("chage", "-l", "n")
    assert files()["shadow"] == before["shadow"]
    run("chage", "-M", "9", "n")
    run("usermod", "-L", "x")
    run("gpasswd", "-d", "a", "wheel")
    run("usermod", "-aG", "wheel,staff", "a")
    run("useradd", "-g", "wheel", "left")
    now = files()
    assert now["passwd"][1] == b"x:x:1005:1000::/:/bin/sh"
    assert now["shadow"][2] == b"n:x:::9::::" and now["shadow"][3].startswith(b"x:!" + hashed)
    assert now["group"][:2] == [b"staff:x:1000:a", b"wheel:x:10:a"]
    assert now["gshadow"] == [b"staff:!::a", b"left:!::", b"wheel:x::a"]
    assert [row[:7] for row in now["shadow"] if row.startswith(b"left")] == [b"left:!:"]
    # An entry that is there twice does not change, and no new account joins a group
    # by the name of an old one.
    run("usermod", "-c", "T", "t", success=False, says=b"/etc/passwd has more than one entry of 't'")
    run("useradd", "gone", success=False, says=b"group 'old' still names 'gone'")
    assert files() == now
    run("groupmems", "-g", "old", "-d", "gone")
    run("useradd", "-g", "old", "gone")
    # The way out that useradd names works for an administrator too.
    put("gshadow", b"staff:!::a\nold:!:past:a\nleft:!::\nwheel:x::a\n", 0o600)
    run("useradd", "past", success=False, says=b"groupmems -g 'old' -d 'past' takes the name out")
    run("groupmems", "-g", "old", "-d", "past")
    run("useradd", "-g", "old", "past")
    # Lists of members that differ stay apart when one name comes or goes.
    def lists():
        return [files()[name][0].rpartition(b":")[2] for name in ("group", "gshadow")]
    for edit, want in ((("groupmod", "-a", "-U", "n", "staff"), [b"a,n", b"a,x,n"]),
                       (("groupmod", "-U", "n", "staff"), [b"n", b"n"]),
                       (("groupmems", "-g", "staff", "-a", "n"), [b"a,n", b"a,x,n"]),
                       (("groupmems", "-g", "staff", "-d", "a"), [b"", b"x"]),
                       (("groupmems", "-g", "staff", "-d", "x"), [b"a", b"a"])):
        put("group", b"staff:x:1000:a\nwheel:x:10:a\nold:x:11:\n")
        put("gshadow", b"staff:!::a,x\nold:!::\n", 0o600)
        run(*edit)
        assert lists() == want, (edit, lists())
    # Without shadow, two entries of a name keep a password each.
    kept = files()["shadow"]
    (etc / "shadow").unlink()
    twice = b"a:x:1000:1000::/home/a:/bin/sh\nt:one:1002:1000::/:/bin/sh\nt:two:1003:1000::/:/bin/sh\nt::1004:1000::/:/bin/sh\n"
    put("passwd", twice)
    run("usermod", "-c", "Ann", "a")
    assert (etc / "passwd").read_bytes() == twice.replace(b"1000::/home", b"1000:Ann:/home", 1)
    run("userdel", "t", success=False, says=b"more than one entry of 't'")
    # A shell can go where nothing lists the shells.
    run("chsh", "-s", "", "a")
    assert (etc / "passwd").read_bytes().startswith(b"a:x:1000:1000:Ann:/home/a:\n")
    run("chsh", "-s", "/bin/sh", "a", success=False, says=b"missing shells")
    put("passwd", b"a:x:1000:1000::/home/a:/bin/sh\n")
    put("shadow", b"\n".join(kept[:1]) + b"\n", 0o600)
    # A home can be on a disk that is not there yet.
    run("adduser", "--no-create-home", "--home", "/mnt/users/far", "--disabled-password", "--comment", "", "far",
        says=b"warn: The home dir /mnt/users/far you specified can't be accessed: No such file or directory\n")
    assert b":/mnt/users/far:" in (etc / "passwd").read_bytes() and not (etc.parent / "mnt").exists()

    # A date can have any of the forms that date(1) reads.
    for text, day in (("2031-1-2", b"22281"), ("Jan 2 2031", b"22281"), ("1/2/31", b"22281"), ("20000", b"20000")):
        run("chage", "-E", text, "a")
        assert files()["shadow"][0].split(b":")[7] == day, text
    run("usermod", "-e", "tomorrow", "a")
    run("chage", "-d", "today", "a")
    fields = files()["shadow"][0].split(b":")
    assert int(fields[7]) == int(fields[2]) + 1
    for text in ("-2", "+5", "never", "2031-02-30", "@5"):
        run("chage", "-E", text, "a", success=False)

    # The folders above a home are made with it.
    run("adduser", "--system", "--home", "/srv/deep/er", "deep")
    assert (etc.parent / "srv/deep/er").is_dir()

    # A failed login without a terminal shows its empty line wherever the column stands.
    # A log that is not there is no error, and one that cannot be read is named.
    record = struct.pack("<hxxi32s4s32s256shhiii16s20x", 6, 9, b"", b"", b"a", b"", 0, 0, 0, 86400, 0, b"")
    put("btmp", record)
    for columns in ("FAILED-LOGIN,USER,FAILED-TTY", "FAILED-TTY,USER", "USER,FAILED-TTY"):
        shown = run("lslogins", "--btmp-file", "/etc/btmp", "--time-format", "iso", "-o", columns, "a")
        assert b"Failed login terminal:" in shown, (columns, shown)
        assert b"Failed login terminal:" not in run("lslogins", "--btmp-file", "/etc/none", "-o", columns, "a")
    for option in ("--wtmp-file", "--btmp-file", "--lastlog-file"):
        assert run("lslogins", option, "/etc/none", "-o", "USER,LAST-LOGIN,FAILED-LOGIN", "a") == run("lslogins", "-o", "USER", "a")
    run("lslogins", "--wtmp-file", "/etc", "--last", success=False, says=b"/etc: Is a directory")

    # Any number of accounts is fine.
    many = range(20000)
    put("passwd", b"".join(b"u%d:x:%d:%d:A User:/home/u%d:/bin/sh\n" % (n, n + 2000, n + 2000, n) for n in many))
    put("shadow", b"".join(b"u%d:!:20000:0:99999:7:::\n" % n for n in many), 0o600)
    put("group", b"".join(b"u%d:x:%d:\n" % (n, n + 2000) for n in many))
    put("gshadow", b"".join(b"u%d:!::\n" % n for n in many), 0o600)
    run("groupadd", "all")
    run("usermod", "-aG", "all", "u19999")
    run("userdel", "u7")
    run("groupdel", "all")
    run("chpasswd", "-e", data=b"".join(b"u%d:!!\n" % n for n in many if n != 7))
    run("chage", "-M", "9", "u19999")
    now = files()
    assert all(len(rows) == 19999 for rows in now.values())
    assert now["shadow"][-1].startswith(b"u19999:!!:") and now["shadow"][-1].endswith(b":0:9:7:::")
