"""pam_namespace beside the module of that name in Debian's libpam. Each case opens and closes a session,
and a script that pam_exec runs in it says what is mounted there and what the folders are; after
the session the same script says what is left outside. Runs in a container of Debian that may mount, with
python3, as its root:

    python3 spaces.py PAMTRY [PART OF A NAME]... [--show]"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import modules as M
from players import Debians, Log, Ours

CONF, INIT = "/etc/security/namespace.conf", "/etc/security/namespace.init"
LOOK = r"""#!/bin/sh
[ "$(readlink /proc/self/ns/mnt)" = "$(cat /p/ns)" ] && echo outside || echo inside
awk '$5 ~ /^\/(p|home)(\/|$)/ { for (i = 7; $i != "-"; i++); more = $(i + 1) == "tmpfs" ? $(i + 1) " " $(i + 3) : ""; print "mount", $4, $5, $6, (i > 7 ? substr($7, 1, index($7, ":") - 1) (i > 8 ? "+" : "") : ""), more }' /proc/self/mountinfo
find /p /home/ann ! -path /p/look ! -path /p/ns -printf '%p %y %m %U:%G %l\n' | sort
exit 0
"""
CASES = []


def case(name, conf, args="", user="ann", before="", files=(), steps="call o;call x", log=True, more=""):
    CASES.append(dict(name=name, conf=conf, args=args, user=user, before=before, files=dict(files), steps=steps, log=log, more=more))


P = "/p/tmp /p/inst/ "
case("user", P + "user")
case("user, twice", P + "user", steps="call o;call x;call o;call x")
case("user, root", P + "user", user="root")
case("prefix", "/p/tmp /p/inst/of- user")
case("instance is there", P + "user", before="mkdir -m 751 /p/inst/ann; chown bob:dev /p/inst/ann; echo x > /p/inst/ann/x")
case("instance is a file", P + "user", before="touch /p/inst/ann")
case("instance is a link", P + "user", before="mkdir /p/else; ln -s /p/else /p/inst/ann")
case("instance of the dir's own mode", P + "user", before="chmod 2750 /p/tmp; chown ann:dev /p/tmp")
for mode in "700", "755", "100", "001":
    case(f"parent {mode}", P + "user", before=f"chmod {mode} /p/inst")
    case(f"parent {mode}, ignored", P + "user", "ignore_instance_parent_mode", before=f"chmod {mode} /p/inst")
case("parent of another", P + "user", before="chown ann /p/inst")
case("parent of another group", P + "user", before="chgrp ann /p/inst")
case("parent of another, ignored", P + "user", "ignore_instance_parent_mode", before="chown ann /p/inst")
case("parent missing", "/p/tmp /p/none/ user")
case("parent is a link", "/p/tmp /p/link/ user", before="ln -s inst /p/link")
case("parent below a folder of the user", "/p/tmp /p/his/inst/ user", before="mkdir -p /p/his/inst; chmod 0 /p/his/inst; chown ann /p/his")
case("dir missing", "/p/none /p/inst/ user")
case("dir is a file", "/p/file /p/inst/ user", before="touch /p/file")
case("dir is a link", "/p/link /p/inst/ user", before="ln -s tmp /p/link")
case("dir below a link", "/p/link/d /p/inst/ user", before="ln -s tmp /p/link; mkdir /p/tmp/d")
case("dir below a folder of the user", "/p/his/d /p/inst/ user", before="mkdir -p /p/his/d; chown ann /p/his")
case("dir with a slash", "/p/tmp/ /p/inst/ user")
case("dir with slashes", "/p//tmp /p//inst/ user")
for flags in ("create", "create=", "create=01777", "create=0711,bob", "create=0711,,dev", "create=1777", "create=0700,root,root", "create=711,bob", "create=711,,dev", "create=,bob,dev", "create=9", "create=700,nobody-here", "create=700,ann,nobody-here",
              "create=700,1001", "create=77777", "create=750,ann,dev,x", "create=-1", "create=0"):
    case(f"make {flags}", f"/p/new /p/inst/ user:{flags}")
case("make, is there", "/p/tmp /p/inst/ user:create=700,bob,dev")
case("make, two levels", "/p/a/b /p/inst/ user:create=700")
case("make, tmpfs", "/p/new none tmpfs:create=0751,bob,dev")
case("make, below the home", "$HOME/a/b /p/inst/ user:create")
for method in ("tmpfs", "tmpdir", "level", "context", "both", "User", "user:", "user:x", "user:shared", "level:shared", "context:shared", "tmpfs:shared", "tmpfs:mntopts=size=64k", "tmpfs:mntopts=size=64k,mode=700",
               "tmpfs:mntopts=nosuid,nodev,noexec", "tmpfs:mntopts=noexec,size=1M,nr_inodes=20", "tmpfs:mntopts=", "tmpfs:mntopts", "tmpfs:mntopts=bogus", "tmpfs:mntopts=ro", "user:mntopts=nosuid", "tmpdir:mntopts=nosuid",
               "tmpdir:shared", "user:noinit:shared", "level:gen", "tmpfs:mntopts=size=1M:noinit", "user:iscript=", "user:iscript"):
    case(f"method {method}", P + method)
case("tmpfs, no prefix", "/p/tmp tmpfs tmpfs")
case("tmpfs, no parent", "/p/tmp /none/none tmpfs")
case("tmpfs, mode of the dir", "/p/tmp x tmpfs", before="chmod 2750 /p/tmp; chown ann:dev /p/tmp")
case("tmpdir, parent 755", P + "tmpdir", before="chmod 755 /p/inst")
case("tmpdir, prefix", "/p/tmp /p/inst/of- tmpdir")
case("tmpdir, inside the folder", "/p/tmp /p/tmp/.of/ tmpdir", before="mkdir -m 0 /p/tmp/.of")
case("tmpdir, files left", P + "tmpdir", more="session optional pam_exec.so /bin/touch /p/tmp/x\n")
case("user, files left", P + "user", more="session optional pam_exec.so /bin/touch /p/tmp/x\n")
case("home", "$HOME $HOME/$USER.inst/inst- user", before="mkdir -p /home/ann/ann.inst; chmod 0 /home/ann/ann.inst; chown -R ann /home/ann; chown root /home/ann/ann.inst")
case("home, elsewhere", "$HOME /p/inst/ user", before="echo x > /home/ann/x; chown ann /home/ann/x")
case("user in the path", "/p/$USER /p/inst/$USER- user", before="mkdir /p/ann")
case("variables inside of words", "/p/x$USERx$HOME /p/inst/ user", before="mkdir -p /p/xannx/home/ann")
case("other variable", "/p/$NAME /p/inst/ user", before="mkdir /p/$NAME")
case("escaped variable", r"/p/\$USER /p/inst/ user", before="mkdir '/p/$USER'")
case("quotes", '"/p/a b" "/p/inst/" "user" "root"', before="mkdir '/p/a b'")
case("quotes inside of a word", '/p/a" "b /p/inst/ user', before="mkdir '/p/a b'")
case("quote without an end", '"/p/a b /p/inst/ user')
case("escapes", r"/p/a\ b /p/inst/ user", before="mkdir '/p/a b'")
case("escape of a tab", r"/p/a\tb /p/inst/ user", before="mkdir '/p/a\tb'")
case("escape in quotes", r'"/p/a\"b" /p/inst/ user', before="mkdir '/p/a\"b'")
case("escape of another letter", r"/p/a\xb /p/inst/ user", before="mkdir '/p/axb' '/p/a\\xb'")
case("single quotes", "'/p/a b' /p/inst/ user", before="mkdir '/p/a b'")
case("tabs", "\t/p/tmp\t/p/inst/\t \tuser\t")
case("comment behind", P + "user # root,ann")
case("comment next to it", P + "user#x")
case("comment in quotes", '"/p/#a" /p/inst/ user', before="mkdir '/p/#a'")
case("line goes on", "/p/tmp \\\n/p/inst/ user")
case("carriage return", P + "user\r")
for who in "root,adm", "ann", "bob,ann", "~ann", "~bob", "~", "~bob,ann", "nobody-here", "~nobody-here", "nobody-here,ann", "1000", "~1000", "ann,", ",ann", "@ann", "ann bob", "bob ann", '"bob, ann"', "~~ann", "ann,~bob", "%ann", "ALL", "~nobody-here,ann", "bob,,ann", "ann,ann":
    case(f"list {who}", P + "user " + who)
case("list, root", P + "user root", user="root")
case("list, ~ and root", P + "user ~ann", user="root")
for line in ("/p/tmp", "/p/tmp /p/inst/", "tmp /p/inst/ user", "/p/tmp inst/ user", "/p/../p/tmp /p/inst/ user", "/p/tmp /p/../p/inst/ user", "/p/./tmp /p/inst/ user", "/p/tmp /p/inst user", "/p/tmp /p/inst/.. user", "/p/a..b /p/inst/ user", "/ /p/inst/ user",
             "$HOME/../tmp /p/inst/ user", '"" /p/inst/ user', '/p/tmp "" user', "/p/tmp $USER user", "/p/tmp / user", P + "bogus"):
    case(f"line {line}", line + "\n/p/two /p/inst/two- user", before="mkdir /p/two; mkdir /p/a..b")
    case(f"line {line}, passed over", line + "\n/p/two /p/inst/two- user", "ignore_config_error", before="mkdir /p/two; mkdir /p/a..b")
case("no file", None)
case("no file, private", None, "mount_private")
case("nothing", "")
case("only a comment", "# x\n\n   \n")
case("nobody's, no space of its own", P + "user ann", steps="call o;call o;call x;call x")
D = "/etc/security/namespace.d/"
case("folder of files", P + "user", files={D + "b.conf": "/p/b /p/inst/b- user\n", D + "a.conf": "/p/a /p/inst/a- user\n", D + "c": "/p/c /p/inst/c- user\n", D + ".d.conf": "/p/d /p/inst/d- user\n"}, before="mkdir /p/a /p/b /p/c /p/d")
case("folder alone", None, files={D + "a.conf": "/p/a /p/inst/a- user\n"}, before="mkdir /p/a")
case("folder with an error", P + "user", files={D + "a.conf": "/p/a x\n"}, before="mkdir /p/a")
case("two folders", P + "user\n/p/two /p/inst/two- user", before="mkdir /p/two")
case("one in the other", "/p/tmp /p/inst/ user\n/p/tmp/in /p/inst/in- user", before="mkdir /p/tmp/in")
case("one in the other, the other way", "/p/tmp/in /p/inst/in- user\n/p/tmp /p/inst/ user", before="mkdir /p/tmp/in")
case("one twice", P + "user\n" + "/p/tmp /p/inst/b- user")
case("instances inside", "/p/tmp /p/tmp/inst/ user", before="mkdir -m 0 /p/tmp/inst")
case("instances of the second inside of the first", "/p/tmp /p/inst/ user\n/p/two /p/tmp/inst/ user", before="mkdir /p/two; mkdir -m 0 /p/tmp/inst")
case("the second fails", P + "user\n/p/none /p/inst/two- user")
SAYS = '#!/bin/sh\necho "$# $*" >> /p/log; id -u >> /p/log; pwd >> /p/log; [ -e "$1/x" ] && echo seen >> /p/log; touch "$1/x"; env | sort | grep -v "^\\(PWD\\|SHLVL\\|_\\|OLDPWD\\|MALLOC\\|ANSWER\\|LC_CTYPE\\|PATH\\|PYTHON\\|HOME\\|HOSTNAME\\|B\\|TZ\\)=" >> /p/log; '
script = lambda status: {INIT + "+x": SAYS + f"exit {status}\n"}
case("script", P + "user", files=script(0))
case("script, twice", P + "user", files=script(0), steps="call o;call x;call o;call x")
case("script, tmpfs", P + "tmpfs", files=script(0))
case("script, tmpdir", P + "tmpdir", files=script(0))
case("script, says no", P + "user", files=script(3))
case("script, killed", P + "user", files={INIT + "+x": "#!/bin/sh\nkill -9 $$\n"})
case("script, noinit", P + "user:noinit", files=script(3))
case("script, not a program", P + "user", files={INIT: SAYS})
case("script, no such interpreter", P + "user", files={INIT + "+x": "#!/none\n"})
case("script, its own", P + "user:iscript=/p/own", files={"/p/own+x": SAYS, **script(3)})
case("script, below the folder", P + "user:iscript=own", files={D + "own+x": SAYS, **script(3)})
case("script, its own and none", P + "user:iscript=/p/none", files=script(0))
case("script, its own is no program", P + "user:iscript=own", files={D + "own": SAYS})
case("script, noinit and its own", P + "user:noinit:iscript=/p/own", files={"/p/own+x": SAYS})
case("script, its own and noinit", P + "user:iscript=/p/own:noinit", files={"/p/own+x": SAYS})
case("script writes", P + "user", files={INIT + "+x": "#!/bin/sh\necho out; echo error >&2\n"})
for args in ("debug", "unmnt_remnt", "unmnt_only", "require_selinux", "gen_hash", "unmount_on_close", "mount_private", "bogus", "use_current_context", "use_default_context", "unmount_on_close debug", "ignore_config_error", "unmnt_remnt unmnt_only"):
    case(f"option {args}", P + "user", args)
    case(f"option {args}, tmpdir and tmpfs", "/p/tmp /p/inst/ tmpdir\n/p/two none tmpfs", args, before="mkdir /p/two")
case("again for another user", P + "user", "unmnt_remnt", before="mkdir -m 1777 /p/inst/bob; touch /p/inst/bob/of-bob; mount --bind /p/inst/bob /p/tmp")
case("again without the option", P + "user", before="mkdir -m 1777 /p/inst/bob; touch /p/inst/bob/of-bob; mount --bind /p/inst/bob /p/tmp")
case("only undone", P + "user", "unmnt_only", before="mkdir -m 1777 /p/inst/bob; touch /p/inst/bob/of-bob; mount --bind /p/inst/bob /p/tmp")
for args in "", "mount_private", "unmount_on_close":
    case(f"shared {args}", P + "user", args, before="mount --bind /p /p; mount --make-shared /p")
    case(f"shared, tmpfs {args}", P + "tmpfs", args, before="mount --bind /p /p; mount --make-shared /p")
case("a mount below", P + "user", before="mkdir /p/tmp/m; mount -t tmpfs none /p/tmp/m")
case("a mount below the instance", P + "user", before="mkdir -m 1777 /p/inst/ann; mkdir /p/inst/ann/m; mount -t tmpfs none /p/inst/ann/m")
case("parent 1000", P + "user", before="chmod 1000 /p/inst")
case("parent 2000", P + "user", before="chmod 2000 /p/inst")
case("parent missing, two levels", "/p/tmp /p/no/ne/ user")
case("parent missing, in a folder of the user", "/p/tmp /p/his/inst/ user", before="mkdir /p/his; chown ann /p/his")
case("parent is a file", "/p/tmp /p/file/ user", before="touch /p/file")
for owner in "root", "ann":
    case(f"dir is a link of {owner} in a folder of the user", "/p/his/link /p/inst/ user", before=f"mkdir /p/his /p/other; ln -s /p/other /p/his/link; chown ann /p/his; chown -h {owner} /p/his/link")
    case(f"parent is a link of {owner} in a folder of the user", "/p/tmp /p/his/link/ user", before=f"mkdir /p/his; ln -s /p/inst /p/his/link; chown ann /p/his; chown -h {owner} /p/his/link")
    case(f"dir is a link of {owner} in a folder for all", "/p/tmp/link /p/inst/ user", before=f"mkdir /p/other; ln -s /p/other /p/tmp/link; chown -h {owner} /p/tmp/link")
    case(f"dir is a link of {owner}", "/p/link /p/inst/ user", before=f"mkdir /p/other; ln -s /p/other /p/link; chown -h {owner} /p/link")
    case(f"dir is a link of {owner} to one of the user", "/p/link /p/inst/ user", before=f"mkdir /p/other; chown ann /p/other; ln -s /p/other /p/link; chown -h {owner} /p/link")
case("dir below a link of the user", "/p/his/link/d /p/inst/ user", before="mkdir -p /p/his /p/other/d; ln -s /p/other /p/his/link; chown -h ann /p/his /p/his/link")
case("dir in a folder of the group", "/p/his/d /p/inst/ user", before="mkdir -p /p/his/d; chown :dev /p/his; chmod 775 /p/his")
case("make, in a folder of the user", "/p/his/d /p/inst/ user:create=0700", before="mkdir -p /p/his; chown ann /p/his")
for text in r'"/p/a\ b"', r"/p/a\bb", r"/p/a\nb", r"/p/a\\b", "/p/a\\", r"/p/a\#b", r"/p/a\"b", r"/p/a\073b", '/p/a""b', r'"/p/a\tb"':
    case(f"word {text}", text + " /p/inst/ user", before=r"""cd /p; mkdir 'a b' 'a\ b' 'a\nb' 'a\bb' 'a\\b' 'a\b' abb anb 'a#b' 'a"b' ab a 'a;b' 'a\tb' a073b 'a '; mkdir "$(printf 'a\bb')" """)
case("ruser", P + "user", "unmnt_remnt", steps="set ruser bob;call o;call x", before="mkdir -m 1777 /p/inst/bob; mount --bind /p/inst/bob /p/tmp")
case("ruser, not for him", P + "user bob", "unmnt_remnt", steps="set ruser bob;call o;call x", before="mkdir -m 1777 /p/inst/bob; mount --bind /p/inst/bob /p/tmp")
case("ruser, not for the new one", P + "user ann", "unmnt_remnt", steps="set ruser bob;call o;call x", before="mkdir -m 1777 /p/inst/bob; mount --bind /p/inst/bob /p/tmp")
case("ruser, for nobody", P + "user ann,bob", "unmnt_remnt", steps="set ruser bob;call o;call x", before="mkdir -m 1777 /p/inst/bob; mount --bind /p/inst/bob /p/tmp")
case("ruser, only undone", P + "user bob", "unmnt_only", steps="set ruser bob;call o;call x", before="mkdir -m 1777 /p/inst/bob; mount --bind /p/inst/bob /p/tmp")
case("ruser, home", "$HOME /p/inst/$USER- user", "unmnt_remnt", steps="set ruser bob;call o;call x", before="mkdir -m 1777 /p/inst/bob; mount --bind /p/inst/bob /home/bob")
case("ruser is unknown", P + "user", "unmnt_remnt", steps="set ruser none-such;call o;call x")
case("ruser is unknown, no option", P + "user", steps="set ruser none-such;call o;call x")
case("script, create", "/p/new /p/inst/ user:create=0700", files=script(0))
case("script, level", P + "level", files=script(0))
case("script, dir below another", "/p/his/d /p/inst/ user", files=script(0), before="mkdir -p /p/his/d; chown ann /p/his")
case("no such user", P + "user", user="nobody-here")
case("close alone", P + "user", steps="call x")
case("silent", P + "user", steps="call o silent;call x silent")
# Where ours differs on purpose: the cases, the lines that may differ then, and why.
MEANT = [
    (r"make create=(\d{3,5}|\d+,.*|9|-1)$", ".*", "a mode is in octal digits, with a 0 before it or without"),
    (r"(method|option|script|tmpdir).*(tmpdir|prefix|left|inside)", r"^(x|outside): .*(RANDOM|/p/tmp/x)|^x=|bin/touch", "the folder for the time of a session goes with it"),
    (r"one in the other$|the second fails|script, (killed|not a program|its own is no program)", r"mount /p/inst|/p/tmp", "a session that does not begin leaves no mounts"),
    (r"shared", r"mount ", "no mount of a session shows up outside, whatever is shared"),
    (r"instances of the second inside", r"mount /p/inst/ann/inst /p/tmp/inst", "an open folder is what is mounted, so its path needs no mount of its own"),
    (r"option mount_private(, .*)?$", r"mount |^outside", "with mount_private nothing of the system shows up in the session"),
    (r"(dir|script, dir) (below|in) |make, in a folder", r"^x: ", "the mounts stay for the programs that are left, below any folder"),
    (r"dir with slashes|ruser, only undone", ".*", "// is /, and unmnt_only never mounts"),
]


def play(player, one, log):
    os.system("while umount -R /p 2>/dev/null; do :; done; for m in $(awk '$5 ~ /^\\/(p|home)\\// { print $5 }' /proc/self/mountinfo | sort -r); do umount $m; done; chmod -R 700 /p 2>/dev/null; rm -rf /p " + D)
    os.umask(0o022)
    os.makedirs("/p/tmp"), os.chmod("/p/tmp", 0o1777), os.mkdir("/p/inst"), os.chmod("/p/inst", 0)
    accounts = {f"/home/{line.split()[0]}/": "" for line in M.USERS.splitlines()}
    os.system("rm -rf /home /etc/pam.d")
    rules = f"session required pam_namespace.so {one['args']}\n{one['more']}session optional pam_exec.so stdout quiet /p/look\n"
    conf = None if one["conf"] is None else one["conf"] + "\n"
    M.put(INIT, None)
    for path, text in {**M.BASE, **accounts, "/etc/pam.d/t": rules, CONF: conf, **one["files"]}.items():
        path, is_program, _ = path.partition("+x")
        M.put(path, text, 0o755 if is_program else None)
    os.system("chown ann:ann /home/ann; chmod 700 /home/ann")
    M.put("/p/ns", os.readlink("/proc/self/ns/mnt"))
    M.put("/p/look", LOOK, 0o755)
    if one["before"]:
        os.system(one["before"])
    log.take()
    lines = player.play([f"start t {one['user']}"] + one["steps"].split(";"), preexec_fn=lambda: os.umask(0o027), env={"PATH": "/usr/bin:/bin"})
    # What the look says of a call comes in one line.
    found = [part for line in lines for part in ([line] if " [" not in line else [line.split(" ")[0]] + [f"{line[0]}: {said}" for said in re.findall(r" \d<([^>]*)>", line)])]
    found += ["outside: " + line for line in os.popen("/p/look").read().splitlines()]
    if os.path.exists("/p/log"):
        # Debian's gives two more words than the page names.
        found += ["script: " + re.sub(r"^6 (.*) [01] [01]$", r"4 \1", line) for line in open("/p/log").read().splitlines()]
    if one["log"]:
        found += ["log" + re.sub(r"\[\d+\]", "", re.sub(r"^(\d+ )?(python3|pamtry)", "", line)) for line in log.take()]
    # A folder below one of somebody else is mounted on itself by Debian's, which holds its path.
    found = [line for line in found if not re.search(r"mount (/(?:p|home)/\S+) \1 ", line)]
    # A folder that is there for the time of a session has a random name.
    return [re.sub(r"(/p/inst/(?:of-)?|/p/tmp/\.of/)(?!ann|root|two|bob)[A-Za-z0-9]{6,12}(?=[ /])", r"\1RANDOM", line) for line in found]


def main():
    show = "--show" in sys.argv
    program, *names = [arg for arg in sys.argv[1:] if arg != "--show"]
    log = Log()
    wrong = many = meant = 0
    for one in CASES:
        if names and not any(one["name"].startswith(name) for name in names):
            continue
        many += 1
        theirs = play(Debians(), one, log)
        if show:
            print(f"## {one['name']}: {one['conf']!r} {one['args']} {one['before']}\n   " + "\n   ".join(line.replace("\\n", "\n        ") for line in theirs))
            continue
        ours = play(Ours(program), one, log)
        theirs, ours = [[line for line in lines if not line.startswith("log")] for lines in (theirs, ours)]
        if theirs == ours:
            continue
        leaks = [line for line in ours if re.match(r"outside: mount \S+ /p/tmp", line) and "mount --bind" not in one["before"].replace("mount --bind /p /p", "")]
        may = next((lines for names, lines, _ in MEANT if re.match(names, one["name"])), None)
        if may and not leaks:
            left = [[line for line in lines if not re.search(may, line)] for lines in (theirs, ours)]
            if left[0] == left[1]:
                meant += 1
                continue
        wrong += 1
        print(f"## {one['name']}: {one['conf']!r} {one['args']} {one['before']}")
        for lines, who in (theirs, "Debian"), (ours, "ours"):
            print("\n".join(f"   {who:6} {line}" for line in lines if line not in (ours if lines is theirs else theirs)))
    print(f"{many} cases, {wrong} differ, and {meant} on purpose")
    return wrong > 0


if __name__ == "__main__":
    sys.exit(main())
