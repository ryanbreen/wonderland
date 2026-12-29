"""@reboot jobs where a folder or a table cannot be read, and where cron ends in between.

startup.py CRON. It replaces root's tables, so it runs only as root in a container. It waits
for the start of one minute.
"""
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import time

if not Path("/.dockerenv").exists():
    sys.exit("run this in a container: it replaces the tables of cron")
RAN = Path("/tmp/cron-startup")
DROP_IN, SPOOL = Path("/etc/cron.d"), Path("/var/spool/cron/crontabs")
MARK, NOTES = Path("/run/crond.reboot"), Path("/run/crond.starting")
# Without them the daemon cannot pass over the modes of files.
RIGHTS = ["setpriv", "--bounding-set=-dac_override,-dac_read_search", "--inh-caps=-all"]


def put(path, text, mode):
    path.write_text(text)
    path.chmod(mode)


def tables():
    """One system table, one in the folder, and a personal one, and nothing has run yet."""
    for path in (RAN, MARK, NOTES, *DROP_IN.iterdir(), *SPOOL.iterdir()):
        path.unlink(missing_ok=True)
    line = "@reboot {}echo {} >> " + str(RAN) + "\n"
    put(Path("/etc/crontab"), line.format("root ", "etc") + f"* * * * * root echo minute >> {RAN}\n", 0o644)
    put(DROP_IN / "drop", line.format("root ", "drop"), 0o644)
    put(SPOOL / "root", line.format("", "own"), 0o600)


def ran():
    """What ran once a start of the system. Those of the minutes are not looked at."""
    time.sleep(2)
    words = RAN.read_text().split() if RAN.exists() else []
    return sorted(word for word in words if word != "minute")


def start():
    return subprocess.Popen([*RIGHTS, sys.argv[1], "-f"])


def end(daemon):
    daemon.send_signal(signal.SIGKILL)
    daemon.wait()


def same(what, found, expected):
    if found != expected:
        sys.exit(f"{what}: {found}, not {expected}")


Path("/dev/log").unlink(missing_ok=True)
log = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
log.bind("/dev/log")
os.chmod("/dev/log", 0o666)

closed = {
    "folder": (DROP_IN, ["etc", "own"], "OPENDIR FAILED (/etc/cron.d)"),
    "table": (DROP_IN / "drop", ["etc", "own"], "/etc/cron.d/drop"),
    "personal table": (SPOOL / "root", ["drop", "etc"], "(root)"),
    "spool": (SPOOL, ["drop", "etc"], str(SPOOL)),
}
for what, (path, others, told) in closed.items():
    tables()
    mode = path.stat().st_mode & 0o7777
    path.chmod(0)
    daemon = start()
    same(f"{what}: the other tables' jobs", ran(), others)
    same(f"{what}: the mark is not there yet", MARK.exists(), False)
    log.setblocking(False)
    lines = []
    while True:
        try:
            lines.append(log.recv(4096).decode())
        except BlockingIOError:
            break
    same(f"{what}: the log tells of it", any(told in line for line in lines), True)
    if what == "folder":
        # The same daemon tries again at the next minute, and the minute's jobs run.
        path.chmod(mode)
        time.sleep(61 - time.time() % 60)
        same("folder: the same daemon tries again", ran(), ["drop", "etc", "own"])
        same("folder: the jobs of the minute", "minute" in RAN.read_text(), True)
    end(daemon)
    path.chmod(mode)
    # The next daemon of the same start of the system does what is left, and nothing twice.
    daemon = start()
    same(f"{what}: the next daemon does what is left", ran(), ["drop", "etc", "own"])
    end(daemon)
    daemon = start()
    same(f"{what}: a third daemon", ran(), ["drop", "etc", "own"])
    same(f"{what}: the mark", (MARK.exists(), NOTES.exists()), (True, False))
    end(daemon)

# A daemon that ends between two jobs of one table: what is noted does not start again.
tables()
put(SPOOL / "root", "".join(f"@reboot echo {n} >> {RAN}\n" for n in "abb"), 0o600)
start_of_system = "wait\0/var/spool/cron/crontabs/root\0root\n"
put(NOTES, start_of_system + f"job\0/var/spool/cron/crontabs/root\0root\0000\0echo a >> {RAN}\n", 0o600)
daemon = start()
same("a noted job", ran(), ["b", "b"])
end(daemon)
tables()
print("startup.py: all passed")
