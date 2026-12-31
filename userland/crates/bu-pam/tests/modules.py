"""Each module against the one of that name in Debian's libpam. A case is a set of files, the
rules of the service t, and a list of calls, which both sides play from the same start; the
answers, what the user is shown, the variables, and the files that are left have to be the same.
Runs in a container of Debian with python3, as its root:

    python3 modules.py PAMTRY [PART OF A NAME]...

With --show it prints what Debian's say, for a new case."""
import ctypes, glob, os, re, shutil, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from players import Debians, Log, Ours

if not os.path.exists("/.dockerenv"):
    sys.exit("run this in a container: it replaces the account files")
TODAY = int(time.time()) // 86400


def hashed(password, salt="saltsalt"):
    crypt = ctypes.CDLL("libcrypt.so.1").crypt
    crypt.restype, crypt.argtypes = ctypes.c_char_p, [ctypes.c_char_p] * 2
    return crypt(password.encode(), f"$6${salt}$".encode()).decode()


GOOD, OLD = hashed("good-secret"), hashed("old-secret")
USERS = f"""root 0 0 {GOOD}:{TODAY}:0:99999:7:::
sys1 101 101 !:{TODAY}:0:99999:7:::
ann 1000 1000 {GOOD}:{TODAY - 10}:0:99999:7:::
bob 1001 1001 :{TODAY}:0:99999:7:::
gone 1002 1002 {GOOD}:{TODAY - 10}:0:99999:7::{TODAY - 2}:
old 1003 1003 {GOOD}:{TODAY - 100}:0:50:7:::
lapsed 1004 1004 {GOOD}:{TODAY - 100}:0:50:7:10::
soon 1005 1005 {GOOD}:{TODAY - 45}:0:50:7:::
tomorrow 1006 1006 {GOOD}:{TODAY - 49}:0:50:7:::
must 1007 1007 {GOOD}:0:0:99999:7:::
locked 1008 1008 !{GOOD}:{TODAY - 10}:0:99999:7:::
early 1009 1009 {GOOD}:{TODAY - 1}:5:99999:7:::
star 1010 1010 *:{TODAY}:0:99999:7:::
odd 1011 1011 {GOOD}:{TODAY + 5}:0:99999:7:::
bare 1012 1012 -
bobmust 1013 1013 :0:0:99999:7:::
"""


def accounts(more=""):
    passwd, shadow, group = "", "", ""
    for line in (USERS + more).splitlines():
        name, uid, gid, rest = line.split(" ", 3)
        home = "/root" if uid == "0" else f"/home/{name}"
        shell = "/usr/sbin/nologin" if name == "sys1" else "/bin/bash"
        gecos = {"ann": "Ann,room 1,,,umask=027", "soon": "Soon,,,,umask=0777"}.get(name, name)
        passwd += f"{name}:x:{uid}:{gid}:{gecos}:{home}:{shell}\n"
        group += f"{name}:x:{gid}:\n" if uid == gid else ""
        if rest != "-":
            shadow += f"{name}:{rest}\n"
    group += "wheel:x:900:ann\ndev:x:901:ann,old\nops:x:902:\nfloppy:x:903:\ngames:x:904:\n"
    return {"/etc/passwd": passwd, "/etc/shadow": shadow, "/etc/group": group, "/etc/gshadow": None}


BASE = {**accounts(), "/etc/pam.d/other": "auth required pam_deny.so\n", "/etc/pam.conf": None, "/etc/environment": "", "/etc/default/locale": None, "/etc/nologin": None, "/run/nologin": None, "/etc/motd": None,
        "/run/motd": None, "/etc/security/limits.conf": "", "/etc/security/opasswd": None, "/etc/security/faillock.conf": "",
        "/etc/nsswitch.conf": "passwd: files\ngroup: files\n", "/etc/netgroup": None, "/etc/sssd/sssd.conf": None, "/var/lib/extrausers/group": None, "/run/utmp": None,
        "/etc/security/pam_env.conf": "", "/etc/securetty": None, "/etc/security/access.conf": "", "/etc/security/time.conf": "",
        "/var/log/lastlog": "", "/var/lib/lastlog/lastlog2.db": None, "/etc/security/group.conf": "", "/etc/security/pwhistory.conf": "", "/etc/shells": "/bin/sh\n/bin/bash\n",
        "/etc/login.defs": "UMASK 022\nENCRYPT_METHOD SHA512\nHOME_MODE 0700\nSYS_UID_MAX 999\nUID_MIN 1000\nFAIL_DELAY 3\n"}
FOLDERS = ["/run/faillock", "/etc/motd.d", "/run/motd.d", "/var/mail", "/home", "/w0", "/etc/security/limits.d", "/etc/security/access.d", "/etc/pam.d", "/usr/lib/pam.d"]


def put(path, text, mode=None):
    if os.path.islink(path) or os.path.isfile(path):
        os.unlink(path)
    elif os.path.isdir(path):
        shutil.rmtree(path)
    if text is None:
        return
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if text.startswith("->"):
        os.symlink(text[2:], path)
        return
    if path.endswith("/"):
        os.makedirs(path, exist_ok=True)
        return
    with open(path, "wb") as file:
        file.write(text.encode("utf-8", "surrogateescape"))
    if path in ("/etc/shadow", "/etc/security/opasswd"):
        mode = 0o600
    os.chmod(path, mode or 0o644)


def tree(paths):
    """What is there: the kind, the mode, the owner, and the text of each file."""
    found = []
    for path in paths:
        every = [path] + sorted(os.path.join(top, name) for top, dirs, files in os.walk(path) for name in dirs + files)
        for each in every:
            try:
                info = os.lstat(each)
            except FileNotFoundError:
                found.append(f"{each}: not there")
                continue
            text = open(each, "rb").read() if os.path.isfile(each) else b""
            if each == "/etc/shadow":
                rows = BASE[each].encode().split(b"\n")
                text = b"\n".join(row for row in text.split(b"\n") if row not in rows)
            if each.startswith("/run/faillock/"):
                text = b" ".join(text[at + 0:at + 52].rstrip(b"\0") + text[at + 52:at + 56].hex().encode() for at in range(0, len(text), 64))
            text = re.sub(rb"\$(6|y)\$[^:,\n]*", lambda m: b"$" + m[1] + b"$" + (b"good" if m[0] == GOOD.encode() else b"other"), text)
            text = text.replace(str(TODAY).encode(), b"TODAY")
            found.append(f"{each}: {info.st_mode:o} {info.st_uid}:{info.st_gid} {text!r}")
    return found


# The calls of a whole visit, and other lists that many cases share.
IN = "call a;call m;call c;call o;env;state;call x;call d"
CASES = []


def case(name, rules, steps, user="ann", files=(), look=(), uid=0, user_set=None, log=False, before=None, env=()):
    CASES.append(dict(name=name, rules=rules, steps=steps, user=user, files=dict(files), look=look, uid=uid, log=log, before=before, env=dict(env)))


def every(name, rules, steps, users, **more):
    for user in users.split():
        case(f"{name} {user}", rules, steps, user, **more)


U = "pam_unix.so"
def word(*answers):
    return "".join(f"answer {answer};" for answer in answers)
EACH = "root ann bob gone old lapsed soon tomorrow must locked early star odd bare bobmust nobody-here sys1"
every("unix auth", f"auth required {U}", word("good-secret") + "call a", EACH)
every("unix auth wrong", f"auth required {U}", word("bad-secret") + "call a", "root ann bob locked nobody-here", log=True)
every("unix auth empty answer", f"auth required {U}", word("") + "call a", "ann bob nobody-here")
every("unix auth no answer", f"auth required {U}", "call a", "ann bob nobody-here", log=True)
every("unix nullok", f"auth required {U} nullok", word("good-secret") + "call a", "ann bob bobmust bare star nobody-here")
every("unix nullok wrong", f"auth required {U} nullok", word("x") + "call a", "ann bob")
every("unix nullok but no", f"auth required {U} nullok", word("x") + "call a nonull", "ann bob")
every("unix nullresetok", f"auth required {U} nullresetok", word("x") + "call a", "bob bobmust")
every("unix nodelay", f"auth required {U} nodelay", word("bad") + "call a", "ann")
every("unix two modules", f"auth required {U}\nauth required {U} try_first_pass", word("good-secret", "x") + "call a", "ann")
every("unix two modules, wrong then right", f"auth optional {U}\nauth required {U} try_first_pass", word("bad", "good-secret") + "call a", "ann")
every("unix two modules, plain", f"auth required {U}\nauth required {U}", word("good-secret", "good-secret") + "call a", "ann")
every("unix two modules, use", f"auth optional {U}\nauth required {U} use_first_pass", word("bad", "good-secret") + "call a", "ann")
every("unix use alone", f"auth required {U} use_first_pass", word("good-secret") + "call a", "ann", log=True)
every("unix unknown option", f"auth required {U} nonsense", word("good-secret") + "call a", "ann", log=True)
every("unix silent", f"auth required {U}", word("bad") + "call a silent", "ann")
case("unix asks for the user", f"auth required {U}", word("ann", "good-secret") + "call a;user", None)
case("unix asks with a prompt", f"auth required {U}", "set prompt who? ;" + word("ann", "good-secret") + "call a;user", None)
case("unix bad name", f"auth required {U}", word("x") + "call a", "-ann", log=True)
case("unix empty name", f"auth required {U}", word("ann", "good-secret") + "call a;user", "")
case("unix setcred", f"auth required {U}", word("good-secret", "bad") + "call c;call a;call c;call a;call c;call d", "ann")
every("unix account", f"account required {U}", "call m", EACH, log=True)
every("unix account silent", f"account required {U}", "call m silent", "gone old lapsed soon")
every("unix account no expiry", f"account required {U} no_pass_expiry", "call m", "gone old lapsed must soon")
every("unix account no expiry after password", f"auth required {U}\naccount required {U} no_pass_expiry", word("good-secret") + "call a;call m", "old must")
every("unix account broken_shadow", f"account required {U} broken_shadow", "call m", "ann bare", log=True)
case("unix session", f"session required {U}", "set ruser bob;set tty pts/7;call o;call x", "ann", log=True)
case("unix session quiet", f"session required {U} quiet", "call o;call x", "ann", log=True)
case("unix session unknown", f"session required {U}", "call o;call x", "nobody-here", log=True)
KEPT = ["/etc/shadow", "/etc/security/opasswd"]
every("unix password", f"password required {U} obscure sha512", word("good-secret", "Newer-word-9", "Newer-word-9") + "call k", "ann bob gone old lapsed must locked early star bare nobody-here", look=KEPT, uid=1000)
every("unix password as root", f"password required {U} obscure sha512", word("Newer-word-9", "Newer-word-9") + "call k", "root ann bob gone old locked early star bare nobody-here", look=KEPT, log=True)
every("unix password expired only", f"password required {U} obscure sha512", word("Newer-word-9", "Newer-word-9") + "call k expired", "ann old must", look=KEPT)
case("unix password wrong old", f"password required {U} sha512", word("bad", "Newer-word-9", "Newer-word-9") + "call k", "ann", look=KEPT, uid=1000)
for name, new in dict(short="aB3$", same="good-secret", case_="GOOD-secret", palindrome="abcdedcba", rotated="ood-secretg", similar="good-secreu", simple="aaaaaaa", digits="123456",
                      long="x" * 600, empty="", six="abcdef", eight="abcdefgh", mixed="aB3$ef", user="ann-ann").items():
    for who in (0, 1000):
        for more in (" obscure", "", " minlen=9"):
            case(f"unix new password {name}{more} as {who}", f"password required {U} sha512{more}",
                 (word("good-secret") if who else "") + word(new, new) + "call k", "ann", look=KEPT, uid=who)
case("unix password differs", f"password required {U} sha512", word("Newer-word-9", "Other-word-9") + "call k", "ann", look=KEPT)
case("unix password none given", f"password required {U} sha512", "call k", "ann", look=KEPT)
case("unix password half given", f"password required {U} sha512", word("Newer-word-9") + "call k", "ann", look=KEPT)
case("unix password type", f"password required {U} sha512 authtok_type=UNIX", word("Newer-word-9", "Newer-word-9") + "call k", "ann", look=KEPT)
case("unix password use_authtok alone", f"password required {U} sha512 use_authtok", word("Newer-word-9", "Newer-word-9") + "call k", "ann", look=KEPT)
case("unix password remember", f"password required {U} sha512 remember=2", word("Newer-word-9", "Newer-word-9") + "call k;" + word("good-secret", "good-secret") + "call k", "ann", look=KEPT)
case("unix password twice", f"password required {U} sha512\npassword required {U} sha512 use_authtok", word("Newer-word-9", "Newer-word-9") + "call k", "ann", look=KEPT)

D = ["auth", "account", "session", "password"]
for name in ("deny", "permit", "warn", "rootok", "nologin", "shells", "localuser", "faildelay", "umask", "loginuid", "keyinit", "group", "time",
             "access", "listfile", "succeed_if", "usertype", "exec", "echo", "debug", "wheel", "securetty", "env", "limits", "motd", "mail", "mkhomedir",
             "pwhistory", "faillock", "xauth", "lastlog2", "canonicalize_user", "issue", "setquota", "unix"):
    case(f"{name} without arguments, all calls", "".join(f"{kind} required pam_{name}.so\n" for kind in D),
         "answer a;answer b;answer c;call a;call c;call m;call o;call x;call d;call k;env", "ann")
    if name not in ("unix", "pwhistory", "exec"):
        every(f"{name} without arguments", "".join(f"{kind} required pam_{name}.so\n" for kind in D), "call a;call m;call c;call o;call x;env", "root nobody-here bob")
case("permit without a user", "auth required pam_permit.so", "call a;user", None)
case("warn log", "auth required pam_warn.so", "set tty pts/1;set rhost h;set ruser r;call a", "ann", log=True)
case("rootok as ann", "auth required pam_rootok.so\naccount required pam_rootok.so\npassword required pam_rootok.so", "call a;call c;call m;call k", "root", uid=1000)

E = "auth required pam_env.so{}\nsession required pam_env.so{}"
def env(name, conf="", plain="", args="", steps="call c;env;call o;env;call x;env", files=(), user="ann", **more):
    case("env " + name, E.format(args, args), steps, user, files={"/etc/security/pam_env.conf": conf, "/etc/environment": plain, **dict(files)}, **more)
env("conf", 'A DEFAULT=1\nB DEFAULT=x OVERRIDE=y\nC DEFAULT="a b"\nD OVERRIDE=${A}\nE DEFAULT=${NONE} OVERRIDE=\nF DEFAULT=@{HOME}/x:@{SHELL}\nG DEFAULT=\\$x\\@y\nH DEFAULT=@{PAM_USER}@@{PAM_RHOST}\n# J DEFAULT=1\n #K DEFAULT=1\nL\n',
    steps="set rhost far;set tty pts/2;call c;env;call o;env;call x;env")
env("conf items", "A DEFAULT=@{PAM_USER}\nB DEFAULT=@{PAM_USER_PROMPT}\nC DEFAULT=@{PAM_TTY}\nD DEFAULT=@{PAM_RUSER}\nE DEFAULT=@{PAM_SERVICE}\nF DEFAULT=@{PAM_NOPE}\n", steps="set ruser rr;set tty t9;call o;env")
for number, line in enumerate(["A DEFAULT", "A DEFAULT=1 OVERRIDE", "A DEFAULT=1 NOPE=2", "A = 1", "A DEFAULT=1 B", 'A DEFAULT="1', 'A DEFAULT="a"b', "A DEFAULT=a\\\nb", "A DEFAULT=a\\", "A DEFAULT=${B", "A DEFAULT=$B",
                               "A DEFAULT=@B", "A DEFAULT=a#b", "A DEFAULT=a #b", "A\tDEFAULT=1\tOVERRIDE=2", "A override=1", "A DEFAULT=1\nA DEFAULT=2", "A DEFAULT=1\nA", "A DEFAULT=1\nA DEFAULT=", "A=B DEFAULT=1",
                               "A DEFAULT=\\\\x", "A DEFAULT=\\x", 'A DEFAULT=""', 'A DEFAULT="" OVERRIDE=""', "A DEFAULT=é", "A DEFAULT=${B}${B}\nB DEFAULT=1", "A DEFAULT=1 DEFAULT=2", "A OVERRIDE=1 DEFAULT=2", "A DEFAULT= OVERRIDE=1",
                               "A DEFAULT=" + "x" * 1100, "A DEFAULT=" + "x" * 9000, "A DEFAULT=1\0\nB DEFAULT=2"]):
    env(f"conf line {number} {line[:24]!r}", "Z DEFAULT=0\n" + line + "\nY DEFAULT=9\n", steps="call o;env")
for number, line in enumerate(["A=1", "export A=1", "A = 1", " A=1", "A=1 # c", "A=a#b", "A='a b'", 'A="a b"', "A=\"a b", "A='a\"", "A=a\\", "A=a\\\nB=2", "A=", "A", "=1", "A=1\nA=2", "A=1\nA=", "A=$HOME", "A=a=b", "1A=1", "A-B=1", "A.B=1", "A=\t1 ",
                               "A=1\r", "A=é", "A=" + "x" * 1100, "A=" + "x" * 9000, "A=1\0B=2", "exportA=1", "export  A=1", "A=\"a\"b", "A='", "A=''", "#A=1", "PATH=/x", "HOME=/x", "LD_PRELOAD=x", "A=1\nunset A", "A=1\nA", "A B=1", "A=1;B=2"]):
    env(f"environment line {number} {line[:24]!r}", plain="Z=0\n" + line + "\nY=9\n", steps="call o;env")
env("both files", "A DEFAULT=1\nB DEFAULT=2\n", "B=3\nC=4\n")
env("readenv off", "A DEFAULT=1\n", "B=3\n", " readenv=0")
env("readenv odd", "A DEFAULT=1\n", "B=3\n", " readenv=x")
env("missing files", None, None)
env("missing files named", "A DEFAULT=1\n", "B=1\n", " conffile=/w0/none envfile=/w0/none")
env("named files", "A DEFAULT=1\n", "B=1\n", " conffile=/w0/c envfile=/w0/e", files={"/w0/c": "C DEFAULT=2\n", "/w0/e": "E=2\n"})
env("user file off", "", "", "", files={"/home/ann/.pam_environment": "U DEFAULT=1\n"})
env("user file", "", "", " user_readenv=1", files={"/home/ann/.pam_environment": "U DEFAULT=1\nV=2\n"})
env("unknown option", "A DEFAULT=1\n", "B=3\n", " nonsense", log=True)
env("unknown user", "A DEFAULT=@{HOME}\n", "B=3\n", user="nobody-here")
env("earlier variable", "A DEFAULT=1\nB DEFAULT=${A}2\nC OVERRIDE=${B}3\n")

L = "session required pam_limits.so"
def limits(name, conf, args="", user="ann", files=(), **more):
    case("limits " + name, L + args, "call o;state;call x", user, files={"/etc/security/limits.conf": conf, **dict(files)}, **more)
limits("files", "ann - nofile 300\n")
limits("soft", "ann soft nofile 300\nann hard nofile 400\n")
limits("other user", "bob - nofile 300\n")
limits("bad line", "ann - nofile x\nann - nofile 301\n", log=True)
limits("maxlogins", "ann - maxlogins 0\n")
limits("unknown user", "* - nofile 300\n", user="nobody-here")
limits("conf", "ann - nofile 300\n", " conf=/w0/l", files={"/w0/l": "ann - nofile 302\n", "/etc/security/limits.d/a.conf": "ann - nofile 303\n"})
limits("conf missing", "ann - nofile 300\n", " conf=/w0/none", log=True)
limits("missing", None)
limits("folder", "ann - nofile 300\n", files={"/etc/security/limits.d/a.conf": "ann - nofile 303\n"})
limits("unreadable", "->/etc/security/limits.conf", log=True)
limits("unknown option", "ann - nofile 300\n", " nonsense", log=True)
limits("chroot missing", "ann - chroot /none\n", log=True)

for user in ("ann", "root", "nobody-here"):
    N = "auth required pam_nologin.so{}\naccount required pam_nologin.so{}"
    for name, files in {"none": {}, "etc": {"/etc/nologin": "closed today\n"}, "run": {"/run/nologin": "going down\n"}, "empty": {"/etc/nologin": ""},
                        "both": {"/etc/nologin": "A\n", "/run/nologin": "B\n"}, "long": {"/etc/nologin": "y" * 3000}, "folder": {"/etc/nologin/": ""}}.items():
        case(f"nologin {name} {user}", N.format("", ""), "call a;call m;call a silent;call c", user, files=files)
    case(f"nologin successok {user}", N.format(" successok", " successok"), "call a;call m", user)
    case(f"nologin file {user}", N.format(" file=/w0/n", " file=/w0/n"), "call a;call m", user, files={"/w0/n": "ours\n", "/etc/nologin": "E"})

for args in ("", " deny", " trust", " group=dev", " root_only", " deny trust", " use_uid", " group=none", " deny group=dev", " root_only trust", " nonsense"):
    for user, uid, ruser in (("root", 1000, "ann"), ("root", 1001, "bob"), ("bob", 1000, "ann"), ("root", 0, "ann"), ("root", 0, None), ("nobody-here", 1000, None), ("root", 1000, "nobody-here"), ("root", 1000, "bob")):
        case(f"wheel{args} {user} by {uid} {ruser}", f"auth required pam_wheel.so{args}\naccount required pam_wheel.so{args}",
             (f"set ruser {ruser};" if ruser else "") + "call a;call c;call m", user, uid=uid)

for tty, extra in (("tty1", ""), ("/dev/tty1", ""), ("pts/1", ""), ("", ""), ("tty9", ""), ("console", ""), ("tty1", " noconsole"), (None, ""), ("pts/2", ""), ("tty", "")):
    for user in ("root", "ann", "nobody-here"):
        for name, file in (("listed", "tty1\npts/2 \n#tty9\n"), ("missing", None), ("empty", "")):
            case(f"securetty {name} {tty} {user}{extra}", f"auth required pam_securetty.so{extra}", (f"set tty {tty};" if tty is not None else "") + "call a;call c", user, files={"/etc/securetty": file})
case("securetty writable", "auth required pam_securetty.so", "set tty tty1;call a", "root", files={"/etc/securetty": "tty1\n"}, before="chmod 666 /etc/securetty")

S = "auth required pam_succeed_if.so quiet {}"
for test in ["uid = 1000", "uid eq 1000", "uid ne 1000", "uid > 999", "uid >= 1000", "uid < 1000", "uid <= 1000", "gid = 1000", "gid eq 1000", "user = ann", "user != ann", "user =~ a*", "user !~ a*", "user in bob:ann", "user in an", "user in ann:",
             "user notin bob:ann", "user ingroup dev", "user ingroup ops:wheel", "user ingroup ops", "user notingroup dev", "user notingroup ops", "user ingroup ann", "user ingroup none", "user notingroup none", "shell = /bin/bash", "home = /home/ann", "home =~ /home/*",
             "ruser = rr", "ruser != rr", "rhost = far", "tty = pts/1", "tty =~ pts/*", "service = t", "service in a:t", "uid eq x", "uid eq", "uid", "", "nope = 1", "uid ~ 1", "uid > 999 user = ann", "uid > 999 user = bob", "user = bob uid eq", "uid eq 01000", "uid > -1",
             "uid eq 1000x", "user < 5", "user = ann extra", "use_uid user = root", "use_uid uid = 0", "user eq ann", "ruser in rr", "user innetgr x", "user notinnetgr x", "user = root", "uid = 0", "user ingroup wheel:root", "[user] = [ann]", "uid notin 1:2", "uid in 1000:2", "uid =~ 10*"]:
    for user in ("ann", "nobody-here"):
        case(f"succeed_if {test} {user}", S.format(test), "set ruser rr;set rhost far;set tty pts/1;call a;call c", user)
case("succeed_if log", "auth required pam_succeed_if.so uid > 5\nauth required pam_succeed_if.so uid < 5", "call a", "ann", log=True)
for test in ("issystem", "isregular", "use_uid issystem", "", "issystem isregular", "nope", "audit issystem"):
    every(f"usertype {test}", f"auth required pam_usertype.so {test}\naccount required pam_usertype.so {test}\nsession required pam_usertype.so {test}\npassword required pam_usertype.so {test}", "call a;call c;call m;call o;call x;call k", "ann sys1 root nobody-here")

F = "auth required pam_faillock.so preauth{0}\nauth [success=1 default=bad] pam_unix.so nodelay\nauth [default=die] pam_faillock.so authfail{0}\nauth sufficient pam_faillock.so authsucc{0}\nauth required pam_deny.so\naccount required pam_faillock.so{0}"
bad, good = word("bad") + "call a;", word("good-secret") + "call a;"
FL = ["/run/faillock"]
for name, conf in {"plain": "", "deny 2": "deny=2\n", "silent": "deny = 2\nsilent\n", "root": "even_deny_root\ndeny=2\n", "root time": "root_unlock_time=5\ndeny=2\n", "group": "admin_group = dev\ndeny=2\n", "never": "unlock_time = never\ndeny=2\n",
                   "nodelay": "nodelay\ndeny=2\n", "bad": "deny=x\n", "bad option": "nope=1\ndeny=2\n", "zero": "deny=0\n", "short": "deny=2\nunlock_time=0\n", "local": "local_users_only\ndeny=2\n", "comment": "# deny=1\ndeny=2 # two\n"}.items():
    for user in ("ann", "root", "nobody-here"):
        case(f"faillock {name} {user}", F.format(""), "set tty pts/3;" + bad + good + "call m;" + bad * 2 + good, user, files={"/etc/security/faillock.conf": conf}, look=FL)
case("faillock success clears", F.format(""), "set rhost far;set tty x;" + bad * 2 + good + "call m;" + bad * 2 + good + "call c;call m", "ann", look=FL, log=True)
# Guesses, with calls between them for which nobody has shown a secret, as those of sudo with NOPASSWD,
# of a su by root, and of cron. Only a password that was right takes the failures away.
again = "start t ann;"
FAILED = dict(files={"/run/faillock/ann": "tty1" + "\0" * 50 + "\5\0" + "\0" * 8}, before="chown ann:root /run/faillock/ann; chmod 660 /run/faillock/ann")
PAGE = "auth required pam_faillock.so preauth\nauth sufficient pam_unix.so nodelay\nauth [default=die] pam_faillock.so authfail\nauth required pam_deny.so\naccount required pam_faillock.so"
for name, steps in {"calls of account alone": (bad + "call m;") * 3 + good, "visits without a secret": (again + bad + again + "call m;") * 3 + again + good, "a visit with a secret": bad * 2 + again + good + "call m;" + again + bad * 2 + again + good,
                    "account after a refusal": bad * 2 + good + bad + "call m;" + bad + "call m", "account for another": bad + good + "set user bob;call m;set user ann;" + bad + "call m"}.items():
    case(f"faillock guesses, {name}", F.format(""), steps, "ann", look=FL)
    case(f"faillock guesses, {name}, in the account rules", PAGE, steps, "ann", look=FL)
case("faillock guesses, root in between", "auth sufficient pam_rootok.so\n" + PAGE, "call a;call m", "ann", look=FL, **FAILED)
case("faillock guesses, authsucc without a secret", "auth required pam_permit.so\nauth required pam_faillock.so authsucc", "call a", "ann", look=FL, **FAILED)
case("faillock guesses, a program that takes the secret", "auth required pam_exec.so expose_authtok /bin/true\nauth required pam_faillock.so authsucc", word("x") + "call a", "ann", look=FL, **FAILED)
# What a module says in the middle takes nothing away: the whole has to end in success, with a password that was right.
WRONG = "auth [success=2 default=ignore] pam_unix.so nodelay\nauth [default=ignore] pam_faillock.so authfail\nauth optional {}\nauth required pam_faillock.so authsucc\n"
case("faillock guesses, a helper says yes to a wrong one", WRONG.format("pam_exec.so expose_authtok /bin/true") + "auth required pam_unix.so use_first_pass nodelay", bad * 2 + good, "ann", look=FL)
case("faillock guesses, a helper says yes to a wrong one, and then", WRONG.format("pam_exec.so expose_authtok /bin/true") + "auth required pam_unix.so use_first_pass nodelay\naccount required pam_faillock.so", bad * 2 + "call m", "ann", look=FL)
case("faillock guesses, a module says yes to all", WRONG.format("pam_permit.so"), bad * 2, "ann", look=FL)
case("faillock guesses, a no after authsucc", "auth required pam_unix.so nodelay\nauth required pam_faillock.so authsucc\nauth required pam_deny.so\naccount required pam_faillock.so", good + "call m", "ann", look=FL, **FAILED)
case("faillock guesses, authsucc in front of the password", "auth required pam_faillock.so authsucc\nauth required pam_unix.so nodelay", good, "ann", look=FL, **FAILED)
case("faillock authfail alone", "auth required pam_permit.so\nauth required pam_faillock.so authfail", "call a", "ann", look=FL)
case("faillock args", F.format(" deny=1 dir=/w0/f"), bad + good + "call m", "ann", look=["/run/faillock", "/w0/f"], log=True)
case("faillock conf missing", F.format(" conf=/w0/none"), bad + good, "ann", look=FL, log=True)
case("faillock unknown argument", F.format(" nonsense"), bad + good, "ann", look=FL, log=True)
case("faillock no word", "auth required pam_faillock.so\n", "call a", "ann", look=FL, log=True)
case("faillock long names", F.format(""), "set rhost " + "h" * 80 + ";" + bad, "ann", look=FL)
case("faillock service only", F.format(""), bad, "ann", look=FL)

for args in ("", " delay=5000000", " delay=0", " delay=x", " delay=-1", " delay=", " nope"):
    case(f"faildelay{args}", f"auth optional pam_faildelay.so{args}\nauth required pam_deny.so", "call a;call c", "ann")
case("faildelay without the item", "auth optional pam_faildelay.so\nauth required pam_deny.so", "call a", "ann", files={"/etc/login.defs": "X 1\n"})
case("faildelay and unix", "auth optional pam_faildelay.so delay=3000000\nauth required pam_unix.so", word("bad") + "call a", "ann")
case("faildelay alone", "auth required pam_faildelay.so", "call a", "ann")

for args in ("", " umask=077", " umask=0777", " umask=x", " umask=1077", " usergroups", " nousergroups", " umask=022 usergroups", " silent", " nope", " usergroups umask=077"):
    for user in ("ann", "bob", "root", "soon", "nobody-here"):
        case(f"umask{args} {user}", f"session required pam_umask.so{args}", "call o;state;call x", user)
for text in ("UMASK 077\n", "UMASK\t027 # x\n", "USERGROUPS_ENAB yes\nUMASK 022\n", "USERGROUPS_ENAB no\nUMASK 022\n", "", "umask 077\n", "UMASK=077\n", "UMASK x\n"):
    every(f"umask defs {text!r}", "session required pam_umask.so", "call o;state", "bob root", files={"/etc/login.defs": text})

M = "session required pam_motd.so"
MOTD = {"/etc/motd": "one\ntwo\n", "/run/motd": "R\n", "/etc/motd.d/b": "B\n", "/etc/motd.d/a": "A\n", "/run/motd.d/c": "C\n", "/run/motd.d/a": "hidden\n"}
for args in ("", " noupdate", " motd=/w0/m", " motd=/none:/w0/m", " motd_dir=/run/motd.d", " motd=/etc/motd motd_dir=/etc/motd.d", " motd=", " nope", " motd=/run/motd.dynamic"):
    case(f"motd{args}", M + args, "call o;env;call o silent;call x", "ann", files={**MOTD, "/w0/m": "mine"})
    case(f"motd run only{args}", M + args, "call o;env", "ann", files={"/run/motd": "R\n"})
case("motd silenced", M, "call o;env", "ann", files={**MOTD, "/etc/motd.d/c": "->/dev/null"})
case("motd empty", M, "call o;env", "ann", files={"/etc/motd": ""})
case("motd none", M, "call o;env", "ann")
case("motd large", M, "call o;env", "ann", files={"/etc/motd": "z" * 70000})
case("motd no newline", M, "call o", "ann", files={"/etc/motd": "a"})
case("motd private", M, "call o;env", "ann", files={"/etc/motd": "a\n", "/etc/motd.d/p": "P\n"}, before="chmod 600 /etc/motd.d/p")
case("motd odd bytes", M, "call o", "ann", files={"/etc/motd": "a\x1b[1mé\udcff\n"})
case("motd folders", M, "call o", "ann", files={"/etc/motd.d/s/": "", "/etc/motd.d/.h": "H\n", "/etc/motd.d/x~": "X\n"})

for args in ("", " nopen", " noenv", " standard", " empty", " quiet", " dir=/w0/mail", " dir=~/box", " hash=1", " close", " standard quiet", " empty quiet", " nope", " dir=", " standard noenv", " close nopen"):
    for name, files, before in (("none", {}, None), ("empty box", {"/var/mail/ann": ""}, None), ("new", {"/var/mail/ann": "From x\n"}, "touch -a -d '1 hour ago' /var/mail/ann"), ("read", {"/var/mail/ann": "From x\n"}, "touch -m -d '1 hour ago' /var/mail/ann"),
                                ("other places", {"/w0/mail/ann": "From x\n", "/home/ann/box": "x", "/var/mail/a/ann": "y"}, "touch -a -d '1 hour ago' /w0/mail/ann /home/ann/box /var/mail/a/ann")):
        case(f"mail{args} {name}", f"auth required pam_mail.so{args}\nsession required pam_mail.so{args}", "call o;env;call x;env", "ann", files=files, before=before)
for name, read, written in (("same second, written later", ".2", ".6"), ("same second, read later", ".6", ".2"), ("same moment", ".2", ".2")):
    times = f"touch -a -d '2026-01-01 10:00:00{read}' /var/mail/ann; touch -m -d '2026-01-01 10:00:00{written}' /var/mail/ann"
    case(f"mail {name}", "session required pam_mail.so standard", "call o", "ann", files={"/var/mail/ann": "From x\n"}, before=times)
case("mail setcred", "auth required pam_mail.so standard", "call a;call c;env;call d;env", "ann")
case("mail silent", "session required pam_mail.so standard", "call o silent;env", "ann", files={"/var/mail/ann": "From x\n"})
case("mail folder", "session required pam_mail.so standard", "call o", "ann", files={"/var/mail/ann/new/1": "x", "/var/mail/ann/cur/2": "x"})
case("mail folder read", "session required pam_mail.so", "call o", "ann", files={"/var/mail/ann/new/": "", "/var/mail/ann/cur/2": "x"})
case("mail folder empty", "session required pam_mail.so standard", "call o", "ann", files={"/var/mail/ann/new/": "", "/var/mail/ann/cur/": ""})
case("mail unknown", "session required pam_mail.so standard", "call o", "nobody-here")

for args in ("", " require_auditd"):
    every(f"loginuid{args}", f"session required pam_loginuid.so{args}", "call o;state;call x", "ann root nobody-here")
for args in ("", " force", " force revoke", " revoke", " nope"):
    every(f"keyinit{args}", f"session required pam_keyinit.so{args}\nauth required pam_keyinit.so{args}", "call o;call x;call c", "ann root nobody-here")

for name, line in {"plain": "t;*;ann;Al0000-2400;floppy", "two": "t;*;ann;Al0000-2400;floppy, games", "not service": "u;*;ann;Al0000-2400;floppy", "group": "t;*;%dev;Al0000-2400;floppy", "no user": "t;*;bob;Al0000-2400;floppy",
                   "tty": "t;pts*;ann;Al0000-2400;floppy", "tty no": "t;tty*;ann;Al0000-2400;floppy", "not": "t;!tty*;!bob;Al0000-2400;floppy", "or": "t|u;pts*&!pts9;bob|ann;Al0000-2400;floppy games", "never": "t;*;ann;!Al0000-2400;floppy",
                   "unknown group": "t;*;ann;Al0000-2400;nogroup9 floppy", "blanks": " t ; * ; ann ; Al0000-2400 ; floppy ", "short": "t;*;ann;Al0000-2400", "bad time": "t;*;ann;Al25;floppy", "continued": "t;*;\\\nann;Al0000-2400;floppy", "comment": "t;*;ann;Al0000-2400;floppy # x",
                   "all": "*;*;*;Al0000-2400;floppy", "none given": "t;*;ann;Al0000-2400;", "no days": "t;*;ann;AlAl0000-2400;floppy", "damaged": "t;*;ann;Al0000-2400;floppy\n;;;;;\nt;*;ann;Al0000-2400;games", "two rules": "t;*;ann;Al0000-2400;floppy\nt;*;ann;Al0000-2400;games"}.items():
    case(f"group {name}", "auth required pam_group.so", "set tty pts/1;call a;state;call c;state;call d;state", "ann", files={"/etc/security/group.conf": line + "\n"})
case("group root", "auth required pam_group.so", "call c;state", "root", files={"/etc/security/group.conf": "*;*;*;Al0000-2400;floppy\n"})
case("group no file", "auth required pam_group.so", "call c;state", "ann", files={"/etc/security/group.conf": None})
now = time.localtime()
day, hour = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"][now.tm_wday], now.tm_hour
other_day = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"][(now.tm_wday + 3) % 7]
span = f"{hour:02}00-{(hour + 1) % 25:02}00"
gap_ = f"{(hour + 3) % 24:02}00-{(hour + 4) % 24:02}00" if (hour + 4) % 24 > (hour + 3) % 24 else "0200-0300"
wrap = f"{(hour + 5) % 24:02}00-{(hour + 2) % 24:02}00"
for name, line in {"all day": "t;*;ann;Al0000-2400", "never": "t;*;ann;!Al0000-2400", "other user": "t;*;bob;!Al0000-2400", "today": f"t;*;ann;{day}0000-2400", "another day": f"t;*;ann;{other_day}0000-2400", "now": f"t;*;ann;Al{span}", "not now": f"t;*;ann;!Al{span}",
                   "later": f"t;*;ann;Al{gap_}", "not later": f"t;*;ann;!Al{gap_}", "around": f"t;*;ann;Al{wrap}", "or": f"t;*;ann;Al{gap_}|{day}0000-2400", "and": f"t;*;ann;Al0000-2400 & {other_day}0000-2400", "root only": "t;*;!root;!Al0000-2400", "all but today": f"t;*;ann;Al{day}0000-2400",
                   "unset": f"t;*;ann;{day}{day}0000-2400", "second counts": "t;*;ann;Al0000-2400\nt;*;ann;!Al0000-2400", "first counts": "t;*;ann;!Al0000-2400\nt;*;ann;Al0000-2400", "no time": "t;*;ann;", "bad": "t;*;ann;xx", "bad service": ";*;ann;!Al0000-2400", "short": "t;*;ann",
                   "bad hours": "t;*;ann;Al9900-9999", "lower": "t;*;ann;al0000-2400", "extra": "t;*;ann;!Al0000-2400;x", "ops": "t;*;ann||bob;!Al0000-2400", "tty": "t;tty*&!ttyp*;ann;!Al0000-2400", "group": "t;*;%dev;!Al0000-2400", "blank": "t ; * ; ann ; ! Al0000-2400", "long": "t;*;ann" + "|x" * 1500 + ";!Al0000-2400",
                   "stars": "t;*n*;ann;!Al0000-2400", "end star": "t;*1;ann;!Al0000-2400", "mid star": "t;t*1;ann;!Al0000-2400"}.items():
    case(f"time {name}", "account required pam_time.so", "set tty tty1;call m;call m silent", "ann", files={"/etc/security/time.conf": line + "\n"})
case("time no file", "account required pam_time.so", "call m", "ann", files={"/etc/security/time.conf": None}, log=True)
case("time other file", "account required pam_time.so conffile=/w0/t", "call m", "ann", files={"/w0/t": "t;*;ann;!Al0000-2400\n"}, log=True)
case("time unknown user", "account required pam_time.so", "call m", "nobody-here", files={"/etc/security/time.conf": "t;*;nobody-here;!Al0000-2400\n"})

OTHERS = {path: text for path, text in accounts("Ann 1020 1020 {0}\nprim 1021 902 {0}\n".format(f"{GOOD}:{TODAY - 10}:0:99999:7:::")).items() if text}
ACCESS = ["+:ann:ALL\n-:ALL:ALL", "-:ann:ALL", "-:ALL:ALL", "+:ALL:ALL", "-:ALL EXCEPT ann:ALL", "-:ALL EXCEPT bob:ALL", "-:(dev):ALL", "-:dev:ALL", "-:(ops):ALL", "-:ann:LOCAL", "-:ann:tty1", "-:ann:tty2", "-:ann:t", "-:ann:far.example.org", "-:ann:.example.org", "-:ann:192.168.1.", "-:ann:192.168.1.0/24", "-:ann:192.168.1.5",
          "-:ann:192.168.1.0/255.255.255.0", "-:ann:192.168.2.0/24", "-:ann:2001:db8::/32", "-:1000:ALL", "-:(1000):ALL", "-:(901):ALL", "-:ann,bob:ALL", "- : ann : ALL", "x:ann:ALL", "-:ann", "-:ann:", "::", "#-:ann:ALL", " -:ann:ALL", "-:ANN:ALL", "-:ann@t:ALL", "-:ann:ALL EXCEPT tty1", "-:ann:ALL EXCEPT LOCAL", "-:ann:NONE",
          "-:(ann):ALL", "-:ann:192.168.1.5/33", "-:ALL EXCEPT (dev) bob:LOCAL", "+:root:ALL\n-:ALL:ALL", "-:ann:pts/*", "-:all:all", "-:ann:0.0.0.0/0", "-:ann:192.168.1.5/32", "-:an:ALL", "-:ann:ALL\n+:ann:ALL", "+:ann:ALL\n-:ann:ALL", "-:ann:" + "h " * 700 + "ALL", "-:ann:ALL\\", "-:ann:\\\nALL"]
for line in ACCESS:
    for where in ("set tty tty1;", "set tty /dev/tty1;", "set tty ssh;set rhost far.example.org;", "set rhost 192.168.1.5;", "set rhost 2001:db8::1;", ""):
        if where in ("set tty tty1;", "set rhost 192.168.1.5;") or line in ("-:ann:LOCAL", "-:ann:tty1", "-:ann:t", "-:ann:far.example.org", "-:ann:.example.org", "-:ann:2001:db8::/32", "-:ann:ALL EXCEPT LOCAL", "-:ann:NONE"):
            case(f"access {line[:40]!r} {where}", "account required pam_access.so nodns", where + "call m", "ann", files={"/etc/security/access.conf": line + "\n"})
# Names are compared with their letters, and the own group of a user counts. Ann and prim are only here.
def access(user, rule, where="set tty tty1;", args="", **more):
    rest = "-:ALL:ALL" if rule[0] == "+" else "+:ALL:ALL"
    case(f"access names, {user} {rule} {where}{args}", "account required pam_access.so nodns" + args, where + "call m", user, files={"/etc/security/access.conf": f"{rule}\n{rest}\n", **OTHERS}, **more)
for user in ("ann", "Ann", "prim"):
    for rule in ("+:ann:ALL", "+:ANN:ALL", "-:ann:ALL", "-:ANN:ALL", "-:ALL EXCEPT ann:ALL", "+:(dev):ALL", "+:dev:ALL", "+:DEV:ALL", "-:(ops):ALL", "-:ops:ALL", "-:OPS:ALL", "+:ops:ALL", "-:(902):ALL", "-:902:ALL", "-:ALL EXCEPT ops:ALL"):
        access(user, rule)
    access(user, "-:ops:ALL", args=" nodefgroup")
for origin in ("tty1", "TTY1", "far.example", "FAR.example", ".EXAMPLE", "T", "t"):
    for where in ("set tty tty1;", "", "set rhost Far.example;"):
        access("ann", f"-:ann:{origin}", where)
for user in ("ann", "Ann", "prim"):
    for group in ("ops", "OPS", "dev", "wheel"):
        case(f"own group, succeed_if {user} {group}", f"auth required pam_succeed_if.so quiet user ingroup {group}", "call a", user, files=OTHERS)
        case(f"own group, succeed_if not {user} {group}", f"auth required pam_succeed_if.so quiet user notingroup {group}", "call a", user, files=OTHERS)
        case(f"own group, listfile {user} {group}", "auth required pam_listfile.so item=group sense=allow file=/w0/l onerr=fail", "call a", user, files={"/w0/l": group + "\n", **OTHERS})
        case(f"own group, listfile apply {user} {group}", f"auth required pam_listfile.so item=tty sense=deny file=/w0/l onerr=fail apply=@{group}", "set tty tty1;call a", user, files={"/w0/l": "tty1\n", **OTHERS})
        case(f"own group, wheel {user} {group}", f"auth sufficient pam_wheel.so trust group={group}\nauth required pam_deny.so", "call a", "root", uid={"ann": 1000, "Ann": 1020, "prim": 1021}[user], files=OTHERS)
        case(f"own group, group {user} {group}", "auth required pam_group.so", "call c;state", user, files={"/etc/security/group.conf": f"*;*;%{group};Al0000-2400;floppy\n", **OTHERS})
        case(f"own group, limits {user} {group}", "session required pam_limits.so", "call o;state", user, files={"/etc/security/limits.conf": f"@{group} - nofile 333\n", **OTHERS})
        case(f"own group, faillock {user} {group}", F.format(f" admin_group={group} deny=1"), bad + good, user, files=OTHERS, look=FL)
case("listfile group of two names", "auth required pam_listfile.so item=group sense=deny file=/w0/l onerr=fail", "call a", "ann", files={"/w0/l": "dev\n", **OTHERS, "/etc/group": "twin:x:901:\ndev:x:901:ann\n"})
for sense in ("allow", "deny"):
    case(f"listfile the case of a host, {sense}", f"auth required pam_listfile.so item=rhost sense={sense} file=/w0/l onerr=fail", "set rhost FAR.example;call a", "ann", files={"/w0/l": "far.example\n"})
# Netgroups of users and of hosts. The rule after the one with a netgroup says the opposite.
NETS = {"/etc/nsswitch.conf": "passwd: files\ngroup: files\nnetgroup: files\n", "/etc/netgroup": f"""people (,ann,) (-,old,)
all (,,)
none (-,-,-)
nested people (,root,)
loop1 loop2 (,ann,)
loop2 loop1 (,bob,)
farhosts (far.example,,) (192.168.1.5,-,)
Here ({os.uname().nodename},ann,)
there (elsewhere,ann,)
tty (tty1,,)
foreign (,ann,other.example)
CASE (FAR.EXAMPLE,ANN,)
"""}
def net(rule, user, where, files=NETS):
    rest = "-:ALL:ALL" if rule[0] == "+" else "+:ALL:ALL"
    case(f"netgroups, {user} {rule} {where}{'' if files is NETS else 'other source'}", "account required pam_access.so nodns", where + "call m", user, files={"/etc/security/access.conf": f"{rule}\n{rest}\n", **files})
NAMES = "people all none nested loop1 loop2 farhosts Here here there tty foreign CASE missing"
for name in NAMES.split() + [""]:
    for user in ("ann", "bob", "old"):
        net(f"+:@{name}:ALL", user, "set tty tty1;")
        net(f"+:@@{name}:ALL", user, "set tty tty1;")
        case(f"netgroups, succeed_if {user} {name}", f"auth required pam_succeed_if.so quiet user innetgr {name}", "call a", user, files=NETS)
        case(f"netgroups, succeed_if not {user} {name}", f"auth required pam_succeed_if.so quiet user notinnetgr {name}", "call a", user, files=NETS)
        case(f"netgroups, time {user} {name}", "account required pam_time.so", "set tty tty1;call m", user, files={"/etc/security/time.conf": f"*;*;@{name};!Al0000-2400\n", **NETS})
        case(f"netgroups, group {user} {name}", "auth required pam_group.so", "set tty tty1;call c;state", user, files={"/etc/security/group.conf": f"*;*;@{name};Al0000-2400;floppy\n", **NETS})
    for where in ("set tty tty1;", "set rhost far.example;", "set rhost Far.Example;", "set rhost 192.168.1.5;", ""):
        net(f"+:ann:@{name}", "ann", where)
        net(f"-:ann:@{name}", "ann", where)
for rule in ("-:@people:ALL", "-:ALL EXCEPT @people:ALL", "+:ALL:@@farhosts", "+:(@people):ALL", "+:@people@@farhosts:ALL"):
    net(rule, "ann", "set rhost far.example;")
for left in ("uid", "ruser", "tty", "service", "home"):
    for group in ("all", "people"):
        for ruser in ("ann", "bob"):
            case(f"netgroups, succeed_if on {left} {group} {ruser}", f"auth required pam_succeed_if.so quiet {left} innetgr {group}", f"set ruser {ruser};set tty ann;call a", "ann", files=NETS)
for where in ("set rhost far.example", "set rhost FAR.example", "set rhost near.example", "set rhost "):
    for group in ("farhosts", "people", "none", "CASE"):
        case(f"netgroups, succeed_if {group} {where}", f"auth required pam_succeed_if.so quiet user innetgr {group}", where + ";call a", "ann", files=NETS)
        case(f"netgroups, succeed_if not {group} {where}", f"auth required pam_succeed_if.so quiet user notinnetgr {group}", where + ";call a", "ann", files=NETS)
for name, source in {"nis": "netgroup: nis\n", "no line": "", "two": "netgroup: nis files\n"}.items():
    for sign in "+-":
        net(f"{sign}:@people:ALL", "ann", f"set tty {name[:3].strip()};", {**NETS, "/etc/nsswitch.conf": "passwd: files\ngroup: files\n" + source})
HALF = {**NETS, "/etc/netgroup": "people (,ann,) (,bob\nmore people\n"}
for sign in "+-":
    for name in ("people", "more", "missing"):
        for user in ("ann", "bob"):
            net(f"{sign}:@{name}:ALL", user, "set tty damaged;", HALF)
case("netgroups, the log of a missing one", "account required pam_access.so", "set tty tty1;call m;call m", "ann", files={"/etc/security/access.conf": "# a rule\n-:@missing:ALL\n", **NETS}, log=True)
for name, there in {"no file": {}, "a folder": {"/etc/netgroup/": ""}}.items():
    for sign in "+-":
        net(f"{sign}:@people:ALL", "ann", f"set tty {name[-4:]};", {**NETS, "/etc/netgroup": None, **there})
case("access.d is no folder", "account required pam_access.so", "call m", "ann", files={"/etc/security/access.d": "x"})
case("limits.d is no folder", "session required pam_limits.so", "call o", "ann", files={"/etc/security/limits.d": "x"})
# Where the rules are, and where the names in them lead.
NOTHING = {"/etc/pam.d/t": None, "/etc/pam.d/other": None}
yes, no = "auth required pam_permit.so\n", "auth required pam_debug.so auth=maxtries\n"
E, L, CONF = "/etc/pam.d", "/usr/lib/pam.d", "/etc/pam.conf"
for name, files in {"none": {E: None}, "usr/lib alone": {E: None, L + "/t": yes}, "usr/lib alone, other": {E: None, L + "/other": yes}, "usr/lib alone, another service": {E: None, L + "/u": yes},
                    "usr/lib empty": {E: None, L + "/": "", CONF: "t " + yes}, "usr/lib and the file": {E: None, L + "/t": yes, CONF: "t " + no}, "etc empty": {CONF: "t " + yes}, "etc empty, usr/lib": {L + "/t": yes},
                    "both": {E + "/t": yes, L + "/t": no}, "other in etc": {E + "/other": no, L + "/t": yes}, "both others": {E + "/other": no, L + "/other": yes}, "the file": {E: None, CONF: "t " + yes},
                    "the file, another service": {E: None, CONF: "u " + yes}, "etc is a file": {E: "x", CONF: "t " + yes}, "etc leads nowhere": {E: "->/none"},
                    **{f"{word.split()[-1]} from {top[1:4]}, in {'both' if len(under) > 1 else under[0][1:4]}": {**({E: None} if E not in (top, *under) else {}), top + "/t": word + " in\n", **{place + "/in": yes if place == E else no for place in under}}
                       for word in ("@include", "auth include", "auth substack") for top in (E, L) for under in ((E,), (L,), (E, L))}}.items():
    case(f"places, {name}", "", "call a", "root", files={**NOTHING, **files})
case("access no file", "account required pam_access.so", "call m", "ann", files={"/etc/security/access.conf": None}, log=True)
case("access all calls", "".join(f"{kind} required pam_access.so\n" for kind in D), "call a;call c;call m;call o;call x;call k", "ann", files={"/etc/security/access.conf": "-:ann:ALL\n"}, log=True)
case("access folder", "account required pam_access.so", "call m", "ann", files={"/etc/security/access.d/a.conf": "-:ann:ALL\n"}, log=True)
case("access other file", "account required pam_access.so accessfile=/w0/a", "call m", "ann", files={"/w0/a": "-:ann:ALL\n", "/etc/security/access.d/a.conf": "+:ann:ALL\n"}, log=True)
case("access other file missing", "account required pam_access.so accessfile=/w0/a", "call m", "ann", log=True)
case("access separators", "account required pam_access.so [fieldsep=|] [listsep=,]", "set tty h:0;call m", "ann", files={"/etc/security/access.conf": "-|ann|h:0\n"})
case("access nodefgroup", "account required pam_access.so nodefgroup", "call m", "ann", files={"/etc/security/access.conf": "-:dev:ALL\n"})
case("access unknown user", "account required pam_access.so", "call m", "nobody-here", files={"/etc/security/access.conf": "+:ALL:ALL\n"}, log=True)
case("access quiet", "account required pam_access.so quiet_log", "call m", "ann", files={"/etc/security/access.conf": "-:ALL:ALL\n"}, log=True)
case("access unknown option", "account required pam_access.so nope", "call m", "ann", files={"/etc/security/access.conf": "+:ALL:ALL\n"}, log=True)

for args in ("item=user sense=deny file=/w0/l onerr=succeed", "item=user sense=allow file=/w0/l onerr=fail", "item=user sense=deny file=/none onerr=succeed", "item=user sense=allow file=/none onerr=fail", "item=group sense=allow file=/w0/l onerr=fail", "item=shell sense=allow file=/w0/l onerr=fail",
             "item=tty sense=allow file=/w0/l onerr=fail", "item=rhost sense=allow file=/w0/l onerr=fail", "item=ruser sense=allow file=/w0/l onerr=fail", "item=tty sense=allow file=/w0/l onerr=fail apply=ann", "item=tty sense=allow file=/w0/l onerr=fail apply=bob", "item=tty sense=allow file=/w0/l onerr=fail apply=@dev",
             "item=tty sense=deny file=/w0/l onerr=fail apply=@ops", "sense=allow file=/w0/l onerr=fail", "item=user file=/w0/l onerr=fail", "item=user sense=allow onerr=fail", "item=user sense=allow file=/w0/l", "item=user sense=deny file=/w0/l", "item=nope sense=allow file=/w0/l onerr=succeed", "item=user sense=nope file=/w0/l onerr=fail",
             "item=user sense=deny file=/w0/l onerr=nope", "item=user sense=deny file=/w0/l onerr=fail nope", "item=user sense=deny file=/w0/l onerr=fail quiet", "", "onerr=succeed"):
    for user in ("ann", "bob", "nobody-here"):
        case(f"listfile {args} {user}", f"auth required pam_listfile.so {args}\nsession required pam_listfile.so {args}", "set tty /dev/tty1;set rhost far;set ruser rr;call a;call c;call o", user, files={"/w0/l": "ann\ndev\n/bin/bash\ntty1\nfar\n"})
case("listfile writable", "auth required pam_listfile.so item=user sense=allow file=/w0/l onerr=fail", "call a", "ann", files={"/w0/l": "ann\n"}, before="chmod 666 /w0/l", log=True)
case("listfile blanks", "auth required pam_listfile.so item=user sense=allow file=/w0/l onerr=fail", "call a", "ann", files={"/w0/l": " ann\nann \nANN\n#ann\n"})
case("listfile no newline", "auth required pam_listfile.so item=user sense=allow file=/w0/l onerr=fail", "call a", "ann", files={"/w0/l": "ann"})
case("listfile no tty", "auth required pam_listfile.so item=tty sense=deny file=/w0/l onerr=fail", "call a", "ann", files={"/w0/l": "ann"})
case("listfile no tty allow", "auth required pam_listfile.so item=tty sense=allow file=/w0/l onerr=succeed", "call a", "ann", files={"/w0/l": "ann"})

SKEL = {"/w0/skel/.profile": "p\n", "/w0/skel/d/x": "x\n", "/w0/skel/link": "->d/x"}
for args in ("", " umask=0077", " skel=/w0/skel", " skel=/none", " silent", " nope", " skel=/w0/skel umask=0022", " umask=x"):
    case(f"mkhomedir{args}", f"session required pam_mkhomedir.so{args}", "call o;call x", "ann", files={**SKEL, "/home/ann": None, "/etc/skel/a": "a\n"}, look=["/home"])
case("mkhomedir there", "session required pam_mkhomedir.so", "call o", "ann", files={"/home/ann/": ""}, look=["/home"])
case("mkhomedir there but a file", "session required pam_mkhomedir.so", "call o", "ann", files={"/home/ann": "x"}, look=["/home"])
case("mkhomedir no home folder", "session required pam_mkhomedir.so skel=/w0/skel", "call o", "ann", files={**SKEL, "/home": None}, look=["/home"])
every("mkhomedir defs", "session required pam_mkhomedir.so skel=/w0/skel", "call o", "ann", files={**SKEL, "/home/ann": None, "/etc/login.defs": "UMASK 027\n"}, look=["/home"])
case("mkhomedir unknown", "session required pam_mkhomedir.so", "call o", "nobody-here")

P = "password required pam_pwhistory.so{}\npassword required pam_unix.so sha512 use_authtok"
PAST = {"/etc/security/opasswd": f"ann:1000:2:{hashed('one-word-1')},{hashed('two-word-2')}\n"}
new = word("Newer-word-9", "Newer-word-9")
for name, args, answers, files in (("fresh", "", new, {}), ("known", "", word("one-word-1", "one-word-1"), PAST), ("known enforced", " enforce_for_root", word("one-word-1", "one-word-1"), PAST), ("current enforced", " enforce_for_root", word("good-secret", "good-secret"), PAST),
                                   ("retry", " enforce_for_root retry=2", word("one-word-1", "one-word-1") + new, PAST), ("remember 1", " remember=1", new, PAST), ("remember 0", " remember=0", new, PAST), ("remember 2", " remember=2", new, PAST),
                                   ("file", " file=/w0/o", new, {}), ("conf", "", new, {"/etc/security/pwhistory.conf": "remember = 1\nenforce_for_root\n", **PAST}), ("conf missing", " conf=/w0/none", new, {}), ("differ", "", word("Newer-word-9", "x"), {}),
                                   ("none", "", "", {}), ("type", " authtok_type=ACME", new, {}), ("use_authtok alone", " use_authtok", new, {}), ("remember many", " remember=900", new, PAST), ("remember bad", " remember=x", new, PAST), ("damaged", " enforce_for_root", new, {"/etc/security/opasswd": "ann:1000\nann:x:y:z\nbob:1:1:\n"}), ("empty new", "", word("", ""), {})):
    case(f"pwhistory {name}", P.format(args), answers + "call k", "ann", files=files, look=KEPT + ["/w0/o"], log=name in ("known", "conf missing"))
case("pwhistory as ann", P.format(""), word("good-secret", "one-word-1", "one-word-1") + "call k", "ann", files=PAST, look=KEPT, uid=1000)
case("pwhistory unknown", P.format(""), new + "call k", "nobody-here")

SH = "#!/bin/sh\necho args \"$@\"\necho err >&2\nid -u\nenv | grep -v PWD= | grep -v SHLVL | sort\ncat\nexit ${STATUS:-0}\n"
for args in ("/w0/s a b", "quiet /w0/s", "stdout /w0/s a", "expose_authtok stdout /w0/s", "log=/w0/log /w0/s", "type=auth stdout /w0/s", "type=open_session stdout /w0/s", "type=nope stdout /w0/s", "seteuid stdout /w0/s", "/none", "w0/s", "", "quiet", "stdout /w0/f", "quiet stdout /w0/f", "quiet_log /w0/f", "nope /w0/s", "stdout /w0/k", "stdout /w0/noexec",
             "stdout /bin/echo [a b] c"):
    case(f"exec {args}", f"auth optional pam_unix.so\nauth required pam_exec.so {args}\naccount required pam_exec.so {args}\nsession required pam_exec.so {args}", "set tty pts/1;set rhost far;answer good-secret;call a;call c;call m;call o;call x", "ann",
         files={"/w0/s": SH, "/w0/f": "#!/bin/sh\necho out\nexit 3\n", "/w0/k": "#!/bin/sh\nkill -9 $$\n", "/w0/noexec": "x"}, before="chmod 755 /w0/s /w0/f /w0/k", look=["/w0/log"], log=True)
case("exec environment", "session required pam_env.so\nsession required pam_exec.so stdout /w0/s", "call o", "ann", files={"/w0/s": SH, "/etc/environment": "AA=1\nPATH=/bin:/usr/bin\n"}, before="chmod 755 /w0/s")
OWN = {"/w0/s": '#!/bin/sh\nenv | grep -e ^A -e ^PATH -e ^LD_ | sort\n', "/etc/environment": "A1=system\nPATH=/usr/bin:/bin\nLD_BIND_NOW=1\n", "/home/ann/.pam_environment": "A1=own\nA2=own\nPATH=/own:/usr/bin:/bin\nLD_PRELOAD=/own.so\n"}
case("exec with a user's file", "auth required pam_env.so user_readenv=1\nsession required pam_env.so user_readenv=1\nsession required pam_exec.so stdout /w0/s", "call c;call o;env", "ann", files=OWN, before="chmod 755 /w0/s")
case("exec long output", "session required pam_exec.so stdout /w0/s", "call o", "ann", files={"/w0/s": "#!/bin/sh\nprintf '%01000d\\n' 5\nprintf 'no newline'\n"}, before="chmod 755 /w0/s")

for args in ("hello", "hello %u on %t from %H as %U at %s", "a  b", "%%x%n", "file=/w0/e", "file=/none", "", "file=/w0/e extra", "[a  b]", "100%", "%"):
    case(f"echo {args}", "".join(f"{kind} required pam_echo.so {args}\n" for kind in D), "set tty pts/1;set rhost far;set ruser rr;call a;call c;call m;call o;call x;call k;call a silent", "ann", files={"/w0/e": "for %u\nand %t\n"})
case("echo without items", "auth required pam_echo.so [%u|%t|%H|%U|%s]", "call a", "ann")

case("debug", "auth required pam_debug.so auth=user_unknown cred=cred_err\naccount required pam_debug.so acct=acct_expired\nsession required pam_debug.so open_session=session_err close_session=perm_denied\npassword required pam_debug.so prechauthtok=success chauthtok=authtok_err", "call a;call c;call d;call m;call o;call x;call k", "ann")
case("debug silent", "auth required pam_debug.so auth=success\nsession required pam_debug.so open_session=ignore", "call a silent;call o silent", "ann")
case("exec silent", "auth required pam_exec.so stdout /w0/s\nsession required pam_exec.so /none", "call a silent;call o silent", "ann", files={"/w0/s": SH}, before="chmod 755 /w0/s")
case("limits too many silent", "session required pam_limits.so", "call o silent", "ann", files={"/etc/security/limits.conf": "ann - maxlogins 0\n"})
case("unix account silent", "account required pam_unix.so", "call m silent", "gone")
case("unix password silent", "password required pam_unix.so", word("good-secret") + "call k silent", "ann", uid=1000)
for args in ("auth=nope", "nope", "auth=user_unknown auth=success", "auth=SUCCESS", "auth=", "prechauthtok=try_again"):
    case(f"debug {args}", f"auth required pam_debug.so {args}\npassword required pam_debug.so {args}", "call a;call c;call k", "ann")

for text in ("/bin/sh\n/bin/bash\n", "/bin/sh\n", None, "", "#/bin/bash\n", " /bin/bash\n", "/bin/bash \n", "/bin/bash"):
    every(f"shells {text!r}", "auth required pam_shells.so\naccount required pam_shells.so", "call a;call c;call m", "ann nobody-here", files={"/etc/shells": text})
case("shells writable", "auth required pam_shells.so", "call a", "ann", before="chmod 666 /etc/shells", log=True)
for args in ("", " file=/w0/p", " file=/none", " nope"):
    every(f"localuser{args}", "".join(f"{kind} required pam_localuser.so{args}\n" for kind in D), "call a;call c;call m;call o;call x;call k", "ann bob nobody-here an ann:x", files={"/w0/p": "ann:x\nbobby:x\nbob\n"})
case("lastlog2", "session required pam_lastlog2.so", "set tty pts/1;call o;call x;set rhost far.example;call o;call o", "ann")
case("lastlog2 host alone", "session required pam_lastlog2.so", "set rhost far.example;call o;call o;call o silent", "ann")
case("lastlog2 silent", "session required pam_lastlog2.so silent", "call o;call o", "ann")
case("loginuid twice", "session required pam_loginuid.so", "call o;state;call o;state", "ann")
case("loginuid of another", "session required pam_loginuid.so", "call o;set user bob;call o;state", "ann")
case("exec password", "password required pam_exec.so stdout /w0/s\npassword required pam_exec.so expose_authtok stdout /w0/s", "answer good-secret;call k", "ann", files={"/w0/s": SH}, before="chmod 755 /w0/s")
for args in (" even_deny_root root_unlock_time=5 deny=1", " root_unlock_time=5 deny=1", " admin_group=dev deny=1 unlock_time=60"):
    every(f"faillock arguments{args}", F.format(args), bad * 2 + good, "root ann bob")
# pam_pwquality comes with a package of its own. What it says of a password is in quality.py.
Q = "password required pam_pwquality.so{}\npassword required pam_unix.so sha512 use_authtok"
CONF = "/etc/security/pwquality.conf"
if glob.glob("/usr/lib/*/security/pam_pwquality.so"):
    for path in (CONF, CONF + ".d/a.conf", CONF + ".d/b.conf"):
        BASE[path] = None
    FOLDERS.append(CONF + ".d")
    short, fine = word("kqzw7"), word("kqzw7vpxm", "kqzw7vpxm")
    for name, args, answers in [("good", "", fine), ("short", "", short), ("two tries", " retry=2", short + fine), ("tries used up", " retry=3", short * 3), ("no more answers", " retry=3", short), ("typed wrong", " retry=2", word("kqzw7vpxm", "x") + fine),
                                ("typed wrong once", "", word("kqzw7vpxm", "x")), ("empty", " retry=2", word("") + fine), ("not enforcing", " enforcing=0", short + word("kqzw7")), ("only told", " enforcing=0 retry=2", short + word("x") + fine),
                                ("another word for it", " authtok_type=LDAP", fine), ("a type without a name", " authtok_type=", fine), ("use_authtok without one", " use_authtok", fine), ("use_first_pass without one", " use_first_pass", fine), ("try_first_pass without one", " try_first_pass", fine),
                                ("local only", " local_users_only", short), ("root too", " enforce_for_root", short), ("unknown word", " nope=1 minlen=4", short), ("no number", " minlen=x", short), ("a lower limit", " minlen=3", word("kqz7p")),
                                ("no dictionary", " dictpath=/none", fine), ("a dictionary is a text", " dictpath=/w0/words", word("vpxmkqzw", "vpxmkqzw")), ("without a dictionary", " dictpath=/none dictcheck=0", fine), ("silent", "", None)]:
        for user in ("bob", "nobody-here"):
            for uid in (0, 1001):
                case(f"pwquality {name}, {user} by {uid}", Q.format(args), "call k silent" if answers is None else answers + "call k", user, files={"/w0/words": "vpxmkqzw\n"}, uid=uid, look=["/etc/shadow"])
    for name, files in {"file": {CONF: "minlen = 12\n"}, "blanks": {CONF: "  minlen=12  # yes\n\n#difok = x\n"}, "no sign": {CONF: "minlen 12\n"}, "capitals": {CONF: "MinLen = 12\n"}, "unknown": {CONF: "nope = 1\nminlen = 12\n"}, "unknown later": {CONF: "minlen = 12\nnope = 1\n"},
                        "no number": {CONF: "minlen = x\nminlen = 12\n"}, "parts": {CONF + ".d/a.conf": "minlen = 12\n", CONF + ".d/b.conf": "minlen = 7\n"}, "parts and file": {CONF + ".d/a.conf": "minlen = 12\n", CONF: "minlen = 7\n"},
                        "a part is wrong": {CONF + ".d/a.conf": "nope\n", CONF: "minlen = 12\n"}, "tries": {CONF: "retry = 2\n"}, "for root": {CONF: "enforce_for_root\n"}, "not enforcing": {CONF: "enforcing = 0\n"}, "local": {CONF: "local_users_only\n"}}.items():
        for uid in (0, 1001):
            case(f"pwquality conf {name} by {uid}", Q.format(""), word("kqzw7") + fine + "call k", "bob", files=files, uid=uid)
            case(f"pwquality conf {name}, longer, by {uid}", Q.format(""), fine + "call k", "bob", files=files, uid=uid)
    case("pwquality after another", "password required pam_pwhistory.so\n" + Q.format(" use_authtok"), short + word("kqzw7") + "call k", "bob", uid=1001)
    case("pwquality with the old one", Q.format(""), word("good-secret", "good-secreT") + "call k", "ann", uid=1000)
    case("pwquality with a wrong old one", Q.format(""), word("bad", "kqzw7vpxm", "kqzw7vpxm") + "call k", "ann", uid=1000)
    case("pwquality other calls", "".join(f"{kind} optional pam_pwquality.so\n" for kind in D), "call a;call c;call m;call o;call x", "ann")
# The keys of a display. The one of ann and the one of root are for :7.
KEY = "for home in /home/ann /root; do rm -f $home/.Xauthority; XAUTHORITY=$home/.Xauthority xauth add :7 . 0123456789abcdef0123456789abcdef 2>/dev/null; done; for u in ann bob; do chown -R $u:$u /home/$u; done"
if os.path.exists("/usr/bin/xauth"):
    BASE.update({"/root/.xauth": None, "/home/ann/.xauth": None})
    def keys(name, user="bob", args="", steps="call o;env;call x", uid=1000, display=":7", before="", more=(), **rest):
        env = {**({} if display is None else {"DISPLAY": display}), **dict(more)}
        case(f"xauth {name}", f"session required pam_xauth.so {args}", steps, user, uid=uid, before=KEY + before, env=env, look=["/home/ann", "/home/bob"], **rest)
    for user in ("ann", "bob", "root", "sys1", "nobody-here"):
        for uid in (0, 1000, 1001, 4000):
            for steps in ("call o;env", "call o;env;call x;env", "call x"):
                keys(f"{user} by {uid} {steps}", user, uid=uid, steps=steps)
    for text in ("bob\n", "bob", "", "b*\n", "# x\nbob\n", " bob\n", "bob \n", "bob\r\n", "bobby\n", "ann\nbob\n", "b?b\n", "[ab]ob\n", "BOB\n", "bob ann\n", "!bob\n*\n", "old\n", "\n", "->/etc/shadow", "->/etc/passwd", "->/none"):
        for uid, home in ((0, "/root"), (1000, "/home/ann")):
            keys(f"export {text!r} by {uid}", uid=uid, files={f"{home}/.xauth/export": text})
        keys(f"export {text!r} for ann alone", "ann", files={"/home/ann/.xauth/export": text})
        keys(f"import {text!r}", files={"/home/bob/.xauth/import": text.replace("bob", "ann").replace("b", "a")})
    keys("export is a folder", files={"/home/ann/.xauth/export/x": "bob\n"})
    keys("the import of root", "root", files={"/root/.xauth/import": "old\n"})
    keys("root by its own list", uid=0, files={"/root/.xauth/export": "*\n", "/home/bob/.xauth/import": "old\n"})
    keys("without a display", display=None)
    keys("without a key", display=":8")
    keys("without a name of a display", display="")
    keys("this host", display="localhost:7.0")
    keys("another file", more={"XAUTHORITY": "/home/ann/k"}, before="; mv /home/ann/.Xauthority /home/ann/k")
    keys("another file, empty", more={"XAUTHORITY": ""})
    for args in ("systemuser=1001", "systemuser=1000", "systemuser=1001 targetuser=1001", "systemuser=2000 targetuser=1000", "nope systemuser=x", "xauthpath=/none", "xauthpath=/usr/bin/xauth", "xauthpath=/bin/true", "xauthpath=/bin/false"):
        keys(args, args=args)
    for uid in (499, 500):
        keys(f"for the account {uid}", "zed", files={"/etc/passwd": BASE["/etc/passwd"] + f"zed:x:{uid}:{uid}::/home/zed:/bin/sh\n"}, before=f"; mkdir -p /home/zed; chown {uid}:{uid} /home/zed")
case("access all networks", "account required pam_access.so nodns", "set rhost 192.168.1.5;call m", "ann", files={"/etc/security/access.conf": "+:ann:0.0.0.0/0\n-:ALL:ALL\n"})
case("issue", "auth required pam_issue.so issue=/w0/i\nauth required pam_unix.so", "answer ann;answer good-secret;call a;call c", None, files={"/w0/i": "Hello \\l\n"})

# The lines of the log that other programs look for. The rest is in words of our own.
# A source of groups that is down: root is asked about by the others, and for the others it is not known.
DOWN = {"/etc/nsswitch.conf": "passwd: files\ngroup: files sss\n", "/etc/sssd/sssd.conf": ""}
def lines(rules):
    return {**DOWN, "/etc/security/access.conf": rules, "/w0/groups": "ops\n", "/etc/security/limits.conf": "@ops - nofile 300\n", "/etc/security/group.conf": "t;*;%ops;Al0000-2400;floppy\n"}
for user in ("root", "ann"):
    for rules in ("-:(ops):ALL\n", "-:(902):ALL\n", "-:(wheel):ALL\n", "-:ALL EXCEPT ops:ALL\n", "+:(wheel):ALL\n-:ALL:ALL\n", "+:(ops):ALL\n-:ALL:ALL\n", "+:ALL EXCEPT ops:ALL\n-:ALL:ALL\n"):
        case(f"unknown groups, {user} {rules!r}", "account required pam_access.so", "call m", user, files=lines(rules))
    for name, rules in {"notingroup": "pam_succeed_if.so user notingroup ops", "ingroup": "pam_succeed_if.so user ingroup ops", "ingroup of two": "pam_succeed_if.so user ingroup ops:wheel",
                        "a list that refuses": "pam_listfile.so item=group sense=deny file=/w0/groups", "a list that lets in": "pam_listfile.so item=group sense=allow file=/w0/groups",
                        "a list for some": "pam_listfile.so item=user sense=deny file=/w0/groups apply=@ops"}.items():
        case(f"unknown groups, {user} {name}", f"auth required {rules}\nauth required pam_permit.so", "call a", user, files=lines(""))
    case(f"unknown groups, {user} limits and more groups", "session required pam_limits.so\nauth required pam_group.so", "call o;call c;state", user, files=lines(""))
    case(f"unknown groups, {user} counts as root", F.format(" admin_group=ops deny=1"), bad + good, user, files=lines(""), look=FL)
for args in ("deny group=ops", "group=ops", "group=wheel"):
    for uid in (0, 1000):
        case(f"unknown groups, {uid} wheel {args}", f"auth required pam_wheel.so {args}\nauth required pam_permit.so", "call a", "root", uid=uid, files=lines(""))
# The sessions of all members count, whichever source has the group. The record is of old, and of the process 1.
SEEN = "\7" + "\0" * 3 + "\1" + "\0" * 3 + "pts/7".ljust(36, "\0") + "old".ljust(32, "\0")
MANY = {"/run/utmp": SEEN.ljust(400 if os.uname().machine == "aarch64" else 384, "\0"), "/etc/nsswitch.conf": "passwd: files\ngroup: files extrausers\n", "/var/lib/extrausers/group": "team:x:3000:ann,old\n"}
for name, files in {"of another source": {}, "of a source that is down": DOWN}.items():
    for user in ("ann", "bob"):
        case(f"logins of a group {name}, {user}", "session required pam_limits.so", "call o", user, files={**MANY, "/etc/security/limits.conf": "%team - maxlogins 1\n", **files})
case("logins of a group, own group", "session required pam_limits.so", "call o", "ann", files={**MANY, "/etc/security/limits.conf": "%dev - maxlogins 1\n"})
# The modules see the name of a service in small letters, as the file has it.
for name in ("t", "T"):
    case(f"service {name}, time", "account required pam_time.so", "start T ann;call m", files={"/etc/security/time.conf": f"{name};*;*;!Al0000-2400\n"})
    case(f"service {name}, succeed_if", f"auth required pam_succeed_if.so service = {name}", "start T ann;call a")

LOGGED = "authentication failure|session (opened|closed) for|password changed|has expired|expired password|bad username|temporarily locked"
# Where ours differs on purpose, with the reason. bu-pam's manual page has the same list.
# What differs on purpose, and why. With two texts, the second has to be in what ours say.
MEANT = {
    **{f"access names, {name}": ("a name is not another one with other letters", f"m={code} ") for name, code in {
        "ann +:ANN": 6, "ann -:ANN": 0, "Ann +:ann": 6, "Ann +:ANN": 6, "Ann -:ann": 0, "Ann -:ANN": 0, "Ann -:ALL EXCEPT ann": 6, "ann -:ann:TTY1 set tty tty1": 0, "ann -:ann:T:": 0, "ann -:ann:T ": 0}.items()},
    "access '-:ANN:ALL'": ("a name is not another one with other letters", "m=0 "),
    "faillock guesses, calls of account alone": ("only a secret takes the failures away", "locked due to 3 failed"),
    "faillock guesses, visits without a secret": ("only a secret takes the failures away", "locked due to 3 failed"),
    "faillock guesses, a visit with a secret, in": ("authfail says no by itself", "b't00000100 t00000100'"),
    "faillock guesses, account after a refusal": ("only a secret takes the failures away", "t00000100 t00000100"),
    "faillock guesses, account for another": ("only a secret takes the failures away", "t00000100"),
    "faillock guesses, root in between": ("only a secret takes the failures away", "tty1"),
    "faillock guesses, authsucc without a secret": ("only a secret takes the failures away", "tty1"),
    "faillock guesses, a helper says yes to a wrong one, and then": ("only a success at the end takes the failures away", "t00000100 t00000100"),
    "faillock guesses, a module says yes to all": ("only a secret takes the failures away", "t00000100 t00000100"),
    "faillock guesses, a no after authsucc": ("only a success at the end takes the failures away", "tty1"),
    **{f"unknown groups, {name}": ("what is not known counts against the user", said) for name, said in {
        "ann '-:(ops)": "m=6 ", "ann '-:(902)": "m=6 ", "ann '+:ALL EXCEPT ops": "m=6 ", "ann notingroup": "a=7 ", "ann a list that refuses": "a=7 ",
        "ann a list for some": "a=3 ", "ann limits": "files [300, 300]", "1000 wheel deny": "a=6 "}.items()},
    "logins of a group": ("utmp(5) counts too, and so does who may be a member", "too many logins"),
    "faillock authfail alone": ("authfail says no by itself", "a=7 "),
    "faillock arguments root_unlock_time=5 deny=1 root": ("root_unlock_time implies even_deny_root", "4<The account is locked"),
    "faillock root time root": ("root_unlock_time implies even_deny_root", "4<The account is locked"),
    "listfile the case of a host, allow": ("the name of a host has no case", "a=0 "),
    "listfile the case of a host, deny": ("the name of a host has no case", "a=7 "),
    "access.d is no folder": ("what cannot be read lets nobody in", "m=26 "),
    "limits.d is no folder": ("what cannot be read lets nobody in", "o=3 "),
    "pwquality a dictionary is a text": ("a dictionary can be a list of words", "it is based on a dictionary word"),
    "group bad time": "a time that is wrong gives nothing",
    **{f"{name} without arguments, all": "the wait of an earlier call does not come back" for name in ("faildelay", "faillock", "unix")},
    "time long": "a rule of any length counts",
    "listfile item=shell sense=allow file=/w0/l onerr=fail nobody-here": "refused with another code",
    "mkhomedir skel=/none": "no home that is half made stays behind",
    "mkhomedir umask=x": "refused before the message",
    "pwhistory conf missing": "conf= is known, as in the manual page",
    "unix password remember": "the file of old passwords is made if it is missing",
    "unix account no expiry must": "no warning that 0 days are left",
    "env conf line 13": "a comment behind a value does not take the value away",
    "exec with a user's file": ("a program of the rules gets nothing that a user wrote", "4<A1=system> 4<PATH=/usr/bin:/bin>\n"),
    "netgroups, the log of a missing one": ("the log names the rule", "/etc/security/access.conf: line 2: there is no netgroup missing"),
    **{f"netgroups, {user} -:@{name}:ALL set tty {tty};": ("with a file that is damaged or cannot be read, a rule that refuses holds", "m=6") for user, name, tty in (("bob", "people", "damaged"), ("bob", "more", "damaged"), ("ann", "people", "lder"))},
    "loginuid require_auditd": "refused before the number is set",
    "faillock success clears": "each refusal has its line in the log at once",
    **{name: "not here yet, and so unknown" for name in ("canonicalize_user", "issue", "setquota")},
}

FILE = "/etc/pam.d/t"


def play(player, one, log):
    os.system("rm -rf " + " ".join(FOLDERS))
    for path, text in {**BASE, **{f"/home/{line.split()[0]}/": "" for line in USERS.splitlines()}, "/var/mail/": "", FILE: one["rules"] + "\n", **one["files"]}.items():
        put(path, text)
    for line in USERS.splitlines():
        name, uid, gid, _ = line.split(" ", 3)
        if os.path.isdir(f"/home/{name}"):
            os.system(f"chown -R {uid}:{gid} /home/{name}") if len(os.listdir(f"/home/{name}")) else os.chown(f"/home/{name}", int(uid), int(gid))
    if one["before"]:
        os.system(one["before"])
    log.take()
    def become():
        os.environ.update(one["env"])
        if one["uid"]:
            os.setresuid(one["uid"], 0, 0)
    start = "start t" if one["user"] is None else "start t " + one["user"]
    steps = [start] + [step for step in one["steps"].split(";") if step]
    lines = player.play(steps, preexec_fn=become, env={"PATH": "/usr/bin:/bin", **one["env"]})
    said = [line for line in steps if line.split()[0] not in ("answer", "set")]
    found = [f"{step}: {line}" for step, line in zip(said, lines)] + lines[len(said):]
    found += tree(one["look"])
    if one["log"]:
        for line in log.take():
            line = re.sub(r"^(\d+ )?(python3|pamtry)", "", line)
            if re.search(LOGGED, line) and "unix_chkpwd" not in line:
                found.append("log" + re.sub(r"\[\d+\]", "", line))
    return found


def main():
    show = "--show" in sys.argv
    program, *names = [arg for arg in sys.argv[1:] if arg != "--show"]
    log = Log()
    os.environ["TZ"] = "UTC"
    wrong, many, meant = 0, 0, 0
    for one in CASES:
        if names and not any(one["name"].startswith(name) for name in names):
            continue
        many += 1
        theirs = play(Debians(), one, log)
        if show:
            print(f"## {one['name']}\n   " + "\n   ".join(line[:900] for line in theirs))
            continue
        ours = play(Ours(program), one, log)
        # How long exactly a refusal takes is random.
        theirs, ours = [[re.sub(r"\.xauth\w{6,}", ".xauth-new", re.sub("wait<[^>]*>", "wait", line)) for line in lines] for lines in (theirs, ours)]
        if theirs != ours:
            why = next((MEANT[name] for name in MEANT if one["name"].startswith(name)), None)
            if why and (isinstance(why, str) or why[1] in "\n".join(ours)):
                meant += 1
                continue
            wrong += 1
            print(f"## {one['name']}: {one['rules'][:300]!r}")
            for at in range(max(len(theirs), len(ours))):
                their, our = [(lines + [""] * 99)[at] for lines in (theirs, ours)]
                print(f"   {our[:300]}" if their == our else f"   Debian {their[:600]}\n   ours   {our[:600]}")
    print(f"{many} cases, {wrong} differ, and {meant} on purpose")
    return wrong > 0


if __name__ == "__main__":
    sys.exit(main())
