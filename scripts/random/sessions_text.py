"""The sessions of sessions.py, each made from a seed: what an administrator types on a server, step by step."""
import os, random, re, socket, stat

from common import G, lines_of, x

KINDS = ("accounts", "accounts", "sudo", "files", "files", "packs", "etc", "rotate", "net", "proc")  # and disks, which needs a system of its own, and cron, which waits
PASSWORDS = ["apple", "banana", "cherry", "radish", "s3cret", "Pass word", "qwerty12"]


class S:
    """What a session has made so far, so that most of its steps find something."""
    users, groups, gone, files = [], [], [], []


def new_user(r):
    n = r.choice(["erin", "frank", "gina", "hugo", "irma", "jan", "kim", "lena", "deploy", "backup2", "git", "web-1", "svc_db", "mia.long", "olaf", "a", "x" * 32])
    if r.random() < 0.93:
        S.users.append(n)
    else:
        n = r.choice(["Bad Name", "1abc", "Erin", "-dash", "ünal", "y" * 33, "x$", "a:b", "ann", "root", "123", ".dot", "a/b", "''", "sam\\$"])
        n = f"'{n}'" if " " in n else n
    return n


def new_group(r):
    n = r.choice(["team", "sales", "build", "docs", "db", "night-shift", "proj_x", "red", "blue"])
    if r.random() < 0.95:
        S.groups.append(n)
        return n
    return r.choice(["Bad", "9lives", "devs", "a:b", "z" * 33, "-x", "'two words'"])


def user(r):
    return r.choice(S.users[-4:] * 3 + S.users + ["ann", "bob", "carol", "dan", "app"] * 2 + ["root", "daemon", "nosuch"]) if r.random() < 0.97 else r.choice(["1000", "www-data", "nobody"])


def group(r):
    return r.choice(S.groups * 3 + ["devs", "ops", "web", "devs", "ops"] + S.users[-2:] + ["sudo", "adm", "ann", "nogroup"]) if r.random() < 0.95 else r.choice(["nosuch", "1100", "60000"])


G.update({
    "newu": new_user, "newg": new_group, "u": user, "g": group,
    "pw": lambda r: r.choice(["s3cret", "s3cret", "banana", "qwerty12", "'Pass word'"]),
    "pwd": lambda r: r.choice(["s3cret", "banana", "qwerty12", "cherry"]),
    "gs": ["‹g›", "‹g›", "‹g›,‹g›", "‹g›,‹g›,‹g›", "''"],
    "sh": ["/bin/bash", "/bin/bash", "/bin/sh", "/usr/sbin/nologin", "/bin/false", "/bin/zsh"],
    "day": ["2027-‹1-9›-1", "2027-12-31", "2026-11-‹10-30›", "20‹450-900›", "-1", "0", "''", "2027-06-30", "1970-01-01", "31/12/2027", "tomorrow"],
    "uid": ["15‹10-40›", "15‹10-40›", "1000", "9‹10-40›", "70000", "0", "4294967295", "abc"],
    "full": ["'Erin Fox'", "'Frank Ö'", "'Gina,Room 1,555-0100,,'", "''", "'a:b'", "'Kim & Co'"],
    "home": ["/home/‹newdir›", "/srv/‹newdir›", "/srv/app/‹newdir›", "/home/ann"],
    "newdir": ["one", "two", "www", "deep/er", "h1"],
})


# ---------------------------------------------------------------- accounts
G["uaopt"] = lines_of("""
9 -m
7 -s ‹sh›
5 -c ‹full›
4 -G ‹gs›
3 -g ‹g›
3 -u ‹uid›
3 -d ‹home›
2 -r
2 -e ‹day›
2 -f ‹0-40›
1 -f -1
2 -N
2 -U
2 -M
1 -k /etc/skel2
1 -b /srv
1 -o
1 -p '$6$abcdefgh$7XxYgtDk1f.N7SJpCTBqz0'
1 -p '!'
1 -K UID_MIN=‹2000¦5000›
1 -K UMASK=‹077¦027›
1 -K HOME_MODE=07‹0¦5›0
1 -l
""")
G["umopt"] = lines_of("""
9 -aG ‹gs›
5 -G ‹gs›
4 -s ‹sh›
4 -c ‹full›
4 -g ‹g›
4 -d ‹home› -m
2 -d ‹home›
4 -l ‹newu›
4 -u ‹uid›
5 -L
5 -U
3 -e ‹day›
3 -f ‹0-40›
2 -rG ‹gs›
1 -p '$6$abcdefgh$7XxYgtDk1f.N7SJpCTBqz0'
1 -o -u ‹uid›
1 -v 300000-300999
1 -w 300000-300999
1 -V 100000-165535
1 -v 5-1
1 -a
""")
G["gaopt"] = lines_of("""
5 -g ‹uid›
3 -r
3 -f
1 -o -g 1100
1 -U ‹u›,‹u›
1 -K GID_MIN=3000
1 -p '!'
""")
ACCOUNTS = lines_of("""
30 useradd‹ ‹uaopt›¦ ‹uaopt› ‹uaopt›¦ -m ‹uaopt› ‹uaopt›¦ -m -s /bin/bash¦› ‹newu›
18 usermod ‹‹umopt›¦‹umopt› ‹umopt›› ‹u›
12 userdel‹¦ -r¦ -r¦ -f¦ -rf› ‹u›
9 groupadd‹¦ ‹gaopt›¦ ‹gaopt› ‹gaopt›› ‹newg›
5 groupmod ‹-n ‹newg›¦-g ‹uid›¦-o -g 1100¦-U ‹u›,‹u›¦-a -U ‹u›¦-p x› ‹g›
5 groupdel‹¦¦ -f› ‹g›
9 gpasswd ‹-a ‹u›¦-a ‹u›¦-d ‹u›¦-M ‹u›,‹u›¦-M ''¦-A ‹u›¦-r¦-R¦-A ‹u› -M ‹u›› ‹g›
9 passwd ‹-l¦-u¦-e¦-S¦-S¦-d¦-n ‹0-9›¦-x ‹20-99›¦-w 5¦-i 9¦-x 30 -n 1 -w 3 -i 4¦-l -q¦-u -q¦-x abc› ‹u›
2 passwd -S -a
4 printf '‹pwd›\\n‹pwd›\\n' | passwd ‹u›
2 printf '‹pwd›⏎x\\n' | tr x ‹a¦b› | passwd ‹u›
7 echo ‹u›:‹pw› | chpasswd‹¦¦ -c SHA512¦ -c SHA256¦ -c MD5¦ -c NONE¦ -s 5000 -c SHA512›
2 echo '‹u›:$6$abcdefgh$7XxYgtDk1f.N7SJpCTBqz0' | chpasswd -e
2 printf '‹u›:‹pwd›\\nnobodyhere:x\\n‹u›:‹pwd›\\n' | chpasswd
9 chage ‹-l¦-l¦-l¦-d ‹day›¦-E ‹day›¦-I ‹0-30›¦-m ‹0-9›¦-M ‹-1¦30¦90¦99999¦abc›¦-W ‹0-9›¦-d 0¦-E -1 -I -1¦-M 60 -m 2 -W 5 -I 10 -E 2027-09-01¦-i -l› ‹u›
3 newusers <<'E'⏎‹nline›⏎‹nline›⏎E
1 newusers‹ -r¦ -b¦ -c SHA512› <<'E'⏎‹nline›⏎E
5 EDITOR="sed -i ‹vied›" ‹vipw¦vigr¦vipw -s¦vigr -s¦vipw -p¦vigr -g›
2 EDITOR=‹true¦false› ‹vipw¦vigr›
5 pwck ‹-r¦-r¦-q -r¦-s¦›
5 grpck ‹-r¦-r¦-s¦›
2 yes | ‹pwck¦grpck›
1 ‹pwconv¦pwunconv¦grpconv¦grpunconv›; ls -l /etc/shadow /etc/gshadow 2>&1
6 sed -i ‹breakit›
4 sed -i 's/^#\\?‹defs›/' /etc/login.defs
2 echo '‹defs1›' >> /etc/login.defs
3 useradd -D‹¦¦ -s ‹sh›¦ -b /srv¦ -f 30¦ -e 2027-12-31¦ -g ‹g››
4 ‹mkdir -p /etc/skel/bin && echo hi > /etc/skel/bin/tool && chmod 755 /etc/skel/bin/tool¦cp -r /etc/skel /etc/skel2; echo two > /etc/skel2/.two¦ln -s .profile /etc/skel/.link¦chmod 2775 /etc/skel¦echo secret > /etc/skel/.key; chmod 600 /etc/skel/.key¦mkfifo /etc/skel/pipe¦mkdir -p /etc/skel/a/b/c; chown -R bob /etc/skel/a¦touch -d 2020-01-01 /etc/skel/old›
8 id‹¦ -u¦ -Gn¦ -gn› ‹u›
4 getent ‹passwd¦group¦shadow¦gshadow› ‹u¦g›
4 groups ‹u›
4 ls -la‹¦n› /home
3 ls -lanR /home/‹u›
3 find /home /srv -nouser -o -nogroup
3 cat /etc/sub‹u¦g›id
2 tail -n ‹2-6› /etc/‹passwd¦group¦shadow¦gshadow›
2 getsubids‹¦ -g› ‹u›
4 chsh‹ -s ‹sh›¦ -s /bin/dash¦ -s sh› ‹u›
3 chfn ‹-f 'New Name'¦-r 12¦-w 555-0123¦-h 555¦-o other¦-f 'a:b'¦-f ''› ‹u›
4 su‹ -¦ -¦ -l¦› ‹u› -c ‹'id; pwd; echo "$HOME $USER $SHELL $LOGNAME"; umask'¦'touch f; ls -l f; rm f'¦'echo $PATH'›
3 printf '‹pwd›\\n' | su ann -c "su‹¦ -› ‹u› -c 'id -un'"
2 su‹ -s /bin/sh¦ -s /bin/bash -¦ -g ‹g›¦ -G ‹g›¦ -p› ‹u› -c 'id; echo $HOME'
2 runuser -u ‹u› -- id
2 runuser‹ -¦› ‹u› -c 'id -un; pwd'
8 adduser --disabled-password --comment ‹''¦'Ina Ode'›‹¦¦ --shell ‹sh›¦ --uid ‹uid›¦ --ingroup ‹g›¦ --no-create-home¦ --home ‹home›¦ --add-extra-groups¦ --quiet› ‹newu›
3 adduser --system‹¦ --group¦ --no-create-home¦ --home /srv/app/sys¦ --group --disabled-login› ‹newu›
4 adduser ‹u› ‹g›
3 deluser‹¦ --remove-home¦ --backup --remove-home¦ --quiet› ‹u›
2 deluser ‹u› ‹g›
2 addgroup‹¦ --system¦ --gid ‹uid›› ‹newg›
2 delgroup‹¦ --only-if-empty› ‹g›
2 echo x > /home/‹u›/new; chown ‹u›:‹g› /home/‹u›/new; ls -ln /home/‹u›/new
2 ‹lslogins -u --noheadings -o USER,UID,GROUP,SHELL¦lslogins -o USER,UID,HOMEDIR,PWD-LOCK ‹u››
1 mail=/var/mail/‹u›; echo m > $mail; chown ‹u›:mail $mail; chmod 660 $mail; ls -l /var/mail
1 touch /etc/nologin; su ‹u› -c id; rm -f /etc/nologin
1 echo '‹u›:‹200000¦300000¦100000›:‹65536¦1000›' >> /etc/sub‹u¦g›id
2 passwd‹¦ ‹u›› < /dev/null
1 setpriv --reuid ‹u› --regid ‹u› --init-groups id
1 chgpasswd <<< '‹g›:‹pwd›'
1 su ann -c 'sg ‹devs¦ops› "id -gn"'
1 su ann -c 'passwd -S; chage -l ann; passwd -S bob; chage -l bob'
1 printf 'apple\\n‹pwd›\\n‹pwd›\\n' | su ann -c passwd
""")
G["nline"] = ["‹newu›:‹pwd›:‹uid›:‹g¦uid›:‹full0›:/home/‹newdir›:/bin/bash", "‹newu›:‹pwd›::::/home/‹newdir›:/bin/sh", "‹newu›:‹pwd›:::‹full0›::", "‹u›:‹pwd›:‹uid›::::", "broken:line", "‹newu›:‹pwd›:::x:/home/‹newdir›:/bin/sh"]
G["full0"] = ["Nina N", "", "Otto,1,2"]
G["vied"] = ["s/Ann/Anna/", "'$d'", "'$a zed:x:1999:1999::/home/zed:/bin/sh'", "'s/^devs.*/devs:x:1100:carol/'", "s/bash/sh/", "'/^dan/d'", "'1i #x'", "s/nope/nope/"]
G["breakit"] = ["'/^dan:/d' /etc/group", "'/^bob:/d' /etc/shadow", "'s/^carol:x:1002/carol:x:1001/' /etc/passwd", "'$a broken' /etc/passwd", "'s/^\\(ops:.*\\)$/\\1,ghost/' /etc/group", "'/^web:/d' /etc/gshadow", "'s,/home/ann,/home/none,' /etc/passwd", "'s/^dan:x:1003:1102/dan:x:1003:4242/' /etc/passwd",
                "'$a dan:x:1009:1100::/:/bin/sh' /etc/passwd", "'s/:x:/::/' /etc/group", "'$a \\\\' /etc/passwd", "'s/^app:/App:/' /etc/passwd", "'$a extra:!:20000:0:99999:7:::' /etc/shadow", "'s/:99999:/:abc:/' /etc/shadow", "'s/^ann:\\$/ann:!$/' /etc/shadow"]
G["defs"] = ["UMASK.*/UMASK\\t\\t‹077¦027›", "HOME_MODE.*/HOME_MODE\\t‹0750¦0755¦0700›", "USERGROUPS_ENAB.*/USERGROUPS_ENAB ‹no¦yes›", "UID_MIN.*/UID_MIN\\t2000", "PASS_MAX_DAYS.*/PASS_MAX_DAYS\\t90", "PASS_MIN_DAYS.*/PASS_MIN_DAYS\\t2", "ENCRYPT_METHOD.*/ENCRYPT_METHOD ‹SHA512¦SHA256¦YESCRYPT›", "SUB_UID_COUNT.*/SUB_UID_COUNT 1000", "DEFAULT_HOME.*/DEFAULT_HOME no", "GID_MAX.*/GID_MAX 1105"]
G["defs1"] = ["CREATE_HOME yes", "SHA_CRYPT_MIN_ROUNDS 6000", "PASS_ALWAYS_WARN no", "GID_MIN 4000", "SUB_GID_MIN 500000", "MAIL_DIR /srv/mail", "SYS_UID_MAX 500", "LOG_INIT no", "MAX_MEMBERS_PER_GROUP 2", "NO_SUCH_THING 1", "USERDEL_CMD /bin/echo", "UMASK 007"]


# ---------------------------------------------------------------- sudo
def sudoers(r):
    who = lambda: r.choice(["ann", "bob", "%devs", "%ops", "carol", "ADMINS", "ALL", "#1001", "%#1100", "dan", "!bob", "ann, bob"])
    cmd = lambda: r.choice(["ALL", "/usr/bin/id", "/usr/bin/id, /usr/bin/whoami", "/usr/bin/cat /etc/shadow", "/usr/bin/cat /var/log/*", "SHOW", "ALL, !/usr/bin/whoami", "/usr/bin/id \"\"", "!SHOW, /usr/bin/env", "/usr/bin/", "sudoedit /etc/hosts", "/usr/bin/ls -l /root", "/usr/bin/id -[ug]", "/usr/bin/cat ^/etc/[a-z]+$", "/usr/sbin/*, /usr/bin/env"])
    runas = lambda: r.choice(["", "(ALL)", "(ALL:ALL)", "(ALL)", "(bob)", "(bob:ops)", "(:ops)", "(OTHERS)", "(root)", "(ALL, !root)"])
    tag = lambda: r.choice(["NOPASSWD: ", "NOPASSWD: ", "NOPASSWD: ", "", "PASSWD: ", "NOPASSWD: SETENV: ", "NOEXEC: ", "NOPASSWD: NOEXEC: "])
    lines = []
    if r.random() < 0.6:
        lines += r.sample(["User_Alias ADMINS = ann, carol", "Runas_Alias OTHERS = bob, dan", "Cmnd_Alias SHOW = /usr/bin/whoami, \\\n    /usr/bin/id -u", "Host_Alias HERE = server, 192.0.2.0/24"], r.randint(1, 4))
    for _ in range(r.choice((0, 0, 1, 2))):
        lines.append("Defaults" + r.choice([" !env_reset", " env_keep += \"FOO BAR\"", ":ann !authenticate", " timestamp_timeout=0", " logfile=/var/log/sudo.log", " secure_path=\"/usr/bin:/bin\"", " umask=077", "!SHOW noexec", ">bob env_keep += FOO", " passprompt=\"pw for %u: \"", " !use_pty", " rootpw", " targetpw", " runas_default=bob", " always_set_home", " env_check += FOO",
                                            " passwd_tries=1", " badpass_message=\"no\"", " lecture=never", " nosuch", " umask=", " setenv", " listpw=never", " env_delete += BAR", " authfail_message=\"%d wrong\"", "@server !lecture", " editor=/usr/bin/vi"]))
    for _ in range(r.choice((1, 1, 2, 3))):
        lines.append(f"{who()} {r.choice(['ALL', 'ALL', 'ALL', 'server', 'HERE', 'other', '!server, ALL'])}={runas()} {tag()}{cmd()}")
    if r.random() < 0.08:
        lines.append(r.choice(["ann ALL=(ALL) NOPASSWD", "bob ALL ALL", "Defaults foo bar", "ann ALL=(ALL ALL", "@include /etc/nothing", "User_Alias admins = ann", "ann ALL = ALL : server = /usr/bin/id", "ann ALL=(ALL) NOPASSWD: id"]))
    return "\n".join(lines)


G["sudoers"] = sudoers
G["scmd"] = ["id", "id -un", "id -u", "whoami", "cat /etc/shadow | wc -l", "env | grep -E '^(HOME|USER|LOGNAME|SUDO_|PATH|SHELL|FOO|BAR|MAIL)' | sort", "ls -l /root", "touch /srv/made; ls -l /srv/made", "cat /var/log/README", "/usr/bin/id -g", "sh -c 'umask; id -Gn; pwd'", "nosuchcommand", "true", "false", "sh -c 'exit 7'", "sh -c 'kill -TERM $$'", "/etc/hosts", "printenv FOO"]
G["sopt"] = ["", "", "", "", "-u bob", "-u ann", "-g ops", "-u bob -g ops", "-u '#1001'", "-i", "-E", "-H", "-s", "-b", "-D /tmp", "-u nosuch", "-k", "--", "-P", "FOO=1", "-u dan", "-p 'x: '", "-C 5", "-T 5"]
SUDO = lines_of("""
12 cat > /etc/sudoers.d/‹local¦local¦extra¦10-team› <<'E'⏎‹sudoers›⏎E⏎chmod ‹440¦440¦440¦440¦644¦666› /etc/sudoers.d/*
3 cat >> /etc/sudoers <<'E'⏎‹sudoers›⏎E
5 visudo -c‹¦¦q¦s›
4 visudo -cf /etc/sudoers.d/‹local¦extra›
9 su ‹who› -c 'FOO=1 BAR=2 sudo -n ‹sopt› ‹scmd›'
9 su - ‹who› -c "sudo -n ‹sopt› ‹scmd›"
7 echo ‹apple¦apple¦banana¦radish¦cherry¦wrong› | su ‹who› -c 'sudo -S‹¦ -k¦ -p ""› ‹sopt› ‹scmd›'
7 sudo -l -U ‹who›
4 su ‹who› -c 'sudo -n -l'
3 su ‹who› -c 'sudo -n -l ‹/usr/bin/id¦/usr/bin/whoami¦whoami¦/usr/bin/cat /etc/shadow¦-u bob id›'; echo $?
2 su ‹who› -c 'sudo -n -ll'
2 su ‹who› -c 'sudo -nv; sudo -k; sudo -K'
4 sudo ‹sopt› ‹scmd›
2 sudo -l
2 sudo -i -u ‹who› ‹id¦pwd¦'echo $HOME'›
1 su ‹who› -c 'EDITOR="sed -i s/local/LOCAL/" sudoedit -n /etc/hosts'; cat /etc/hosts
2 EDITOR="sed -i s/local/LOCAL/" sudoedit ‹/etc/hosts¦/srv/new.txt¦/etc/hosts /etc/fstab›; ls -l /etc/hosts
2 EDITOR="‹sed -i 's/^%sudo.*//'¦sed -i 's/ALL/AL L/'¦true›" visudo‹¦ -f /etc/sudoers.d/local› < /dev/null
2 gpasswd -‹a¦d› ‹who› ‹sudo¦devs¦ops›
1 usermod -‹L¦U› ‹who›
1 chown ‹bob¦root› /etc/sudoers.d/local
1 rm -f /etc/sudoers.d/‹local¦extra›
1 cat /var/log/sudo.log
1 ls -la /etc/sudoers.d /etc/sudoers
1 chage -d 0 ‹who›
1 touch /etc/nologin; su ‹who› -c 'sudo -n id'; rm /etc/nologin
1 cp /usr/bin/id /usr/local/bin/id; su ‹who› -c 'sudo -n id -un'
""")
G["who"] = ["ann", "ann", "ann", "bob", "bob", "carol", "dan"]


# ---------------------------------------------------------------- files and rights
DIRS = ["data", "data/a", "data/a/b", "data/c d", "www", "www/html", "www/logs", "share", "share/in", "priv"]


def tree(session, root):
    """/srv/files: a tree with many owners, set-ID bits, links, sockets, FIFOs, devices, holes, lists of rights, and attributes."""
    r = random.Random(f"tree/{session['tree']}")
    top = root + "/srv/files"
    os.makedirs(top)
    owners = [0, 0, 1000, 1000, 1001, 1002, 1003, 33, 4242, 65534]
    groups = [0, 1000, 1100, 1100, 1101, 1102, 33, 5555, 1001]
    made = []
    for d in DIRS:
        if d in ("data", "www") or os.path.isdir(os.path.dirname(f"{top}/{d}") or top) and r.random() < 0.85:
            os.makedirs(f"{top}/{d}", exist_ok=True)
    folders = [""] + [d for d in DIRS if os.path.isdir(f"{top}/{d}")]
    for n in range(r.randint(8, 22)):
        d = r.choice(folders)
        name = (d + "/" if d else "") + r.choice(["file", "notes.txt", "run.sh", "log", "img.bin", "x y", "-dash", ".hidden", "é", "conf", "index.html", "a*b", "new\nline", "big", "empty"]) + r.choice(["", "", "", str(n)])
        path = f"{top}/{name}"
        if os.path.lexists(path):
            continue
        kind = r.choice(["f"] * 12 + ["sparse", "fifo", "socket", "null", "loop", "link", "link", "dirlink", "dangling", "hard", "hard", "outlink"])
        files = [p for p, k in made if k == "f"]
        if kind == "f":
            with open(path, "wb") as f:
                f.write(b"" if r.random() < 0.15 else (f"{name} {n}\n" * r.choice((1, 3, 40, 900))).encode())
        elif kind == "sparse":
            with open(path, "wb") as f:
                f.write(b"start")
                f.seek(300000)
                f.write(b"end")
        elif kind == "fifo":
            os.mkfifo(path)
        elif kind == "socket" and len(path) < 100:
            with socket.socket(socket.AF_UNIX) as s:
                s.bind(path)
        elif kind in ("null", "loop"):
            os.mknod(path, (stat.S_IFCHR if kind == "null" else stat.S_IFBLK) | 0o666, os.makedev(1, 3) if kind == "null" else os.makedev(7, 7))
        elif kind == "link" and files:
            os.symlink(os.path.relpath(r.choice(files), os.path.dirname(path)), path)
        elif kind == "dirlink":
            os.symlink(r.choice(["/srv/files/data", "../data", "data", "."]), path)
        elif kind == "dangling":
            os.symlink("nowhere", path)
        elif kind == "outlink":
            os.symlink(r.choice(["/etc/hosts", "/home/bob", "/etc/security"]), path)
        elif kind == "hard" and files:
            os.link(r.choice(files), path)
        else:
            continue
        made.append((path, kind))
    for path, kind in made + [(f"{top}/{d}", "d") for d in reversed(folders)]:
        os.lchown(path, r.choice(owners), r.choice(groups))
        if not os.path.islink(path):
            os.chmod(path, r.choice([0o755, 0o755, 0o775, 0o2775, 0o1777, 0o750, 0o700] if kind == "d" else [0o644, 0o644, 0o640, 0o600, 0o755, 0o4755, 0o2755, 0o666, 0o444, 0o6711, 0o1644, 0o000]))
            if r.random() < 0.15 and kind in "df":
                os.setxattr(path, "user." + r.choice(["note", "origin", "b"]), r.choice([b"one", b"two words", b"\0\1\2", b""]))
            if r.random() < 0.12 and kind in "df":
                acl = [(1, 7, -1), (2, r.choice((4, 6, 7)), r.choice((1000, 1001))), (4, 5, -1), (8, r.choice((4, 6)), 1101), (16, r.choice((4, 7)), -1), (32, r.choice((0, 4)), -1)]
                value = (2).to_bytes(4, "little") + b"".join(t.to_bytes(2, "little") + p.to_bytes(2, "little") + (i & 0xffffffff).to_bytes(4, "little") for t, p, i in acl)
                os.setxattr(path, "system.posix_acl_access", value)
                if kind == "d" and r.random() < 0.6:
                    os.setxattr(path, "system.posix_acl_default", value)
        when = r.randint(1_500_000_000, 1_790_000_000) * 10**9 + r.choice((0, 0, 123456789))
        os.utime(path, ns=(when, when), follow_symlinks=False)


def name_in(r):
    """A file of the tree as a person would write it: most often one that is there."""
    have = S.files or ["data"]
    p = r.choice(have)
    if r.random() < 0.05:
        p = r.choice(["nosuch", "data/nosuch/deep", "/etc/hosts", "."])
    if r.random() < 0.06:
        return r.choice(["data/*", "*", "www/*", "data/a/*", "./*"])
    if p.startswith("-"):
        p = "./" + p
    return p if re.fullmatch(r"[\w./é]+", p) else "'" + p + "'"


G.update({
    "f": name_in,
    "d": lambda r: r.choice([d if " " not in d else f"'{d}'" for d in S.dirs] or ["data"]),
    "new": lambda r: r.choice(["new", "copy", "data/new", "www/copy", "out/x", "'n e w'", "target", "share/new"]),
    "mode": ["644", "755", "600", "u+x", "g+w", "o-rwx", "a+rX", "go-w", "u+s", "g+s", "+t", "2775", "4755", "1777", "u=rwx,g=rx,o=", "g=u", "-x", "+x", "a-w", "0", "7777", "u-s,g-s", "=", "00755", "g-s", "ug+rwX,o-rwx", "o=g-w", "888", "u+"],
    "own": ["ann", "ann:devs", "bob:", ":ops", "root:root", "1000:1100", "4242:5555", "carol.carol", "www-data:www-data", "+1001", "nosuch", "ann:nosuch", "root"],
    "acl": ["u:bob:rwx", "u:bob:r", "g:ops:rw", "g:ops:r-x", "m::r", "m::rwx", "o::-", "u::rwx,g::rx,o::r", "d:u:ann:rwx", "d:g:devs:rwX", "u:bob:rwX,g:ops:rX", "d:o::-", "u:nosuch:r", "u:1001:rw", "u:4242:r", "g::-", "u:bob:7", "x:y:z"],
})
FILES = lines_of("""
12 chown‹¦¦ -R¦ -R¦ -h¦ -v¦ -c¦ -Rc¦ -RH¦ -RL¦ -RP¦ -hR¦ --from=ann¦ --from=:devs¦ -R --from=ann:devs› ‹own› ‹f›
4 chgrp‹¦ -R¦ -v¦ -h¦ -Rv› ‹devs¦ops¦1100¦nosuch¦web› ‹f›
14 chmod‹¦¦ -R¦ -R¦ -v¦ -c¦ -Rv¦ -f› ‹mode› ‹f›
1 chmod --reference=‹f› ‹f›
1 chown --reference=‹f› ‹f›
12 setfacl ‹-m ‹acl›¦-m ‹acl›¦-R -m ‹acl›¦-x u:bob¦-x g:ops¦-b¦-k¦-R -b¦-d -m u:bob:rx¦--set u::rwx,g::rx,o::-,u:ann:r¦-n -m u:ann:rw¦-x m¦-R -d -m g:devs:rwX¦--mask -m u:bob:r¦-R -P -m u:bob:rX¦-R -L -m u:bob:rX¦--test -m u:bob:rw› ‹f›
7 getfacl‹¦¦ -R¦ -n¦ -c¦ -p¦ -t¦ -e¦ -d¦ -a¦ -s -R¦ -E -n› ‹f›
2 getfacl -R ‹d› > /tmp/acls; setfacl -R -b ‹d›; setfacl --restore=/tmp/acls; getfacl -R ‹d› | cmp - /tmp/acls
5 setfattr ‹-n user.note -v hello¦-n user.note -v 0x414200¦-n user.b64 -v 0sYWJj¦-n user.a.b -v '"q u"'¦-x user.note¦-h -n user.l -v x¦-n bad -v x¦-n trusted.x -v 1¦-n security.capability -v 0sAQAAAgAgAAAAAAAAAAAAAAAAAAA=› ‹f›
5 getfattr ‹-d¦-d -m -¦-n user.note¦-R -d¦-d -e hex¦-d -e base64¦--only-values -n user.note¦-d -m '^user\\.'¦--absolute-names -d› ‹f›
2 getfattr -R -d -m '^user' ‹d› > /tmp/attrs; setfattr --restore=/tmp/attrs
4 chattr ‹+i¦-i¦+a¦-a¦-R -ia¦=¦+d¦-R +i¦-R -i¦+i -V¦+A› ‹f›
4 lsattr‹¦ -d¦ -R¦ -a¦ -l¦ -v› ‹f›
3 chattr -R -ia .
6 install‹¦ -d¦ -m 750¦ -o ann -g devs¦ -m 4755 -o root¦ -p¦ -b¦ -C¦ -v¦ -D› ‹f› ‹new›
2 install -d‹¦ -m 2770 -o bob -g ops¦ -v› out/in/deep ‹new›
12 cp‹ -a¦ -a¦ -a¦ -r¦ -rp¦ -R¦ -p¦¦ -al¦ -as¦ -aT¦ -a --no-preserve=ownership¦ -r --preserve=mode,ownership¦ -r --preserve=xattr¦ -ab¦ -au¦ -rL¦ -aH¦ -an¦ -dR¦ -a --attributes-only¦ -v -a¦ --parents -a¦ -r --preserve=all¦ -rx¦ -af¦ -a --remove-destination¦ -a --sparse=always› ‹f› ‹new›
6 mv‹¦¦ -v¦ -n¦ -b¦ -f¦ -T¦ -u¦ --backup=numbered¦ --exchange› ‹f› ‹new›
4 rm‹ -rf¦ -r¦ -f¦ -rv¦ -d¦ -ri› ‹f› < /dev/null
4 ln‹ -s¦ -s¦¦ -sf¦ -sfn¦ -P¦ -L¦ -sr¦ -f› ‹f› ‹new›
2 mkdir‹ -p¦ -m 2770¦ -p -m 700¦ -v¦› ‹new› out
2 mknod‹¦ -m 600¦ -m 666› ‹new› ‹c 1 5¦b 7 9¦p¦c 1¦p 1 2›
1 mkfifo -m 622 ‹new›
3 touch‹¦ -d '2025-05-05 05:05:05'¦ -r www¦ -h -d 2024-01-01¦ -c¦ -a¦ -m› ‹f›
1 truncate -s ‹0¦100¦+10¦1M¦%512› ‹f›
6 stat -c '%n %A %a %U:%G %s %F %h %t:%T' ‹f›
4 ls -l‹a¦aR¦an¦ad¦R¦aZ¦i -d› ‹f› | sed 's/^ *[0-9]\\{5,\\} //'
5 find . ‹-perm /6000¦-perm -2000¦-uid 4242¦-nouser¦-user ann -type f¦-type s¦-type p -o -type c -o -type b¦-links +1 -type f¦-perm -o+w ! -type l¦-empty¦-newermt 2024-01-01 -type f¦-group devs¦! -perm -u+r› ‹-printf '%p %M %u:%g\\n'¦-print¦-ls¦-exec ls -ld {} +¦-exec chmod o-w {} +¦-exec chown -h root:root {} \\;¦-delete› | sed 's/^ *[0-9]* *[0-9]* //' | sort
4 su ‹who› -c "‹cat ‹f›¦echo x >> ‹f›¦ls -l ‹d›¦rm -f ‹f›¦chmod 777 ‹f›¦chown ann ‹f›¦touch ‹d›/mine; ls -l ‹d›/mine¦cp -p ‹f› /tmp/got; ls -l /tmp/got¦mkdir ‹d›/sub; ls -ld ‹d›/sub¦chgrp devs ‹f››"
2 echo more >> ‹f›
1 dd if=/dev/zero of=‹f› bs=1k count=‹1-9› conv=‹notrunc¦fsync¦notrunc,fsync› 2>/dev/null
1 umask ‹077¦002¦000¦027›; touch ‹new›; mkdir out2; cp ‹f› out2; ls -la out2
1 du -a --apparent-size ‹d› | sort -k2
1 hardlink‹¦ -n¦ -c -v› . | grep -v -i -e time -e duration
1 namei -l /srv/files/‹f›
1 cmp ‹f› ‹f›
1 sed -i‹¦.bak¦ --follow-symlinks› 's/o/0/' ‹f›
1 shred -u‹¦ -n 1› ‹f›
1 chroot --userspec=‹ann¦bob:ops¦1000:1100› / id
""")

# ---------------------------------------------------------------- packages of files
G.update({
    "zip": ["", "", "z", "J", "j", "a"],
    "topt": ["--acls --xattrs", "--acls --xattrs --numeric-owner", "--numeric-owner", "--sparse", "--exclude='*.txt'", "--exclude=data/a", "--one-file-system", "--owner=ann --group=devs", "--mode=go-w", "--transform='s,^,pre/,'", "-h", "--hard-dereference", "--no-recursion", "--sort=name", "--mtime='2026-01-01 00:00Z'", "--format=ustar", "--format=pax", "--format=gnu", "--remove-files", "--exclude-vcs", "-P", "--xattrs-include='*'", "--checkpoint", "--totals", "-v"],
    "xopt": ["-p", "-p", "--acls --xattrs", "--acls --xattrs -p", "--same-owner", "--no-same-owner", "--no-same-permissions", "--numeric-owner", "--strip-components=1", "-k", "--overwrite", "--unlink-first", "-m", "--keep-newer-files", "--wildcards '*.txt'", "--transform='s,data,DATA,'", "-v", "--owner=bob", "--no-overwrite-dir", "--recursive-unlink", "--delay-directory-restore", "--skip-old-files", "--one-top-level=top", "-O"],
    "rs": ["-a", "-a", "-aAX", "-aAX", "-aAXH", "-aH", "-aHAXS", "-rlptgoD", "-r", "-rt", "-a --numeric-ids", "-aR", "-av", "-ac", "-aW", "-au", "-aX --fake-super", "-rltvz"],
    "rsopt": ["--delete", "--delete", "--delete-excluded --exclude='*.txt'", "--exclude=a", "--exclude='.*'", "--include='*/' --include='*.txt' --exclude='*'", "--chown=ann:devs", "--chmod=Du=rwx,go=rx,Fu=rw,go=r", "--chmod=g+w", "-n -i", "-i", "-b --suffix=.old", "--backup-dir=/srv/back/old", "--ignore-existing", "--existing", "--size-only", "--checksum", "--inplace", "--remove-source-files", "--stats | grep files", "--link-dest=/srv/files", "--copy-links", "--safe-links", "--copy-unsafe-links", "--munge-links", "--no-o --no-g", "--usermap=ann:bob --groupmap=devs:ops", "--omit-dir-times", "--max-size=1k", "--min-size=100", "--prune-empty-dirs", "--out-format='%i %n%L'", "--keep-dirlinks", "--force", "--specials --no-devices", "--max-delete=1 --delete", "--partial", "--sparse", "--files-from=/tmp/list", "--dirs", "--super", "--no-implied-dirs", "--mkpath", "--log-file=/tmp/rsync.log", "--itemize-changes --delete-after"],
})
PACKS = lines_of("""
12 tar -c‹zip›f /srv/t‹1-2›.tar‹¦ ‹topt›¦ ‹topt› ‹topt›› ‹d›‹¦ ‹f››
4 tar -C /srv -cpf /srv/t‹1-2›.tar‹¦ --acls --xattrs› files
10 mkdir -p /srv/r‹1-2›; tar -C /srv/r‹1-2› -xf /srv/t‹1-2›.tar‹¦¦ ‹xopt›¦ ‹xopt› ‹xopt››
3 tar -C / -xpf /srv/t‹1-2›.tar --numeric-owner --one-top-level=/srv/r3
6 tar -t‹v¦v¦¦vv›f /srv/t‹1-2›.tar‹¦ --numeric-owner¦ --full-time¦ --acls --xattrs¦ data› | sort
3 tar -‹r¦u›f /srv/t1.tar ‹f›
2 tar -df /srv/t‹1-2›.tar
1 tar --delete -f /srv/t1.tar ‹f›
2 tar -cf /srv/inc‹1-3›.tar --listed-incremental=/srv/snap ‹d›; tar -tf /srv/inc1.tar --listed-incremental=/dev/null | sort
1 tar -Af /srv/t1.tar /srv/t2.tar
12 rsync ‹rs›‹¦ ‹rsopt›¦ ‹rsopt› ‹rsopt›› ‹./¦‹d›/¦‹d›¦‹f›› /srv/‹back¦back¦back2/›
3 rsync ‹rs› --delete‹¦ ‹rsopt›› /srv/back/ /srv/back2/
2 rsync --list-only -a ./ | sort -k5
1 printf 'data\\nwww/html\\nnosuch\\n' > /tmp/list
8 cp ‹-a¦-a¦-a¦-rp¦-r¦-R --preserve=all¦-aL¦-aH¦-al¦-ax¦-au¦-a --backup=numbered¦-aT¦-a --parents¦-dpR¦-r --copy-contents¦-aP --reflink=auto¦-a --sparse=never› ‹d›‹¦/.› /srv/‹c1¦c2¦back¦new›
4 find ‹d› -depth‹¦ -print0› | cpio‹ ¦ -0 ›-‹oa --reproducible¦pdm¦o --format=newc --reproducible¦pdma¦pdmu› ‹¦/srv/p1¦> /srv/a.cpio› 2>&1 | head -c 300 | tr -cd '[:print:]\\n'
2 mkdir -p /srv/u; cd /srv/u && cpio -i‹d¦dm¦dmu¦t¦tv¦dmv --no-absolute-filenames› < /srv/a.cpio 2>&1 | sort
2 install -d -m 2775 -o ann -g devs /srv/back /srv/r1
3 echo changed >> ‹f›
2 touch -d '2026-12-‹1-25›' ‹f›
2 rm -rf ‹f› /srv/c1
2 chmod ‹mode› ‹f›
2 chown ‹-h ¦›‹own› ‹f›
2 setfacl -m ‹acl› ‹f›
2 setfattr -n user.note -v v‹1-9› ‹f›
3 ls -lan‹R¦› /srv/‹back¦r1¦c1›
3 find /srv/‹back¦back2¦r1¦r2¦c1¦r3› -printf '%P %M %U:%G %s %y\\n' 2>&1 | sort
2 diff -r --no-dereference . /srv/back 2>&1 | grep -v -e fifo -e special | sort
2 getfacl -Rn /srv/‹back¦r1› 2>/dev/null | head -60
2 getfattr -Rd /srv/‹back¦r1› 2>/dev/null
1 zip -qr‹y¦› /srv/z.zip ‹d›; unzip -o‹q¦qX¦qK› /srv/z.zip -d /srv/uz; ls -lanR /srv/uz
1 su ‹who› -c 'mkdir -p /tmp/w; cd /tmp/w; tar -xf /srv/t1.tar; ls -lanR . | head -50'
1 split -b 4k /srv/t1.tar /srv/part.; cat /srv/part.* | cmp - /srv/t1.tar
1 gzip -‹k¦f¦kf› ‹f›; gunzip -f ‹f›.gz
1 tar -cf - ‹d› | (mkdir -p /srv/pipe; cd /srv/pipe; tar -xpf -)
""")

# ---------------------------------------------------------------- files of settings
G.update({
    "etc": ["/etc/hosts", "/etc/hosts", "/etc/fstab", "/etc/fstab", "/etc/ssh/sshd_config", "/etc/ssh/sshd_config", "/etc/resolv.conf", "/etc/sysctl.d/local.conf", "/etc/crontab", "/etc/network/interfaces", "/etc/profile", "/etc/security/limits.conf", "/etc/motd", "/etc/login.defs", "/etc/environment", "/etc/nftables.conf", "/etc/default/cron"],
    "hostline": ["192.0.2.‹1-20›\\t‹web¦db¦mail›‹1-3›.example.test ‹web¦db¦mail›‹1-3›", "192.0.2.‹1-20› old", "2001:db8::‹1-9› six", "# ‹comment¦192.0.2.9 off›"],
    "fsline": ["/dev/sd‹a¦b›‹1-3› /‹srv¦home¦data¦boot› ‹ext4¦xfs¦vfat¦auto› ‹defaults¦noatime,nodev¦ro¦defaults,nofail¦rw,uid=1000¦errors=remount-ro› 0 ‹0-3›", "UUID=0a1b2c3d-0000-4000-8000-00000000000‹1-9› /srv ext4 defaults 0 2", "tmpfs /tmp tmpfs size=‹1¦64›‹g¦m¦%›,mode=1777 0 0", "LABEL=data /mnt/data ext4 defaults,x-systemd.automount 0", "/swapfile none swap sw 0 0", "nas:/export /mnt/nas nfs rw,soft 0 0", "/dev/sda1 /srv", "proc /proc proc defaults 0 0", "/srv/files /mnt/files none bind 0 0", "//nas/x /mnt/c\\040d cifs guest 0 0", "garbage"],
    "sshline": ["PermitRootLogin ‹no¦yes¦prohibit-password¦maybe›", "PasswordAuthentication ‹no¦yes›", "Port ‹22¦2222¦99999¦abc›", "AllowUsers ann bob@192.0.2.*", "AllowGroups devs", "X11Forwarding no", "MaxAuthTries ‹3¦x›", "ListenAddress ‹0.0.0.0¦192.0.2.5:22¦::¦nosuch host›", "ClientAliveInterval ‹60¦5m¦1h30›", "Match ‹User ann¦Group devs¦Address 192.0.2.0/24¦User bob Address 10.0.0.0/8¦all›\\n  ‹X11Forwarding yes¦PasswordAuthentication no¦ForceCommand /bin/true¦ChrootDirectory /srv¦Port 23›", "Subsystem sftp internal-sftp", "Banner /etc/motd", "UseDNS no", "NoSuchOption yes", "Ciphers ‹aes256-gcm@openssh.com¦nosuch›", "LogLevel ‹VERBOSE¦LOUD›", "KbdInteractiveAuthentication no", "AuthorizedKeysFile .ssh/authorized_keys /etc/ssh/keys/%u", "PermitEmptyPasswords", "MaxStartups 10:30:60", "PermitTTY no", "AcceptEnv LANG LC_* FOO", "StrictModes no", "Compression delayed", "LoginGraceTime 30", "PubkeyAuthentication yes"],
    "edsed": ["'s/^#\\?\\(PermitRootLogin\\).*/\\1 no/' /etc/ssh/sshd_config", "'s/^#Port 22/Port 2222/' /etc/ssh/sshd_config", "'/^#/d; /^$/d' ‹etc›", "'$a ‹hostline›' /etc/hosts", "'/old/d' /etc/hosts", "'s/localhost/localhost loghost/' /etc/hosts", "'2i # by hand' ‹etc›", "'1,3s/^/#/' ‹etc›", "'s/\\(defaults\\)/\\1,noatime/' /etc/fstab", "-E 's/^(nameserver) .*/\\1 198.51.100.1/' /etc/resolv.conf", "'/^Match/,$d' /etc/ssh/sshd_config", "-e '/^17/s/17/23/' -e 's/daily/DAILY/' /etc/crontab", "'s/[ \\t]*$//' ‹etc›", "'/server/{h;d};${p;x}' /etc/hosts", "'0,/^#/s//;/' ‹etc›", "'/umask/c umask 027' /etc/profile", "'y/abc/ABC/' /etc/motd"],
    "cronline": ["‹0-59› ‹0-23› * * ‹*¦1-5¦0¦mon,wed› ‹cmdx›", "*/‹5¦15¦0¦90› * * * * ‹cmdx›", "@‹daily¦hourly¦reboot¦weekly¦fortnightly› ‹cmdx›", "MAILTO=‹root¦\"\"¦ann›", "SHELL=/bin/bash", "0 ‹25¦1,2,30› * * * ‹cmdx›", "# a comment", "0 2 31 2 * ‹cmdx›", "5 4 * * sun,Sat /bin/a %b\\%c", "1-10/3,40-50 0-6/2 1,15 jan-mar 1 ‹cmdx›", "* * * *", "~ 1 * * * ‹cmdx›", "  10   5 *  * 7   ‹cmdx›"],
    "cmdx": ["/usr/local/bin/backup", "/bin/true", "run-parts /etc/cron.daily >/dev/null 2>&1", "echo $HOME", "cd / && ls"],
    "sysline": ["net.ipv4.ip_forward = ‹0¦1›", "net.ipv4.conf.all.rp_filter=‹0-2›", "net.ipv6.conf.all.forwarding=1", "kernel.sysrq=0", "vm.swappiness = ‹10¦x›", "# note", "; note", "-net.ipv4.nosuch = 1", "net.ipv4.nosuch = 1", "net/ipv4/tcp_syncookies = 1", "net.ipv4.conf.*.accept_redirects = 0", "net.ipv4.ping_group_range = 0 2147483647", "novalue", "net.core.somaxconn=‹512¦4096›"],
    "ifline": ["auto ‹lo¦eth0¦eth1¦br0›", "allow-hotplug eth‹0-1›", "iface lo inet loopback", "iface eth0 inet dhcp", "iface eth‹0-1› inet static\\n  address 192.0.2.‹2-9›‹/24¦\\n  netmask 255.255.255.0›\\n  gateway 192.0.2.1", "iface eth0 inet6 static\\n  address 2001:db8::2/64", "iface br0 inet manual\\n  up ip link add br0 type bridge || true\\n  down ip link del br0", "iface eth1 inet manual\\n  pre-up echo pre $IFACE $MODE\\n  post-up echo post $METHOD\\n  mtu 1400", "source-directory /etc/network/interfaces.d", "iface bad inet nosuch", "no-auto-down eth0", "  orphan line"],
})
ETC = lines_of("""
14 sed -i‹¦¦.bak¦ -n› ‹edsed›
5 echo ‹-e ¦›'‹hostline›' >> /etc/hosts
5 echo '‹fsline›' >> /etc/fstab
6 printf '‹sshline›\\n' >> /etc/ssh/sshd_config
5 printf '‹ifline›\\n' >> /etc/network/interfaces
4 printf '‹sysline›\\n‹sysline›\\n' ‹>¦>>› /etc/sysctl.d/‹local.conf¦99-x.conf¦no-suffix›
6 findmnt --verify‹¦¦ --verbose› 2>&1
3 findmnt ‹--fstab¦-s -n -o SOURCE,TARGET,FSTYPE,OPTIONS¦-s -t ext4¦--fstab -T /srv¦-s -l -o TARGET,FREQ,PASSNO¦-sP¦-sJ¦--fstab -e›
6 sshd -t‹¦ -f /etc/ssh/sshd_config¦ -o 'Port 1'›
4 sshd -T‹¦ -C user=ann,host=x,addr=192.0.2.4› | grep -i -E '^(port|permitroot|passwordauth|allow|x11f|maxauth|listen|clientalive|loglevel|banner|usedns|forcec|chroot|subsys|acceptenv|maxstart)' | sort
1 ssh-keygen -A; ls /etc/ssh | sort
7 crontab - <<'E'⏎‹cronline›⏎‹cronline›⏎‹cronline›⏎E
4 crontab ‹-l¦-l¦-r¦-l -u ann¦-r -u ann¦-u ann /etc/motd¦-T /etc/motd¦-i -r¦-n /etc/motd›
3 echo '‹cronline›' | crontab -u ‹who› -
2 (crontab -l; echo '‹cronline›') | crontab -
2 EDITOR="sed -i 's/^0/30/'" crontab -e‹¦ -u ann›
2 ls -l /var/spool/cron/crontabs; cat /var/spool/cron/crontabs/*
3 su ‹who› -c 'echo "‹cronline›" | crontab -; crontab -l'
1 echo ‹ann¦bob› >> /etc/cron.‹allow¦deny›
5 ‹printf '#!/bin/sh\\necho ‹one¦two›\\n' > /etc/cron.daily/‹10-a¦b.sh¦job_x¦z~¦UPPER›; chmod ‹755¦755¦644› /etc/cron.daily/*¦mkdir -p /etc/rc.d; for i in 3 1 2; do printf '#!/bin/sh\\necho '$i' "$@"\\nexit '$((i-1))'\\n' > /etc/rc.d/0$i; chmod 755 /etc/rc.d/0$i; done›
5 run-parts ‹--test¦--list¦--report --test¦--lsbsysinit --test¦--regex '^[a-z.]+$' --test¦--reverse --test¦-v --test› /etc/‹cron.daily¦rc.d¦cron.hourly¦nosuch›
3 run-parts‹¦ --exit-on-error¦ --arg=go -a 2¦ -v¦ --report¦ --reverse¦ --umask=077¦ --stdin› /etc/rc.d
4 sysctl ‹-n net.ipv4.ip_forward¦net.ipv4.conf.all.rp_filter¦-w net.ipv4.ip_forward=1¦-p /etc/sysctl.d/local.conf¦-e -p /etc/sysctl.d/99-x.conf¦nosuch.key¦-q -w net.ipv4.tcp_syncookies=0¦-r '^net.ipv4.ip_fo'¦-w net.ipv4.ip_forward¦-b net.ipv4.ip_forward¦-N net.ipv4.ip_forward¦-n -e nosuch net.ipv4.ip_forward›
4 ifquery ‹--list¦-l --allow=hotplug¦eth0¦eth1¦--state¦-a --list¦lo›
4 ‹ifup¦ifdown› ‹-n -a¦--no-act eth0¦-nv eth1¦-n --force eth1¦-n br0› 2>&1
7 ‹ed -s ‹etc› <<'E'⏎‹edcmd›⏎‹edcmd›⏎w⏎q⏎E¦ed ‹etc› <<'E'⏎,n⏎‹edcmd›⏎w /tmp/ed.out⏎Q⏎E›
7 cp ‹etc› /tmp/new; sed -i ‹'s/a/A/'¦'1d'¦'$a last'¦'3,5d'¦'s/#.*//'› /tmp/new; diff -u ‹etc› /tmp/new > /tmp/p.diff; patch ‹-p0¦--dry-run -p0¦-b¦-R¦-p0 -N¦-p0 -V numbered¦-o /tmp/patched› ‹etc› < /tmp/p.diff
3 patch‹¦ -R¦ --forward¦ -F0› ‹etc› < /tmp/p.diff
6 awk ‹'!/^#/ && NF' ‹etc›¦'$1 ~ /^192/ {print $2}' /etc/hosts¦'NF>=4 {printf "%-20s %s\\n", $2, $3}' /etc/fstab¦-F: '$3>=1000 {print $1,$7}' /etc/passwd¦'{gsub(/#.*/,"")} NF' ‹etc›¦-i inplace '{sub(/defaults/,"DEF")} 1' /etc/fstab¦'/^Match/{m=1} m' /etc/ssh/sshd_config¦-v OFS='\\t' '$1=$1' /etc/hosts›
3 awk '‹/old/{next} 1¦{print NR": "$0}¦NR==FNR{a[$1];next} !($1 in a)›' ‹etc› ‹etc› > /tmp/x && cat /tmp/x > ‹etc›
3 tee ‹-a ¦›‹etc› <<E ‹> /dev/null¦›⏎# $(hostname) ‹one¦two›⏎E
3 grep ‹-v '^#'¦-c ''¦-n -i port¦-E '^(Port|Match)'¦-rl 192.0.2 /etc/hosts› ‹etc›
2 getent hosts ‹localhost¦server¦web1¦192.0.2.5¦six¦old›
2 getent ahosts ‹web1¦server›
2 hostname ‹-f¦-s¦-d¦-i¦-I¦newname¦-F /etc/hostname›
2 cp -a --backup=numbered ‹etc› ‹etc›.orig; ls /etc/hosts* /etc/fstab*
2 install -m ‹600¦644› -b /tmp/new ‹etc›
1 chmod ‹600¦666¦640› ‹etc›
1 diff ‹-u¦-y -W 80¦-c¦-q› ‹etc› ‹etc›.bak | sed -E 's/\\t20.*//'
1 mount ‹/mnt/nosuch¦-f -v /srv¦-a -f -v› 2>&1
1 vi -es ‹etc› <<'E'⏎‹%s/a/A/g¦g/^#/d¦1,2m$¦$put ='x'›⏎wq⏎E
""")
G["edcmd"] = ["g/^#/d", "1i\n# top\n.", "$a\nlast line\n.", "/localhost/s//LOCAL/", "1,2p", "2d", ",s/e/E/", "1,3m$", "1t$", "g/a/s/$/ x/", "/nosuch/d", "$=", "1,2j", "v/a/p", "kx", "u"]


# ---------------------------------------------------------------- logs that turn
def rotation(r):
    lines = []
    for _ in range(r.choice((1, 1, 1, 2))):
        names = r.choice(["/var/log/app/*.log", "/var/log/app/access.log", "/var/log/app/access.log /var/log/app/error.log", "\"/var/log/app/with space.log\"", "/var/log/app/a*.log /var/log/app/e*.log", "/var/log/app/*.log /var/log/other/*.log", "/var/log/app/{access,error}.log", "/var/log/app/nosuch.log", "/var/log/app/*"])
        body = []
        for d in r.sample(DIRECTIVES, r.randint(2, 9)):
            body.append("    " + x(r, d))
        if r.random() < 0.35:
            body.append("    " + r.choice(["postrotate", "postrotate", "prerotate", "firstaction", "lastaction", "preremove"]) + "\n        " + r.choice(["echo \"$1\" >> /tmp/said", "echo done >> /tmp/said", "exit 1", "test -f /var/log/app/access.log && echo there", "echo args: \"$@\" >&2"]) + "\n    endscript")
        lines.append(names + " {\n" + "\n".join(body) + "\n}")
    top = [x(r, d) for d in r.sample(DIRECTIVES, r.choice((0, 0, 1, 2, 3)))]
    return "\n".join(top + lines)


DIRECTIVES = ["rotate ‹0-5›", "rotate ‹0-5›", "daily", "weekly‹¦ 3¦ 7›", "monthly", "yearly", "hourly", "size ‹10¦1k¦100k¦1M¦0›", "minsize ‹1k¦100k›", "maxsize ‹1k¦100k›", "compress", "compress", "delaycompress", "nocompress", "missingok", "missingok", "notifempty", "ifempty", "create", "create ‹0640 ann adm¦600¦0644 root root¦0640 nosuch adm›", "nocreate", "copytruncate", "copy", "dateext", "dateext", "dateformat ‹-%Y%m%d¦.%s¦-%Y-%m-%d-%H¦bad›", "dateyesterday", "sharedscripts", "nosharedscripts", "olddir ‹/var/log/app/old¦old¦/nosuch›", "createolddir 750 ann adm", "start ‹0¦1¦5›", "extension .log", "addextension .bak", "maxage ‹1¦10¦400›", "minage 1", "su ‹ann adm¦root root›", "compresscmd /usr/bin/gzip", "compressext .Z", "compressoptions -1", "shred", "nomail", "mail root", "tabooext + .bad", "nosuchdirective", "rotate", "size x", "renamecopy", "noolddir", "include /etc/logrotate.extra", "allowhardlink", "uncompresscmd /usr/bin/gunzip", "nodateext", "dateformat -%Y%m%d%H%M%S", "ignoreduplicates"]
G["rotation"] = rotation
ROTATE = lines_of("""
14 cat > /etc/logrotate.d/‹app¦app¦other¦bad~› <<'E'⏎‹rotation›⏎E
30 logrotate‹¦¦ -v¦ -f¦ -f¦ -d¦ -vf¦ -d -f› -s /var/lib/logrotate/app /etc/logrotate.d/app‹¦¦¦ /etc/logrotate.d/other›
6 logrotate‹¦ -v¦ -f¦ -d› /etc/logrotate.conf
5 cat > /var/lib/logrotate/app <<'E'⏎logrotate state -- version 2⏎"/var/log/app/access.log" ‹2026-12-‹1-31›-3:0:0¦2025-1-1-0:0:0¦2027-1-2-0:0:0¦2027-1-1-23:59:59¦2026-12-26-0:0:0¦2030-1-1-0:0:0›⏎"/var/log/app/error.log" ‹2026-12-‹1-31›-3:0:0¦2026-11-30-1:0:0›⏎E
1 echo ‹garbage¦'"/var/log/app/access.log" 2026-13-45-1:1:1'› ‹>¦>>› /var/lib/logrotate/app
8 echo "‹more¦a line›" >> /var/log/app/‹access¦error¦a¦with space›.log
4 head -c ‹2000¦200000¦2000000› /dev/zero | tr '\\0' ‹a¦b› > /var/log/app/‹access¦error›.log
2 : > /var/log/app/‹access¦error›.log
2 touch -d '‹2026-12-‹1-30›¦2025-06-01›' /var/log/app/*.log‹¦.*›
1 rm -f /var/log/app/‹access.log¦error.log.1¦*.gz›
1 chown ann:adm /var/log/app‹¦/*›; chmod ‹755¦775¦770› /var/log/app
1 mkdir -p /var/log/app/old; chmod ‹755¦700› /var/log/app/old
1 ln -s access.log /var/log/app/link.log
1 ln /var/log/app/error.log /var/log/app/hard.log
5 ls -l /var/log/app‹¦ /var/log/app/old 2>/dev/null›
4 sort /var/lib/logrotate/app
2 cat /tmp/said
2 zcat /var/log/app/*.gz 2>/dev/null | head -5 | cut -c1-80
1 chmod ‹666¦600¦664› /etc/logrotate.d/app
1 chown ann /etc/logrotate.d/app
1 echo '‹daily¦compress¦su ann adm›' > /etc/logrotate.extra
1 logrotate‹ -l /tmp/lr.log -v¦ --skip-state-lock¦ --wait-for-state-lock› -s /var/lib/logrotate/app /etc/logrotate.d/app; tail -n 3 /tmp/lr.log 2>/dev/null
1 logrotate‹¦ /nosuch¦ -s¦ -x¦ --version 2>&1 | head -0›
1 stat -c '%n %a %U:%G %s %h' /var/log/app/*
""")

# ---------------------------------------------------------------- the network
G.update({
    "dev": lambda r: r.choice((S.files or ["lo"]) * 3 + ["lo", "nosuch"]),
    "newdev": lambda r: (lambda n: (S.files.append(n), n)[1])(r.choice(["eth0", "eth1", "lan0", "veth1", "br0", "dmz", "d2"])),
    "mac": lambda r: f"02:00:00:00:0{r.randint(0, 9)}:{r.randint(10, 99)}",
    "ip4": ["192.0.2.‹1-20›", "10.‹0-3›.0.‹1-9›", "198.51.100.‹1-9›", "172.16.‹0-3›.1"],
    "net4": ["192.0.2.0/24", "10.‹0-3›.0.0/16", "198.51.100.0/‹24-28›", "default", "172.16.0.0/12", "203.0.113.‹1-9›", "0/0", "10.1.2.3/8"],
    "ip6": ["2001:db8::‹1-9›", "fd00:‹1-3›::‹1-9›", "fe80::‹1-9›"],
    "net6": ["2001:db8:‹1-9›::/48", "fd00:‹1-3›::/64", "default"],
    "fam": ["ip", "ip", "inet", "inet", "ip6", "arp", "bridge", "netdev"],
    "tab": ["filter", "filter", "nat", "t1"],
    "ch": ["input", "input", "forward", "output", "web", "post"],
    "sel": ["tcp dport ‹22¦80¦{ 80, 443 }¦1024-65535¦ssh¦!= 25›", "udp dport ‹53¦domain¦{ 67, 68 }›", "ip saddr ‹192.0.2.0/24¦10.0.0.1¦!= 10.0.0.0/8¦{ 192.0.2.1, 192.0.2.9 }¦@allowed›", "ip daddr 192.0.2.5", "ct state ‹established,related¦new¦invalid¦{ established, related }›", "iifname ‹\"eth0\"¦eth*¦{ eth0, lan0 }¦lo›", "oif lo", "icmp type ‹echo-request¦{ echo-request, destination-unreachable }›", "meta l4proto ‹tcp¦{ tcp, udp }¦icmp›", "ip6 saddr 2001:db8::/32", "limit rate ‹5/second¦10/minute burst 3 packets¦over 1 mbytes/second›", "tcp flags ‹syn¦& (syn | ack) == syn¦syn,ack›", "meta mark ‹1¦0x10›", "ip protocol ‹icmp¦6›", "ether saddr 02:00:00:00:00:01", "ip ttl < 5", "ct mark 5", "th dport 53", "meta skuid ann", "ip dscp cs1", "fib saddr type local", "tcp option maxseg size 1-500", "vlan id 5"],
    "verdict": ["accept", "accept", "drop", "drop", "reject", "reject with ‹tcp reset¦icmp type admin-prohibited¦icmpx type port-unreachable›", "counter accept", "counter", "log prefix \"‹in¦x y›: \" ‹drop¦level warn¦›", "jump web", "return", "queue num 1", "masquerade", "snat to 192.0.2.7", "dnat to 10.0.0.5:8080", "redirect to :8080", "meta mark set 1", "counter packets 5 bytes 300 drop", "ct mark set mark", "notrack", "continue", "goto web", "counter comment \"hello\""],
    "rule": ["‹sel› ‹verdict›", "‹sel› ‹verdict›", "‹sel› ‹sel› ‹verdict›", "‹verdict›", "‹sel› ‹verdict› comment \"‹a¦web in›\""],
    "hook": ["{ type filter hook ‹input¦forward¦output¦input¦prerouting› priority ‹0¦filter¦-10¦filter + 5¦mangle›‹; policy ‹accept¦drop›¦›; }", "{ type nat hook ‹postrouting¦prerouting¦output› priority ‹srcnat¦dstnat¦100›; }", "{ type route hook output priority mangle; }"],
    "qh": lambda r: "'" + x(r, r.choice(G["hook"])) + "'",
    "qrule": lambda r: "'" + x(r, r.choice(G["rule"])) + "'",
    "setdef": ["{ type ipv4_addr; }", "{ type ipv4_addr; flags interval; elements = { 192.0.2.0/28, 10.0.0.1 }; }", "{ type inet_service; elements = { 22, 80, 443 }; }", "{ type ipv4_addr . inet_service; }", "{ type ether_addr; }", "{ type ipv4_addr; timeout 1h; size 100; }", "{ typeof ip saddr; comment \"c\"; }", "{ type ipv4_addr; flags constant; }", "{ type ipv4_addr; flags interval; auto-merge; elements = { 10.0.0.0/25, 10.0.0.128/25 }; }"],
})


def ruleset(r):
    out = []
    if r.random() < 0.6:
        out.append("flush ruleset")
    if r.random() < 0.3:
        out.append("define lan = { 192.0.2.0/24, 10.0.0.0/8 }")
    for t in r.sample(["inet filter", "ip nat", "ip filter", "ip6 t6", "bridge b"], r.choice((1, 1, 2))):
        out.append(f"table {t} {{")
        if r.random() < 0.4 and "nat" not in t:
            out.append("\tset allowed " + x(r, "‹setdef›").replace("; ", "\n\t\t").replace("{ type", "{\n\t\ttype").replace("}", "\n\t}") if r.random() < 0.3 else "\tset allowed " + x(r, "‹setdef›"))
        if r.random() < 0.25:
            out.append("\tmap m { type inet_service : verdict; elements = { 22 : accept, 80 : drop }; }")
        if r.random() < 0.3:
            out.append("\tchain web {\n\t\ttcp dport 80 accept\n\t}")
        for c in r.sample(["input", "forward", "output"] if "nat" not in t else ["post", "pre"], r.randint(1, 2)):
            kind = f"type filter hook {c} priority {r.choice(['0', 'filter', '10'])}; policy {r.choice(['accept', 'drop'])};" if "nat" not in t else f"type nat hook {c}routing priority {'srcnat' if c == 'post' else 'dstnat'};"
            rules = [x(r, "‹rule›") for _ in range(r.randint(1, 5))]
            if r.random() < 0.2:
                rules.append("ip saddr $lan accept")
            out.append(f"\tchain {c} {{\n\t\t{kind}\n" + "\n".join("\t\t" + l for l in rules) + "\n\t}")
        out.append("}")
    return "\n".join(out)


G["ruleset"] = ruleset
NET = lines_of("""
12 ip link add ‹newdev› ‹address ‹mac› ¦address ‹mac› mtu 1400 ¦address ‹mac› ¦txqueuelen 500 ›type ‹dummy¦dummy¦dummy¦bridge¦bridge stp_state 1 forward_delay 400¦veth peer name p‹1-3› address ‹mac›¦vrf table 10›
3 ip link add link ‹dev› name ‹newdev› address ‹mac› type ‹vlan id ‹1-5000›¦macvlan mode bridge¦vlan id 7 protocol 802.1ad¦ipvlan mode l2›
12 ip link set ‹dev› ‹up¦up¦up¦down¦mtu ‹1280-9000›¦master br0¦nomaster¦address ‹mac›¦name ‹newdev›¦alias 'the lan'¦promisc on¦arp off¦txqueuelen 77¦multicast off¦group 5¦mtu 5¦type bridge stp_state 1 ageing_time 1000¦up mtu 1300¦addrgenmode none¦allmulticast on›
3 ip link del ‹dev›‹¦ type dummy›
14 ip addr add ‹ip4›/‹8¦16¦24¦24¦32¦33› ‹¦brd + ¦label ‹dev›:1 ¦scope link ¦scope host ¦valid_lft 600 preferred_lft 300 ¦metric 50 ¦noprefixroute ›dev ‹dev›
4 ip ‹-6 ¦›addr add ‹ip6›/64 dev ‹dev› nodad
2 ip addr add 10.9.0.1 peer 10.9.0.2‹/32¦› dev ‹dev›
4 ip addr del ‹ip4›/24 dev ‹dev›
3 ip addr ‹flush dev ‹dev›¦flush dev ‹dev› scope global¦replace ‹ip4›/24 dev ‹dev›¦change ‹ip4›/24 dev ‹dev› label ‹dev›:x¦flush to 10.0.0.0/8›
12 ip route ‹add¦add¦add¦replace¦append¦change¦del¦del¦prepend› ‹net4› ‹via ‹ip4› ¦dev ‹dev› ¦via ‹ip4› dev ‹dev› ¦dev ‹dev› scope link ¦via ‹ip4› metric ‹1-500› ¦dev ‹dev› src ‹ip4› ¦via ‹ip4› onlink dev ‹dev› ¦dev ‹dev› table ‹100¦main¦local¦200› ¦dev ‹dev› mtu 1300 advmss 1200 ¦dev ‹dev› proto static ¦nexthop via ‹ip4› weight 2 nexthop via ‹ip4› ›
3 ip route add ‹blackhole¦unreachable¦prohibit¦throw› ‹net4›‹¦ metric 9›
4 ip -6 route ‹add¦add¦del¦replace› ‹net6› ‹via ‹ip6› ¦dev ‹dev› ¦via ‹ip6› dev ‹dev› metric 5 ›
6 ip route ‹¦show¦show table all¦show dev ‹dev›¦show ‹net4›¦list proto static¦show table 100¦show scope link¦show root 10.0.0.0/8¦show match 10.0.0.1¦show exact 192.0.2.0/24›
5 ip route get ‹ip4›‹¦ from ‹ip4›¦ oif ‹dev›¦ mark 1›
2 ip route flush ‹table 100¦dev ‹dev›¦cache¦proto static¦10.0.0.0/8›
5 ip rule ‹add from ‹ip4› table 100‹ priority ‹90-200›¦›¦add fwmark 1 lookup 200 prio 50¦add to ‹net4› unreachable¦add iif ‹dev› table main pref 7¦del from ‹ip4›¦del prio ‹90-200›¦del table 100¦add not from 10.0.0.0/8 table 100¦flush¦add ipproto tcp dport 80 table 100 prio 60¦add uidrange 1000-1001 table 100 pref 61¦add from 10.0.0.0/8 prohibit prio 70›
3 ip ‹-6 ¦›rule ‹¦list¦show table 100›
4 ip neigh ‹add ‹ip4› lladdr ‹mac› dev ‹dev›¦add ‹ip4› lladdr ‹mac› dev ‹dev› nud ‹permanent¦reachable¦stale›¦del ‹ip4› dev ‹dev›¦replace ‹ip4› lladdr ‹mac› dev ‹dev› nud permanent¦flush dev ‹dev›¦add proxy ‹ip4› dev ‹dev›¦show¦show dev ‹dev›¦show nud permanent¦show proxy¦change ‹ip4› lladdr ‹mac› dev ‹dev››
5 ip ‹-br¦-br -4¦-4¦-6¦-o¦-s¦-d¦-o -4› addr‹¦ show ‹dev›¦ show up¦ show dev ‹dev› scope global¦ show label '*:1'¦ show to 192.0.2.0/24¦ show type dummy›
4 ip ‹-br ¦-d ¦-s ¦-o ¦›link‹¦ show ‹dev›¦ show up¦ show type bridge¦ show master br0¦ show group 5›
3 ip -j‹¦ -p› ‹addr¦link¦route¦rule¦neigh¦-d link¦-4 addr show ‹dev››
1 ip ‹maddr¦tuntap¦netconf show dev ‹dev›¦ntable show dev ‹dev›¦-s neigh¦token¦link show type vlan›
2 ip -batch - <<'E'‹¦ ›⏎link add ‹newdev› type dummy⏎addr add ‹ip4›/24 dev ‹dev›⏎link set ‹dev› up⏎route add ‹net4› dev ‹dev›⏎E
5 ifconfig ‹‹dev›¦‹dev› ‹ip4›¦‹dev› ‹ip4› netmask 255.255.255.0¦‹dev› up¦‹dev› down¦‹dev› mtu 1400¦‹dev› ‹ip4›/24¦‹dev› add ‹ip6›/64¦‹dev›:0 ‹ip4›¦-a¦-s¦‹dev› hw ether ‹mac›¦‹dev› promisc¦‹dev› broadcast 192.0.2.255›
4 route ‹-n¦add default gw ‹ip4›¦add -net 10.2.0.0 netmask 255.255.0.0 dev ‹dev›¦add -host ‹ip4› dev ‹dev›¦del default¦del -net 10.2.0.0/16¦-n -e¦-6 -n¦add -net 10.5.0.0/16 reject¦add -net 10.3.0.0/16 gw ‹ip4› metric 5›
2 arp ‹-n¦-s ‹ip4› ‹mac›¦-d ‹ip4›¦-an¦-i ‹dev› -s ‹ip4› ‹mac›¦-e -n›
2 netstat ‹-rn¦-i¦-rn6¦-ln›
2 sysctl -w net.ipv4.‹ip_forward=‹0¦1›¦conf.all.forwarding=1¦ip_default_ttl=60›
5 cat > /etc/network/interfaces <<'E'⏎auto lo ‹dev›⏎iface lo inet loopback⏎iface ‹dev› inet static⏎  address ‹ip4›/24⏎‹  gateway 192.0.2.1⏎¦  up ip route add 10.8.0.0/16 dev $IFACE⏎¦  mtu 1400⏎¦  hwaddress 02:00:00:00:00:77⏎¦  metric 7⏎¦›E
6 ‹ifup¦ifdown¦ifup¦ifdown¦ifup -v¦ifdown -v¦ifup --force¦ifquery --state¦ifquery --check› ‹-a¦eth0¦‹dev›¦lo› 2>&1
2 cat /run/network/ifstate; ls /run/network
10 cat > /etc/nftables.conf <<'E'⏎‹ruleset›⏎E⏎nft ‹-c ¦¦¦›-f /etc/nftables.conf
5 nft add table ‹fam› ‹tab›
5 nft add chain ‹fam› ‹tab› ‹ch›‹¦ ‹qh›¦ ‹qh››
10 nft ‹add¦add¦insert¦-e add¦-a -e insert› rule ‹fam› ‹tab› ‹ch› ‹qrule›
7 nft ‹¦-a¦-n¦-s¦-nn¦-y› list ‹ruleset¦ruleset¦table ‹fam› ‹tab›¦chain ‹fam› ‹tab› ‹ch›¦tables¦chains¦sets¦ruleset inet¦counters¦set inet filter allowed›
3 nft -j list ‹ruleset¦tables¦chains›
4 nft add set inet filter allowed '‹setdef›'
3 nft ‹add¦delete¦get› element inet filter allowed '{ ‹192.0.2.‹1-9›¦10.0.0.1¦443¦192.0.2.0/25¦10.0.0.1 timeout 5m¦10.0.0.1 . 80› }'
3 nft ‹delete¦delete¦replace› rule ‹fam› ‹tab› ‹ch› handle ‹2-9›‹¦ accept›
3 nft ‹flush ruleset¦flush chain ‹fam› ‹tab› ‹ch›¦flush table ‹fam› ‹tab›¦delete table ‹fam› ‹tab›¦delete chain ‹fam› ‹tab› ‹ch›¦destroy table ‹fam› ‹tab›¦rename chain ‹fam› ‹tab› ‹ch› other›
6 nft ‹-s ¦›list ruleset > /tmp/rules; ‹nft flush ruleset; ¦›nft ‹-c ¦›-f /tmp/rules; nft ‹-s ¦›list ruleset | diff /tmp/rules - 
1 nft ‹-c ¦›‹'add table ip a; add chain ip a b; add rule ip a b tcp dport 1 drop'¦add rule ip nosuch x accept¦bogus¦list¦add rule inet filter input tcp dport 99999 accept¦-f /nosuch¦-i < /dev/null¦describe tcp dport¦describe ct state¦monitor --help›
""")

# ---------------------------------------------------------------- processes and logs
G.update({
    "daemon": ["/usr/local/bin/worker", "/usr/local/bin/worker", "/usr/local/bin/stubborn", "/usr/local/bin/looper"],
    "pidf": ["/run/worker.pid", "/run/worker.pid", "/run/x.pid"],
    "sig": ["TERM", "HUP", "USR1", "KILL", "15", "9", "INT", "SIGTERM", "STOP", "CONT", "0", "RTMIN+1", "NOSUCH"],
    "fac": ["user.notice", "auth.info", "daemon.err", "mail.warning", "cron.debug", "local0.info", "kern.crit", "authpriv.notice", "user.emerg", "nosuch.info", "local7.alert", "err", "news.notice"],
})
PROC = lines_of("""
16 start-stop-daemon --start ‹--background --make-pidfile ¦-b -m ¦-b -m ¦-b ¦-b -m --quiet ¦--test ¦--oknodo -b -m ›--pidfile ‹pidf› ‹¦--chuid ann¦--chuid bob:ops¦--chdir /srv¦--nicelevel 5¦--umask 077¦--user ann¦--name worker¦--group ops¦--verbose¦-c ann -d /tmp -k 027¦--output /var/log/worker.log¦--startas /usr/local/bin/worker› --exec ‹daemon›‹¦ -- one two›
12 start-stop-daemon --stop ‹¦--oknodo ¦--quiet ¦--test ¦--verbose ¦--remove-pidfile ¦--retry 1 ¦--retry TERM/1/KILL/2 ¦--signal ‹sig› ›‹--pidfile ‹pidf›¦--pidfile ‹pidf›¦--name worker¦--name stubborn¦--user ann¦--pidfile ‹pidf› --name ‹worker¦other›¦--pidfile /run/nosuch.pid›
4 start-stop-daemon --status ‹--pidfile ‹pidf›¦--name ‹worker¦nosuch›¦--pidfile /run/nosuch.pid¦--user ann›
8 ‹daemon› ‹one¦two¦› & echo $! > ‹pidf›; sleep 0.1
5 nohup ‹daemon› ‹a¦b› ‹> /srv/out.txt 2>&1 ¦> /dev/null 2>&1 ¦›& sleep 0.1
9 kill ‹-‹sig›¦-s ‹sig›¦¦-n 15› $(cat ‹pidf›)
3 kill ‹-l¦-l 15¦-l TERM¦-L¦-l 143¦-l NOSUCH¦-TERM 99999¦abc¦-9¦›
3 /usr/bin/kill ‹-‹sig›¦-s ‹sig›¦--timeout 100 KILL¦-p¦› $(cat ‹pidf›)
8 killall ‹-v¦-q¦¦-‹sig›¦-e¦-u ann¦-w¦-r¦-I¦-o 1h¦-y 1h¦-s ‹sig›› ‹worker¦stubborn¦looper¦nosuch¦sleep›
9 pkill ‹-f¦-f¦-x¦-u ann¦-‹sig› -f¦-P 1¦-o -f¦-n -f¦-c -f¦-e -f¦-g 0¦-G ops¦-s 1¦--signal ‹sig› -f¦-F ‹pidf›› ‹worker¦stubborn¦looper¦'worker one'¦nosuch›
7 pgrep ‹-c¦-l¦-a¦-fa¦-u ann -l¦-x -l¦-lf¦-v -c¦-P 1 -l¦-d, -l¦-c -f¦-A -l› ‹worker¦stubborn¦looper¦nosuch› | sed 's/^[0-9,]*/N/' | sort
4 pidof ‹worker¦-x worker¦-s sleep¦-o %PPID sleep¦-x looper¦-c sleep› | wc -w
7 ps ‹-eo user:10,group:10,ni,args¦-eo user:10,args --no-headers¦-C worker -o user,args¦-u ann -o args¦axo ni,args¦-ef --no-headers¦-eo args --sort=args¦-o args -p $(cat ‹pidf›)› | grep -v -e 'ps ' -e grep -e sort -e sed | sed -E 's/ +[0-9]+ +[0-9]+ .*[0-9]:[0-9]+ / N /' | sort
4 timeout ‹0.2¦-s ‹sig› 0.2¦-k 0.2 0.2¦--preserve-status 0.2¦--foreground 0.2¦-v 0.2¦1¦0¦x¦-s KILL 0.1› ‹sleep ‹0.1¦3›¦/usr/local/bin/stubborn¦true¦false¦sh -c 'exit 3'¦nosuchcommand›; echo $?
3 nice ‹-n 5¦-5¦-n -5¦¦--adjustment=19¦-n x› ‹nice¦sh -c 'nice'¦nosuch›; echo $?
2 renice ‹-n 7¦+3¦5¦-n -2› ‹-p $(cat ‹pidf›)¦-u ann¦-p 99999› | sed 's/^[0-9]*/N/'
4 ‹syslogd¦syslogd¦syslogd -m 0¦syslogd -n & sleep 0.2;¦syslogd -a /srv/log.sock›; sleep 0.1
12 logger ‹¦-p ‹fac›¦-p ‹fac›¦-t ‹web¦'a b'›¦-i -t x¦-s¦-p ‹fac› -t app¦-f /etc/motd¦--id=77¦--rfc5424¦--no-act -s¦-e -s¦--size 10› ‹'hello there'¦"$(printf 'two\\nlines')"¦-- -dash¦'é ü'¦'tab	x'¦''¦'%s %d'›
2 printf 'l1\\n\\nl3\\n<13>pri\\n' | logger‹¦ --prio-prefix¦ -e› -t in
5 cat > /etc/syslog.conf <<'E'⏎‹sysl›⏎‹sysl›⏎‹*.*	/var/log/all¦*.*	-/var/log/all›⏎E
5 kill -‹HUP¦HUP¦TERM› $(cat /run/syslog*.pid 2>/dev/null | head -1)
6 sleep 0.1; tail -n ‹3¦5› /var/log/‹syslog¦auth.log¦messages¦all¦user.log¦daemon.log¦error›
2 ls -l /var/log | grep -v total
2 ‹last¦last -n 3¦last ann¦lastb¦who¦who -b¦w -h¦users¦who -a¦uptime -p¦runlevel¦last reboot¦lslogins -l› 2>&1 | head -5
2 mv /var/log/‹syslog¦all› /var/log/old.log; kill -HUP $(cat /run/syslog*.pid 2>/dev/null | head -1); logger again; sleep 0.1; cat /var/log/‹syslog¦all›
2 setsid ‹-f¦-w¦› sh -c 'sleep 0.05; echo sid; exit 4'; echo $?; sleep 0.1
2 setpriv ‹--reuid ann --regid devs --clear-groups¦--reuid 1001 --keep-groups¦--no-new-privs¦--reuid bob --init-groups --regid ops¦--dump¦--bounding-set -all --reuid ann --clear-groups --regid 0¦--pdeathsig KILL¦--reset-env› ‹id¦sh -c 'id -Gn; echo $HOME'›
1 flock ‹-n¦-x¦-w 0.1¦-n -E 9¦-s› /run/l ‹echo got¦sh -c 'flock -n /run/l echo twice; echo $?'›
1 choom -n ‹100¦-5¦2000› -- cat /proc/self/oom_score_adj
1 taskset ‹-c 0¦1¦-c 0,1¦-c 99› nproc
1 prlimit ‹--nofile=100:200¦--nproc=50¦--nofile=x¦--core=0¦--cpu=5:1› sh -c 'ulimit -n; ulimit -u'
1 chrt ‹-p 1¦-b 0 true¦-i 0 true¦-m¦-o 0 echo x›
1 ionice ‹-c 3 true¦-c2 -n7 ionice¦-c idle ionice¦-p 1¦-c 9 true›
2 su ‹who› -c '/usr/local/bin/worker mine > /dev/null 2>&1 & sleep 0.1'
2 su ‹who› -c 'kill $(cat ‹pidf›); pkill ‹worker¦-f looper›; echo $?'
1 ‹pstree -a¦pstree -A 1¦pstree -u¦pstree -c -a› | grep -v -e pstree -e grep | cut -c1-60
1 fuser ‹-v ¦›‹/srv/out.txt¦/usr/bin/dash¦/nosuch› 2>&1 | sed 's/[0-9][0-9]*/N/g'
1 killall5 -‹0¦‹sig››; echo $?
1 ‹dmesg¦dmesg -c¦dmesg -n 9¦dmesg --nosuch› > /dev/null; echo $?
2 service ‹--status-all¦nosuch start¦cron status¦cron start› 2>&1 | head -5
3 printf '#!/bin/sh\\n### BEGIN INIT INFO\\n# Provides: wk\\n# Required-Start:\\n# Required-Stop:\\n# Default-Start: 2\\n# Default-Stop: 0\\n### END INIT INFO\\n. /lib/lsb/init-functions\\ncase $1 in\\nstart) log_daemon_msg Starting wk; start-stop-daemon --start -b -m --pidfile /run/wk.pid --exec /usr/local/bin/worker; log_end_msg $?;;\\nstop) start-stop-daemon --stop --retry 2 --pidfile /run/wk.pid;;\\nstatus) status_of_proc -p /run/wk.pid /usr/local/bin/worker wk;;\\nesac\\n' > /etc/init.d/wk; chmod 755 /etc/init.d/wk; /etc/init.d/wk start
4 ‹service wk¦/etc/init.d/wk› ‹start¦stop¦status¦restart›
1 echo "‹* * * * * ann /bin/true¦bad line¦@reboot root touch /srv/booted›" > /etc/cron.d/new; cron; sleep 0.2; ls -l /run/crond.pid /srv; kill $(cat /run/crond.pid)
2 echo 'touch /tmp/at-ran; id -un' | at ‹now + 1 hour¦noon tomorrow¦23:59¦'10:00 Jul 31 2027'¦teatime¦nosuchtime¦'next week'¦-t 202708011200¦midnight› 2>&1 | sed 's/job [0-9]*/job N/'
2 ‹atq¦at -c 1¦atrm 1¦atrm 99¦su ann -c atq¦ls -l /var/spool/cron/atjobs¦su ‹who› -c 'echo true | at noon tomorrow'› 2>&1
1 echo ‹ann¦bob› >> /etc/at.‹allow¦deny›
""")
G["sysl"] = ["‹user¦auth¦daemon¦mail¦local0¦*›.‹*¦info¦err¦=notice¦!err¦none›\t‹-¦›/var/log/‹one¦two¦all›", "*.info;auth.none\t/var/log/messages", "auth,authpriv.*\t/var/log/auth.log", "*.emerg\t*", "# comment", "user.*\t|/run/pipe", "bad line", "*.*\t@192.0.2.9", "kern.*\t/dev/null", "!web\n*.*\t/var/log/web"]

# ---------------------------------------------------------------- disks: files that stand for them, and what the kernel then mounts
ID = "‹11111111-2222-4333-8444-555555555555¦aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee›"
G.update({
    "i": ["a", "a", "a", "b", "b", "c"],
    "id": [ID],
    "lab": ["data", "ROOT", "'a b'", "a-very-long-label-here", "''", "é"],
    "mp": ["/mnt/one", "/mnt/one", "/mnt/two"],
    "ext": ["ext4", "ext4", "ext2", "ext3"],
    "ptype": ["L", "83", "82", "c", "ef", "5", "8e", "U", "S", "E"],
    "feat": ["^has_journal", "^metadata_csum", "^64bit", "^resize_inode", "^extent", "^dir_index", "^huge_file", "^sparse_super", "inline_data", "^uninit_bg,^metadata_csum", "quota", "nosuch", "^filetype", "sparse_super2", "flex_bg", "project,quota", "encrypt", "casefold"],
    "mopt": ["ro", "noatime", "nosuid,nodev", "noexec", "sync", "nosuch", "data=journal", "errors=remount-ro", "ro,noload", "relatime", "strictatime", "user", "defaults", "noauto,nofail", "usrquota", "uid=1000,gid=1100,umask=027", "barrier=0", "discard", "commit=30", "nodiratime", "lazytime", "X-mount.mkdir", "x-systemd.automount"],
    "psize": ["+2M", "+4M", "+1M", "+300K", "", "+99M", "8191", "4096"],
    "pt": ["dos", "gpt", "gpt"],
    "sect": ["2048", "4096", "8192", "", "34", "1"],
})
DISK = lines_of("""
12 mkfs.‹ext› -q -F -U ‹id› -E hash_seed=‹id›‹¦¦ -L ‹lab›¦ -b ‹1024¦4096¦2048¦512›¦ -N ‹64¦500›¦ -m ‹0¦1¦5.5¦60›¦ -O ‹feat›¦ -O ‹feat›,‹feat›¦ -I ‹128¦256¦1024¦100›¦ -i 8192¦ -T ‹small¦largefile¦news¦nosuch›¦ -J size=‹1¦4¦2000›¦ -g 1024¦ -e remount-ro¦ -M /data¦ -G 4¦ -d /etc/skel¦ -E hash_seed=‹id›,root_owner=1000:1100¦ -E hash_seed=‹id›,lazy_itable_init=0,stride=4,stripe-width=8¦ -n¦ -t ext4¦ -E nosuch=1› /srv/img/‹i›.img‹¦¦¦¦ 2M¦ 900¦ 99M›
2 mke2fs -q -F ‹-j ¦-t ext4 ¦-t ext2 ¦-v ¦¦-n ›-U ‹id› -E hash_seed=‹id› /srv/img/‹i›.img | sed 's/^Creat.*[0-9]:[0-9].*//'
4 mkfs.‹vfat¦fat¦msdos› -i 12345678‹¦ -n ‹DATA¦lower¦'A B'¦TOOLONGLABEL1›¦ -F ‹12¦16¦32¦8›¦ -s ‹1¦8¦3›¦ -S 1024¦ -f 1¦ -r 112¦ -R 4¦ --invariant¦ -v¦ -I¦ -a› /srv/img/‹i›.img
4 mkswap ‹-U ‹id›¦-U ‹id› -L ‹lab›¦-U ‹id› -p ‹4096¦1000¦8192›¦-U clear¦-f -U ‹id›¦-U ‹id› -v0¦-U x› /srv/img/‹i›.img
2 mkfs.minix ‹¦-1¦-2¦-3¦-n 14¦-n 9¦-i 100¦-3 -n 30› /srv/img/‹i›.img
1 mkfs -t ‹ext4 -q -F -U ‹id› -E hash_seed=‹id›¦nosuch¦vfat -i 12345678› /srv/img/‹i›.img
9 tune2fs ‹-L ‹lab›¦-c ‹30¦-1¦0¦x›¦-i ‹10d¦2w¦3m¦0¦-1›¦-m ‹0¦2¦80¦-1›¦-r ‹100¦99999999›¦-e ‹continue¦remount-ro¦panic¦x›¦-o ‹acl¦^acl¦journal_data,^user_xattr¦nosuch›¦-O ‹feat›¦-O ‹feat›,‹feat›¦-O ^has_journal¦-j¦-u ‹ann¦1000¦nosuch›¦-g devs¦-U ‹id¦clear¦x›¦-C 99¦-E stride=8¦-E mount_opts=nodelalloc¦-E hash_alg=tea¦-M /srv¦-T 20260101¦-I 256¦-f -O ^has_journal¦-Q usrquota¦-s 1¦› /srv/img/‹i›.img
6 ‹tune2fs -l¦dumpe2fs -h¦tune2fs -l¦dumpe2fs -hx¦dumpe2fs› /srv/img/‹i›.img 2>&1 | grep -v -i -E 'time|checked|checksum|lifetime|last|hash seed|tune2fs |dumpe2fs '
3 e2label /srv/img/‹i›.img ‹¦¦‹lab››
8 resize2fs ‹-f ¦¦¦-M ¦-P ¦-p ›/srv/img/‹i›.img‹¦¦ ‹3¦6¦12¦20¦40¦100›M¦ 1000¦ 8000s¦ 500K¦ x›
9 e2fsck ‹-fy¦-fy¦-fp¦-p¦-fn¦-n¦-y¦-f -y -v¦-fyD¦-fy -b ‹8193¦32768¦99›¦-p -C 0¦-fy -E discard¦-fn -t› /srv/img/‹i›.img
2 fsck ‹-t ext4¦-A¦-N¦-a¦-n¦-y¦-V -n¦-T -f -y¦-M› /srv/img/‹i›.img
3 fsck.‹vfat¦fat› ‹-n¦-a¦-v -n¦-y¦-l -n¦-w -a¦-t -a¦-r -n› /srv/img/‹i›.img
1 fsck.minix ‹-f¦-fl¦-fs¦-a› /srv/img/‹i›.img
7 debugfs -w -R '‹clri <‹2¦7¦8¦11¦12¦13›>¦ssv ‹free_blocks_count 5¦free_inodes_count 1¦inodes_count 9¦state 0¦magic 0¦first_ino 3¦wtime 0¦log_block_size 9¦mnt_count 99¦lastcheck 0¦feature_incompat 0x8000¦blocks_count 77›¦sif <12> ‹links_count 7¦mode 0¦size 99999999¦blocks 3¦block[0] 1¦uid 9¦dtime 5›¦unlink ‹f1¦dir¦lost+found›¦freeb ‹30¦100› 20¦setb 200 9¦freei <12>¦seti <20>¦ln f1 f9¦mknod p p¦rm f1¦set_bg 0 free_blocks_count 1¦mkdir x¦kill_file <12>›' /srv/img/‹i›.img
3 debugfs -R '‹ls -l¦stat <2>¦stat f1¦show_super_stats -h¦cat f1¦icheck 100¦ncheck 11 12¦imap <12>¦testb 50 10¦ffb 3¦ffi¦dump f1 /tmp/f1¦bogus¦ls -p dir¦ex f1¦blocks f1¦logdump› ' /srv/img/‹i›.img 2>&1 | grep -v -i -E 'time|checksum|last|hash seed|debugfs |lifetime|checked'
6 dd if=/dev/zero of=/srv/img/‹i›.img bs=‹512¦1024¦4096› seek=‹0¦1¦2¦3¦8¦20¦64¦100¦200› count=‹1¦1¦2¦8¦16› conv=notrunc 2>/dev/null
2 yes damage | head -c ‹512¦1024¦4096› | dd of=/srv/img/‹i›.img bs=512 seek=‹2¦4¦6¦8¦10¦16¦66¦80¦130¦200¦300› conv=notrunc 2>/dev/null
3 truncate -s ‹1M¦4M¦8M¦8M¦16M¦33M¦+1M¦-1M¦700K› /srv/img/‹i›.img
1 cp --sparse=always /srv/img/‹i›.img /srv/img/‹i›.img
16 mkdir -p ‹mp›; mount ‹¦¦¦-o loop ¦-t ‹ext›  ¦-o ‹mopt› ¦-o ‹mopt›,‹mopt› ¦-r ¦-v ¦-o loop,ro ¦-t auto ¦-t vfat ¦-n ¦-w ›/srv/img/‹i›.img ‹mp›
9 cp -a /etc/skel/. /etc/passwd /etc/init.d ‹mp›/; mkdir -p ‹mp›/dir/sub; head -c ‹100¦5000¦300000¦3000000› /dev/zero | tr '\\0' x > ‹mp›/f1; ln -s f1 ‹mp›/link; ls -lR ‹mp› | head -40
4 rm -rf ‹mp›/‹init.d¦f1¦dir¦passwd¦*›; echo more >> ‹mp›/f2; sync -f ‹mp›; ls -la ‹mp›
9 umount ‹¦¦¦-v ¦-l ¦-R ¦-d ¦-f ¦-a -t ext4 ¦-q ›‹‹mp›¦‹mp›¦/srv/img/‹i›.img¦‹mp› ‹mp››
5 mount -o remount‹,‹ro¦rw¦noatime¦nosuid¦nosuch¦ro,bind›› ‹mp›
3 mount ‹--bind¦--rbind¦--move¦--bind -o ro¦-o bind,nosuid› ‹‹mp›¦/etc¦/srv/app› ‹mp›
2 mount ‹--make-private¦--make-shared¦--make-rslave¦--make-unbindable› ‹mp›
2 mkdir -p ‹mp›; mount -t tmpfs‹¦ -o size=1m,mode=700¦ -o nr_inodes=5,uid=1000¦ -o size=x¦ -o noexec,nosuid¦ -o size=50%› ‹tmpfs¦none¦'a b'› ‹mp›
6 findmnt ‹-no FSTYPE,OPTIONS ‹mp›¦-n ‹mp›¦-rno TARGET,FSTYPE ‹mp›¦-M ‹mp› -o TARGET,LABEL,UUID¦-t ext4 -o TARGET,FSTYPE¦-J -o target,fstype ‹mp›¦-D -t ext4,vfat -o FSTYPE,SIZE,TARGET¦-P -o TARGET,OPTIONS ‹mp›¦-no PROPAGATION ‹mp›¦-T ‹mp›/f1 -no TARGET¦-l -t vfat -o TARGET¦-no LABEL,UUID,SOURCE ‹mp››
4 df ‹-h¦-T¦-i¦-P¦-B1M¦--output=fstype,size,used,avail,target› ‹mp›
3 stat -f -c '%T %b %f %a %s %c %l' ‹mp›; du -s ‹mp›; mountpoint ‹-d ¦-q ¦›‹mp› | sed 's/^[0-9:]*/N/'
12 blkid ‹-p¦-p -o export¦-p -s TYPE -o value¦-p -s LABEL -s UUID¦-o udev -p¦-p -u filesystem¦-p -n ext4,vfat¦-i -p¦-p -o full¦-o device -p¦-p -O 0 -S 1M¦-c /dev/null¦-c /dev/null -t TYPE=ext4¦-L data¦-U ‹id›¦-c /dev/null -o list› /srv/img/‹i›.img
6 wipefs ‹¦-n¦-a¦-a -n¦-o 0x438¦-t ext4¦-a -t ‹dos¦ext4¦gpt¦noext4››‹¦ -J¦ -p¦ -q¦ -b¦ -O TYPE,OFFSET¦ -i› /srv/img/‹i›.img
13 printf 'label: ‹pt›\\n‹label-id: 0x12345678\\n¦label-id: AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE\\n¦first-lba: 2048\\n¦unit: sectors\\n¦table-length: 8\\n¦grain: 4096\\n¦›\\n‹part›‹part›‹part›' | sfdisk ‹¦-q ¦--no-reread ¦-w always ¦-W always ¦-n ¦-X ‹pt› ¦-f ¦--append ¦-N 1 ¦--wipe never ›/srv/img/‹i›.img
7 sfdisk ‹-d¦-l¦-J¦-s¦-V¦-F¦-T -X dos¦-r¦-l -o Device,Start,Size,Type¦--part-type /srv/img/a.img 1 ‹82¦U¦c› #¦-A¦--delete¦--verify¦--bytes -l¦--disk-id› /srv/img/‹i›.img
4 sfdisk ‹--part-type¦--part-label¦--part-uuid¦--part-attrs¦--activate¦--delete¦--disk-id¦--relocate› /srv/img/‹i›.img ‹1¦2¦9¦0xabcd1234¦gpt-bak-std›‹¦ ‹83¦U¦boot¦‹id›¦RequiredPartition¦LegacyBIOSBootable››
10 printf '‹fd›‹fd›‹fd›‹p¦¦v¦i\\n1›\\n‹w¦w¦w¦q›\\n' | fdisk ‹¦¦-w never ¦-c=dos ¦-u=cylinders ¦-b 4096 ›/srv/img/‹i›.img 2>&1 | grep -v -i -E 'welcome|identifier'
4 fdisk ‹-l¦-l -o Device,Start,End,Type¦-x¦-l -u=cylinders¦-l --bytes› /srv/img/‹i›.img | grep -v identifier
9 parted -s ‹-a ‹none¦minimal¦optimal› ¦¦¦-m ¦-f ›/srv/img/‹i›.img ‹mklabel ‹msdos¦gpt¦loop¦nosuch¦bsd¦mac›¦mkpart ‹primary¦logical¦extended¦name1› ‹ext4 ¦fat32 ¦linux-swap ¦›‹1MiB¦0%¦2048s¦4MB¦50%› ‹3MiB¦100%¦6MB¦5000s¦-1s¦1MB›¦rm ‹1¦2¦9›¦name 1 'boot part'¦set 1 ‹boot¦lvm¦esp¦hidden¦nosuch› ‹on¦off›¦toggle 1 boot¦resizepart 1 ‹5MiB¦100%¦1MB›¦align-check optimal 1¦print free¦unit s print¦unit MiB print free¦disk_set pmbr_boot on¦print all›
5 parted -s ‹-m ¦›/srv/img/‹i›.img ‹unit ‹s¦MiB¦%¦compact¦chs› ›print
3 partx ‹-o NR,START,END,SECTORS,SIZE¦-g -o NR,START,TYPE¦-P¦-r¦-l¦-b¦-n 1:2› ‹-s ¦›/srv/img/‹i›.img
9 losetup ‹-f --show¦-f --show -P¦-f --show -r¦-f --show -o 1048576¦-f --show -P -b 4096¦-f --show --sizelimit 2M¦-f --show -o 512¦--nooverlap -f --show› /srv/img/‹i›.img > /run/loop; cat /run/loop
8 L=$(cat /run/loop); ‹lsblk -no NAME,TYPE,SIZE,FSTYPE,LABEL,MOUNTPOINT $L¦blockdev --getsize64 --getss --getro $L¦losetup -l -O BACK-FILE,OFFSET,RO,SIZELIMIT,PARTSCAN $L¦partx -l $L¦partprobe $L; ls ${L}p* 2>&1 | wc -l¦blkid -p ${L}p1¦mount ${L}p1 /mnt/one¦mkfs.ext4 -q -F -U ‹id› -E hash_seed=‹id› ${L}p1¦mkswap -U ‹id› ${L}p1¦sfdisk -d $L¦blockdev --setro $L; blockdev --getro $L¦losetup -c $L¦mount $L /mnt/two¦partx ‹-u¦-a¦-d› $L; ls ${L}p* 2>&1 | wc -l¦wipefs ${L}p1¦e2fsck -fy $L¦fstrim -v /mnt/one¦dd if=$L bs=512 count=1 2>/dev/null | md5sum¦lsblk -rbno SIZE,RO,TYPE $L¦echo ', +2M' | sfdisk --append $L¦delpart $L 1; ls ${L}p* 2>&1 | wc -l¦resize2fs $L¦tune2fs -L on ${L}p1¦blockdev --flushbufs $L¦lsblk -J -o NAME,FSTYPE,UUID $L¦findfs UUID=‹id›¦blockdev --report $L | tail -1 | cut -c1-40¦lsblk -f $L¦lsblk -P -o NAME,PTTYPE,PARTTYPE,PARTUUID $L¦lsblk -t $L | cut -c1-40¦lsblk -D $L›
5 losetup -d $(cat /run/loop); losetup -a | grep -c "$(cat /run/loop):"
2 losetup -j /srv/img/‹i›.img -l -O BACK-FILE,OFFSET
5 L=$(cat /run/loop); ‹swapon ‹¦-p 5 ¦-v ¦-d ¦-f ¦-o pri=3 ›$L; swapon --show=TYPE,SIZE,PRIO --noheadings --raw | sort¦swapoff ‹-v ¦›$L¦swapon $L; swapoff $L; echo $?¦swaplabel -L new $L¦swaplabel $L›
2 swaplabel ‹¦-L ‹lab›¦-U ‹id›› /srv/img/‹i›.img
2 fatlabel /srv/img/‹i›.img ‹¦NEW¦new name¦toolonglabel12¦-r›
3 echo '‹/srv/img/a.img /mnt/one auto loop,ro 0 0¦/srv/img/b.img /mnt/two ext4 loop,noauto,user 0 2¦LABEL=data /mnt/one auto defaults 0 0¦tmpfs /mnt/two tmpfs size=1m 0 0¦UUID=‹id› none swap sw 0 0¦/etc /mnt/one none bind 0 0›' >> /etc/fstab
4 mkdir -p /mnt/one /mnt/two; ‹mount -a¦mount /mnt/one¦mount /mnt/two¦umount -a -t tmpfs¦mount -a -t tmpfs¦mount -av¦mount -fv /mnt/one¦findmnt -s -o SOURCE,TARGET,OPTIONS¦findmnt --verify¦su ann -c 'mount /mnt/two'¦swapon -a¦mount -a -O noauto›
1 fsfreeze ‹-f¦-u› ‹mp›; fsfreeze -u ‹mp›
1 badblocks ‹-s ¦-v ¦›-b 1024 /srv/img/‹i›.img ‹¦100¦9999999› 2>&1 | tail -2
1 e2image -‹r¦Q› /srv/img/‹i›.img /tmp/i.img; blkid -p -o value -s TYPE /tmp/i.img; rm -f /tmp/i.img
1 filefrag ‹-e ¦›‹mp›/f1 | sed 's/[0-9]*\\.\\. *[0-9]*://g'
1 setfacl -m u:ann:rwx ‹mp›/f1; chattr +i ‹mp›/f1; lsattr ‹mp›; rm -f ‹mp›/f1; chattr -i ‹mp›/f1
""")
G["part"] = ["‹sect›, ‹2M¦4M¦1M¦+¦5000¦›, ‹ptype›\\n", "‹sect›, ‹2M¦4M¦1M¦+¦5000¦›\\n", "start=‹2048¦4096¦6144›, size=‹2048¦4096¦8192›, type=‹ptype›‹¦, bootable¦, name=\"x y\"¦, attrs=GUID:60¦, uuid=‹id››\\n", "size=2M, type=linux\\n", ", ,\\n", "1M\\n", ""]
G["fd"] = ["o\\n", "g\\n", "n\\n\\n\\n\\n‹psize›\\n", "n\\np\\n1\\n\\n‹psize›\\n", "n\\np\\n2\\n\\n‹psize›\\n", "n\\ne\\n\\n\\n\\n", "t\\n‹1¦2¦›\\n‹82¦c¦20¦L¦uefi›\\n", "a\\n1\\n", "d\\n‹1¦2¦›\\n", "p\\n", "F\\n", "x\\n‹f¦i\\n0x12345678¦p¦n\\n1\\nboot›\\nr\\n", "m\\n", "z\\n", "l\\nq\\n", "i\\n1\\n"]

# ---------------------------------------------------------------- cron and at, whose minute comes while the session waits
G.update({
    "soon": ["* * * * *", "* * * * *", "*/1 * * * *", "$(date +%-M -d '1 minute') * * * *", "$(date +%-M -d '1 minute') $(date +%-H -d '1 minute') * * *", "0-59 * * ‹$(date +%-m)¦*› *", "* * $(date +%-d) * $(date +%a)", "*/2 * * * *", "1-59/2 * * * *", "* * 31 2 *", "59 23 * * *", "* ‹$(date +%-H)¦*› * * ‹*¦mon-sun¦0-7›"],
    "task": ["echo ran >> /srv/log-‹1-5›", "id -un", "echo to the user", "env | sort | grep -E '^(HOME|PATH|SHELL|LOGNAME|USER|MAILTO|X)=' >> /srv/env-‹1-5›", "false", "sh -c 'echo no >&2; exit 3'", "cat % line one % line two", "pwd", "nosuchcommand", "echo a\\\\% b", "umask", "run-parts --report /srv/parts", "test -t 0 || echo none", "printf 'x\\\\n\\\\ny'", "echo $0 $SHELL", "logger -t job from cron", "sleep 1; echo slow", "true"],
    "cenv": ["MAILTO=ann", "MAILTO=''", "MAILTO=ann,bob", "SHELL=/bin/bash", "PATH=/usr/bin:/bin", "X='a b'", "HOME=/srv", "MAILFROM=x@example.test", "CRON_TZ=UTC", "CONTENT_TYPE=text/html", "LOGNAME=bob", "RANDOM_DELAY=0", "# a comment"],
})
CRON = lines_of("""
10 crontab - <<E⏎‹‹cenv›⏎¦›‹‹cenv›⏎¦›‹soon› ‹task›⏎‹‹soon› ‹task›⏎¦›‹@reboot ‹task›⏎¦›E
8 crontab -u ‹ann¦ann¦bob¦dan¦app¦daemon› - <<E⏎‹‹cenv›⏎¦›‹soon› ‹task›⏎‹‹soon› ‹task›⏎¦›E
9 cat > /etc/cron.d/‹job¦job¦other¦with.dot¦back~¦UPPER› <<E⏎‹‹cenv›⏎¦›‹soon› ‹root¦ann¦bob¦nosuch¦app› ‹task›⏎‹‹soon› ‹ann¦root› ‹task›⏎¦›‹@reboot root ‹task›⏎¦›E
4 cat >> /etc/crontab <<E⏎‹soon› ‹root¦ann¦carol› ‹task›⏎E
2 chmod ‹666¦755¦600¦000› /etc/cron.d/job; chown ‹ann¦root› /etc/cron.d/job
1 ln -s /srv/linked /etc/cron.d/link; echo '* * * * * root echo linked >> /srv/log-l' > /srv/linked
2 mkdir -p /srv/parts; printf '#!/bin/sh\\necho part\\n' > /srv/parts/one; chmod ‹755¦644› /srv/parts/one
6 echo '‹task›' | at ‹now¦now + 1 minute¦now + 1 minute¦$(date +%H:%M -d '1 minute')¦-m now¦-q b now¦-M now + 1 minute¦-t $(date +%Y%m%d%H%M -d '1 minute')¦now + 2 hours› 2>&1 | sed 's/job [0-9]*/job N/'
3 echo '‹task›' | su ‹ann¦bob¦dan› -c 'at ‹now¦now + 1 minute¦-m now›' 2>&1 | sed 's/job [0-9]*/job N/'
1 echo '‹task›' | batch 2>&1 | sed 's/job [0-9]*/job N/'
1 atq | wc -l
1 echo ‹ann¦bob› >> /etc/‹cron.allow¦cron.deny¦at.deny›
1 usermod ‹-L¦-s /usr/sbin/nologin¦-e 1› ‹ann¦bob›
1 passwd -d ann
1 chown root:root /var/spool/cron/crontabs/*; chmod 640 /var/spool/cron/crontabs/*
1 crontab -r‹¦ -u ann›
1 mv /home/ann /home/was
""")
MINUTE = "s=$(date +%-S); sleep $((62 - s))"

WHERE = {"files": "/srv/files", "packs": "/srv/files", "cron": "/root"}
STEPS = {"accounts": ACCOUNTS, "sudo": SUDO, "files": FILES, "packs": PACKS, "etc": ETC, "rotate": ROTATE, "net": NET, "proc": PROC, "disks": DISK, "cron": CRON}


def wrap(kind, steps, where, ident="try", lc="C.UTF-8"):
    env = {"PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/root", "LC_ALL": lc, "TZ": "UTC", "USER": "root", "LOGNAME": "root", "SHELL": "/bin/bash", "TERM": "dumb"}
    return {"kind": kind, "steps": steps, "env": env, "where": WHERE.get(kind, "/root"), "tree": where, "id": ident}


def prepare(session, root):
    """What a kind of sessions finds besides the system: a tree of files, logs, or programs that stay."""
    kind = session["kind"]
    os.unlink(root + "/usr/sbin/sendmail")  # whoever sends mail finds this
    with open(root + "/usr/sbin/sendmail", "w") as f:
        f.write('#!/bin/sh\nm=$(cat); printf "%s\\n" "$*" "$m" >> /var/mail/sent\n')
    os.chmod(root + "/usr/sbin/sendmail", 0o755)
    with open(root + "/var/mail/sent", "w"):
        os.chmod(root + "/var/mail/sent", 0o666)
    if kind in ("files", "packs"):
        tree(session, root)
    elif kind == "rotate":
        r = random.Random(f"logs/{session['tree']}")
        os.makedirs(root + "/var/log/app")
        os.makedirs(root + "/var/log/other")
        os.makedirs(root + "/var/lib/logrotate", exist_ok=True)
        for n in ("access.log", "error.log", "a.log", "empty.log", "with space.log", "access.log.1", "access.log.2.gz", "error.log.1", "../other/o.log", "error.log-20261201", "access.log.3.gz"):
            if r.random() < 0.8:
                path = f"{root}/var/log/app/{n}"
                data = b"" if "empty" in n else f"{n} line\n".encode() * r.choice((1, 20, 400, 20000))
                if n.endswith("gz"):
                    import gzip
                    data = gzip.compress(data, mtime=0)
                with open(path, "wb") as f:
                    f.write(data)
                os.chown(path, r.choice((0, 1000)), r.choice((0, 4)))
                os.chmod(path, r.choice((0o640, 0o644, 0o600)))
                when = 1798000000 - r.randint(0, 40 * 86400)
                os.utime(path, (when, when))
        os.makedirs(root + "/var/log/app/old")
    elif kind == "disks":
        os.makedirs(root + "/srv/img")
        for n, size in (("a", 8 << 20), ("b", 33 << 20), ("c", 2 << 20)):
            with open(f"{root}/srv/img/{n}.img", "wb") as f:
                f.truncate(size)
    elif kind == "proc":
        for n, body in (("worker", "while :; do sleep 100; done"), ("stubborn", "trap '' TERM HUP INT\nwhile :; do sleep 100; done"), ("looper", "trap 'exit 0' TERM\nwhile :; do sleep 100 & wait; done")):
            path = f"{root}/usr/local/bin/{n}"
            with open(path, "w") as f:
                f.write("#!/bin/sh\n" + body + "\n")
            os.chmod(path, 0o755)


def session(kind, seed, number):
    r = random.Random(f"{kind}/{seed}/{number}")
    if kind == "all":
        kind = KINDS[number % len(KINDS)]
    S.users, S.groups, S.gone, S.files, S.dirs = [], [], [], [], []
    where = r.randint(0, 9999)
    if kind in ("files", "packs"):
        import shutil, tempfile
        top = tempfile.mkdtemp(dir="/t")
        tree({"tree": where}, top)
        for d, folders, files in os.walk(top + "/srv/files"):
            for n in folders + files:
                p = os.path.relpath(os.path.join(d, n), top + "/srv/files")
                (S.dirs if n in folders and not os.path.islink(os.path.join(d, n)) else S.files).append(p)
        S.dirs.sort()
        S.files = sorted(S.files + S.dirs)
        S.files = [f for f in S.files if "\n" not in f] + ["."]
        shutil.rmtree(top)
    steps = [x(r, r.choice(STEPS[kind])) for _ in range(r.choice((5, 8, 10, 12, 15, 20, 25, 40)))]
    if kind == "disks":  # most sessions begin with something on the disks
        steps[0] = x(r, "mkfs.‹ext› -q -F -U ‹id› -E hash_seed=‹id› /srv/img/a.img")
        if r.random() < 0.5:
            steps[1] = x(r, r.choice([l for l in DISK if "label: " in l or "mkfs.‹vfat" in l]).replace("‹i›", "b"))
    if kind == "cron":
        made = [x(r, r.choice(CRON)) for _ in range(r.choice((2, 3, 4, 6, 8)))]
        more = [x(r, r.choice(CRON)) for _ in range(r.choice((0, 1, 2)))]
        steps = ["syslogd; rm -f /etc/cron.d/[a-i]* /etc/cron.d/[k-z]*", *made, "cron; atd; sleep 0.5", MINUTE, "cat /srv/log-* /srv/env-* 2>/dev/null"] + (more + [MINUTE] if more else []) + ["grep -i -h -E 'cron|atd' /var/log/syslog | sed 's/^.\\{15\\}//; s/\\[[0-9]*\\]//' | sort", "kill $(cat /run/crond.pid /run/atd.pid); sleep 0.2"]
    if kind == "sudo" and r.random() < 0.8:
        steps[0] = x(r, SUDO[0])
    if kind == "rotate":
        steps[0] = x(r, ROTATE[0].replace("‹app¦app¦other¦bad~›", "app"))
    if kind == "packs":
        steps[0] = x(r, PACKS[0].replace("/srv/t‹1-2›", "/srv/t1"))
    if kind == "proc" and r.random() < 0.5:
        steps[0] = "syslogd; sleep 0.1"
    steps = [re.sub(r" +(?=\n|$)", "", s) for s in steps]
    return wrap(kind, steps, where, f"{kind}/{seed}/{number}", r.choice(("C.UTF-8", "C.UTF-8", "C")))


def purpose(session, finding):
    """Why a difference is on purpose, if each part of it is."""
    lines, step = finding[2], session["steps"][finding[0]]
    parts = ["\n".join(lines[i:i + 2]) for i in range(0, len(lines), 2)]
    here = [p for p in PURPOSE if re.search(rf"(?<![\w-])({p[0]})(?![\w-])", step)]
    for command, what, why, *rest in here:
        if rest and not callable(what) and re.search(what, "\n".join(lines)):  # the whole command is refused, or goes on
            return why
    test = lambda what, part: what(part) if callable(what) else re.search(what, part)
    whys = [next((why for _, what, why, *rest in here if not rest and test(what, part)), None) for part in parts]
    return whys[0] if all(whys) else None


def narrower(part):
    """Whether ours gives no right that the other does not give."""
    modes = re.findall(r"mode +(?:theirs|ours): 0o(\d+)", part)
    return len(modes) == 2 and int(modes[1], 8) & ~int(modes[0], 8) == 0


# What our commands do otherwise on purpose, as their pages say: the command, what such a difference shows, and why.
# ALL stands for a command that is refused or that goes on, so that everything behind it is another too.
ALL = True
PURPOSE = (
    ("sudo|sudoedit|visudo", r"no valid sudoers sources found, quitting", "a mistake that could lift a restriction refuses everybody, sudoers(5)", ALL),
    ("sudo|sudoedit|visudo", r"is world writable|is owned by|: syntax error|referenced but not defined|duplicate \w+_Alias|expected a fully", "sudo names a mistake with more words, sudoers(5)"),
    ("sudo|sudoedit", r"/var/mail/sent: (data|size|there|time)", "the mail has the words of our messages"),
    ("sudo", r"a command is required", "the message without a command"),
    ("crontab", r"ours: b'crontab: wrong number of files", "two FILE operands are refused, crontab(1)", ALL),
    ("crontab", r"ours: b'\"[^\"]*\":\d+: (bad|missing)", "a line that never runs as written is refused, crontab(1)", ALL),
    ("crontab", r"status -25", "the question for an answer has an end"),
    ("chsh|chfn", r"ours: b'chsh: expected an absolute shell path", "a relative shell is refused, chsh(1)", ALL),
    ("chpasswd", r"ours: b.chpasswd: line \d+: ", "one wrong line changes no password, chpasswd(8)", ALL),
    ("chpasswd", r"/etc/shadow: data .*\n?.*rounds=", "chpasswd has its own default of rounds, chpasswd(8)"),
    ("newusers", r"ours: b'newusers: ID reserved or already in use", "a second account with a user ID is refused, newusers(8)", ALL),
    ("usermod", r"home is not a directory owned by the account|must belong to root", "-m moves only a home of the account, usermod(8)", ALL),
    ("usermod", r"home .*(exists|is there)|(exists|is there).* home", "a home that cannot be moved changes nothing, usermod(8)", ALL),
    ("deluser", r"status 0 \| ours 82", "a home of somebody else stays, deluser(8)", ALL),
    ("vipw|vigr", r"invalid (passwd|group|shadow|gshadow) entry on line", "a line that is no record is refused, vipw(8)", ALL),
    ("gpasswd", r"/etc/gshadow: (data|size) .*:::", "a group without a password is locked, gpasswd(1)"),
    ("useradd|adduser", r"ours: b.*(still has|lists) ", "a name that a group still lists is refused, useradd(8)", ALL),
    ("adduser|addgroup", r"/home/\S+: time", "files of the skeleton keep their times, useradd(8)"),
    ("useradd|adduser", r"(special files in a|unsafe) skeleton", "a skeleton that others can write to makes no home, useradd(8)", ALL),
    ("usermod", r"/etc/passwd: data[^\n]*\n?[^\n]*:/home/", "a home that cannot be moved changes nothing, usermod(8)"),
    ("userdel|deluser", r"protected system account|not owned by \S+, not removing", "root and the folders of others stay, userdel(8)", ALL),
    ("chpasswd", r"unexpected operand", "chpasswd takes no operand", ALL),
    ("vipw|vigr", r"(shadow|passwd) too\?", "both files are one edit, vipw(8)", ALL),
    ("su|runuser|sg", r"/var/log/btmp: (data|time|size)", "a refused name is written down, su(1)"),
    ("su", r"ours: b'Password: (su|runuser|sg): Authentication failure", "su asks also for an unknown name, su(1)"),
    ("cp|install|rsync", narrower, "a copy without the list of its source gives nobody more than the list, cp(1)"),
    ("cp", r"there theirs: None", "a folder that is copied into itself has all files, cp(1)"),
    ("hardlink", r"Method: |Duration: ", "hardlink compares the bytes themselves"),
    ("lsattr", r"lsattr|^out line .*b'-\S* \./\.", "the names come in another order"),
    ("chattr|lsattr", r"1\.47\.\d \(", "chattr names its own version"),
    ("tar", narrower, "a pipe, a socket, and a device get no set-ID bits, tar(1)"),
    ("tar", r"theirs: .*Cannot hard link to", "hard links below the folder of --one-top-level lead to their files there, tar(1)", ALL),
    ("crontab", r"DO NOT EDIT", "the table is as it was given, crontab(1)"),
    ("findmnt", r"err line .*parse error|parse error, \d+ errors", "the original ends by a signal", ALL),
    ("zip|unzip", r"adding: |creating: |inflating: |extracting: |linking: ", "zip takes the names of a folder in order, zip(1)"),
    ("ls|stat|du|find", r"\.(gz|bz2|xz|zst)\b", "the length of packed bytes"),
    ("logrotate", r"already exists, renaming to ", "a plain archive moves up when compress is new, logrotate(8)", ALL),
    ("logrotate", r"/var/log/\S+\.\d+: there theirs: None", "a plain archive moves up when compress is new, logrotate(8)"),
    ("logrotate", r"/var/mail/sent: (there|data|holes)|ours: b'mailing ", "with -d nothing is mailed, logrotate(8)"),
    ("logrotate", r"err line .*(won't try to dispose|Reading state from file|state file .* does not exist|failed to rename|getting file ACL|log needs rotating)", "-v and -d have other words"),
    ("fsck", r"-A checks what", "-A and a volume are another wish each, fsck(8)", ALL),
    ("tune2fs|debugfs", r"Filesystem features: |[Oo]rphan|e2fsck: |files \(.*blocks|free (blocks|inodes)|Free (blocks|inodes)", "without a journal the orphan file goes too, tune2fs(8)"),
    ("resize2fs", r"Estimated minimum|FSLASTBLOCK|Resizing the filesystem|smaller than minimum|blocks long|[Bb]locks|[Ff]ree ", "the smallest size is counted from what is in use, resize2fs(8)"),
    ("fdisk|sfdisk|fsck|mkfs|mount|lsblk", r"util-linux 2\.\d+|Wonderland \d", "the name of the version"),
    ("syslogd", r"/0\.1: there", "a path of the command line starts in the folder of the caller, syslogd(8)"),
    ("setfattr", r"invalid dump at line", "a dump without values changes nothing, setfattr(1)", ALL),
    ("getfattr", r"# file: .*\n.*# file: |getfattr: .*\n.*getfattr: ", "the names come in order, getfattr(1)"),
    ("cp", r"attributes +theirs: \{'system.posix_acl_.*\n.*ours: \{\}", "a copy has the list of its source and none of the folder around it, cp(1)"),
    ("cp", r"cannot create directory '.*/\.'", "a copy of a folder that is named with /. and --parents", ALL),
    ("cp|install", r"out line .*-r.*\n.*-r", "a copy without the list of its source gives nobody more than the list, cp(1)"),
    ("sed", narrower, "a file with other text has no set-ID bits, sed(1)"),
    ("tar", r"/srv/snap: data|sockets? ignored", "a socket is no member, and the list of an incremental archive says so"),
    ("tar", r"err line .*Cannot open: No such file", "the folder of -C comes before the archive"),
    ("tar", r"Unexpected inconsistency when making directory", "a folder that is there is taken as it is", ALL),
    ("tar", r"\.tar: data line \d+ theirs: None\n.*ours: b\"'[^']*' b'5'", "-u adds a folder that the archive has not"),
    ("zip|unzip", r"err line .*zip warning|zip warning", "zip names what it leaves out"),
    ("unzip", narrower, "a file gets a set-ID bit only with its owner, unzip(1)"),
    ("cpio", r"\\xc7q|qL|b'q", "the number of the device in an old header"),
    ("cpio", narrower, "a pipe, a socket, and a device get no set-ID bits"),
    ("cpio", r"Cannot stat: |is meaningless with|Too many arguments", "another word for a wrong call"),
    ("rsync", r"user\.rsync\.%stat", "the original writes a number that is not set"),
    ("rsync", r"b'cd\+|\.log: data|building file list|owned by an untrusted user", "the lines come in another order"),
    ("gzip|gunzip", r"is not a directory or a regular file", "the kind of a file comes before its rights"),
    ("crontab", r"No modification made", "an edit within the same second counts", ALL),
    ("crontab", r"file name must be specified for replace", "without FILE the table comes from standard input, crontab(1)", ALL),
    ("cat|ls|find|grep", r"DO NOT EDIT", "the table is as it was given, crontab(1)"),
    ("findmnt", r"out line .*b''\n", "the lines to both outputs come in order"),
    ("patch", r"/tmp/patched: (data|size)", "-o writes the whole file when no hunk fits"),
    ("nft", r"err line .*Error: ", "nft words a mistake in another way"),
    ("nft", r"\.nft\.history", "-i keeps no history without a terminal"),
    ("ip", r"out line 1 theirs: b'1: lo ", "the type counts for addresses too, ip-address(8)"),
    ("adduser", r"usermod: no changes", "an empty comment is no change to tell of"),
    ("adduser", r"status 0 \| ours 61", "without a password there is no account, adduser(8)", ALL),
    ("adduser|addgroup|deluser|delgroup", r"Unknown option|invalid for option|ours: b\"?'?add(user|group): |theirs: b'(adduser|deluser|addgroup) \[--|--\w+ needs a number", "another word for a wrong call", ALL),
    ("deluser", r"^err line .*ours: None|theirs: b''$", "a blank line less in a message"),
    ("deluser", r"/root/\w+\.tar\.gz: data|-rw-r--r-- ", "the archive of a home has the folder itself, deluser(8)"),
    ("useradd", r"/etc/shadow: data .*theirs: b'[^']*:!:\d+::::::'", "-f counts for an account of the system too, useradd(8)"),
    ("useradd|usermod", r"ours: b\"\w+: invalid date", "a date that no calendar has is refused, useradd(8)", ALL),
    ("gpasswd", r"/etc/g?shadow: data|/etc/group: data", "a name is in a list once, gpasswd(1)"),
    ("gpasswd", r"Removing user", "a removal that does not happen is not told of"),
    ("gpasswd", r"theirs: b\"gpasswd: user '.*\n.*ours: b\"gpasswd: group '", "the group is looked up first"),
    ("usermod", r"/etc/g?(shadow|group): data", "a new name takes the place of the old one in a list"),
    ("usermod|userdel|groupdel", r"currently used by process", "another process of the account"),
    ("newusers", r"/home(/[\w/]+)?: (there|time)|/home/\S+: there|/srv/\S+: there", "one wrong line makes no account and no home, newusers(8)"),
    ("newusers", r"/etc/shadow: data .*\n.*:abc:", "a damaged line of shadow stays"),
    ("passwd", r"/etc/(passwd|shadow): data .*\n?.*(::20820:|:x:1001)", "the empty password is in shadow, passwd(1)"),
    ("vipw|vigr", r"is in (passwd|shadow|group|gshadow) but not in|is in shadow but", "both files are one edit, vipw(8)", ALL),
    ("lslogins", r"USER +UID GROUP|^out line", "the columns have another width"),
    ("sg|newgrp", r"group access denied", "a group without a password asks for none, newgrp(1)", ALL),
    ("chage|userdel|groupdel|delgroup|useradd|usermod|groupadd|passwd", r"configuration error - unknown item", "an item of login.defs that we do not have is no error"),
    ("groupmod|groupadd", r"Invalid member username", "a message with the name of the command"),
    ("useradd|usermod|chage|passwd|groupadd|groupmod", r"status [236] \| ours [126]$", "which of two mistakes is told first"),
    ("vipw|vigr", r"theirs: b'You have modified", "an edit that changes no byte is none, vipw(8)", ALL),
    ("pwck", r"directory '", "a home of an account of the system can be missing, pwck(8)"),
    ("useradd|adduser|groupadd|addgroup", r"/etc/group: data .*:!:\d+:'\n.*:x:\d+:", "a group without a password"),
    ("userdel|usermod|deluser", r"/srv/mail/", "MAIL_DIR of login.defs does not count, useradd(8)", ALL),
    ("useradd|adduser|usermod|gpasswd|groupadd", r"err line 2 theirs: b[\"']\w+: (group|user) '.*' does not exist", "one name that is not there is enough"),
    ("adduser", r"home directory .*already exists", "another word for a home that is there"),
    ("usermod", r"group '.*\n.*ours: b\"usermod: user '", "which of two mistakes is told first"),
    ("adduser|addgroup", r"configuration error - unknown item", "an item of login.defs that we do not have is no error"),
    ("sudo|sudoedit", r"ours: b[\"']/etc/sudoers\S*:\d", "a mistake that could lift a restriction refuses everybody, sudoers(5)", ALL),
    ("sudo|sudoedit|su", r"/\S+: data .*ELF", "a copied program is another program"),
    ("cp", r"/root/\w+: data line 1 theirs: b'.x7fELF", "a copied program is another program"),
    ("sudo|sudoedit|visudo", r"ours: b'(sudo|sudoedit|visudo): /etc/sudoers\S* is (world writable|owned by)", "a file of rules that others can write refuses everybody, sudoers(5)", ALL),
    ("sudo", r"Defaults.*nosuch|use_pty, nosuch|, nosuch", "a setting that does not exist is not listed"),
    ("sudo", r"Defaults>|Runas and Command-specific", "the settings come in the order of their kinds"),
    ("visudo", r"Standard input is not a terminal", "the editor's own words", ALL),
    ("visudo", r"status 0 \| ours 1", "what sudo would refuse is an error for -c too, visudo(8)", ALL),
    ("visudo", r"What now|referenced but not defined|: parsed OK|bad permissions", "visudo asks on standard error, and what sudo would refuse is an error, visudo(8)", ALL),
    ("sudo|visudo", r"[Uu]sage: |Try '\w+ --help'|audit plugin", "another word for a wrong call"),
    ("sudo", r"\.sudo_as_admin_successful|/home/ann: time", "the file that says that sudo works comes before a refused option"),
    ("visudo", r"unused \w+_Alias", "unused aliases come in the order of the files"),
    ("sfdisk", r"status 0 \| ours 1|does not contain a recognized partition table", "a disk without a table is a mistake, sfdisk(1)", ALL),
    ("sfdisk", r"unexpected arguments|failed to parse partition number|no partition number specified|no relocate operation|no partition table (was )?found|unsupported command|out of range|Failed to add #", "another word for a wrong call"),
    ("parted", r"has a file system and no partition table", "a file system without a table can only be shown, parted(8)", ALL),
    ("parted", r"GNU Parted 3|parted \(Wonderland\)", "the name of the version"),
    ("parted", r"GNU Parted 3|parted \(Wonderland\)", "the name of the version"),
    ("e2fsck|fsck", r"is mounted\.|Cannot continue, aborting", "a mounted disk is not repaired, e2fsck(1)", ALL),
    ("e2fsck", r"Memory used: ", "the memory is that of the program"),
    (r"fatlabel|fsck\.\w+|mkfs\.\w+|wipefs|debugfs|tune2fs|mkswap|resize2fs", r"Device or resource busy|contains a mounted filesystem|fsck.minix from|is mounted", "a file behind a loop device is in use, as a disk is, wipefs(1)", ALL),
    ("mount", r"mount point does not exist|mount failed: Invalid argument|unknown filesystem type|already mounted on|fsconfig\(\) failed", "which of two mistakes is told first"),
    ("mkfs", r"invalid option -- '3'|status 0 \| ours 8", "version 3 of MINIX is not made, mkfs.minix(1)", ALL),
    ("wipefs", r"\.bak: there", "-n makes no file, wipefs(1)", ALL),
    ("fdisk", r"bad usage|DOS mode is not supported", "another word for a wrong call"),
    ("fdisk", r"the editor works in sectors only", "the editor works in sectors only, fdisk(8)", ALL),
    ("sfdisk", r": out line \d+|^out line \d+ +(theirs|ours): b'(>>> |/srv/img/\w.img\d: |Leaving|Script header)", "what sfdisk tells of a wrong script, which changes nothing"),
    ("debugfs", r"the bitmaps do not fit inode", "an inode that is not in use is not freed again", ALL),
    ("cp", r"cannot create regular file .* Read-only file system", "the order of a folder"),
    (r"mk\w*fs[\w.]*", r"Bad option\(s\) specified: nosuch|lowercase labels might", "another word for a wrong call"),
    ("tune2fs", r"Bad magic number|interval between checks is too big|invalid option", "which of two mistakes is told first"),
    ("debugfs", r"Filesystem not open|[Uu]sage: |contains an? \w+ file system", "another word for a wrong call"),
    ("debugfs", r"belongs to the file system itself", "the inodes of the file system itself stay, debugfs(8)", ALL),
    ("umount", r"ours 0", "umount finds a file by its loop device, umount(8)", ALL),
    ("parted", r"Partition Table: loop", "a FAT volume is a disk without a table", ALL),
    ("resize2fs", r"Not enough space to build|No space left on device", "a size that cannot be changes nothing, resize2fs(8)", ALL),
    ("logrotate", r"include is not allowed in|found error in|missing '\{' after|unexpected text after|duplicate log entry|not a number|expected after", "a block with a mistake is skipped, logrotate(8)", ALL),
    ("logrotate", r"\.bak: there|a\.log\.tmp: No such file", "addextension counts also before the first block, logrotate(8)", ALL),
    ("logrotate", r"/nosuch: there", "-d makes no folder, logrotate(8)", ALL),
    ("logrotate", r"for mailing|/var/mail/sent", "with -d nothing is mailed, logrotate(8)", ALL),
    ("findmnt", r"status (-11|139)", "the original ends by a signal"),
    ("sshd", r"Unsupported option", "an option that sshd does not have is an error, sshd_config(5)", ALL),
    ("syslogd", r"is not a rule; skipping it", "syslogd names a line that is no rule"),
    ("syslogd", r"/var/log/\S+: mode theirs: 0o100644", "logs have the mode 0640, syslogd(8)"),
    ("logrotate", r"/var/log\S*-\d{8}\S*: there", "rotate 0 keeps no archive with a date, logrotate(8)"),
    ("logrotate", r"Allocating hash table|removing last \d+ log config|\.damaged: there", "messages of -v about its own tables"),
    ("logrotate", r"bad argument .*unknown error", "an unknown option is named before anything is done"),
    ("cp|rsync|install", r"system.posix_acl_access.*\n.*ours: (None|.*posix_acl_default)", "a default list does not stay on a copy that keeps the mode, cp(1)"),
    ("cp", r"cannot copy a directory, .*into itself", "a folder into itself, cp(1)"),
    ("getfattr", r"0sQ\w*A=*'|ours: b'user\.[^=]*=0s", "a byte 0 at the end is shown, getfattr(1)"),
    ("cpio", r": time theirs: (\S+ \S+)\.0{9}\n.*ours: \1\.\d{9}", "a copy keeps the whole time"),
    ("cpio", r": there theirs: None\n.*ours: {'mode': '0o40755'", "the folder is made before the names are read"),
    ("tar", r"Cannot update compressed archives", "-A to a packed archive is refused, tar(1)", ALL),
    ("tar", r"directory cycle while following", "a cycle of links has an end", ALL),
    ("at|batch|atd", r"no atd is running|No atd running|atjobs\S*: (owner|data|size|there|mode)|job \d+ at", "a job's file has a form of its own, at(1)"),
    ("killall5", r"b'1'\n.*b'2'", "killall5 ends with 2 when it found nothing, killall5(8)"),
    ("last|lastb", r"wtmp\.db|command not found", "last reads /var/log/wtmp, last(1)"),
    ("service", r"Usage: service|unrecognized service|No such file|processes ", "service starts programs without scripts, service(8)"),
    ("cron|service", r"/run/crond\.", "cron notes its start in files of its own"),
    ("nft", r"release_name", "nft names its own release"),
    ("mv", r"Unknown error -1", "the reason of a failed exchange is named"),
    ("fuser|taskset|pkill|kill|crontab", r"err line .*([Uu]sage|missing process ID|specification|expected mask)", "another word for a wrong call"),
    ("fuser", r"o process specification given", "another word for a wrong call"),
)
