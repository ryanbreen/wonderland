"""crond's options that choose whose tables count and where the output of the jobs goes.

ways.py CROND. It replaces root's tables, so it runs only as root in a container.
"""
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import threading
import time

if not Path("/.dockerenv").exists():
    sys.exit("run this in a container: it replaces the tables of cron")
RAN, MAIL = Path("/tmp/cron-ways"), Path("/tmp/cron-mail")
DROP_IN, SPOOL = Path("/etc/cron.d"), Path("/var/spool/cron/crontabs")
MARK, NOTES = Path("/run/crond.reboot"), Path("/run/crond.starting")
MAILER = f"cat >> {MAIL}; echo args $# >> {MAIL}"

Path("/dev/log").unlink(missing_ok=True)
log = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
log.bind("/dev/log")
os.chmod("/dev/log", 0o666)
lines = []


def listen():
    while True:
        lines.append(log.recv(8192).decode())


threading.Thread(target=listen, daemon=True).start()


def put(path, text, mode):
    path.write_text(text)
    path.chmod(mode)


def run(*options, host=None):
    """The words that ran, the log, and the mail of a start with a table for each question."""
    for path in (RAN, MAIL, MARK, NOTES, *DROP_IN.iterdir(), *SPOOL.iterdir()):
        path.unlink(missing_ok=True)
    line = "@reboot {}echo {} >> " + str(RAN) + "\n"
    put(DROP_IN / "kept.d", "no entry\n" + line.format("root ", "drop") + "-@reboot root echo said; echo $PATH\n", 0o644)
    put(DROP_IN / "open", line.format("root ", "open"), 0o666)
    put(DROP_IN / "copy~", line.format("root ", "copy"), 0o644)
    put(SPOOL / "root", line.format("", "own"), 0o644)
    if host:
        put(SPOOL / ".cron.hostname", host + "\n", 0o644)
    lines.clear()
    environment = {**os.environ, "PATH": "/inherited:/usr/bin:/bin"}
    daemon = subprocess.Popen([sys.argv[1], "-n", *options], env=environment)
    time.sleep(2)
    # A hangup does not end it.
    daemon.send_signal(signal.SIGHUP)
    time.sleep(0.2)
    if daemon.poll() is not None:
        sys.exit(f"{options}: the daemon ended")
    daemon.kill()
    daemon.wait()
    time.sleep(0.2)
    words = sorted(RAN.read_text().split()) if RAN.exists() else []
    return words, "\n".join(lines), MAIL.read_text() if MAIL.exists() else ""


bad = 0


def check(what, good):
    global bad
    if not good:
        print("wrong:", what)
        bad += 1


words, told, mail = run("-s")
check("-s: the jobs", words == ["drop", "own"])
check("-s: the output", "CMDOUT (said)" in told and "CMDOUT (/usr/bin:/bin:/usr/sbin:/sbin)" in told)
check("-s: a line with a minus sign", "CMD (echo said" not in told and "CMD (echo own" in told)
check("-s: what is left out", "BAD FILE MODE (/etc/cron.d/open)" in told and "in line 1 (/etc/cron.d/kept.d)" in told)
words, told, mail = run("-m", MAILER)
check("-m: the mail", "To: root\nSubject: Cron <root@" in mail and "\n\nsaid\n" in mail and "args 0" in mail)
check("-m: the log", "CMDOUT" not in told)
words, told, mail = run("-m", "off")
check("-m off", words == ["drop", "own"] and not mail and "CMDOUT" not in told)
words, told, mail = run("-p", "-P", "-s")
check("-p", words == ["drop", "open", "own"])
check("-P", "CMDOUT (/inherited:/usr/bin:/bin)" in told)
check("-c without a host", run("-c", "-i")[0] == ["drop"])
check("-c with another host", run("-c", host="other.example.test")[0] == ["drop"])
check("-c with this host", run("-c", host=os.uname().nodename)[0] == ["drop", "own"])
words, told, mail = run("-x", "sch,test", "-s")
check("-x test", words == [] and "CMDOUT (not run, because of -x test: echo own" in told)
print("ways.py:", f"{bad} failed" if bad else "all passed")
sys.exit(bool(bad))
