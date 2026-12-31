"""Drive only private, pre-bound sockets and a newly allocated PTY."""

import contextlib
import itertools
import os
from pathlib import Path
import re
import select
import signal
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import termios
import time
import unittest


# SOCAT can name another one, such as the original.
SOCAT = os.environ.get("SOCAT") or Path(__file__).resolve().parents[2] / "target/debug/socat"
HOST = socket.inet_ntoa(socket.INADDR_LOOPBACK.to_bytes(4, "big"))
# Two certificates that say who they are themselves: of one.test, and of someone else.
KEYS = Path(__file__).resolve().parents[2] / "batteries/web-server/input"
CUT = b"the connection ended before TLS did"
ROOT = sys.platform == "linux" and os.geteuid() == 0


def free_port(kind=socket.SOCK_STREAM):
    with socket.socket(socket.AF_INET, kind) as sock:
        sock.bind((HOST, 0))
        return sock.getsockname()[1]


def ask(sock, data):
    """Send, half close, and read everything that comes back."""
    with sock:
        sock.settimeout(5)
        sock.sendall(data)
        sock.shutdown(socket.SHUT_WR)
        with sock.makefile("rb") as incoming:
            return incoming.read()


def connect(family, address):
    """Connect as soon as the child listens."""
    limit = time.monotonic() + 5
    while True:
        sock = socket.socket(family)
        try:
            sock.connect(address)
            return sock
        except (ConnectionRefusedError, FileNotFoundError):
            sock.close()
            if time.monotonic() > limit:
                raise
            time.sleep(0.02)


def run(*args, data=b""):
    got = subprocess.run([SOCAT, *args], input=data, capture_output=True, timeout=10)
    # Each line starts with a date, a time, the name, and a process number.
    lines = [
        re.sub(rb"^\S+ \S+ \S+\[\d+\] ", b"", line).decode()
        for line in got.stderr.splitlines()
    ]
    return got.returncode, got.stdout, lines


def listener(family, address):
    sock = socket.socket(family)
    sock.bind(address)
    sock.listen(1)
    sock.settimeout(5)
    return sock


class Relay(unittest.TestCase):
    def server(self, *args):
        """A child that runs until a signal ends it."""
        proc = subprocess.Popen(
            [SOCAT, *args], stdin=subprocess.DEVNULL, stderr=subprocess.PIPE
        )

        def end():
            proc.terminate()
            proc.communicate(timeout=5)

        self.addCleanup(end)
        return proc

    def test_fork_serves_clients_at_once(self):
        with tempfile.TemporaryDirectory(dir=".") as work:
            path = work + "/socket"
            proc = self.server(f"UNIX-LISTEN:{path},fork,mode=600", "EXEC:cat")
            with connect(socket.AF_UNIX, path) as first:
                # The first client is still there while the second one is served.
                self.assertEqual(os.stat(path).st_mode & 0o777, 0o600)
                self.assertEqual(ask(connect(socket.AF_UNIX, path), b"two"), b"two")
                self.assertEqual(ask(first, b"one"), b"one")
            proc.terminate()
            self.assertIn(b"exiting on signal 15", proc.communicate(timeout=5)[1])
            self.assertEqual(proc.returncode, 128 + signal.SIGTERM)
            self.assertFalse(os.path.exists(path))

    def test_a_program_learns_its_peer(self):
        port = free_port()
        self.server(
            f"TCP4-LISTEN:{port},bind={HOST},reuseaddr,fork",
            "SYSTEM:read line; echo $SOCAT_PEERADDR $SOCAT_SOCKPORT $line",
        )
        got = ask(connect(socket.AF_INET, (HOST, port)), b"hello\n")
        self.assertEqual(got, f"{HOST} {port} hello\n".encode())

    def test_range_turns_a_client_away(self):
        port = free_port()
        self.server(f"TCP4-LISTEN:{port},bind={HOST},range=192.0.2.0/24,fork", "EXEC:cat")
        with connect(socket.AF_INET, (HOST, port)) as sock:
            sock.settimeout(5)
            self.assertEqual(sock.recv(1), b"")

    def test_udp_answers_each_packet(self):
        port = free_port(socket.SOCK_DGRAM)
        self.server(f"UDP4-RECVFROM:{port},bind={HOST},fork", "SYSTEM:read a; echo got $a")
        for word in (b"one", b"two"):
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
                sock.connect((HOST, port))
                sock.settimeout(0.2)
                for attempt in range(25):
                    try:
                        sock.send(word + b"\n")
                        self.assertEqual(sock.recv(99), b"got " + word + b"\n")
                        break
                    except (ConnectionRefusedError, TimeoutError):
                        time.sleep(0.02)
                else:
                    self.fail("no answer")

    def test_a_program_on_a_terminal(self):
        code, out, lines = run(
            "-t5", "-", "SYSTEM:test -t 0 && test -t 1 && echo terminal; read a,pty,rawer",
            data=b"\n",
        )
        self.assertEqual((code, out, lines), (0, b"terminal\n", []))

    def test_proxy(self):
        with listener(socket.AF_INET, (HOST, 0)) as proxy:
            port = proxy.getsockname()[1]
            proc = subprocess.Popen(
                [SOCAT, "-t5", "-", f"PROXY:{HOST}:example.test:99,proxyport={port}"],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            )
            with proxy.accept()[0] as peer:
                peer.settimeout(5)
                asked = b""
                while not asked.endswith(b"\r\n\r\n"):
                    asked += peer.recv(99)
                self.assertEqual(asked.split(b"\r\n")[0], b"CONNECT example.test:99 HTTP/1.0")
                peer.sendall(b"HTTP/1.0 200 Yes\r\n\r\nreply")
                peer.shutdown(socket.SHUT_WR)
                self.assertEqual(proc.communicate(b"", timeout=5)[0], b"reply")
            self.assertEqual(proc.returncode, 0)

    def test_failures(self):
        port = free_port()
        for args, code, line in (
            (["-", "NOSUCH:1"], 1, 'E unknown device/address "NOSUCH"'),
            (["-", "OPEN:absent/file"], 1, 'No such file or directory'),
            (["-", f"TCP4:{HOST}:{port}"], 1, "Connection refused"),
            (["-u", "EXEC:false", "-"], 1, "exited with status 1"),
            (["-u", "SYSTEM:exit 3,nofork", "-"], 1, "nofork"),
        ):
            with self.subTest(args=args):
                got = run(*args)
                self.assertEqual((got[0], got[1]), (code, b""), got)
                self.assertTrue(any(line in text for text in got[2]), got)

    def test_files_are_not_overwritten_by_mistake(self):
        with tempfile.TemporaryDirectory(dir=".") as work:
            file = Path(work) / "archive"
            file.write_bytes(b"keep")
            for args in (
                ["-u", f"CREATE:{file}", "-"],
                ["-u", f"OPEN:{file},wronly,trunc,unlink-early", "-"],
                ["-u", "-", f"PIPE:{file}"],
                ["-", f"PIPE:{file}"],
            ):
                with self.subTest(args=args):
                    self.assertEqual(run(*args, data=b"new")[:2], (1, b""))
                    self.assertEqual(file.read_bytes(), b"keep")

    @unittest.skipUnless(sys.platform == "linux", "needs a file that fails with EIO")
    def test_a_failed_read_is_not_the_end(self):
        # No page of memory is at 0, which read(2) reports as EIO.
        got = run("-u", "OPEN:/proc/self/mem", "-")
        self.assertEqual(got[:2], (1, b""), got)

    def test_a_program_that_writes_before_it_reads(self):
        with tempfile.TemporaryDirectory(dir=".") as work:
            script = Path(work) / "both.py"
            script.write_text(
                "import sys\n"
                "sys.stdout.buffer.write(bytes(1000000))\n"
                "sys.stdout.flush()\n"
                "print(len(sys.stdin.buffer.read()), file=sys.stderr)\n"
            )
            for how in ("", ",pipes"):
                with self.subTest(how=how):
                    got = subprocess.run(
                        [SOCAT, "-t5", "-", f"EXEC:{sys.executable} {script}{how}"],
                        input=bytes(1000000), capture_output=True, timeout=20,
                    )
                    self.assertEqual((got.stdout, got.stderr), (bytes(1000000), b"1000000\n"))

    def test_a_slow_proxy_is_not_given_up(self):
        # connect-timeout limits the connection, but not the proxy's own work.
        with listener(socket.AF_INET, (HOST, 0)) as proxy:
            port = proxy.getsockname()[1]
            for address, answers in (
                (f"PROXY:{HOST}:{HOST}:99,proxyport={port}", [b"HTTP/1.0 200 Yes\r\n\r\n"]),
                (f"SOCKS4:{HOST}:{HOST}:99,socksport={port}", [b"\x00\x5a" + bytes(6)]),
            ):
                with self.subTest(address=address):
                    proc = subprocess.Popen(
                        [SOCAT, "-t5", "-", address + ",connect-timeout=0.3"],
                        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                    )
                    with proxy.accept()[0] as peer:
                        peer.settimeout(5)
                        for answer in answers:
                            self.assertTrue(peer.recv(999))
                            time.sleep(0.6)
                            peer.sendall(answer)
                        peer.sendall(b"reply")
                        peer.shutdown(socket.SHUT_WR)
                        self.assertEqual(proc.communicate(timeout=5)[0], b"reply")
                    self.assertEqual(proc.returncode, 0)

    def test_programs_do_not_outlive_socat(self):
        # A program that only takes data has a second for its work, whatever -t
        # says, and any other the time of -t. Then a TERM signal ends it.
        with tempfile.TemporaryDirectory(dir=".") as work:
            script, log = Path(work) / "worker", Path(work) / "log"
            script.write_text(
                "#!/bin/sh\ntrap 'echo stopped >>\"$2\"; exit' TERM\n"
                "cat >/dev/null\nn=0\n"
                'while [ $n -lt "$1" ]; do sleep 0.1; n=$((n+1)); done\n'
                'echo done >>"$2"\n'
            )
            script.chmod(0o700)
            quick, slow = f"EXEC:{script} 4 {log}", f"EXEC:{script} 60 {log}"
            for args, wanted in (
                (["-t0.1", "-u", "-", quick], "done"),
                (["-t0.1", "-u", "-", slow], "stopped"),
                (["-t0.1", "-", f"EXEC:sleep 60!!{quick}"], "done"),
                (["-t0.1", "-", f"EXEC:sleep 60!!{slow}"], "stopped"),
                (["-t0.1", "-", slow], "stopped"),
                (["-t3", "-", quick], "done"),
            ):
                with self.subTest(args=args):
                    log.unlink(missing_ok=True)
                    self.assertEqual(run("-d0", *args, data=b"x")[:2], (0, b""))
                    limit = time.monotonic() + 5
                    while not (log.exists() and log.read_text()):
                        self.assertLess(time.monotonic(), limit)
                        time.sleep(0.02)
                    self.assertEqual(log.read_text().split(), [wanted])

    def test_a_signal_or_a_failure_stops_the_programs(self):
        with tempfile.TemporaryDirectory(dir=".") as work:
            script, log = Path(work) / "worker", Path(work) / "log"
            script.write_text(
                f"#!/bin/sh\ntrap 'echo stopped >{log}; exit' TERM\necho x\n"
                "while :; do sleep 0.1; done\n"
            )
            script.chmod(0o700)
            for broken in (False, True):
                with self.subTest(broken=broken):
                    log.unlink(missing_ok=True)
                    reader, writer = os.pipe()
                    if broken:
                        os.close(reader)
                    proc = subprocess.Popen(
                        [SOCAT, "-d0", "-u", f"EXEC:{script}", "-"],
                        stdout=writer, stderr=subprocess.DEVNULL,
                    )
                    os.close(writer)
                    if not broken:
                        self.assertEqual(os.read(reader, 9), b"x\n")
                        proc.terminate()
                    wanted = 1 if broken else 128 + signal.SIGTERM
                    self.assertEqual(proc.wait(timeout=5), wanted)
                    if not broken:
                        os.close(reader)
                    limit = time.monotonic() + 5
                    while not (log.exists() and log.read_text()):
                        self.assertLess(time.monotonic(), limit)
                        time.sleep(0.02)

    def test_no_program_is_left_while_an_address_opens(self):
        with tempfile.TemporaryDirectory(dir=".") as work, listener(
            socket.AF_INET, (HOST, 0)
        ) as silent:
            fifo = f"{work}/fifo"
            os.mkfifo(fifo)
            proxy = f"PROXY:{HOST}:target.test:9,proxyport={silent.getsockname()[1]}"
            # Without a pause, the signal comes at about the time when the
            # wait starts, and it must not be lost on either side of that.
            for args, pause in (
                (["EXEC:sleep 60", proxy], 0.2),
                (["EXEC:sleep 60", f"OPEN:{fifo}"], 0.2),
                *[(["EXEC:sleep 60", f"OPEN:{fifo}"], 0)] * 20,
                (["-u", "EXEC:sleep 60", f"EXEC:{work}/missing,nofork"], None),
                (["-u", "EXEC:sleep 60", f"SHELL:x,nofork,shell={work}/missing"], None),
            ):
                stopped = pause is not None
                with self.subTest(args=args, pause=pause):
                    # Every process that is left holds the pipe open.
                    alive, inherited = os.pipe()
                    proc = subprocess.Popen(
                        [SOCAT, "-d", "-d", *args], pass_fds=[inherited],
                        stdin=subprocess.DEVNULL, stderr=subprocess.PIPE,
                    )
                    os.close(inherited)
                    try:
                        if stopped:
                            # The program has started, and the wait comes next.
                            while b"forked off child" not in proc.stderr.readline():
                                self.assertIsNone(proc.poll())
                            time.sleep(pause)
                            proc.terminate()
                        proc.communicate(timeout=5)
                        self.assertEqual(
                            proc.returncode, 128 + signal.SIGTERM if stopped else 1
                        )
                        self.assertTrue(select.select([alive], [], [], 5)[0])
                    finally:
                        os.close(alive)

    def test_the_end_of_a_program_ends_the_transfer(self):
        # The other program sends nothing, so no write can fail.
        for status, wanted in ((0, 0), (3, 1)):
            with self.subTest(status=status):
                start = time.monotonic()
                got = run("-t0.2", "-u", "EXEC:sleep 60", f"SYSTEM:exit {status}")
                self.assertEqual(got[:2], (wanted, b""), got)
                self.assertLess(time.monotonic() - start, 5)

    def test_programs_get_their_directory_and_descriptors(self):
        with tempfile.TemporaryDirectory(dir=".") as work:
            got = run("-u", f"SYSTEM:pwd,chdir={os.path.relpath(work)}", "-")
            self.assertEqual(got[:2], (0, os.path.realpath(work).encode() + b"\n"), got)
        for number in range(3, 10):
            with self.subTest(number=number):
                got = run("-", f"SYSTEM:cat <&{number},fdin={number}", data=b"in")
                self.assertEqual(got, (0, b"in", []))
                got = run("-u", f"SYSTEM:echo out >&{number},fdout={number}", "-")
                self.assertEqual(got, (0, b"out\n", []))

    def test_a_forking_client_keeps_its_limit(self):
        with listener(socket.AF_INET, (HOST, 0)) as server:
            port = server.getsockname()[1]
            self.server(f"TCP4:{HOST}:{port},fork,max-children=2,interval=0.05", "EXEC:cat")
            peers = [server.accept()[0] for _ in range(2)]
            server.settimeout(0.4)
            with self.assertRaises(TimeoutError):
                server.accept()
            # The place of a client that has gone is free again.
            peers.pop().close()
            server.settimeout(5)
            peers.append(server.accept()[0])
            for peer in peers:
                peer.close()

    def test_options_that_turn_packets_away(self):
        port = free_port(socket.SOCK_DGRAM)
        for args in (
            ["-0", "-u", f"UDP-LISTEN:{port},ipv6only=1", "-"],
            ["-u", f"UDP4-RECV:{port},lowport", "-"],
        ):
            with self.subTest(args=args):
                proc = subprocess.Popen(
                    [SOCAT, "-T1", *args], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL
                )
                with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
                    for _ in range(5):
                        time.sleep(0.1)
                        try:
                            sock.sendto(b"x", (HOST, port))
                        except ConnectionRefusedError:
                            pass
                proc.terminate()
                self.assertEqual(proc.communicate(timeout=5)[0], b"")

    def test_a_datagram_client_tries_again_with_its_name(self):
        with tempfile.TemporaryDirectory(dir=".") as work:
            path, own = work + "/server", work + "/own"
            proc = subprocess.Popen(
                [SOCAT, "-u", "-", f"UNIX-SENDTO:{path},bind={own},retry=50,interval=0.05"],
                stdin=subprocess.PIPE,
            )
            time.sleep(0.3)
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as sock:
                sock.bind(path)
                sock.settimeout(5)
                proc.communicate(b"hi", timeout=5)
                self.assertEqual(sock.recvfrom(9), (b"hi", own))
            self.assertEqual((proc.returncode, os.path.exists(own)), (0, False))

    def test_tls_listens(self):
        port = free_port()
        self.server(
            f"OPENSSL-LISTEN:{port},bind={HOST},fork,cert={KEYS}/one.pem,key={KEYS}/one.key"
            f",cafile={KEYS}/two.pem",
            "SYSTEM:echo $SOCAT_OPENSSL_X509_SUBJECT; cat",
        )
        known = ssl.create_default_context(cafile=f"{KEYS}/one.pem")
        for own, wanted in ((None, None), ("one", None), ("two", b"CN = *.two.test\nhello")):
            if own:
                known.load_cert_chain(f"{KEYS}/{own}.pem", f"{KEYS}/{own}.key")
            with self.subTest(own=own):
                plain = connect(socket.AF_INET, (HOST, port))
                plain.settimeout(5)
                got = None
                try:
                    with known.wrap_socket(plain, server_hostname="one.test") as sock:
                        sock.sendall(b"hello")
                        got = b""
                        while len(got) < len(wanted or b"x"):
                            got += sock.recv(99) or self.fail("no answer")
                except (ssl.SSLError, ConnectionError):
                    got = None
                self.assertEqual(got, wanted)

    def test_tls_connects(self):
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(f"{KEYS}/one.pem", f"{KEYS}/one.key")
        with listener(socket.AF_INET, (HOST, 0)) as server:
            for options, code in (
                ("cafile={0}/one.pem,cn=one.test", 0),
                ("cafile={0}/one.pem", 1),
                ("cafile={0}/two.pem,cn=one.test", 255),
                ("verify=0", 0),
            ):
                with self.subTest(options=options):
                    address = f"OPENSSL:{HOST}:{server.getsockname()[1]},"
                    proc = subprocess.Popen(
                        [SOCAT, "-t5", "-", address + options.format(KEYS)],
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                    )
                    with server.accept()[0] as plain:
                        plain.settimeout(5)
                        try:
                            with context.wrap_socket(plain, server_side=True) as sock:
                                if code == 0:
                                    proc.stdin.write(b"ask")
                                    proc.stdin.flush()
                                    self.assertEqual(sock.recv(9), b"ask")
                                    # The end of the input does not hold the answer up.
                                    proc.stdin.close()
                                    self.assertEqual(sock.recv(9), b"")
                                    sock.sendall(b"reply")
                                    sock.unwrap()
                                else:
                                    self.assertEqual(sock.recv(9), b"")
                        except (ssl.SSLError, ConnectionError):
                            self.assertNotEqual(code, 0)
                    self.assertEqual(proc.wait(timeout=5), code)
                    self.assertEqual(proc.stdout.read(), b"" if code else b"reply")
                    self.assertNotIn(CUT, proc.stderr.read())
                    for file in (proc.stdin, proc.stdout, proc.stderr):
                        file.close()

    @unittest.skipUnless(sys.platform == "linux", "message queues are Linux's")
    def test_message_queues(self):
        name = f"/socat-test-{os.getpid()}"
        # What is left goes with the last transfer.
        self.addCleanup(run, "-u", f"POSIXMQ-RECV:{name},o-nonblock,unlink-close", "-")

        def send(text, options=""):
            self.assertEqual(run("-u", "-", f"POSIXMQ-SEND:{name}{options}", data=text), (0, b"", []))

        def read(kind, options=""):
            return run("-u", "-T0.3", f"POSIXMQ-{kind}:{name}{options}", "-")

        for text, options in ((b"low ", ""), (b"high ", ",mq-prio=9"), (b"middle ", ",mq-prio=3")):
            send(text, options)
        self.assertEqual(read("RECV"), (0, b"high ", []))
        self.assertEqual(read("READ"), (0, b"middle low ", []))
        send(b"old")
        send(b"new", ",mq-flush")
        self.assertEqual(read("READ"), (0, b"new", []))
        self.assertEqual(run("-t0.3", "-", f"POSIXMQ:{name}", data=b"echo"), (0, b"echo", []))
        # A block has to have room for the longest message.
        send(b"longer than four")
        code, out, lines = run("-u", "-b4", f"POSIXMQ-READ:{name}", "-")
        self.assertEqual((code, out), (1, b""))
        self.assertIn("Message too long", lines[0])
        code, out, lines = run("-u", "-b4", f"POSIXMQ-RECV:{name}", "-")
        self.assertEqual((code, out), (1, b""))
        self.assertIn("Message too long", lines[0])
        self.assertEqual(read("READ")[1], b"longer than four")
        for kind in ("READ", "RECV"):
            send(b"longer than four")
            code, out, lines = read(kind, ",readbytes=6")
            self.assertEqual((code, out), (0, b"longer"))
            self.assertIn("the rest of that is lost", lines[0])
        # The end has to wait for room as the data does, unless -T says for how long.
        data = os.urandom(81920)
        with tempfile.NamedTemporaryFile(dir=".") as file:
            file.write(data)
            file.flush()
            args = ["-u", f"OPEN:{file.name}", f"POSIXMQ-SEND:{name},shut-null"]
            self.assertEqual(run("-T0.5", *args), (0, b"", []))
            self.assertEqual(run("-u", "-T0.3", f"POSIXMQ-READ:{name}", "-"), (0, data, []))
            proc = self.server(*args)
            with self.assertRaises(subprocess.TimeoutExpired):
                proc.wait(timeout=0.5)
            self.assertEqual(run("-u", f"POSIXMQ-READ:{name}", "-"), (0, data, []))
            self.assertEqual(proc.wait(timeout=5), 0)
        with tempfile.TemporaryDirectory(dir=".") as work:
            proc = self.server("-u", f"POSIXMQ-RECV:{name},fork", f"SYSTEM:read a; >{work}/$a")
            for text in (b"one", b"two"):
                send(text)
            limit = time.monotonic() + 5
            while sorted(os.listdir(work)) != ["one", "two"] and time.monotonic() < limit:
                time.sleep(0.02)
            self.assertEqual(sorted(os.listdir(work)), ["one", "two"])
            self.assertIsNone(proc.poll())
        self.assertEqual(read("READ", ",unlink-close"), (0, b"", []))
        code, _, lines = read("READ", ",o-creat=0")
        self.assertEqual(code, 1)
        self.assertIn("No such file or directory", lines[0])

    def test_dtls_on_a_bad_path(self):
        """Both ends, with one datagram of each way lost, and every other one there twice."""
        port = free_port(socket.SOCK_DGRAM)
        self.server(
            f"OPENSSL-DTLS-SERVER:{port},bind={HOST},fork,cert={KEYS}/one.pem,key={KEYS}/one.key"
            f",cafile={KEYS}/two.pem",
            "SYSTEM:echo $SOCAT_OPENSSL_X509_SUBJECT; cat",
        )
        near = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        far = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.addCleanup(near.close)
        self.addCleanup(far.close)
        near.bind((HOST, 0))
        far.connect((HOST, port))
        proc = subprocess.Popen(
            [SOCAT, "-t2", "-", f"OPENSSL-DTLS-CLIENT:{HOST}:{near.getsockname()[1]},cn=one.test"
             f",cafile={KEYS}/one.pem,cert={KEYS}/two.pem,key={KEYS}/two.key"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        self.addCleanup(proc.communicate)
        proc.stdin.write(b"hello")
        proc.stdin.flush()
        peer, seen, got = None, {near: 0, far: 0}, b""
        wanted = b"CN = *.two.test\nhello"
        limit = time.monotonic() + 15
        # The path stays until the client has said the end, and the server has heard it.
        while proc.poll() is None and time.monotonic() < limit:
            for source in select.select([near, far, proc.stdout], [], [], 0.1)[0]:
                if source is proc.stdout:
                    got += os.read(proc.stdout.fileno(), 99)
                    if got == wanted and not proc.stdin.closed:
                        proc.stdin.close()
                    continue
                try:
                    data, sender = source.recvfrom(65536)
                except ConnectionRefusedError:
                    # The server does not listen yet, and the client asks again.
                    seen[near] = 0
                    continue
                peer = sender if source is near else peer
                seen[source] += 1
                # The second end can come when the server has ended already.
                with contextlib.suppress(ConnectionRefusedError):
                    for _ in range(0 if seen[source] == 3 else 2):
                        far.send(data) if source is near else near.sendto(data, peer)
        proc.kill()
        proc.stdin = None
        self.assertEqual((got, proc.communicate()[1]), (wanted, b""))
        self.assertGreater(min(seen.values()), 3)

    def path(self, options):
        """The addresses of two ends with DTLS, and the two sockets of the path between them."""
        port = free_port(socket.SOCK_DGRAM)
        near, far = (socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(2))
        self.addCleanup(near.close)
        self.addCleanup(far.close)
        near.bind((HOST, 0))
        far.connect((HOST, port))
        return (
            f"OPENSSL-DTLS-SERVER:{port},bind={HOST},verify=0,cert={KEYS}/one.pem,key={KEYS}/one.key"
            + options,
            f"OPENSSL-DTLS-CLIENT:{HOST}:{near.getsockname()[1]},verify=0",
            near,
            far,
        )

    def test_dtls_one_way(self):
        # What ends the greeting gets lost once, and so does the end of the data. The side that has
        # the file does not read, and has to give both again.
        file = KEYS / "one.pem"
        for serves in (True, False):
            with self.subTest(serves=serves):
                server, client, near, far = self.path("")
                procs = []
                for args in (
                    [f"OPEN:{file}", server] if serves else [server, "-"],
                    [client, "-"] if serves else [f"OPEN:{file}", client],
                ):
                    procs.append(subprocess.Popen(
                        [SOCAT, "-u", *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE
                    ))
                    self.addCleanup(procs[-1].communicate)
                    self.addCleanup(procs[-1].kill)
                    time.sleep(0.3)
                peer, lost, limit = None, set(), time.monotonic() + 10
                while any(proc.poll() is None for proc in procs) and time.monotonic() < limit:
                    for source in select.select([near, far], [], [], 0.05)[0]:
                        try:
                            data, sender = source.recvfrom(65536)
                            peer = sender if source is near else peer
                            # A change of keys, and an alert.
                            if (source is far) == serves and data[0] in {20, 21} - lost:
                                lost.add(data[0])
                            elif source is near:
                                far.send(data)
                            else:
                                near.sendto(data, peer)
                        except ConnectionRefusedError:
                            pass
                self.assertEqual([proc.poll() for proc in procs], [0, 0])
                self.assertEqual(lost, {20, 21} if serves else {21})
                self.assertEqual(procs[serves].stdout.read(), file.read_bytes())

    def test_dtls_with_a_slow_reader(self):
        # The other side says its end and is gone before all of its data has been read here, where
        # this side still says its own end again.
        with tempfile.TemporaryDirectory(dir=".") as work:
            file = Path(work) / "data"
            file.write_bytes(os.urandom(150_000))
            server, client, near, far = self.path("")
            far.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1_000_000)
            self.server("-t5", server, f"SYSTEM:cat >/dev/null; cat {file}")
            time.sleep(0.3)
            proc = subprocess.Popen(
                [SOCAT, "-t5", "-", client + ",rcvbuf=1000000"],
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            )
            self.addCleanup(proc.communicate)
            self.addCleanup(proc.kill)
            peer, has_ended, limit = None, False, time.monotonic() + 5
            while not has_ended and time.monotonic() < limit:
                for source in select.select([near, far], [], [], 0.05)[0]:
                    data, sender = source.recvfrom(65536)
                    if source is near:
                        peer = sender
                        far.send(data)
                    else:
                        near.sendto(data, peer)
                        # An alert.
                        has_ended = data[0] == 21
            near.close()
            got = b""
            while part := os.read(proc.stdout.fileno(), 4000):
                got += part
                time.sleep(0.01)
            self.assertEqual((proc.wait(timeout=5), proc.stderr.read()), (0, b""))
            self.assertEqual(len(got), 150_000)
            self.assertEqual(got, file.read_bytes())

    def test_a_greeting_that_stops(self):
        server, client, near, far = self.path(",rcvtimeo=1")
        proc = self.server("-u", server, "-")
        time.sleep(0.3)
        self.server("-u", client, "-")
        near.settimeout(5)
        far.settimeout(5)
        data, peer = near.recvfrom(65536)
        far.send(data)
        near.sendto(far.recv(65536), peer)
        # The cookie is there, and the last ten bytes never come (RFC 6347, sections 4.1 and 4.2.2).
        data, _ = near.recvfrom(65536)
        size, piece = (int.from_bytes(data[a:b], "big") - 10 for a, b in ((11, 13), (22, 25)))
        far.send(data[:11] + size.to_bytes(2, "big") + data[13:22] + piece.to_bytes(3, "big")
                 + data[25:-10])
        self.assertIsNone(proc.poll())
        self.assertIn(b"SSL_accept(): nobody answers", proc.communicate(timeout=5)[1])
        self.assertEqual(proc.returncode, 1)

    def say(self, plain, tls, data, whole, stays=False):
        """Shake hands, and send with the last message of that DATA and, for a WHOLE one, the end.
        Then close this way of the connection, unless it STAYS."""
        incoming, outgoing, sock = tls
        plain.settimeout(5)
        while True:
            try:
                sock.do_handshake()
                break
            except ssl.SSLWantReadError:
                plain.sendall(outgoing.read())
                incoming.write(plain.recv(65536) or self.fail("no answer"))
        sock.write(data)
        if whole:
            with self.assertRaises(ssl.SSLWantReadError):
                sock.unwrap()
        plain.sendall(outgoing.read())
        if not stays:
            plain.shutdown(socket.SHUT_WR)

    def sides(self, version):
        """Both sides of TLS, with what they read and write in memory."""
        made = []
        for side in (ssl.PROTOCOL_TLS_SERVER, ssl.PROTOCOL_TLS_CLIENT):
            context = ssl.SSLContext(side)
            context.check_hostname, context.verify_mode = False, ssl.CERT_NONE
            context.minimum_version = context.maximum_version = version
            if side == ssl.PROTOCOL_TLS_SERVER:
                context.load_cert_chain(f"{KEYS}/one.pem", f"{KEYS}/one.key")
            made.append(context)
        return made

    @staticmethod
    def in_memory(context, serves):
        both = ssl.MemoryBIO(), ssl.MemoryBIO()
        return *both, context.wrap_bio(*both, server_side=serves)

    def test_tls_ends_with_the_handshake(self):
        # Data can come in one piece with the end of the handshake and with the end of TLS. Without
        # that end they are still handed on, but the transfer is no good one.
        for version in (ssl.TLSVersion.TLSv1_2, ssl.TLSVersion.TLSv1_3):
            contexts = self.sides(version)
            for serves in (True, False):
                for whole in (True, False):
                    with self.subTest(version=version, serves=serves, whole=whole):
                        port = free_port()
                        if serves:
                            own = listener(socket.AF_INET, (HOST, port))
                            address = f"OPENSSL:{HOST}:{port},verify=0"
                        else:
                            address = self.listens(port)
                        proc = subprocess.Popen(
                            [SOCAT, "-u", address, "-"],
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                        )
                        if serves:
                            plain = own.accept()[0]
                            own.close()
                        else:
                            plain = connect(socket.AF_INET, (HOST, port))
                        with plain:
                            tls = self.in_memory(contexts[not serves], serves)
                            self.say(plain, tls, b"data", whole)
                            out, err = proc.communicate(timeout=5)
                        self.assertEqual((out, proc.returncode), (b"data", int(not whole)), err)
                        self.assertEqual(CUT in err, not whole, err)

    @staticmethod
    def listens(port):
        return (
            f"OPENSSL-LISTEN:{port},bind={HOST},cert={KEYS}/one.pem,key={KEYS}/one.key,verify=0"
        )

    def test_tls_passes_a_cut_on(self):
        # A peer behind TLS that gets what someone cut has to see that, too, whatever the options
        # say of an ordinary end.
        server, client = self.sides(ssl.TLSVersion.TLSv1_3)
        for serves, resets, option in itertools.product(
            (True, False), (False, True), ("", ",shut-none")
        ):
            with self.subTest(serves=serves, resets=resets, option=option):
                port = free_port()
                with listener(socket.AF_INET, (HOST, 0)) as own:
                    far = f"OPENSSL:{HOST}:{own.getsockname()[1]},verify=0"
                    addresses = [far, self.listens(port)] if serves else [self.listens(port), far]
                    addresses[1] += option
                    proc = subprocess.Popen([SOCAT, "-u", *addresses], stderr=subprocess.PIPE)
                    if serves:
                        plain = own.accept()[0]
                        self.say(plain, self.in_memory(server, True), b"data", False, resets)
                        last = connect(socket.AF_INET, (HOST, port))
                        context, names = client, {}
                    else:
                        plain = connect(socket.AF_INET, (HOST, port))
                        self.say(plain, self.in_memory(client, False), b"data", False, resets)
                        last = own.accept()[0]
                        context, names = server, {"server_side": True}
                    last.settimeout(5)
                    with plain, context.wrap_socket(
                        last, suppress_ragged_eofs=False, **names
                    ) as sock:
                        self.assertEqual(sock.recv(9), b"data")
                        if resets:
                            linger = struct.pack("ii", 1, 0)
                            plain.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, linger)
                            plain.close()
                        with self.assertRaises((ssl.SSLEOFError, ConnectionError)):
                            sock.recv(9)
                    wanted = b"Connection reset" if resets else CUT
                    self.assertIn(wanted, proc.communicate(timeout=5)[1])
                    self.assertEqual(proc.returncode, 1)

    def test_numbers_that_do_not_fit(self):
        for option in ("type=4294967297", "protocol=4294967302", "sndbuf=-2147483649"):
            with self.subTest(option=option):
                status, _, lines = run("-", f"TCP4:{HOST}:1,{option}")
                wanted = f'E parseopts(): the value of option "{option}" is too large'
                self.assertEqual((status, lines[:1]), (1, [wanted]))

    def test_addresses_that_are_bytes(self):
        port = free_port()
        where = f"x{port:04x} x{socket.inet_aton(HOST).hex()} x{bytes(8).hex()}"
        self.server(f"SOCKET-LISTEN:2:6:{where},fork", "SYSTEM:echo $SOCAT_PEERADDR; cat")
        got = ask(connect(socket.AF_INET, (HOST, port)), b"hello")
        self.assertEqual(got, f"{HOST}\nhello".encode())
        self.assertEqual(run("-", f"SOCKET-CONNECT:2:6:{where}", data=b"x")[:2],
                         (0, f"{HOST}\nx".encode()))
        self.assertEqual(run("-", "SOCKET-CONNECT:2:6:x123")[0], 1)
        with listener(socket.AF_INET, (HOST, 0)) as own:
            proc = subprocess.Popen(
                [SOCAT, "-t5", f"ACCEPT-FD:{own.fileno()}", "EXEC:cat"], pass_fds=[own.fileno()]
            )
            self.assertEqual(ask(connect(socket.AF_INET, own.getsockname()), b"on"), b"on")
            self.assertEqual(proc.wait(timeout=5), 0)

    @unittest.skipUnless(ROOT, "needs the rights of root on Linux")
    def test_other_protocols(self):
        port = free_port()
        for name in ("SCTP", "UDPLITE"):
            with self.subTest(name=name):
                self.server(f"{name}4-LISTEN:{port},bind={HOST}", "SYSTEM:read a; echo got $a")
                time.sleep(0.3)
                # SCTP has no connection that is open one way only.
                got = run("-t1", "-T1", "-", f"{name}4:{HOST}:{port},shut-none", data=b"one\n")
                self.assertEqual(got[:2], (0, b"got one\n"), got)
        # A packet to this machine itself comes back, without the header of IPv4.
        for address in (f"IP4-DATAGRAM:{HOST}:253", "IP6-SENDTO:[::1]:253"):
            with self.subTest(address=address):
                self.assertEqual(run("-t.3", "-", address, data=b"packet"), (0, b"packet", []))
        with self.subTest("a part of a packet"):
            proc = subprocess.Popen(
                [SOCAT, "-u", "-T3", "IP4-RECV:253,readbytes=8", "-"], stdout=subprocess.PIPE
            )
            time.sleep(0.3)
            self.assertEqual(run("-u", "-", f"IP4-SENDTO:{HOST}:253", data=b"ABCDEFGHIJ")[0], 0)
            self.assertEqual(proc.communicate(timeout=5)[0], b"ABCDEFGH")
            self.assertEqual(proc.returncode, 0)
        with self.subTest("a network interface"):
            wanted = bytes(12) + b"\x88\xb5frame"
            proc = subprocess.Popen(
                [SOCAT, "-u", "-T.5", "INTERFACE:lo", "-"], stdout=subprocess.PIPE
            )
            time.sleep(0.2)
            self.assertEqual(run("-u", "-", "INTERFACE:lo", data=wanted), (0, b"", []))
            self.assertIn(wanted, proc.communicate(timeout=5)[0])

    @unittest.skipUnless(ROOT, "needs the rights of root on Linux")
    def test_names_of_services(self):
        if subprocess.run(["unshare", "-m", "true"], stderr=subprocess.DEVNULL).returncode:
            self.skipTest("nothing can be mounted here")
        with tempfile.TemporaryDirectory(dir=".") as work:
            path = work + "/services"
            Path(path).write_text(
                "one 9001/tcp\none 9002/udp\none 9003/sctp\none 9004/udplite\n"
                "two 9005/tcp\ntwo 9006/udp\n"
            )
            # Only this program gets to see the file.
            start = 'mount --bind "$0" /etc/services && exec "$@"'
            for address, port in (
                ("SCTP4:{}:one", 9003), ("SCTP4:{}:two", 9005),
                ("UDPLITE4:{}:one", 9004), ("UDPLITE4:{}:two", 9006),
                ("TCP4:{}:one", 9001), ("UDP4:{}:one", 9002), ("DCCP4:{}:two", None),
            ):
                with self.subTest(address=address):
                    got = subprocess.run(
                        ["unshare", "-m", "sh", "-c", start, path, SOCAT, "-dd", "-T.1", "-",
                         address.format(HOST)],
                        stdin=subprocess.DEVNULL, capture_output=True, timeout=5,
                    )
                    wanted = f"{HOST}:{port}" if port else "Servname not supported"
                    self.assertIn(wanted.encode(), got.stderr)

    @unittest.skipUnless(ROOT, "needs the rights of root on Linux")
    def test_flags_of_an_interface(self):
        flags = Path("/sys/class/net/wltest0/flags")
        link = ["ip", "link", "add", "wltest0", "type", "dummy"]
        if subprocess.run(link, stderr=subprocess.DEVNULL).returncode:
            self.skipTest("no interface can be made here")
        self.addCleanup(subprocess.run, ["ip", "link", "del", "wltest0"], check=True)
        up, promiscuous, everything = 1, 1 << 8, 1 << 9
        both = up | promiscuous | everything
        self.assertEqual(int(flags.read_text(), 16) & both, 0)
        proc = subprocess.Popen([SOCAT, "-u", "-T1", "INTERFACE:wltest0,up,promisc,allmulti", "-"])
        time.sleep(0.5)
        self.assertEqual(int(flags.read_text(), 16) & both, both)
        self.assertEqual(proc.wait(timeout=5), 0)
        # What only the socket wants goes with it.
        self.assertEqual(int(flags.read_text(), 16) & both, up)
        # Nothing can be read then.
        got = run("-u", "-T.1", "INTERFACE:wltest0,up=0", "-")
        self.assertIn("Network is down", got[2][0])
        self.assertEqual(int(flags.read_text(), 16) & both, 0)
        # What someone else has set stays.
        link = ["ip", "link", "set", "wltest0", "up", "promisc", "on", "allmulticast", "on"]
        subprocess.run(link, check=True)
        got = run("-u", "-T.1", "INTERFACE:wltest0,promisc=0,allmulti=0", "-")
        self.assertEqual((got[0], int(flags.read_text(), 16) & both), (0, both))

    def test_lines_with_a_history(self):
        script = (
            'printf "name: "; read a; printf "Password: "; read b; echo "$a has $b"; '
            'while printf "> "; read c; do echo "($c)"; done'
        )
        with tempfile.TemporaryDirectory(dir=".") as work:
            history = Path(work) / "history"
            history.write_text("before\n")
            (Path(work) / "program").write_text(script)
            own, far = os.openpty()
            self.addCleanup(os.close, own)
            modes = termios.tcgetattr(far)
            proc = subprocess.Popen(
                [SOCAT, "-t2", f"READLINE,history={history},noecho=^Pass", f"EXEC:sh {work}/program"],
                stdin=far, stdout=far, stderr=far,
                env={**os.environ, "TERM": "xterm", "INPUTRC": "/dev/null"},
            )
            self.addCleanup(proc.wait)
            self.addCleanup(proc.kill)
            seen = b""

            def until(wanted):
                nonlocal seen
                limit = time.monotonic() + 5
                while wanted not in seen:
                    if not select.select([own], [], [], max(0, limit - time.monotonic()))[0]:
                        self.fail(f"no {wanted} in {seen}")
                    seen += os.read(own, 999)
                part, seen = seen.split(wanted, 1)
                return part + wanted

            until(b"name: ")
            os.write(own, b"mf\x02\x7fo\r")
            until(b"Password: ")
            # Nobody sees it, and a key can still take a letter back.
            os.write(own, b"secret\x7fT\r")
            self.assertNotIn(b"secre", until(b"of has "))
            until(b"secreT")
            until(b"> ")
            # What comes sooner was typed ahead.
            time.sleep(0.2)
            # The line before the last one, and more at its end.
            os.write(own, b"\x1b[A\x1b[A and after\r")
            until(b"(before and after)")
            until(b"> ")
            os.write(own, b"\x04")
            # On macOS the modes change back only when the terminal has taken what was written.
            limit = time.monotonic() + 5
            while proc.poll() is None and time.monotonic() < limit:
                if select.select([own], [], [], 0.05)[0]:
                    os.read(own, 999)
            self.assertEqual(proc.poll(), 0)
            self.assertEqual(history.read_text(), "before\nof\nbefore and after\n")
            self.assertEqual(termios.tcgetattr(far), modes)
            os.close(far)

    def test_a_secret_that_is_pasted_ahead(self):
        script = (
            'sleep 0.5; printf "name: "; read a; sleep 0.3; printf "Password: "; read b; sleep 0.1; '
            'printf "$a has $b\\n> "; read c; echo "($c)"; printf "more: "; read d'
        )
        plain = b"of\rsecret\rlast\r"
        marked = b"\x1b[200~of\nsecret\nlast\x1b[201~\r"
        for paste, waits in ((plain, False), (plain, True), (marked, True)):
            with self.subTest(paste=paste, waits=waits), tempfile.TemporaryDirectory(dir=".") as work:
                history = Path(work) / "history"
                (Path(work) / "program").write_text(script)
                own, far = os.openpty()
                self.addCleanup(os.close, own)
                proc = subprocess.Popen(
                    [SOCAT, f"READLINE,history={history},noecho=^Pass", f"EXEC:sh {work}/program"],
                    stdin=far, stdout=far, stderr=far,
                    env={**os.environ, "TERM": "xterm", "INPUTRC": "/dev/null"},
                )
                self.addCleanup(proc.wait)
                self.addCleanup(proc.kill)
                seen, kept, limit = b"", "", time.monotonic() + 8
                if not waits:
                    # The terminal must not show it itself.
                    while termios.tcgetattr(far)[3] & termios.ECHO and time.monotonic() < limit:
                        time.sleep(0.01)
                    os.write(own, paste)
                while b"more: " not in seen and time.monotonic() < limit:
                    if select.select([own], [], [], 0.05)[0]:
                        seen += os.read(own, 999)
                    if waits and b"name: " in seen:
                        os.write(own, paste)
                        waits, kept = False, "of\n"
                self.assertIn(b"of has secret", seen)
                self.assertIn(b"(last)", seen)
                self.assertNotIn(b"secret", seen.split(b"of has ")[0])
                self.assertNotIn(b"last", seen.split(b"(last)")[0])
                # Only the line at the prompt was not ahead of anything.
                self.assertEqual(history.read_text() if history.exists() else "", kept)
                os.close(far)

    @contextlib.contextmanager
    def typist(self, script, options="", kept="", init=""):
        """Someone at a terminal, with the functions that type and that wait for some output. KEPT is
        what the history has at the end."""
        with tempfile.TemporaryDirectory(dir=".") as work:
            history = Path(work) / "history"
            history.write_text("before\n")
            (Path(work) / "program").write_text(script)
            (Path(work) / "init").write_text(init)
            own, far = os.openpty()
            self.addCleanup(os.close, own)
            proc = subprocess.Popen(
                [SOCAT, f"READLINE,history={history},noecho=^Pass",
                 f"EXEC:sh {work}/program{options}"],
                stdin=far, stdout=far, stderr=far,
                env={**os.environ, "TERM": "xterm", "INPUTRC": f"{work}/init"},
            )
            self.addCleanup(proc.wait)
            self.addCleanup(proc.kill)
            os.close(far)
            seen = b""

            def until(wanted):
                nonlocal seen
                limit = time.monotonic() + 8
                at = 0
                while (end := seen.find(wanted, max(0, at - len(wanted)))) < 0:
                    if not select.select([own], [], [], max(0, limit - time.monotonic()))[0]:
                        self.fail(f"no {wanted} in {seen[-999:]}")
                    at = len(seen)
                    seen += os.read(own, 9999)
                part, seen = seen[:end], seen[end + len(wanted):]
                return part

            def write(text):
                # What comes sooner was typed ahead.
                time.sleep(0.2)
                os.write(own, text)

            yield write, until
            self.assertEqual(history.read_text(), "before\n" + kept)

    def test_a_secret_behind_an_echo(self):
        script = 'printf "$ "; read a; sleep 1; printf "Password: "; read b; echo "($b)"; sleep 5'
        with self.typist(script, ",pty", "ssh\n") as (write, until):
            until(b"$ ")
            write(b"ssh\rsecret\r")
            # The other terminal shows both, as it knows of no secret yet, and nobody else does.
            seen = until(b"(secret)")
            self.assertEqual(seen.count(b"secret"), 1, seen)

    def test_a_secret_whose_prompt_is_late(self):
        script = (
            'printf "name: "; read a; echo Checking...; sleep 2; printf "Password: "; read b; '
            'echo "($b)"; sleep 5'
        )
        with self.typist(script, kept="of\n") as (write, until):
            until(b"name: ")
            write(b"of\rsecret\r")
            self.assertNotIn(b"secret", until(b"(secret)"))
        # Typed only after a while, a line shows, but only until the prompt is there.
        with self.typist(script, kept="of\n") as (write, until):
            until(b"name: ")
            write(b"of\r")
            until(b"Checking...")
            write(b"sec")
            until(b"sec")
            self.assertIn(b"\x1b[J", until(b"Password: "))
            write(b"ret\r")
            self.assertNotIn(b"ret", until(b"(secret)"))

    def test_typing_beside_a_talker(self):
        for pause in ("sleep 0.05", ":"):
            script = f'while {pause}; do echo log; done & read a; kill $!; echo "($a)"; sleep 5'
            with self.subTest(pause=pause), self.typist(script) as (write, until):
                until(b"log")
                for key in (b"s", b"t", b"o", b"p"):
                    write(key)
                # It shows, and as it answers no prompt, no history gets it.
                until(b"stop")
                write(b"\r")
                until(b"(stop)")

    def test_a_full_history(self):
        script = (
            'printf "> "; read a; echo "($a)"; read b; echo "($b)"; printf "> "; read c; '
            'echo "($c)"; sleep 5'
        )
        init = "set history-size 1\n"
        with self.typist(script, kept="one\ntwo\n", init=init) as (write, until):
            until(b"> ")
            write(b"one\r")
            until(b"(one)")
            write(b"blind\r")
            until(b"(blind)")
            until(b"> ")
            write(b"\x1b[Atwo\r")
            until(b"(two)")

    def child(self, *args):
        proc = subprocess.Popen([SOCAT, "-T3", *args], stdin=subprocess.DEVNULL)
        self.addCleanup(proc.wait, timeout=5)
        return proc

    def test_reply_after_half_close(self):
        with tempfile.TemporaryDirectory(dir=".") as work:
            path = os.fsencode(work) + b"/socket\xc3\xbf"
            with listener(socket.AF_UNIX, path) as local, listener(
                socket.AF_INET, (HOST, 0)
            ) as tcp:
                proc = self.child(
                    "-t3", "-b2", b"UNIX-CONNECT:" + path,
                    f"TCP4:{HOST}:{tcp.getsockname()[1]}",
                )
                with local.accept()[0] as left, tcp.accept()[0] as right:
                    left.settimeout(5)
                    right.settimeout(5)
                    left.sendall(b"\xff\x00\x01")
                    left.shutdown(socket.SHUT_WR)
                    with right.makefile("rb") as incoming:
                        self.assertEqual(incoming.read(), b"\xff\x00\x01")
                    right.sendall(b"reply")
                    right.shutdown(socket.SHUT_WR)
                    with left.makefile("rb") as incoming:
                        self.assertEqual(incoming.read(), b"reply")
                    self.assertEqual(proc.wait(timeout=5), 0)

    def test_short_program_on_a_terminal(self):
        # FreeBSD and macOS can throw away the output of one that ends before socat has
        # closed the program's end of the terminal.
        for _ in range(100):
            got = run("-u", "EXEC:/bin/echo hello,pty,setsid,ctty", "-")
            self.assertEqual(got, (0, b"hello\r\n", []))

    def test_raw_pty(self):
        with tempfile.TemporaryDirectory(dir=".") as work:
            link = Path(work) / "terminal"
            path = str(Path(work) / "socket")
            with listener(socket.AF_UNIX, path) as local:
                # Opening the second address establishes that link exists.
                proc = self.child("-u", f"PTY,link={link},rawer,readbytes=4", "UNIX:" + path)
                with local.accept()[0] as peer, link.open("wb", buffering=0) as tty:
                    peer.settimeout(5)
                    tty.write(b"\x03\r\xff\x00")
                    with peer.makefile("rb") as incoming:
                        self.assertEqual(incoming.read(), b"\x03\r\xff\x00")
                    self.assertEqual(proc.wait(timeout=5), 0)
                    self.assertFalse(link.is_symlink())


if __name__ == "__main__":
    unittest.main()
