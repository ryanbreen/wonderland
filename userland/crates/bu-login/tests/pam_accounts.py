#!/usr/bin/env python3
"""passwd, chsh, and chfn under rules of /etc/pam.d, each case with Debian's program and with ours.

It runs like pam.py, with its accounts and its terminal, as root in a throwaway Debian 13 container.
usage: pam_accounts.py OURS [--show] [NAME]...      OURS is a folder with our programs."""
import os, re, shutil, subprocess, sys

import pam

pam.USERS["root"] = (0, pam.HASH, ":20000:0:99999:7:::")
GOOD, NEW, NEXT = "good-secret\n", "Str4nge-new-word\n", "An0ther-odd-word\n"
WARN = "".join(f"{kind} optional pam_exec.so stdout /t/show\n" for kind in ("auth", "account", "session", "password"))
UNIX = "auth required pam_unix.so nodelay\naccount required pam_unix.so\nsession required pam_unix.so\npassword required pam_unix.so obscure sha512\n"
CHANGE = (("Current password:", GOOD), ("New password:", NEW), ("Retype new password:", NEW))
FRESH = (("New password:", NEW), ("Retype new password:", NEW))


def debug(kind, answer):
    """One kind of rules that answers like this, before the usual ones."""
    calls = {"auth": "auth", "account": "acct", "session": "open_session", "check": "prechauthtok", "password": "chauthtok"}
    return f"{'password' if kind == 'check' else kind} required pam_debug.so {calls[kind]}={answer}\n" + UNIX


CASES = []
def case(name, argv, uid=0, steps=(), rules=None, files=None, feed=None):
    CASES.append(dict(name=name, argv=argv, uid=uid, steps=steps, rules=rules or {}, files=files or {}, feed=feed))


# passwd
for who, uid, more in ("ann", 1000, ()), ("root", 0, ("ann",)):
    steps = CHANGE if uid else FRESH
    case(f"passwd by {who}", ["passwd", *more], uid, steps)
    case(f"passwd by {who}, traced", ["passwd", *more], uid, steps, {"passwd": WARN + UNIX})
    case(f"passwd -q by {who}", ["passwd", "-q", *more], uid, steps, {"passwd": WARN + UNIX})
    case(f"passwd -k by {who}", ["passwd", "-k", *more], uid, steps, {"passwd": WARN + UNIX})
    case(f"passwd by {who}, not the same", ["passwd", *more], uid, (*steps[:-1], ("Retype", "other\n")))
    case(f"passwd by {who}, a short one", ["passwd", *more], uid, (*steps[:-2], ("New", "ab\n"), ("Retype", "ab\n"), *FRESH))
    case(f"passwd by {who}, nothing typed", ["passwd", *more], uid, (*steps[:-2], ("New", "\n"), ("Retype", "\n"), ("New", "\x04")))
    case(f"passwd by {who}, the end of the input", ["passwd", *more], uid, (*steps[:-2], ("New", "\x04")))
    case(f"passwd by {who}, the interrupt key", ["passwd", *more], uid, (*steps[:-2], ("New", "\x03")))
    case(f"passwd by {who}, a text of the rules", ["passwd", *more], uid, steps, {"passwd": "password optional pam_echo.so hello %u from %s\n" + UNIX})
    case(f"passwd -q by {who}, a text of the rules", ["passwd", "-q", *more], uid, steps, {"passwd": "password optional pam_echo.so hello %u from %s\n" + UNIX})
    case(f"passwd by {who}, history", ["passwd", *more], uid, steps, {"passwd": "password required pam_pwhistory.so remember=3 use_authtok\npassword required pam_unix.so sha512 use_authtok\n"})
    case(f"passwd by {who}, history asks", ["passwd", *more], uid, (*steps[:-2], ("New", GOOD), ("Retype", GOOD), ("New", NEW), ("Retype", NEW)),
         {"passwd": "password required pam_pwhistory.so remember=3 retry=2 enforce_for_root\npassword required pam_unix.so sha512 use_authtok\n"})
    for answer in ("success", "authtok_err", "perm_denied", "try_again", "user_unknown", "authtok_lock_busy", "abort", "ignore"):
        case(f"passwd by {who}, check {answer}", ["passwd", *more], uid, steps, {"passwd": debug("check", answer)})
        case(f"passwd by {who}, update {answer}", ["passwd", *more], uid, steps, {"passwd": debug("password", answer)})
    case(f"passwd by {who}, no file", ["passwd", *more], uid, (), {"passwd": None})
    case(f"passwd by {who}, no rules for passwords", ["passwd", *more], uid, (), {"passwd": "auth required pam_permit.so\n", "other": "auth required pam_permit.so\n"})
    case(f"passwd by {who}, no rules at all", ["passwd", *more], uid, steps, {None: None})
    case(f"passwd by {who}, a broken rule", ["passwd", *more], uid, (), {"passwd": "password required\n" + UNIX})
    case(f"passwd by {who}, a missing include", ["passwd", *more], uid, (), {"passwd": "@include not-there\n" + UNIX})
    case(f"passwd by {who}, an unknown module", ["passwd", *more], uid, (), {"passwd": "password required pam_nowhere.so\n" + UNIX})
    case(f"passwd by {who}, permit alone", ["passwd", *more], uid, (), {"passwd": "password required pam_permit.so\n"})
    case(f"passwd -s by {who}", ["passwd", "-s", *more], uid, (), feed=NEW)
    case(f"passwd -s by {who}, traced", ["passwd", "-s", *more], uid, (), {"passwd": WARN + UNIX}, feed=NEW)
    case(f"passwd -s by {who}, two lines", ["passwd", "-s", *more], uid, (), feed=NEW + NEXT)
    case(f"passwd -s by {who}, a short one", ["passwd", "-s", *more], uid, (), feed="ab\n")
    case(f"passwd -s by {who}, no line", ["passwd", "-s", *more], uid, (), feed="")
    case(f"passwd by {who}, not on a terminal", ["passwd", *more], uid, (), feed=(GOOD if uid else "") + NEW + NEW)
    case(f"passwd -q -s by {who}", ["passwd", "-q", "-s", *more], uid, (), feed=NEW)
case("passwd by ann, a wrong old one", ["passwd"], 1000, (("Current password:", "no\n"),))
case("passwd by ann, a similar one", ["passwd"], 1000, (CHANGE[0], ("New", "good-secret1\n"), ("Retype", "good-secret1\n"), *FRESH))
case("passwd by ann, the same one", ["passwd"], 1000, (CHANGE[0], ("New", GOOD), ("Retype", GOOD), *FRESH))
case("passwd by ann, for bob", ["passwd", "bob"], 1000)
case("passwd by ann, for ann", ["passwd", "ann"], 1000, CHANGE)
case("passwd by ann, for root by number", ["passwd", "0"], 1000)
case("passwd by root for nobody", ["passwd", "nobody-here"])
case("passwd by old", ["passwd"], 1002, CHANGE)
case("passwd -k by old", ["passwd", "-k"], 1002, CHANGE)
case("passwd -k by root for old", ["passwd", "-k", "old"], 0, CHANGE)
case("passwd by gone", ["passwd"], 1003, CHANGE)
case("passwd by must", ["passwd"], 1004, CHANGE)
case("passwd by free", ["passwd"], 1005, FRESH)
case("passwd by daemon", ["passwd"], 1, (("Current password:", "x\n"),))
case("passwd for root", ["passwd"], 0, FRESH)
case("passwd -S by ann", ["passwd", "-S"], 1000, (), {"passwd": debug("check", "perm_denied")})
case("passwd -l by root", ["passwd", "-l", "ann"], 0, (), {"passwd": debug("check", "perm_denied")})
case("passwd -k -l by root", ["passwd", "-k", "-l", "ann"], 0, (), {"passwd": debug("check", "perm_denied")})
# chsh and chfn
PASS = (("Password:", GOOD),)
for tool, change in ("chsh", ("-s", "/bin/dash")), ("chfn", ("-r", "12")):
    ask = "Login Shell", "/bin/dash\n"
    if tool == "chfn":
        ask = "Room Number", "12\n"
    more = [(ask,)] if tool == "chsh" else [(ask, ("Work Phone", "\n"), ("Home Phone", "\n"))]
    for who, uid, target in ("ann", 1000, ()), ("root", 0, ("ann",)):
        steps = PASS if uid else ()
        case(f"{tool} by {who}", [tool, *change, *target], uid, steps)
        case(f"{tool} by {who}, traced", [tool, *change, *target], uid, steps, {tool: WARN + UNIX})
        case(f"{tool} by {who}, asks", [tool, *target], uid, (*steps, *(() if uid else (("Full Name", "Ann\n"),) if tool == "chfn" else ()), *more[0], *(() if uid or tool == "chsh" else (("Other", "\n"),))))
        case(f"{tool} by {who}, no file", [tool, *change, *target], uid, (), {tool: None})
        case(f"{tool} by {who}, no rules at all", [tool, *change, *target], uid, steps, {None: None})
        case(f"{tool} by {who}, a broken rule", [tool, *change, *target], uid, (), {tool: "auth required\naccount required pam_permit.so\n"})
        case(f"{tool} by {who}, a missing include", [tool, *change, *target], uid, (), {tool: "@include not-there\n" + UNIX})
        for kind in ("auth", "account", "session"):
            for answer in ("perm_denied", "auth_err", "maxtries", "new_authtok_reqd", "acct_expired", "user_unknown"):
                case(f"{tool} by {who}, {kind} {answer}", [tool, *change, *target], uid, PASS, {tool: debug(kind, answer)})
        case(f"{tool} by {who}, a text of the rules", [tool, *change, *target], uid, steps, {tool: "auth optional pam_echo.so hello auth\naccount optional pam_echo.so hello account\nsession optional pam_echo.so hello session\nauth sufficient pam_rootok.so\n" + UNIX})
        case(f"{tool} by {who}, not on a terminal", [tool, *change, *target], uid, (), feed=GOOD)
        case(f"{tool} by {who}, for bob", [tool, *change, "bob"], uid, ())
        case(f"{tool} by {who}, wrong", [tool, *(("-s", "/bin/not") if tool == "chsh" else ("-r", "1:2")), *target], uid, steps)
    case(f"{tool} by ann, a wrong password", [tool, *change], 1000, (("Password:", "no\n"),))
    case(f"{tool} by ann, the end of the input", [tool, *change], 1000, (("Password:", "\x04"),))
    case(f"{tool} by ann, the interrupt key", [tool, *change], 1000, (("Password:", "\x03"),))
    case(f"{tool} by free", [tool, *change], 1005, ())
    case(f"{tool} by free, nullok", [tool, *change], 1005, (), {tool: UNIX.replace("nodelay", "nodelay nullok")})
    case(f"{tool} by old", [tool, *change], 1002, PASS)
    case(f"{tool} by must", [tool, *change], 1004, PASS)
    case(f"{tool} by gone", [tool, *change], 1003, PASS)
    case(f"{tool} by daemon", [tool, *change], 1, PASS)
    case(f"{tool} by root for daemon", [tool, *change, "daemon"], 0, ())
    case(f"{tool} by root for nobody", [tool, *change, "nobody-here"], 0, ())
case("chfn by ann, a field she may not change", ["chfn", "-f", "Me"], 1000, PASS)
case("chfn by ann, a session as in the packages", ["chfn", "-r", "12"], 1000, PASS, {"chfn": WARN + "@include common-auth\n@include common-account\n@include common-session\n"})

# What differs on purpose, and what then has to be there.
MEANT = {
    **{f"passwd by {who}, the interrupt key": ("the key ends the program", "Password change has been aborted.") for who in ("ann", "root")},
    **{f"passwd {how}": ("the options are not listed again", "only root can use --stdin/-s option") for how in
       ("-s by ann", "-s by ann, traced", "-s by ann, two lines", "-s by ann, a short one", "-s by ann, no line", "-q -s by ann")},
    "passwd -k -l by root": ("the options are not listed again", "passwd: "),
    "passwd -s by root, no line": ("the status says that nothing changed", "passwd: password unchanged"),
    **{f"{tool} by {who}, no rules at all": ("without any rules the program checks the password itself",) for tool in ("passwd", "chsh", "chfn") for who in ("ann", "root")},
    **{f"passwd by {who}, a missing include": ("the text says what a wrong rule says elsewhere", "passwd: password unchanged") for who in ("ann", "root")},
}


def state(uid):
    """The entries of the user of the case, with each password as the one that it is."""
    out = []
    for line in open("/etc/shadow"):
        name, hashed, *rest = line.rstrip("\n").split(":")
        for text in (GOOD, NEW, NEXT, "ab", "good-secret1"):
            text = text.strip()
            code = 'print crypt($ARGV[0], $ARGV[1]) eq $ARGV[1] ? "yes" : "no"'
            if len(hashed) > 20 and subprocess.run(["perl", "-e", code, text, hashed], capture_output=True, text=True).stdout == "yes":
                hashed = f"[{text} {hashed.split('$')[1] if hashed.split('$')[1] != 'y' else 6}]"
        if hashed != pam.USERS.get(name, ("", "*"))[1] and "[good-secret 6]" != hashed:
            today = "today" if rest[0] not in ("20000", "10000", "0") else rest[0]
            out.append(":".join([name, hashed, today, *rest[1:]]))
    for line in open("/etc/passwd"):
        if ":::" not in line.replace("::/", ":::", 1) or not line.rstrip().endswith(("/bin/sh", "nologin")):
            out.append(line.strip())
    if os.path.exists("/etc/security/opasswd"):
        out += [re.sub(r"\$.*", "HASH", line.strip()) for line in open("/etc/security/opasswd")]
    return out


def feed(argv, uid, text, env):
    """Run a program without a terminal."""
    done = subprocess.run(argv, input=text.encode(), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env, user=uid, group=uid, extra_groups=[uid],
                          start_new_session=True, timeout=30, cwd="/")
    return done.stdout.decode("utf-8", "backslashreplace"), f"exit {done.returncode}"


def main():
    args = [arg for arg in sys.argv[1:] if arg != "--show"]
    ours, names = args[0], args[1:]
    os.makedirs("/t", exist_ok=True)
    if not os.path.exists("/t/pam.d"):
        shutil.copytree("/etc/pam.d", "/t/pam.d")
    os.makedirs("/ours", exist_ok=True)
    for name in ("passwd", "chsh", "chfn"):
        if os.path.exists(f"{ours}/{name}"):
            shutil.copy(f"{ours}/{name}", f"/ours/{name}")
            os.chmod(f"/ours/{name}", 0o4755)
    wrong = many = meant = 0
    for one in CASES:
        if names and not any(one["name"].startswith(name) for name in names):
            continue
        many += 1
        found = []
        for folder in ("/usr/bin/", "/ours/") if "--show" not in sys.argv else ("/usr/bin/",):
            pam.reset(one["rules"], {"/etc/shells": "/bin/sh\n/bin/dash\n/bin/bash\n", **one["files"]})
            env = {"PATH": "/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/", "TERM": "dumb", "LANG": "C"}
            argv = [folder + one["argv"][0], *one["argv"][1:]]
            said, how = feed(argv, one["uid"], one["feed"], env) if one["feed"] is not None else pam.play(argv, one["uid"], one["steps"], env)
            found.append((pam.clean(said, folder), how, state(one["uid"])))
        if "--show" in sys.argv:
            print(f"## {one['name']}: {found[0][1]}\n" + "\n".join("   " + line for line in [*found[0][0].rstrip("\n").split("\n"), *found[0][2]]))
        elif found[0] != found[1]:
            if one["name"] in MEANT and all(text in found[1][0] for text in MEANT[one["name"]][1:]):
                meant += 1
                continue
            wrong += 1
            print(f"## {one['name']}")
            for who, (said, how, left) in zip(("Debian", "ours"), found):
                print(f"   {who}: {how}\n" + "\n".join("      " + line for line in [*said.rstrip("\n").split("\n"), *left]))
    print(f"{many} cases, {wrong} differ, and {meant} on purpose")


if __name__ == "__main__":
    main()
