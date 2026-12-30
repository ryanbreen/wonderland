"""cron, atd, anacron, and syslogd on a disk without room, and after a job of cron has made some.

full_disk.py DIR: DIR has cron, at, atd, anacron, and syslogd. It replaces the tables, the jobs, and
the logs, so it runs only as root in a container that may mount. /run, the spool, the logs, and the
temporary files are on one small disk, which is full of bytes the first time and of names the second.
At the end a second syslogd and a second anacron start beside those that began without room.
It takes about eight minutes.
"""
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import time

if not Path("/.dockerenv").exists():
    sys.exit("run this in a container: it replaces the tables of cron")
PROGRAMS = Path(sys.argv[1]).resolve()
HERE = Path("/tmp/full-disk")
RAN, SMALL = HERE / "ran", HERE / "small"
PLACES = {"run": "/run", "spool": "/var/spool/cron", "log": "/var/log"}
bad = 0


def check(what, found, expected=True):
    global bad
    good = found == expected
    bad += not good
    print("ok  " if good else "BAD ", what, "" if good else f": {found!r}, not {expected!r}", flush=True)


def call(name, *args, **more):
    return subprocess.run([PROGRAMS / name, *args], capture_output=True, text=True, timeout=30, **more)


def prepare():
    shutil.rmtree(HERE, ignore_errors=True)
    SMALL.mkdir(parents=True)
    subprocess.run(["mount", "-t", "tmpfs", "-o", "size=256k,nr_inodes=60", "tmpfs", SMALL], check=True)
    for name, path in PLACES.items():
        (SMALL / name).mkdir()
        Path(path).mkdir(parents=True, exist_ok=True)
        subprocess.run(["mount", "--bind", SMALL / name, path], check=True)
    for name in ("tmp", "ana", "spool/crontabs", "spool/atjobs"):
        (SMALL / name).mkdir()
    (SMALL / "spool/crontabs").chmod(0o1730)
    shutil.chown(SMALL / "spool/atjobs", "root", "daemon")
    (SMALL / "spool/atjobs").chmod(0o1770)
    for table in Path("/etc/cron.d").iterdir():
        table.unlink()
    Path("/etc/crontab").write_text(
        f"@reboot root echo reboot >> {RAN}\n"
        f"* * * * * root echo minute >> {RAN}; echo output\n"
        f"* * * * * root test ! -e {HERE}/clean || rm -f {SMALL}/filler*\n")
    (HERE / "rules").write_text("*.* /var/log/messages\n")
    (HERE / "anacrontab").write_text(f"1 0 job echo anacron >> {RAN}\n")
    Path("/dev/log").unlink(missing_ok=True)


def fill(kind):
    try:
        if kind == "bytes":
            with open(SMALL / "filler", "wb", buffering=0) as filler:
                while filler.write(b"x" * 4096):
                    pass
        for n in range(100):
            (SMALL / f"filler{n}").touch()
    except OSError as e:
        print(f"--- {kind}: {e}")


def times(word):
    return RAN.read_text().split().count(word) if RAN.exists() else 0


def next_minute():
    time.sleep(63 - time.time() % 60)


def start(name, *args):
    return subprocess.Popen([PROGRAMS / name, *args], env={**os.environ, "TMPDIR": str(SMALL / "tmp")})


def refused(name):
    """The words that keep a second daemon away. One that starts is ended."""
    try:
        done = subprocess.run([PROGRAMS / name, "-f"], capture_output=True, text=True, timeout=2)
    except subprocess.TimeoutExpired:
        return "it runs"
    return done.stderr if done.returncode == 1 else done.returncode


def main(kind):
    prepare()
    check("at takes a job", call("at", "now", input=f"echo at >> {RAN}\n").returncode, 0)
    fill(kind)
    daemons = {
        "syslogd": start("syslogd", "-n", "--no-klog", "-f", HERE / "rules", "-D", HERE / "none", "-P", "/run/syslog.pid"),
        "cron": start("cron", "-f"),
        "atd": start("atd", "-f"),
    }
    next_minute()
    for name, daemon in daemons.items():
        check(f"{name} goes on", daemon.poll(), None)
    for word in ("reboot", "minute", "at"):
        check(f"the job {word} ran once", times(word), 1)
    anacron = call("anacron", "-d", "-n", "-t", HERE / "anacrontab", "-S", SMALL / "ana",
                   env={**os.environ, "TMPDIR": str(SMALL / "tmp")})
    check("the job of anacron ran", times("anacron"), 1)
    check("  and it says what it could not write", "No space left on device" in anacron.stderr)
    check("no second cron", "can't lock" in str(refused("cron")))
    check("no second atd", "another one runs already" in str(refused("atd")))
    (HERE / "clean").touch()
    next_minute()
    check("a job made room", len(list(SMALL.glob("filler*"))), 0)
    check("at takes a job again", call("at", "now", input=f"echo later >> {RAN}\n").returncode, 0)
    next_minute()
    check("the jobs of each minute ran", times("minute"), 3)
    check("nothing else ran twice", (times("reboot"), times("at"), times("later")), (1, 1, 1))
    for name, path in (("cron", "crond.pid"), ("atd", "atd.pid"), ("syslogd", "syslog.pid")):
        file = Path("/run") / path
        check(f"{name}'s process ID", file.read_text().strip() if file.exists() else "", str(daemons[name].pid))
    log = Path("/var/log/messages").read_text()
    check("the log has whole lines", all(line.count("syslogd: ") + line.count("cron[") + line.count("CRON[")
                                         + line.count("atd[") + line.count("anacron[") <= 2
                                         for line in log.splitlines()) and log.endswith("\n"))
    check("  and says that some are missing", "messages are missing here" in log)
    check("  and has those of later", "crond.pid is written again" in log)
    check("no second cron", "can't lock" in str(refused("cron")))
    check("no second atd", "another one runs already" in str(refused("atd")))
    daemons["cron"].send_signal(signal.SIGKILL)
    daemons["cron"].wait()
    daemons["cron"] = start("cron", "-f")
    time.sleep(2)
    check("the next cron does not start @reboot jobs again", times("reboot"), 1)
    for daemon in daemons.values():
        daemon.kill()
        daemon.wait()


def second():
    """Two of each: the first began on a full disk, and the second when there was room again."""
    prepare()
    table = HERE / "waits"
    table.write_text(f"1 1 waits echo waited >> {RAN}\n")
    anacron = ("-d", "-t", table, "-S", SMALL / "ana")
    syslogd = ("-n", "--no-klog", "-f", HERE / "rules", "-D", HERE / "none", "-p", "/run/one", "-P", "/run/one.pid")
    name = Path("/run/one.pid")
    fill("names")
    waiting, first = start("anacron", *anacron), start("syslogd", *syslogd)
    time.sleep(2)
    check("syslogd goes on without its socket", (first.poll(), Path("/run/one").exists()), (None, False))
    for filler in SMALL.glob("filler*"):
        filler.unlink()
    other = start("syslogd", *syslogd)
    call("anacron", "-n", *anacron)
    check("a second anacron leaves the job to the first", times("waited"), 0)
    time.sleep(32)
    check("the process ID is that of the syslogd with the socket", name.read_text().strip(), str(other.pid))
    other.terminate()
    other.wait()
    time.sleep(32)
    check("  and the other's after its end", name.read_text().strip() if name.exists() else "", str(first.pid))
    waiting.wait(timeout=60)
    check("the job ran once", times("waited"), 1)
    check("  and has its date", (SMALL / "ana/waits").stat().st_size, 9)
    first.kill()
    first.wait()


for run in (lambda: main("bytes"), lambda: main("names"), second):
    try:
        run()
    finally:
        for path in (*PLACES.values(), SMALL):
            subprocess.run(["umount", path], check=False)
print("full_disk.py:", f"{bad} failed" if bad else "all passed")
sys.exit(bool(bad))
