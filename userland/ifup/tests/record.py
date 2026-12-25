"""What ifup and ifdown record when something comes between.

Run it on Linux. It needs no privilege: the commands for the links fail without
a message, and the interfaces exist only in its files. IFUP and IFDOWN can name
other programs, such as the originals. Those leave an interface recorded with
--ignore-errors, after a second signal, and when nobody reads what they say
about the signal. They do not run the programs of a directory that a signal
leaves out, and still call the interface configured. The original ifquery
takes a list that it cannot read for an empty one.
"""

import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time
import unittest


DEBUG = Path(__file__).resolve().parents[2] / "target/debug"
IFUP = os.environ.get("IFUP") or str(DEBUG / "ifup")
IFDOWN = os.environ.get("IFDOWN") or str(DEBUG / "ifdown")
IFQUERY = os.environ.get("IFQUERY") or str(DEBUG / "ifquery")


class Record(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.work = Path(work.name)
        (self.work / "state").mkdir()

    def start(self, command, text, *args):
        (self.work / "interfaces").write_text(text)
        return subprocess.Popen(
            [command, "-i", self.work / "interfaces", f"--state-dir={self.work}/state", "--no-scripts", *args],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            start_new_session=True,
        )

    def run_to_end(self, process, limit=5):
        try:
            out, _ = process.communicate(timeout=limit)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            out, _ = process.communicate()
            self.fail(f"it still runs after {limit} seconds: {out}")
        return process.returncode, out

    def go(self, command, text, *args):
        return self.run_to_end(self.start(command, text, *args))

    def stop(self, process, number, times=1):
        """Send a signal once the first command runs."""
        self.assertEqual(process.stdout.readline(), "ready\n")
        for _ in range(times):
            os.kill(process.pid, number)
            time.sleep(0.2)
        return self.run_to_end(process)

    def state(self):
        file = self.work / "state/ifstate"
        return file.read_text().split() if file.exists() else []

    def test_a_signal_leaves_nothing_recorded(self):
        text = "auto t0 t1\niface t0 inet manual\n pre-up echo ready; sleep 0.5; echo end\n pre-up echo more\n" \
               "iface t1 inet manual\n pre-up echo other\n"
        for number, name in ((signal.SIGINT, "Interrupt"), (signal.SIGTERM, "Terminated"), (signal.SIGHUP, "Hangup")):
            for args in (["t0"], ["t0", "t1"], ["--no-loopback", "-a"], ["--ignore-errors", "t0"]):
                with self.subTest(name=name, args=args):
                    got = self.stop(self.start(IFUP, text, *args), number)
                    said = f"Got signal {name}, terminating...\nend\nifup: failed to bring up t0\n"
                    self.assertEqual(got, (1, said))
                    self.assertEqual(self.state(), [])
        # So the next one starts again.
        self.assertEqual(self.go(IFUP, text, "t0"), (0, "ready\nend\nmore\n"))
        self.assertEqual(self.state(), ["t0=t0"])

    def test_a_signal_when_nobody_reads_the_messages(self):
        text = "iface t0 inet manual\n pre-up kill -s TERM $PPID; sleep 0.2\n pre-up echo more\n"
        for args in ([], ["-v"]):
            with self.subTest(args=args):
                process = self.start(IFUP, text, *args, "t0")
                process.stdout.close()
                self.assertEqual((process.wait(timeout=5), self.state()), (1, []))

    def test_a_second_signal_does_not_wait(self):
        text = "iface t0 inet manual\n up echo ready; exec sleep 3 >&- 2>&-\n"
        start = time.monotonic()
        status, _ = self.stop(self.start(IFUP, text, "t0"), signal.SIGTERM, times=2)
        self.assertEqual((status, self.state()), (1, []))
        self.assertLess(time.monotonic() - start, 2)

    def test_a_signal_after_the_last_command_changes_nothing(self):
        text = "iface t0 inet manual\n up echo ready; sleep 0.5\n"
        status, _ = self.stop(self.start(IFUP, text, "t0"), signal.SIGTERM)
        self.assertEqual((status, self.state()), (0, ["t0=t0"]))

    def test_a_failure_leaves_an_interface_configured_that_was(self):
        up, down = "iface t0 inet manual\n", "iface t0 inet manual\n up false\n up echo more\n"
        self.assertEqual(self.go(IFUP, down, "--force", "t0"), (1, "ifup: failed to bring up t0\n"))
        self.assertEqual(self.go(IFUP, up, "t0"), (0, ""))
        self.assertEqual(self.go(IFUP, down, "--force", "t0"), (0, ""))
        self.assertEqual(self.state(), ["t0=t0"])

    def test_a_signal_stops_ifdown(self):
        text = "iface t0 inet manual\n down echo ready; sleep 0.5\n post-down echo more\niface t1 inet manual\n"
        self.go(IFUP, text, "t0", "t1")
        got = self.stop(self.start(IFDOWN, text, "t0", "t1"), signal.SIGTERM)
        self.assertEqual(got, (1, "Got signal Terminated, terminating...\n"))
        self.assertEqual(self.state(), ["t1=t1"])

    def test_the_hook_of_a_vlan_does_not_wait_for_its_parent(self):
        text = "iface t0 inet manual\niface t0.5 inet manual\n" \
               f" post-down {IFDOWN} -i {self.work}/interfaces --state-dir={self.work}/state t0\n"
        self.assertEqual(self.go(IFUP, text, "t0", "t0.5"), (0, ""))
        status, out = self.go(IFDOWN, text, "t0")
        self.assertIn("recursion detected for interface t0 in parent-lock phase\n", out)
        self.assertEqual((status, self.state()), (0, []))

    def test_a_mapping_script_that_reads_nothing(self):
        script = self.work / "script"
        script.write_text("#!/bin/sh\necho known\n")
        script.chmod(0o755)
        lines = " map a line of the mapping\n" * 20000
        text = f"mapping t0\n script {script}\n{lines}iface known inet manual\n"
        self.assertEqual(self.go(IFUP, text, "t0"), (0, ""))
        self.assertEqual(self.state(), ["t0=known"])

    def test_a_setting_that_the_kernel_refuses(self):
        # No interface can have an MTU of 1 for IPv6, or one of 34 bits. sysctl
        # refuses the one, and ip the other.
        for mtu, said in (("1", "sysctl: "), ("9999999999", "mtu")):
            with self.subTest(mtu=mtu):
                status, out = self.go(IFUP, f"iface lo inet6 manual\n mtu {mtu}\n", "--force", "lo")
                self.assertIn(said, out)
                self.assertEqual((status, self.state()), (0, ["lo=lo"]))

    def test_a_list_that_cannot_be_written(self):
        # A directory is in the way.
        (self.work / "state/ifstate").mkdir()
        text = "iface t0 inet manual\n up echo ran\n"
        for _ in range(2):
            status, out = self.go(IFUP, text, "t0")
            self.assertEqual(status, 1)
            self.assertIn("failed to record the state", out)

    def test_a_list_that_cannot_be_read(self):
        text = "iface t0 inet manual\n"
        (self.work / "state/ifstate").mkdir()
        said = f": failed to open statefile {self.work}/state/ifstate: Is a directory\n"
        self.assertEqual(self.go(IFQUERY, text, "--state"), (1, "ifquery" + said))
        self.assertEqual(self.go(IFDOWN, text, "-a"), (1, "ifdown" + said))
        (self.work / "state/ifstate").rmdir()
        (self.work / "state/ifstate.t0").mkdir()
        said = f"ifquery: failed to open statefile {self.work}/state/ifstate.t0: Is a directory\n"
        self.assertEqual(self.go(IFQUERY, text, "--state", "t0"), (1, said))
        (self.work / "state/ifstate").write_text("t0=t0\n")
        self.assertEqual(self.go(IFQUERY, text, "--state"), (1, said))

    def test_a_state_that_cannot_be_read(self):
        """Only an interface that it may concern stays up."""
        text = "iface t0 inet manual\niface other inet manual\n"
        record = self.work / "state"
        for unread, args, status in (("other", ["t0"], 0), ("other", ["-X", "other", "-a"], 0), ("other", ["-a"], 1),
                                     ("other", ["-a", "-n"], 1),
                                     ("t0.5", ["-X", "t0.5", "t0"], 0), ("t0.5", ["t0"], 1)):
            with self.subTest(unread=unread, args=args):
                (record / "ifstate").write_text(f"t0=t0\n{unread}={unread}\n")
                (record / "ifstate.t0").write_text("t0\n")
                (record / f"ifstate.{unread}").mkdir()
                got, out = self.go(IFDOWN, text, *args)
                self.assertEqual(got, status, out)
                self.assertEqual(f"ifstate.{unread}" in out, status == 1, out)
                self.assertEqual("t0=t0" in self.state(), "-n" in args or args == ["t0"] and status == 1)
                (record / f"ifstate.{unread}").rmdir()


if __name__ == "__main__":
    unittest.main()
