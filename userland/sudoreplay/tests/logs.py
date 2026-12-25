"""Log sessions with sudo and play them with sudoreplay, as root, in a container.

The first argument is a directory of Linux builds: sudo, sudoedit, sudoreplay,
and chpasswd. The second is one with the sudo and the sudoreplay of Debian, and
each program of the two reads the logs of the other.
The test replaces the account files, /etc/sudoers, and /var/log/sudo-io, so it
runs only where /.dockerenv exists. The container needs a tmpfs of 128 KiB at
/small (docker run --tmpfs /small:size=128k,mode=755).
"""
import fcntl
import gzip
import os
from pathlib import Path
import shutil
import signal
import struct
import subprocess
import sys
import termios
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "crates/bu-login/tests"))
from sessions import BINS, Terminal, log, put, run_all

DEBIAN = Path(sys.argv.pop(2)).resolve()
PROGRAMS = Path("/opt/logs")
LOGS = Path("/var/log/sudo-io")
SUDO, REPLAY = str(PROGRAMS / "ours/sudo"), str(PROGRAMS / "ours/sudoreplay")
WRITERS = [SUDO, str(PROGRAMS / "debian/sudo")]
READERS = [REPLAY, str(PROGRAMS / "debian/sudoreplay")]
RULES = "root ALL=(ALL:ALL) ALL\nua ALL=(ALL:ALL) NOPASSWD: ALL\n"


def install():
    for source, name, programs in ((BINS, "ours", ("sudo", "sudoedit", "sudoreplay")),
                                   (DEBIAN, "debian", ("sudo", "sudoreplay"))):
        home = PROGRAMS / name
        shutil.rmtree(home, ignore_errors=True)
        home.mkdir(parents=True)
        for program in programs:
            shutil.copy(source / program, home / program)
            os.chown(home / program, 0, 0)
            os.chmod(home / program, 0o4755 if program != "sudoreplay" else 0o755)


def policy(settings, rules=RULES):
    Path("/etc/sudoers").unlink(missing_ok=True)
    shutil.rmtree("/etc/sudoers.d", ignore_errors=True)
    put("/etc/sudoers", f"Defaults !syslog\nDefaults {settings}\n{rules}", 0o440)
    for place in (LOGS, Path("/small/io"), Path("/srv/io")):
        shutil.rmtree(place, ignore_errors=True)


def run(*argv, uid=0, **kw):
    kw = kw if "input" in kw or "stdin" in kw else {"stdin": subprocess.DEVNULL, **kw}
    done = subprocess.run(argv, user=uid, group=uid, extra_groups=(), cwd="/", capture_output=True, timeout=20,
                          env={"PATH": "/usr/bin:/bin", "TZ": "UTC", **kw.pop("env", {})}, **kw)
    return done.returncode, done.stdout, done.stderr


def size(terminal, lines, columns):
    fcntl.ioctl(terminal.master, termios.TIOCSWINSZ, struct.pack("HHHH", lines, columns, 0, 0))


def text(path):
    data = Path(path).read_bytes()
    return gzip.decompress(data) if data[:2] == b"\x1f\x8b" else data


def log_of(name="00/00/01"):
    home = LOGS / name
    return {file.name: text(file) for file in home.iterdir()}


def test_each_program_reads_the_logs_of_the_other():
    odd = ["printf", "%s", "a b", "c'd", "e\\f", "g\nh", "é", "", "#", '"q"', "i\x1bj"]
    for settings in ("", ", !compress_io", ", iolog_flush"):
        for sudo in WRITERS:
            policy("log_input, log_output" + settings)
            script = "read a; stty size; read a; stty size; echo got $a; exit 3"
            t = Terminal("/bin/sh", "-c", f'stty rows 24 cols 80; exec {sudo} sh -c "$0"', script, uid=2001,
                         env={"PATH": "/usr/bin:/bin"})
            t.send(b"go\n").expect(b"24 80\r\n")
            size(t, 30, 100)
            t.send(b"word\n").expect(b"30 100\r\ngot word\r\n").end(3)
            assert run(sudo, *odd)[:2] == (0, "".join(odd[2:]).encode())
            script = "cat; echo err >&2; head -c 300000 /dev/zero | tr '\\0' x"
            status, out, err = run(sudo, "-u", "ub", "-g", "extra", "sh", "-c", script, input=b"one\ntwo\n")
            assert (status, out, err) == (0, b"one\ntwo\n" + b"x" * 300000, b"err\n"), (sudo, status, len(out), out[:20], err)

            lists = [run(reader, "-l") for reader in READERS]
            assert lists[0] == lists[1] and lists[0][1].count(b"\n") == 3, (sudo, lists)
            lines = lists[0][1].decode().splitlines()
            assert " : ua : HOST=" in lines[0] and " ; TTY=pts/" in lines[0], lines
            assert lines[0].endswith(" ; CWD=/ ; USER=root ; TSID=000001 ; COMMAND=/usr/bin/sh -c "
                                     "'read a; stty size; read a; stty size; echo got $a; exit 3'"), lines
            assert " : root : HOST=" in lines[1] and "TTY=" not in lines[1], lines
            assert lines[1].endswith(" %s 'a b' c\\'d e\\\\f g#012h é  # \"q\" i#033j"), lines
            assert " ; USER=ub ; GROUP=extra ; TSID=000003 ; " in lines[2], lines
            for name in ("000001", "000002", "000003"):
                for streams in ("stdin", "stdout", "stderr", "ttyin", "ttyout", "stdin,ttyin,stdout,stderr,ttyout"):
                    asked = ("-n", "-m", "0", "-f", streams, name)
                    played = [run(reader, *asked) for reader in READERS]
                    assert played[0] == played[1] and played[0][0] == 0, (sudo, asked, played)
            assert log_of()["ttyin"] == b"go\nword\n" and b" 30 100\n" in log_of()["timing"], log_of()
            assert log_of()["ttyout"].endswith(b"24 80\r\nword\r\n30 100\r\ngot word\r\n"), log_of()
            assert run(REPLAY, "-n", "-m", "0", "-f", "stdout", "000003")[1].endswith(b"cat; echo err >&2; "
                       b"head -c 300000 /dev/zero | tr '\\0' xone\ntwo\n" + b"x" * 300000 + b"\r\n")
            assert run(REPLAY, "-n", "-m", "0", "-f", "stdin", "000003")[1].endswith(b"' xone\ntwo\n\r\n")


def test_which_streams_are_logged():
    policy("log_ttyout, iolog_mode=0640, iolog_user=ua, iolog_file=%{user}/x%%%{runas_user}-%{command}-%{seq}",
           "root ALL=(ALL:ALL) NOLOG_OUTPUT: /usr/bin/id\nroot ALL=(ALL:ALL) LOG_INPUT: /usr/bin/cat\n")
    assert run(SUDO, "cat", input=b"in\n")[1] == b"in\n" and run(SUDO, "id", "-u")[1] == b"0\n"
    home = LOGS / "root/x%root-cat-00/00/01"
    names = {"log", "log.json", "timing", "stdin", "ttyin", "ttyout"}
    assert {file.name for file in home.iterdir()} == names and text(home / "stdin") == b"in\n"
    assert not (LOGS / "root/x%root-id-00").exists()
    for file in home.iterdir():
        found = os.stat(file)
        assert (found.st_uid, found.st_gid) == (2001, 2001), file
        assert found.st_mode & 0o777 == (0o440 if file.name == "timing" else 0o640), file
    for place in (LOGS, home.parent, home):
        assert os.stat(place).st_mode & 0o777 == 0o750, place
    # sudo -l and a command that is not there have no session.
    policy("log_output")
    assert run(SUDO, "-l")[0] == 0 and run(SUDO, "/nowhere/x")[0] == 1 and not LOGS.exists()
    # The number starts again after the last one, and another log is not lost
    # when the number is.
    policy("log_output, maxseq=2")
    for word in ("a", "b", "c"):
        run(SUDO, "echo", word)
    assert (log_of("00/00/01")["stdout"], log_of("00/00/02")["stdout"]) == (b"c\n", b"b\n")
    policy("log_output")
    run(SUDO, "echo", "a")
    (LOGS / "seq").write_text("-\n")
    run(SUDO, "echo", "b")
    assert (log_of("00/00/01")["stdout"], log_of("00/00/02")["stdout"]) == (b"a\n", b"b\n")
    policy("log_output, iolog_file=%{user}/%{seq}")
    run(SUDO, "echo", "a")
    run(SUDO, "echo", "b", uid=2001)
    for word in ("c", "d"):
        (LOGS / "seq").unlink(missing_ok=True)
        run(SUDO, "echo", word)
    def logs():
        return {str(file.parent.relative_to(LOGS)): text(file) for file in LOGS.rglob("stdout")}

    assert logs() == {"root/00/00/01": b"a\n", "ua/00/00/02": b"b\n", "root/00/00/02": b"c\n", "root/00/00/03": b"d\n"}, logs()
    # Also with a date behind the number, and with a user whose logs are elsewhere.
    policy("log_output, maxseq=1000, iolog_file=%{seq}/%Y/%m")
    for word in ("a", "b"):
        run(SUDO, "echo", word)
        (LOGS / "seq").unlink()
    assert sorted((name[:8], data) for name, data in logs().items()) == [("00/00/01", b"a\n"), ("00/00/02", b"b\n")], logs()
    policy("log_output, iolog_file=%{user}/%{seq}")
    os.makedirs("/srv/io/far")
    LOGS.mkdir()
    os.symlink("/srv/io/far", LOGS / "root")
    for word in ("a", "b"):
        run(SUDO, "echo", word)
        (LOGS / "seq").unlink()
    assert [text(f"/srv/io/far/00/00/0{number}/stdout") for number in (1, 2)] == [b"a\n", b"b\n"]
    # A free number comes first after that, though the last one has a log.
    policy("log_output, maxseq=5")
    for word in ("a", "b", "c", "d", "e"):
        run(SUDO, "echo", word)
    shutil.rmtree(LOGS / "00/00/04")
    (LOGS / "seq").write_text("+000001")
    run(SUDO, "echo", "f")
    assert [log_of(f"00/00/0{number}")["stdout"] for number in range(1, 6)] == [b"a\n", b"b\n", b"c\n", b"f\n", b"e\n"]
    # Debian's goes on from a number of ours that has been around.
    policy("log_output, maxseq=2")
    for word in ("a", "b", "c", "d", "e"):
        run(SUDO, "echo", word)
    assert (LOGS / "seq").read_bytes() == b"+000001" and log_of("00/00/01")["stdout"] == b"e\n"
    run(WRITERS[1], "echo", "f")
    assert (LOGS / "seq").read_bytes() == b"000002\n" and log_of("00/00/02")["stdout"] == b"f\n"


def test_the_streams_of_the_caller():
    policy("log_input, log_output")
    # A shell reads its next line where the command stopped.
    put("/srv/lines", "".join(f"{number}\n" for number in range(30000)))
    script = f"for x in 1 2 3; do read a; echo $a; {SUDO} true; {SUDO} head -c 2 -; done; {SUDO} wc -l; cat"
    with open("/srv/lines") as lines:
        # head(1) reads 2 bytes here, and nothing ahead of them.
        found = run("sh", "-c", script, stdin=lines)
    assert found == (0, b"0\n1\n2\n3\n4\n5\n29994\n", b""), found
    # Neither a file that cannot take the output nor one without input is lost.
    with open("/dev/full", "wb") as full:
        for name, more in (("output", ""), ("error", ">&2")):
            pipes = {"stdout": full if name == "output" else subprocess.PIPE,
                     "stderr": full if name == "error" else subprocess.PIPE}
            done = subprocess.run([SUDO, "sh", "-c", f"echo example {more}"], stdin=subprocess.DEVNULL, **pipes)
            assert done.returncode == 1, name
            if name == "output":
                assert done.stderr == b"sudo: unable to write to standard output: No space left on device\n", done
            t = Terminal("/bin/sh", "-c", f"exec {SUDO} sh -c 'echo example {more}' {1 + (name == 'error')}>/dev/full")
            assert (b"unable to write to standard output: No space" in t.end(1)) == (name == "output"), name
    # Nobody reads the output any more. The command finds out at its next write, or
    # at once in a script without a terminal.
    for settings in ("", ", !use_pty"):
        for sudo in WRITERS:
            for script, status, after, leads in (("/bin/echo a; sleep 0.3; exit 7", 7, "", True),
                                                 ("/bin/echo a; sleep 0.3; /bin/echo b; echo $? > /srv/after", 0, "141\n", True),
                                                 ("/bin/echo a; sleep 0.3; echo > /srv/after", -signal.SIGPIPE, "", False),
                                                 ("trap '' PIPE; /bin/echo a; sleep 0.3; exit 7", 7, "", False)):
                policy("log_output" + settings)
                put("/srv/after", "")
                reader, writer = os.pipe()
                os.close(reader)
                done = subprocess.run([sudo, "sh", "-c", script], stdin=subprocess.DEVNULL, stdout=writer, stderr=subprocess.PIPE,
                                      start_new_session=leads)
                os.close(writer)
                found = done.returncode, Path("/srv/after").read_text(), log_of()["stdout"]
                assert found == (status, after, b"a\n") and b"write" not in done.stderr, (sudo, script, found, done.stderr)
    policy("log_input, log_output")
    directory = os.open("/", os.O_RDONLY)
    status, out, err = run(SUDO, "cat", stdin=directory)
    assert status == 1 and b"Is a directory" in err, (status, out, err)
    assert run(SUDO, "true", stdin=directory)[0] == 0
    os.close(directory)


def test_a_command_never_runs_without_its_log():
    policy("log_input, log_output, command_timeout=1m")
    after = Path("/srv/after")
    outcomes = set()
    for terminal in (False, True):
        for room in range(1, 9):
            after.unlink(missing_ok=True)
            crowd = []
            try:
                # The container has a limit, and nothing new starts at it.
                while True:
                    done = threading.Event()
                    thread = threading.Thread(target=done.wait)
                    crowd.append((done, thread))
                    thread.start()
            except RuntimeError:
                crowd.pop()

            def leave(some):
                for done, thread in some:
                    done.set()
                    thread.join()

            leave(crowd[:room])
            try:
                if terminal:
                    t = Terminal("/bin/sh", "-c", f"exec {SUDO} sh -c 'echo > /srv/after' < /dev/null")
                    t.end()
                    status = t.child.returncode
                else:
                    status = run(SUDO, "sh", "-c", "echo > /srv/after")[0]
            finally:
                leave(crowd[room:])
            assert after.exists() == (status == 0), (terminal, room, status)
            outcomes.add((terminal, status))
    assert outcomes == {(False, 0), (False, 1), (True, 0), (True, 1)}, outcomes
    # Each log says that nothing follows.
    assert all(os.stat(file).st_mode & 0o222 == 0 for file in LOGS.rglob("timing"))


def test_passwords():
    script = "stty -echo; printf 'Password: '; read x; stty echo; echo; printf 'name: '; read y; echo $y"
    for settings, typed in (("log_input", b"secret\rplain\r"), ("log_input, !log_passwords", b"******\rplain\r"),
                            ("log_input, log_output, !log_passwords, passprompt_regex+=(?i)NAME:", b"******\r*****\r")):
        policy(settings)
        t = Terminal(SUDO, "sh", "-c", script, uid=2001)
        t.expect(b"Password: ").send(b"secret\r").expect(b"name: ").send(b"plain\r").end(0)
        assert log_of()["ttyin"] == typed, (settings, log_of())
    # The question can be a line of its own.
    policy("log_input, !log_passwords")
    t = Terminal(SUDO, "sh", "-c", "stty -echo; echo 'Enter password:'; read x; stty echo; echo name:; read y", uid=2001)
    t.expect(b"password:\r\n").send(b"secret\r").expect(b"name:\r\n").send(b"plain\r").end(0)
    assert log_of()["ttyin"] == b"******\rplain\r", log_of()
    # It can come in pieces, with or without its line break.
    for pieces in (("Pass", "word: "), ("Pass", "word:\\n"), ("Pa", "ss", "wo", "rd:", "\\n"), ("Password:\\n", "> ")):
        policy("log_input, !log_passwords")
        script = "stty -echo; " + "".join(f"printf '{piece}'; sleep 0.1; " for piece in pieces) + "echo > /srv/ready; read x; echo name:; read y"
        Path("/srv/ready").unlink(missing_ok=True)
        t = Terminal(SUDO, "sh", "-c", script, uid=2001)
        while not Path("/srv/ready").exists():
            t.pump(0.05)
        t.send(b"secret\r").expect(b"name:\r\n").send(b"plain\r").end(0)
        assert log_of()["ttyin"] == b"******\rplain\r", (pieces, log_of())


def test_a_log_that_cannot_be_written():
    # Nobody else may be able to lead root to another file.
    os.makedirs("/srv/open", exist_ok=True)
    os.chmod("/srv/open", 0o777)
    os.makedirs("/srv/theirs", exist_ok=True)
    os.chown("/srv/theirs", 2002, 2002)
    for place in ("/srv/open/io", "/srv/theirs/io", "/dev/null/io"):
        for setting, status, out in (("", 1, b""), (", ignore_iolog_errors", 0, b"ran\n")):
            policy(f"log_output, iolog_dir={place}{setting}")
            found = run(SUDO, "echo", "ran", uid=2001)
            assert found[:2] == (status, out) and found[2].startswith(b"sudo: ") and place.rsplit("/", 1)[0].encode() in found[2], (place, found)
            assert not Path(place).exists()
    policy("log_output, iolog_dir=/srv/io, iolog_file=one")
    os.makedirs("/srv/io/one")
    put("/srv/victim", "mine")
    os.symlink("/srv/victim", "/srv/io/one/ttyout")
    status, out, err = run(SUDO, "echo", "ran")
    assert Path("/srv/victim").read_text() == "mine" and (status, out, err) == (0, b"ran\n", b""), (status, out, err)
    # A full disk ends the command, on a terminal and without one.
    script = "head -c 300000 /dev/zero | tr '\\0' x; sleep 20; echo > /srv/after"
    Path("/srv/after").unlink(missing_ok=True)
    policy("log_output, !compress_io, iolog_dir=/small/io, logfile=/var/log/sudo.log")
    Path("/var/log/sudo.log").unlink(missing_ok=True)
    start = time.monotonic()
    err = run(SUDO, "sh", "-c", script)[2]
    assert err == b"sudo: unable to write to I/O log file: No space left on device\n", err
    # Nothing follows in that log.
    assert os.stat("/small/io/00/00/01/timing").st_mode & 0o222 == 0
    shutil.rmtree("/small/io")
    seen = Terminal(SUDO, "sh", "-c", script, uid=2001).end()
    assert b"sudo: unable to write to I/O log file: No space left on device" in seen, seen[-200:]
    assert time.monotonic() - start < 15 and not Path("/srv/after").exists()
    record = " ".join(Path("/var/log/sudo.log").read_text().split())
    assert "ua : unable to write to I/O log file: No space left on device ; TTY=" in record, record
    policy("log_output, !compress_io, iolog_dir=/small/io, ignore_iolog_errors")
    status, out, err = run(SUDO, "sh", "-c", "head -c 300000 /dev/zero; echo over")
    assert (status, len(out)) == (0, 300005) and err.count(b"unable to write") == 1, (status, len(out), err)


def test_stops_and_programs_left_behind():
    policy("log_output, log_input, iolog_flush")
    t = Terminal("/bin/bash", "--norc", "-i", uid=2001, env={"PS1": "> ", "TERM": "dumb"})
    t.send(f"{SUDO} sh -c 'echo ready; sleep 1; echo more'\n".encode()).expect(b"\r\nready\r\n").send(b"\x1a")
    t.expect(b"Stopped").send(b"sleep 0.5; fg\n").expect(b"\r\nmore\r\n").send(b"exit\n").end(0)
    timing = log_of()["timing"].decode().splitlines()
    signals = [line.split() for line in timing if line.startswith("7 ")]
    assert [signal[2] for signal in signals] == ["TSTP", "CONT"] and float(signals[1][1]) >= 0.4, timing
    for reader in READERS:
        waits = []
        for option in ("-n", "-nS"):
            start = time.monotonic()
            assert b"ready\r\n^Zmore\r\n" in run(reader, option, "000001")[1]
            waits.append(time.monotonic() - start)
        assert waits[1] - waits[0] > 0.3, (reader, waits)
    # sudo does not wait for a program that keeps the pipe.
    start = time.monotonic()
    done = subprocess.Popen([SUDO, "sh", "-c", "(sleep 5; echo late) & echo now"], stdin=subprocess.DEVNULL,
                            stdout=subprocess.PIPE)
    assert done.wait(10) == 0 and time.monotonic() - start < 4
    done.stdout.close()


def test_sudoedit():
    policy("log_output, log_input")
    put("/srv/file", "one\n")
    put("/srv/editor", "#!/bin/sh\nread word\necho $word >> \"$1\"\necho saved\n", 0o755)
    t = Terminal(SUDO, "-e", "/srv/file", uid=2001, env={"SUDO_EDITOR": "/srv/editor"})
    t.send(b"two\n").expect(b"saved").end(0)
    assert Path("/srv/file").read_text() == "one\ntwo\n"
    lists = [run(reader, "-l")[1] for reader in READERS]
    assert lists[0] == lists[1] and lists[0].endswith(b" ; COMMAND=/srv/editor -- /srv/file\n"), lists
    assert b"saved\r\n" in log_of()["ttyout"]
    # No editor starts here, and the log says so.
    status, _, err = run(SUDO, "-e", "/dev/null", uid=2001, env={"SUDO_EDITOR": "/srv/editor"})
    assert status == 1 and b"/dev/null: " in err, (status, err)
    assert os.stat(LOGS / "00/00/02/timing").st_mode & 0o222 == 0
    assert run(REPLAY, "-F", "-n", "000002") == (1, b"Replaying sudo session: /srv/editor -- /dev/null\r\n", b"")


def hand(name, timing, head="1000000000:al:bo::/dev/tty1:24:80", **streams):
    home = LOGS / name
    shutil.rmtree(home, ignore_errors=True)
    put(home / "log", f"{head}\n/x\n/bin/a\n")
    put(home / "timing", timing)
    for stream, data in streams.items():
        put(home / stream, data)


def test_playing_on_a_terminal():
    policy("log_output")
    hand("t", "4 0.5 1\n4 9 1\n4 9 1\n4 0.5 1\n", ttyout="1234")
    # A space holds it, and another key goes on. Enter ends a wait.
    t = Terminal(REPLAY, "t").expect(b"Replaying sudo session: /bin/a\r\n").send(b" ")
    t.pump(1)
    assert t.seen.endswith(b"/bin/a\r\n") and not t.echo()
    t.send(b"x").expect(b"1").send(b"\n").expect(b"2").send(b"\n").expect(b"34").end(0)
    # Four times as fast, and then an eighth of that.
    start = time.monotonic()
    t = Terminal(REPLAY, "t").send(b">>").expect(b"1").expect(b"2", 4)
    assert 1.5 < time.monotonic() - start < 4, t.seen
    t.send(b"\x03").end(-signal.SIGINT)
    t = Terminal(REPLAY, "t").expect(b"1")
    assert not t.echo()
    t.child.send_signal(signal.SIGTERM)
    while t.child.poll() is None:
        t.pump(0.05)
    assert t.echo()
    # The size goes back at the end, and at a signal.
    hand("t", "4 0.1 3\n5 0.1 30 90\n4 0.1 4\n", "1000000000:al:bo::/dev/tty1:50:100", ttyout="a\r\nbcd\n", stdout="")
    # It has its size before the program looks at it.
    t = Terminal("/bin/sh", "-c", f"stty rows 24 cols 80; exec {REPLAY} t", env={"PATH": "/usr/bin:/bin"})
    t.expect(b"\x1b[8;50;100t")
    size(t, 50, 100)
    t.expect(b"\r\na\r\n").expect(b"\x1b[8;30;90t").expect(b"bcd\n")
    size(t, 30, 90)
    seen = t.end(0)
    assert b"too small" not in seen and seen.endswith(b"\x1b[8;24;80t"), seen
    small = (b"Warning: your terminal is too small to properly replay the log.\nLog geometry is 50 x 100, "
             b"your terminal's geometry is 24 x 80.\r\n")
    for options, env in ((["-R"], {}), ([], {"TERM": "vt100"})):
        t = Terminal(REPLAY, *options, "t", env=env)
        size(t, 24, 80)
        seen = t.end(0)
        assert small in seen and b"\x1b[" not in seen, seen


def test_playing_what_is_still_written():
    policy("log_output, iolog_flush")
    pipe = os.pipe()
    child = subprocess.Popen([SUDO, "sh", "-c", "echo a; read x; echo b"], stdin=pipe[0], stdout=subprocess.PIPE)
    assert child.stdout.readline() == b"a\n"
    player = subprocess.Popen([REPLAY, "-F", "-n", "000001"], stdout=subprocess.PIPE)
    time.sleep(0.5)
    assert player.poll() is None
    os.write(pipe[1], b"\n")
    assert child.wait(10) == 0
    out = player.communicate(timeout=10)[0]
    assert player.returncode == 0 and out.endswith(b"echo ba\nb\n\r\n"), out


def test_a_new_log_in_the_place_of_the_one_that_plays():
    policy("log_output")
    for options in ((), ("-F",)):
        hand("t", "4 0 3\n1 1.5 4\n4 0 3\n", ttyout="oneend", stdout="two\n")
        os.chmod(LOGS / "t/timing", 0o400)
        player = subprocess.Popen([REPLAY, *options, "-n", "-s", "1", "t"], stdout=subprocess.PIPE)
        time.sleep(0.5)
        hand("t", "4 0 6\n1 0 6\n", "1000000001:al:bo::/dev/tty1:24:80", ttyout="NEWNEW", stdout="OTHER\n")
        out = player.communicate(timeout=10)[0]
        assert (player.returncode, out) == (0, b"Replaying sudo session: /bin/aonetwo\nend\r\n"), out


def test_a_compressed_file_in_a_log():
    for settings in ("log_output", "log_output, !compress_io"):
        policy(settings)
        packed = run(SUDO, "sh", "-c", "echo hello | gzip -n")[1]
        assert packed[:2] == b"\x1f\x8b"
        status, out, err = run(REPLAY, "-n", "000001")
        assert status == 0 and out.endswith(b"gzip -n" + packed + b"\r\n"), (settings, out, err)


def test_faults_in_a_log():
    policy("log_output")
    hand("t", "4 0 3\n4 0 x\n4 0 1\n", ttyout="abcde")
    for reader in READERS:
        assert run(reader, "-n", "t") == (1, b"Replaying sudo session: /bin/aabc\r\n",
                                          b"sudoreplay: invalid timing file line: 4 0 x\n"), reader
    put(LOGS / "u/log", "nothing")
    put(LOGS / "v/log.json", '{ "timestamp": { "seconds": 5 }, ')
    status, out, err = run(REPLAY, "-l")
    assert status == 0 and out.count(b"\n") == 1 and b"; TSID=t ;" in out, out
    assert err == (b"sudoreplay: /var/log/sudo-io/u/log: invalid log file\n"
                   b"sudoreplay: /var/log/sudo-io/v/log.json:1: syntax error\n"), err
    # What a sudo that was killed has left.
    hand("t", gzip.compress(b"4 0 1\n" * 10)[:-9], ttyout="b" * 20)
    assert run(REPLAY, "-n", "t") == (0, b"Replaying sudo session: /bin/a" + b"b" * 10 + b"\r\n", b"")


install()
run_all(globals())
