#!/usr/bin/env python3
"""The jobs of cron and atd under rules of /etc/pam.d: what runs, with what, and what the modules are asked.

Run it as root in a throwaway Debian 13 container with cron and at, once with Debian's programs and once with ours, and
compare the two transcripts. Each pass waits for the start of a minute.

    python3 pam_jobs.py CRON ATD AT [PASS ...]"""
import os, re, shutil, signal, socket, subprocess, sys, threading, time
from pathlib import Path

T = Path("/t")
SEEN, TABLES = T / "seen", Path("/var/spool/cron/crontabs")
USERS = ["plain", "table", "refused", "late", "old", "twice", "behind", "wrong", "root"]
OWN = f"""#!/bin/sh
echo "$PAM_USER: $PAM_TYPE gets PATH=$PATH LD_PRELOAD=$LD_PRELOAD MINE=$MINE AA=$AA" >> {SEEN}
"""
NOTE = f"""#!/bin/sh
echo "$PAM_USER: $PAM_TYPE tty=$PAM_TTY ruser=$PAM_RUSER rhost=$PAM_RHOST service=$PAM_SERVICE as $(id -ru):$(id -u) umask $(umask) nofile $(ulimit -n)" >> {SEEN}
"""
JOB = f"""#!/bin/sh
who=$(id -un)
say() {{ echo "$who: $1 $2" >> {SEEN}; }}
say "$1" "begins: $(id) umask $(umask) nofile $(ulimit -n) loginuid $(cat /proc/self/loginuid) in $PWD"
[ "$2" = env ] && env | grep -v -e ^_ -e ^PWD= -e ^SHLVL= -e ^OLDPWD= | sort | while read -r line; do say "$1" "  $line"; done
sleep 1
say "$1" ends
"""
TRACE = "".join(f"{kind} required pam_exec.so quiet {T}/note\n" for kind in ("auth", "account", "session"))
MAIN = TRACE + f"""auth required pam_unix.so
account [success=1 default=ignore] pam_succeed_if.so quiet user != refused
account required pam_deny.so
account required pam_unix.so
session required pam_unix.so
session required pam_loginuid.so
session required pam_limits.so
session required pam_umask.so umask=0027
session required pam_env.so
"""
PACKAGED = {name: Path(f"/etc/pam.d/{name}").read_text() for name in ("cron", "atd")}
RULES = {
    "main": MAIN,
    "credentials": "auth required pam_debug.so cred=cred_err\n" + MAIN,
    "groups": f"auth required pam_group.so\n" + MAIN,
    "own": f"auth required pam_env.so user_readenv=1\n{MAIN}session required pam_env.so user_readenv=1\nsession required pam_exec.so quiet {T}/own\n",
    "session": MAIN + "session required pam_debug.so open_session=session_err\n",
    "account": "account required pam_debug.so acct=new_authtok_reqd\n" + MAIN,
    "text": MAIN + "account optional pam_echo.so an account of %u\nsession optional pam_echo.so a session of %u\n",
    "damaged": "account required\n" + MAIN,
    "include": "@include not-there\n" + MAIN,
    "missing": None,
    "packaged": "",
    "without": "",
}


def put(path, text, mode=0o644, owner=0, group=0):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(mode)
    os.chown(path, owner, group)


def listen():
    """Stands in for syslogd. The end of cron or atd is not one of a job."""
    Path("/dev/log").unlink(missing_ok=True)
    log = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
    log.bind("/dev/log")
    os.chmod("/dev/log", 0o666)

    def read():
        while True:
            line = log.recv(65536).split(b">", 1)[-1][16:].rstrip(b"\n\0").decode(errors="replace")
            line = re.sub(r"\[\d+\]", "", line, count=1)
            who = next((user for user in USERS if re.search(rf"\b{user}\b", line)), "-")
            with open(SEEN, "a") as file:
                file.write(f"{who}: log: {line}\n")
    threading.Thread(target=read, daemon=True).start()


def prepare(name):
    today = int(time.time() / 86400)
    for number, user in enumerate(USERS[:-1], 1000):
        subprocess.run(["useradd", "-m", "-u", str(number), "-s", "/bin/sh", user], check=True)
    lines = []
    for line in open("/etc/shadow"):
        fields = line.rstrip("\n").split(":")
        if fields[0] == "late":
            fields[7] = "10"
        if fields[0] == "old":
            fields[2:5] = [str(today - 100), "0", "10"]
        if fields[0] in USERS:
            fields[1] = "*" if fields[0] != "old" else "$6$salt$x"
        lines.append(":".join(fields) + "\n")
    put("/etc/shadow", "".join(lines), 0o640)
    put(T / "note", NOTE, 0o755)
    put(T / "job", JOB, 0o755)
    put(T / "own", OWN, 0o755)
    if name == "own":
        put("/home/plain/.pam_environment", "LD_PRELOAD=/none/own.so\nPATH=/own:/usr/bin:/bin\nMINE=own\n")
    put(SEEN, "", 0o666)
    put("/etc/security/limits.conf", "* hard nofile 321\n* soft nofile 123\nroot hard nofile 555\nroot soft nofile 555\n")
    put("/etc/security/group.conf", "cron;*;plain;Al0000-2400;games\natd;*;plain;Al0000-2400;games\n")
    put("/etc/environment", "PATH=/of/pam:/usr/bin:/bin\nAA=pam\nBB=pam\nLANG=C.UTF-8\nHOME=/of/pam\nLOGNAME=pam\nSHELL=/bin/bash\nMAILTO=pam\nTZ=UTC\n")
    put("/etc/default/locale", "LC_TIME=C.UTF-8\nCC=locale\n")
    text = RULES[name]
    for service in PACKAGED:
        if text is None:
            Path(f"/etc/pam.d/{service}").unlink()
        elif text:
            put(f"/etc/pam.d/{service}", text)
    if name == "without":
        shutil.rmtree("/etc/pam.d")
    listen()


def show(title):
    """The lines of each user, in their order, without what differs by chance."""
    print(f"== {title}")
    found = {}
    for line in SEEN.read_text().splitlines():
        who, _, rest = line.partition(": ")
        found.setdefault(who, []).append(re.sub(r"\b[a-z]0\w{13}|[=ab]0[0-9a-f]{12}\b", "JOB", rest))
    for who in [*USERS, "-"]:
        print(f"-- {who}")
        for line in found.get(who, []):
            print("  ", line)
    SEEN.write_text("")


def end(daemon):
    daemon.terminate()
    try:
        daemon.wait(5)
    except subprocess.TimeoutExpired:
        daemon.kill()
        print("   it had to be killed")


def cron(program):
    for path in [*TABLES.iterdir(), *Path("/etc/cron.d").iterdir(), Path("/etc/crontab")]:
        path.unlink(missing_ok=True)
    group = subprocess.run(["getent", "group", "crontab"], capture_output=True, text=True).stdout.split(":")[2]
    tables = {
        "plain": f"* * * * * {T}/job one env\n",
        "table": f"PATH=/of/table:/usr/bin:/bin\nAA=table\nLANG=C\nHOME=/tmp\nMAILTO=\"\"\n* * * * * {T}/job one env\n",
        "twice": f"* * * * * {T}/job one\n* * * * * sleep 2; {T}/job two\n",
        "behind": f"* * * * * (sleep 2; {T}/job behind) >/dev/null 2>&1 & {T}/job first\n",
        "wrong": f"* * * * * {T}/job one; exit 3\n",
        "root": f"* * * * * {T}/job one env\n",
    }
    for number, user in enumerate(USERS[:-1], 1000):
        put(TABLES / user, tables.get(user, f"* * * * * {T}/job one\n"), 0o600, number, int(group))
    put(TABLES / "root", tables["root"], 0o600, 0, int(group))
    put("/etc/crontab", f"AA=system\n* * * * * plain sleep 6; {T}/job system env\n")
    # Not in the minute that is about to end, and not in two of them.
    time.sleep((63 - time.time() % 60) % 60 if time.time() % 60 > 50 else 0)
    daemon = subprocess.Popen([program, "-f"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(61 - time.time() % 60 + 10)
    show("cron")
    end(daemon)


def at(program, client):
    subprocess.run("rm -f /var/spool/cron/atjobs/[!.]* /etc/at.deny", shell=True)
    put("/etc/at.allow", "".join(user + "\n" for user in USERS))
    for user in USERS:
        text = f"{T}/job one env\n" if user in ("plain", "root") else f"{T}/job one; exit 3\n" if user == "wrong" else f"(sleep 2; {T}/job behind) & {T}/job first\n" if user == "behind" else f"{T}/job one\n"
        env = {"PATH": "/of/client:/usr/bin:/bin", "HOME": "/tmp", "AA": "client", "LOGNAME": user, "USER": user}
        number = USERS.index(user) + 1000 if user != "root" else 0
        for _ in range(2 if user == "twice" else 1):
            subprocess.run([client, "now"], input=text.encode(), env=env, cwd="/tmp", user=number, group=number, extra_groups=[number], capture_output=True, umask=0o002)
    daemon = subprocess.Popen([program, "-f"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(12)
    show("atd")
    end(daemon)
    left = sorted(re.sub(r"[=ab]0[0-9a-f]{12}", "JOB", path.name) for path in Path("/var/spool/cron/atjobs").iterdir() if not path.name.startswith("."))
    print("   left:", *left)
    # A job that runs while its daemon ends.
    if "main" in sys.argv[4:]:
        env = {"PATH": "/usr/bin:/bin", "HOME": "/tmp"}
        subprocess.run([client, "now"], input=f"sleep 3; {T}/job long\n".encode(), env=env, cwd="/tmp", user=1000, group=1000, extra_groups=[1000], capture_output=True)
        daemon = subprocess.Popen([program, "-f"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(1.5)
        end(daemon)
        time.sleep(4)
        show("a job outlives atd")


def main():
    if not Path("/.dockerenv").exists() or len(sys.argv) != 5:
        sys.exit(__doc__)
    sys.stdout.reconfigure(line_buffering=True)
    prepare(sys.argv[4])
    print(f"#### {sys.argv[4]}")
    at(sys.argv[2], sys.argv[3])
    cron(sys.argv[1])


if __name__ == "__main__":
    main()
