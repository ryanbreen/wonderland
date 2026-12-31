"""Run Debian's commands and ours beside each other on a Debian that systemd runs.

    python3 beside.py PROGRAMS [LIST...]

PROGRAMS is a folder with our static Linux programs, and LIST one of LISTS
below, or all of them. It builds and starts one container, wonderland-systemd-lab, and
removes it at the end ($LAB is another name for both). Each line of a list runs with the original and then with ours, and what
differs is shown. Some differences mean nothing: the order in which the manager keeps units, and
what a slow or a fast run finds. A person has to look at them. The help, the notes that are longer
than a line, and a few others are in words of our own, and are left out here.
"""
import difflib
import os
from pathlib import Path
import re
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
NAME = os.environ.get("LAB", "wonderland-systemd-lab")
# The list, what prepares it, and the user that runs it.
LISTS = {
    "root": ("root.sh", "root"),
    "systemctl": ("units.sh", "root"),
    "jobs": ("units.sh", "root"),
    "user": ("units.sh", "lab"),
    "service": ("scripts.sh", "root"),
    "journalctl": ("journal.sh", "root"),
    "hostnamectl": ("settings.sh", "root"),
    "localectl": ("settings.sh", "root"),
    "timedatectl": ("settings.sh", "root"),
    "settings": ("settings.sh", "lab"),
}
PROGRAMS = ["systemctl", "service", "journalctl", "hostnamectl", "localectl", "timedatectl"]
# What each run has another value for.
CHANGING = [
    (r"\b[0-9a-f]{32}\b", "ID"),
    (r"(Main PID: |Process: |PID=|pid[= ]|job |Job: |└─|├─)[0-9]+", r"\1N"),
    (r"([A-Z][a-z]{2} )?\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)?", "TIME"),
    (r"(\d+(\.\d+)?(y|month|months|w|day|days|h|min|s|ms|us) ?)+(?= ago| left|\b)", "SPAN"),
    (r"(Memory|CPU|Mem peak|Tasks|IO|IP):.*", r"\1: N"),
    (r"(Monotonic|Current|Peak|NSec|Available|GroupId|USec)=.*", r"\1=N"),
    (r"^\s*\d+ (?=\S+ +(start|stop|restart))", "N "),
    (r"[A-Z][a-z]{2} \d\d \d\d:\d\d:\d\d (\S+ [^:\[]+)(\[\d+\])?", r"TIME \1"),
    (r"  +", "  "),
]
# Texts of ours that say the same in other words.
OWN = [
    r"(?s)E\| The unit files have no installation config.*?instance name specified\.",
    r"(?s)E\| None of these units has a line.*?name of an instance",
    r"(?s)E\| Hint: unit globs expand.*?for more details\.",
    r"(?s)E\| Hint: a pattern finds only.*?refer to\.",
    r"(?s)E\| The following unit files have been enabled in global.*?scope:\nE\| [^\n]*",
    r"E\| Still enabled for all users[^\n]*",
    r"(?s)E\| Hint: the service must declare.*?for details\.",
    r"(?s)E\| Hint: only a service that names.*?can be asked\.",
    r"E\| Hint: (a static|static) hostname is [^\n]*",
]


def docker(*args, **more):
    return subprocess.run(["docker", *args], text=True, errors="replace", **more)


def run(name, own):
    prepare, user = LISTS[name]
    docker("exec", NAME, "sh", f"/lab/{prepare}", capture_output=True)
    path = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    words = ["exec", "-u", user, "-e", "PATH=" + ("/opt/bin:" if own else "") + path]
    if user != "root":
        words += ["-w", f"/home/{user}", "-e", "XDG_RUNTIME_DIR=/run/user/1000"]
    text = docker(*words, NAME, "sh", "/lab/run.sh", f"/lab/{name}.txt",
                  capture_output=True, timeout=900).stdout
    for pattern in OWN:
        text = re.sub(pattern, "E| OWN WORDS", text)
    for pattern, short in CHANGING:
        text = re.sub(pattern, short, text, flags=re.M)
    return re.split(r"^(?=\$ )", text, flags=re.M)[1:]


def compare(name):
    theirs, ours = run(name, False), run(name, True)
    if len(theirs) != len(ours):
        sys.exit(f"{name}: the lists have different lengths")
    different = 0
    for one, other in zip(theirs, ours):
        if one == other:
            continue
        # Units come in the manager's own order, which is another after each change.
        same = sorted(one.split()) == sorted(other.split())
        different += not same
        print(one.split("\n")[0] + ("   (another order)" if same else ""))
        if not same:
            lines = difflib.unified_diff(one.split("\n"), other.split("\n"), lineterm="", n=0)
            print("\n".join("    " + line for line in list(lines)[2:42]))
    print(f"{name}: {len(theirs)} lines, {different} differ")
    return different


def main():
    if len(sys.argv) < 2 or sys.argv[1].startswith("-"):
        sys.exit(__doc__)
    programs = Path(sys.argv[1])
    lists = sys.argv[2:] or list(LISTS)
    docker("build", "-q", "-t", NAME, HERE, check=True, stdout=subprocess.DEVNULL)
    docker("run", "-d", "--name", NAME, "--hostname", "lab", "--memory", "1500m",
           "--cgroupns=private", "--tmpfs", "/run", "--tmpfs", "/run/lock", "--tmpfs", "/tmp",
           "--network", "none", "--cap-add", "SYS_ADMIN", "--cap-add", "NET_ADMIN", "--cap-add",
           "SYS_PTRACE", "-e", "container=docker", NAME, "sh", "-c",
           "mount -o remount,rw /sys/fs/cgroup; exec /sbin/init",
           check=True, stdout=subprocess.DEVNULL)
    try:
        docker("exec", NAME, "mkdir", "-p", "/opt/bin", check=True)
        docker("cp", "-q", f"{HERE}/.", f"{NAME}:/lab", check=True)
        for name in PROGRAMS:
            docker("cp", "-q", programs / name, f"{NAME}:/opt/bin/{name}", check=True)
        for _ in range(60):
            state = docker("exec", NAME, "systemctl", "is-system-running", capture_output=True)
            if state.stdout.strip() in ("running", "degraded"):
                break
            time.sleep(1)
        different = sum(compare(name) for name in lists)
    finally:
        docker("rm", "-f", NAME, stdout=subprocess.DEVNULL)
    sys.exit(1 if different else 0)


main()
