"""Check typed passwords against hashes that Debian made, as root, in a container.

The first argument is a directory of Linux builds: su, login, sulogin, vlock,
chpasswd, sudo, passwd, newgrp, sg, chsh, and chfn. The container is Debian 13
with its own su, passwd, chpasswd, and mkpasswd, and with gcc. The test replaces
the account files, and takes the system's libcrypt away for a while, so it runs
only where /.dockerenv exists, and the last test needs the SYS_PTRACE capability,
which lets it read the memory of su. A build that links the C library dynamically asks
that library for yescrypt, gost-yescrypt, and SunMD5, and a static build refuses
them.
"""
from contextlib import contextmanager
import ctypes
import os
from pathlib import Path
import shutil
import subprocess
import sys

from sessions import BINS, CLOSED, GOOD, NEW, ROOT_PW, Terminal, install, log, put, run_all, shadow

DYNAMIC = b"/ld-linux" in (BINS / "su").read_bytes()
THEIRS = ("$y$", "$gy$", "$md5")
ASK = b"password for ua: "
ORIGINAL = Path("/original")
FOREIGN = b"cannot check the password: its hash is damaged, or of a method that is not supported here"
METHODS = [line.split()[0] for line in subprocess.run(
    ["mkpasswd", "-m", "help"], capture_output=True, text=True, check=True).stdout.splitlines()[1:]]


def prepare():
    """Keep Debian's programs, and put ours where they were."""
    ORIGINAL.mkdir(exist_ok=True)
    # Debian's su then answers a wrong password without its wait of two seconds.
    asks = Path("/etc/pam.d/common-auth")
    put(asks, asks.read_text().replace("pam_unix.so nullok\n", "pam_unix.so nullok nodelay\n"))
    for name in ("su", "passwd", "chpasswd"):
        kept = ORIGINAL / name
        if not kept.exists():
            shutil.copy(shutil.which(name), kept)
            kept.chmod(0o4755)
    install()
    for name in ("sudo", "passwd", "newgrp", "chsh", "chfn"):
        path = Path("/usr/bin", name)
        path.unlink(missing_ok=True)
        shutil.copy(BINS / name, path)
        os.chown(path, 0, 0)
        path.chmod(0o4755)


def quick():
    """No delay after a refusal, and three programs that ask ua."""
    put("/etc/login.defs", "FAIL_DELAY 0\nLOGIN_RETRIES 1\nROOT_LOGIN no\nCHFN_RESTRICT rwh\nENCRYPT_METHOD YESCRYPT\n")
    put("/etc/sudoers", "Defaults passwd_tries=1\nua ALL=(ALL) ALL\n", 0o440)
    shutil.rmtree("/run/sudo", ignore_errors=True)


def made(method, password=GOOD):
    return subprocess.run(["mkpasswd", "-m", method, "-s"], input=password, capture_output=True,
                          check=True).stdout.decode().strip()


def bigcrypt(password=GOOD):
    """mkpasswd has no name for this method, which a setting of 14 characters asks for."""
    crypt_r = ctypes.CDLL("libcrypt.so.1").crypt_r
    crypt_r.restype = ctypes.c_char_p
    return crypt_r(password, b"xY" + b"." * 12, ctypes.create_string_buffer(256 * 1024)).decode()


def field(name):
    rows = (row.split(":") for row in Path("/etc/shadow").read_text().splitlines())
    return next(row[1] for row in rows if row[0] == name)


def su(password, program="/bin/su"):
    """Whether ub becomes ua."""
    return su_each((password,), program)[0]


def su_each(passwords, program="/bin/su"):
    """Whether ub becomes ua with each of these, all asked at the same time."""
    answers = []
    for password, t in [(password, Terminal(program, "ua", "-c", "echo I am $(id -u)", uid=2002).password(password))
                        for password in passwords]:
        seen = t.end()
        assert password == b"" or password not in seen, seen
        entered = b"I am 2001" in seen
        assert t.child.returncode == (0 if entered else 1), (t.child.returncode, seen)
        assert entered or any(text in seen for text in (b"Authentication failure", FOREIGN, CLOSED)), seen
        answers.append(entered)
    return answers


def login(password):
    t = Terminal("/bin/login", "ua").password(password)
    t.send(b"echo I am $(id -u); exit\n")
    seen = t.end()
    assert t.child.returncode == (1 if CLOSED in seen else 0), (t.child.returncode, seen)
    assert (b"I am 2001" in seen) != (b"Login incorrect" in seen or CLOSED in seen), seen
    return b"I am 2001" in seen


def sudo(password):
    seen = Terminal("/usr/bin/sudo", "-k", "/bin/sh", "-c", "echo I am $(id -u)", uid=2001).password(password, ASK).end()
    assert (b"I am 0" in seen) or b"incorrect password attempt" in seen or FOREIGN in seen, seen
    return b"I am 0" in seen


def passwd(password):
    before = field("ua")
    t = Terminal("/usr/bin/passwd", uid=2001).password(password, b"Current password: ")
    while t.child.poll() is None and b"New password: " not in t.seen:
        t.pump(0.05)
    if b"New password: " not in t.seen:
        assert b"password unchanged" in t.end(10) and field("ua") == before
        return False
    t.password(NEW, b"New password: ").password(NEW, b"new password: ").end(0)
    assert field("ua").startswith("$6$rounds=500000$"), field("ua")
    shadow("ua", 1, before)
    return True


def chsh(password):
    done = Terminal("/usr/bin/chsh", "-s", "/bin/ash", uid=2001).password(password)
    done.end()
    changed = "/home/ua:/bin/ash" in Path("/etc/passwd").read_text()
    assert done.child.returncode == (0 if changed else 1), done.seen
    put("/etc/passwd", Path("/etc/passwd").read_text().replace("/home/ua:/bin/ash", "/home/ua:/bin/sh"))
    return changed


def chfn(password):
    done = Terminal("/usr/bin/chfn", "-r", "12", uid=2001).password(password)
    done.end()
    changed = ":,12,,:" in Path("/etc/passwd").read_text()
    assert done.child.returncode == (0 if changed else 1), done.seen
    put("/etc/passwd", Path("/etc/passwd").read_text().replace(":,12,,:", "::"))
    return changed


def vlock(password, **kw):
    """Whether the lock opens. Control-D and a signal end a lock that did not."""
    t = Terminal(BINS / "vlock", **kw).expect(b"Press Enter to unlock it.").send(b"\n").password(password)
    while t.child.poll() is None and t.seen.count(b"Press Enter to unlock it.") < 2:
        t.pump(0.05)
    opened = t.child.poll() is not None
    if not opened:
        t.child.kill()
    t.end(0 if opened else -9)
    return opened


def group(program):
    def enter(password):
        put("/etc/group", Path("/etc/group").read_text() + "door:x:2200:\n")
        put("/etc/gshadow", "".join(f"{row.split(':')[0]}:!::{row.split(':')[3]}\n" for row in
                                    Path("/etc/group").read_text().splitlines()).replace("door:!:", f"door:{field('ua')}:"),
            0o600)
        t = Terminal(*program, uid=2001).password(password)
        seen = t.end()
        Path("/etc/gshadow").unlink()
        put("/etc/group", Path("/etc/group").read_text().replace("door:x:2200:\n", ""))
        assert (b"I am 2200" in seen) == (t.child.returncode == 0), seen
        return b"I am 2200" in seen
    return enter


def sulogin(password):
    shadow("root", 1, field("ua"))
    t = Terminal(BINS / "sulogin").password(password, b"continue): ")
    while b"# " not in t.seen and b"Login incorrect" not in t.seen:
        t.pump(0.05)
    entered = b"Login incorrect" not in t.seen
    t.send(b"exit\n" if entered else b"\x04").end(0)
    return entered


ALL = {
    "su": su, "login": login, "sudo": sudo, "passwd": passwd, "chsh": chsh, "chfn": chfn,
    "vlock": lambda p: vlock(p, env={"USER": "ua"}), "vlock as ua": lambda p: vlock(p, uid=2001),
    "newgrp": group(("/usr/bin/newgrp", "-c", "echo I am $(id -g)", "door")),
    "sg": group((BINS / "sg", "door", "-c", "echo I am $(id -g)")), "sulogin": sulogin,
}


def checkable(stored):
    return DYNAMIC or not stored.startswith(THEIRS)


def test_every_method_as_debian():
    """Debian's su and ours give the same answers for each method that crypt(5)
    names and Debian's library takes, but for BSDI's: Debian's su refuses it."""
    quick()
    assert len(METHODS) == 12, METHODS
    for method in METHODS:
        stored = made(method)
        shadow("ua", 1, stored)
        # Traditional DES drops what follows the eighth character.
        typed = (GOOD, b"First-secret", GOOD[:8], b"")
        right = [password == GOOD or (method, password) == ("descrypt", GOOD[:8]) for password in typed]
        assert su_each(typed, ORIGINAL / "su") == [r and method != "bsdicrypt" for r in right], method
        assert su_each(typed) == [r and checkable(stored) for r in right], method
    assert GOOD.decode() not in log()


def test_every_program():
    quick()
    for method in ("yescrypt", "sha256crypt", "md5crypt", "descrypt"):
        stored = made(method)
        for name, program in ALL.items():
            shadow("ua", 1, stored)
            if checkable(stored):
                assert program(GOOD) and not program(b"First-secret"), (method, name)
            elif name in ("sulogin", "vlock"):
                continue
            else:
                assert not program(GOOD), (method, name)
            shadow("root", 1, "!")
    assert GOOD.decode() not in log()


def test_bigcrypt():
    """The length of this hash follows the password. So a wrong password gives one
    of another length, and that must not look like a damaged hash."""
    quick()
    stored = bigcrypt()
    assert len(stored) == 24, stored
    wrong = (b"First-secret", GOOD[:8], b"x", b"", GOOD * 2)
    shadow("ua", 1, stored)
    for typed in (GOOD, *wrong):
        assert su(typed, ORIGINAL / "su") == (typed == GOOD), typed
        assert su(typed) == (typed == GOOD), typed
        if typed != GOOD:
            assert "refused:password " in log().splitlines()[-1], (typed, log().splitlines()[-1])
    for name, program in ALL.items():
        shadow("ua", 1, stored)
        assert program(GOOD) and not program(b"First-secret") and not program(b"x"), name
        shadow("root", 1, "!")
    # Another password may be right, unless no build here checks the hash.
    for hashed, known in ((stored, True), (made("bsdicrypt"), True), (made("sunmd5"), DYNAMIC)):
        shadow("ua", 1, hashed)
        for ask, *argv in ((ASK, "/usr/bin/sudo", "-k", "id"), (b"Current password: ", "/usr/bin/passwd"),
                           (b"Password: ", "/usr/bin/chsh", "-s", "/bin/ash")):
            seen = Terminal(*argv, uid=2001).password(b"x", ask).end()
            assert (FOREIGN in seen) != known, (hashed, argv, seen)


def test_accounts_made_by_debian():
    """Debian's passwd and chpasswd write yescrypt. Ours write SHA512."""
    quick()
    subprocess.run([ORIGINAL / "chpasswd"], input=b"ua:%s\n" % NEW, check=True, capture_output=True)
    assert field("ua").startswith("$y$"), field("ua")
    assert su(NEW) == DYNAMIC and not su(GOOD)
    t = Terminal(ORIGINAL / "passwd", "ua").password(GOOD, b"New password: ").password(GOOD, b"new password: ")
    t.end(0)
    assert field("ua").startswith("$y$"), field("ua")
    for name, program in ALL.items():
        if DYNAMIC or name not in ("vlock", "sulogin"):
            assert program(GOOD) == DYNAMIC, name
    for tool, argv, text in (("chpasswd", (), b"ua:%s\n" % GOOD), ("passwd", ("ua",), b"%s\n%s\n" % (GOOD, GOOD))):
        shadow("ua", 1, "!")
        subprocess.run([BINS / tool, *argv], input=text, check=True, capture_output=True)
        assert field("ua").startswith("$6$rounds=500000$"), (tool, field("ua"))
        assert su(GOOD) and su(GOOD, ORIGINAL / "su"), tool


def test_fields_that_nothing_matches():
    quick()
    whole, sha256, sha512 = made("yescrypt"), made("sha256crypt"), made("sha512crypt")
    damaged = [sha256[:-1], sha256[:20], sha512[:-1], sha512 + ".", sha512[:-1] + "-", whole[:-1] + "-",
               "$y$", "$y$j9T$", whole[:-1], whole[:-20], whole.rsplit("$", 1)[0], whole + ".", whole[:-2] + "!.",
               whole.replace("$j9T$", "$!!!$"), whole.replace("$y$", "$zz$"), whole.replace("$y$", "$Y$"), "$"]
    for stored in ["", "!", "*", "!!", "!" + whole, "*" + whole, "x", "NP", "*0", bigcrypt()[:-1], *damaged]:
        shadow("ua", 1, stored)
        assert not any(su_each((GOOD, b"", stored.encode()))), stored
        why = "password-hash-not-supported" if stored in damaged else "password"
        assert all(f"refused:{why} " in row for row in log().splitlines()[-3:]), (stored, log().splitlines()[-3:])
        for name in ("login", "sudo", "passwd", "chsh", "vlock as ua", "newgrp"):
            if name == "newgrp" and stored not in damaged:
                continue
            # Without a password, passwd has nothing to ask for.
            if name == "passwd" and not stored:
                continue
            assert not ALL[name](GOOD), (stored, name)
        shadow("root", 1, "!")
        assert b"no password could unlock" in Terminal(BINS / "vlock", env={"USER": "ua"}).end(1), stored
    # --force skips no password that is there, though nobody can check it.
    for stored in damaged:
        shadow("root", 1, stored)
        assert b"# " not in Terminal(BINS / "sulogin", "-e").expect(b"cannot be checked").send(b"\n").end(1), stored
    shadow("ua", 1, whole[:-1])
    for ask, *argv in ((ASK, "/usr/bin/sudo", "id"), (b"Current password: ", "/usr/bin/passwd"),
                       (b"Password: ", "/usr/bin/chsh", "-s", "/bin/ash")):
        assert FOREIGN in Terminal(*argv, uid=2001).password(GOOD, ask).end(), argv


def test_ages():
    """What an account's dates say holds whatever the method."""
    quick()
    shadow("ua", 1, made("yescrypt"))
    shadow("ua", 7, "1")
    assert not su(GOOD) and not login(GOOD)
    if DYNAMIC:
        assert "refused:account-expired " in log().splitlines()[-1], log()
    assert b"account validation failure" in Terminal("/usr/bin/sudo", "id", uid=2001).end(1)
    shadow("ua", 7, "")
    shadow("ua", 2, "0")
    if not DYNAMIC:
        assert not su(GOOD)
        return
    t = Terminal("/usr/bin/sudo", "id", uid=2001).password(GOOD, ASK).password(b"wrong", b"Current password: ")
    assert b"unable to change expired password" in t.end(1)
    Terminal("/bin/su", "ua", uid=2002).password(b"wrong").end(1)
    t = Terminal("/bin/su", "ua", "-c", "true", uid=2002).password().password(GOOD, b"Current password: ")
    t.password(NEW, b"New password: ").password(NEW, b"new password: ").end(0)
    assert field("ua").startswith("$6$") and su(NEW)
    # Past the grace period not even the right password changes it.
    shadow("ua", 1, made("yescrypt"))
    for at, value in ((2, "100"), (4, "10"), (6, "1")):
        shadow("ua", at, value)
    assert not su(GOOD) and not login(GOOD)


LIBRARY = """
#include <fcntl.h>
#include <string.h>
#include <unistd.h>
static void mark(void) { close(open("/tmp/loaded", O_CREAT | O_WRONLY, 0666)); }
__attribute__((constructor)) static void start(void) { mark(); }
#ifdef BODY
char *crypt_r(const char *phrase, const char *setting, void *data) {
    char *out = data;
    BODY;
}
#endif
"""


def library(path, body=None):
    """A libcrypt that leaves a mark when it is loaded."""
    path.parent.mkdir(parents=True, exist_ok=True)
    put("/tmp/library.c", LIBRARY)
    define = [] if body is None else [f"-DBODY={body}"]
    subprocess.run(["gcc", "-shared", "-fPIC", *define, "-o", path, "/tmp/library.c"], check=True)
    path.chmod(0o755)


@contextmanager
def system_library(replacement=None):
    """Take the system's library away, or put another one in its place."""
    real = Path("/usr/lib", os.uname().machine + "-linux-gnu", "libcrypt.so.1").resolve(strict=True)
    away = real.with_name("kept-libcrypt")
    real.rename(away)
    try:
        if replacement is not None:
            shutil.copy(replacement, real)
        yield away
    finally:
        away.replace(real)


def test_without_the_library():
    quick()
    shadow("ub", 1, field("ua"))
    shadow("root", 1, "!")
    kept = {method: made(method) for method in METHODS}
    for method in ("yescrypt", "sunmd5"):
        stored = made(method)
        shadow("ua", 1, stored)
        with system_library():
            assert not su(GOOD) and "refused:password-hash-not-supported " in log().splitlines()[-1]
            assert not login(GOOD) and not sudo(GOOD) and not passwd(GOOD) and not chsh(GOOD)
            assert b"no password could unlock" in Terminal(BINS / "vlock", env={"USER": "ua"}).end(1)
            # Our own methods need no library.
            for own in ("md5crypt", "descrypt", "bcrypt", "scrypt", "nt"):
                shadow("ua", 1, kept[own])
                assert su(GOOD), own
            shadow("ua", 1, field("ub"))
            assert su(GOOD) and login(GOOD) and sudo(GOOD) and vlock(GOOD, env={"USER": "ua"})
        shadow("ua", 1, stored)
        assert su(GOOD) == DYNAMIC
    # Systems without the older interface call the library libcrypt.so.2.
    with system_library() as away:
        newer = away.with_name("libcrypt.so.2")
        newer.symlink_to(away.name)
        try:
            assert su(GOOD) == DYNAMIC
        finally:
            newer.unlink()


def test_a_library_that_fails():
    """Whatever the library says, only the stored hash itself is a match."""
    quick()
    if not DYNAMIC:
        return
    stored = made("yescrypt")
    shadow("ua", 1, stored)
    fake = Path("/tmp/fake.so")
    for body in (None, "return 0", 'return "*0"', 'return "*1"', 'return ""', 'return ":"',
                 'strcpy(out, setting); out[strlen(out) - 1] = 0; return out',
                 'strcpy(out, setting); strcat(out, "."); return out',
                 'strcpy(out, setting); out[0] = 42; return out',
                 'strcpy(out, setting); out[strlen(out) - 1] ^= 1; return out'):
        library(fake, body)
        Path("/tmp/loaded").unlink(missing_ok=True)
        with system_library(fake):
            assert not su(GOOD), body
            assert Path("/tmp/loaded").exists(), body
            assert not login(GOOD) and not sudo(GOOD), body
    # The same library, saying what the stored hash is, shows that this one was asked.
    library(fake, "return strcpy(out, setting)")
    with system_library(fake):
        assert su(b"anything")


def test_a_hostile_caller():
    """The caller's environment and directory choose no library."""
    quick()
    evil = Path("/tmp/evil")
    for name in ("libcrypt.so.1", "libcrypt.so.2"):
        library(evil / name, "return strcpy(out, setting)")
    evil.chmod(0o755)
    shadow("ua", 1, made("yescrypt"))
    mark = Path("/tmp/loaded")
    mark.unlink(missing_ok=True)
    enter = ("/bin/sh", "-c", "cd /tmp/evil && exec \"$@\"", "sh")
    ways = [{"LD_LIBRARY_PATH": "/tmp/evil"}, {"LD_LIBRARY_PATH": ""}, {"LD_LIBRARY_PATH": ":"},
            {"LD_LIBRARY_PATH": "."}, {}]
    ways += [{**way, name: value} for way in ways for name, value in (
        ("LD_PRELOAD", "/tmp/evil/libcrypt.so.1"), ("LD_AUDIT", "/tmp/evil/libcrypt.so.1"))]
    for way in ways:
        start = (*enter, "env", *(f"{k}={v}" for k, v in way.items()))
        asked = []
        for argv, uid, ask, answer in (
            (("/bin/su", "ua", "-c", "id -u"), 2002, b"Password: ", b"2001"),
            (("/usr/bin/sudo", "-k", "/usr/bin/id", "-u"), 2001, ASK, b"\n0\r"),
        ):
            asked += [(Terminal(*start, *argv, uid=uid).password(b"wrong", ask), 1, answer),
                      (Terminal(*start, *argv, uid=uid).password(GOOD, ask), 0 if DYNAMIC else 1, answer)]
        asked.append((Terminal(*start, "/usr/bin/passwd", uid=2001).password(b"wrong"), 10, b"New password"))
        for t, status, answer in asked:
            seen = t.end(status)
            assert (answer in seen) == (status == 0), (way, t.child.args, seen)
        assert not mark.exists(), way
    # Without more rights than its caller, a program loads no library if the
    # caller names a search path. It says that it cannot check the password.
    shadow("root", 1, made("yescrypt"))
    for value in ("/tmp/evil", "", "."):
        t = Terminal(*enter, "env", f"LD_LIBRARY_PATH={value}", BINS / "sulogin").expect(b"cannot be checked")
        assert b"# " not in t.send(b"\n").end(1)
        assert not mark.exists(), value


def test_the_typed_password_is_wiped():
    """su waits for its command with nothing of the password in its memory."""
    quick()
    for method in ("yescrypt", "sha512crypt"):
        shadow("ua", 1, made(method))
        if not checkable(field("ua")):
            continue
        t = Terminal("/bin/su", "ua", "-c", "echo ready; read x", uid=2002).password().expect(b"ready")
        found, home = [], False
        with open(f"/proc/{t.child.pid}/mem", "rb", 0) as memory:
            for row in Path(f"/proc/{t.child.pid}/maps").read_text().splitlines():
                span, mode, *_ = row.split()
                if not mode.startswith("rw"):
                    continue
                start, end = (int(part, 16) for part in span.split("-"))
                memory.seek(start)
                data = memory.read(end - start)
                home |= b"/home/ua" in data
                if GOOD in data:
                    found.append(row)
        t.child.kill()
        t.end(-9)
        # The home directory, which stays, shows that this reads the memory.
        assert home and not found, (method, found)


if __name__ == "__main__":
    prepare()
    run_all(globals())
