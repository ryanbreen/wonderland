"""Drive only private, pre-bound sockets and a newly allocated PTY."""

import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import tempfile
import time
import unittest


SOCAT = Path(__file__).resolve().parents[2] / "target/debug/socat"
HOST = socket.inet_ntoa(socket.INADDR_LOOPBACK.to_bytes(4, "big"))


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
