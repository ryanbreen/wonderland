"""Named network namespaces, in network and mount namespaces of their own.

Run it as root on Linux, with unshare(1), mount(8), and findmnt(8). IP can name
another program, such as the original: every case passes with iproute2 6.15.0.
"""

import os
from pathlib import Path
import subprocess
import sys
import unittest


IP = os.environ.get("IP") or str(Path(__file__).resolve().parents[2] / "target/debug/ip")
FILES = Path("/etc/netns")


def ip(*args, data=""):
    got = subprocess.run([IP, *args], input=data, capture_output=True, text=True, timeout=10)
    return got.returncode, got.stdout, got.stderr


class Names(unittest.TestCase):
    def good(self, *args, data=""):
        status, out, err = ip(*args, data=data)
        self.assertEqual((status, err), (0, ""), args)
        return out

    def setUp(self):
        for name in ("one", "two"):
            self.good("netns", "add", name)

    def tearDown(self):
        self.good("-all", "netns", "delete")
        self.assertEqual(self.good("netns"), "")

    def test_two_addresses_leave_none_for_a_broadcast(self):
        for text in ("10.1.0.3/32 brd +", "10.1.0.4/31 brd +", "10.1.0.6/31 brd -", "10.1.0.9/30 brd +"):
            self.good("-n", "one", "address", "add", *text.split(), "dev", "lo")
        rows = self.good("-n", "one", "-o", "-4", "address", "show", "dev", "lo").splitlines()
        shown = [" ".join(row.split()[3:-4]) for row in rows]
        self.assertIn("10.1.0.3/32 scope global", " | ".join(shown))
        self.assertNotIn("10.1.0.5", " ".join(shown))
        self.assertEqual([row for row in shown if "brd" in row], [row for row in shown if "brd 10.1.0.11 " in row])

    def test_a_list_has_the_numbers(self):
        self.good("netns", "set", "one", "5")
        self.assertEqual(sorted(self.good("netns").splitlines()), ["one (id: 5)", "two"])
        # The kernel takes a moment to forget the namespaces of an earlier test.
        numbers = self.good("netns", "list-id").splitlines()
        self.assertIn("nsid 5 (iproute2 netns name: one)", numbers)
        self.assertEqual(self.good("-j", "netns", "list-id", "nsid", "5"), '[{"nsid":5,"name":"one"}]\n')
        got = ip("netns", "set", "two", "5")
        self.assertEqual(got, (2, "", "Error: The specified nsid is already used.\n"))
        # What the namespace with number 5 calls the others.
        self.good("-n", "one", "netns", "set", "two", "7")
        self.good("netns", "set", "two", "6")
        want = "nsid 7 current-nsid 6 (iproute2 netns name: two)\n"
        self.assertEqual(self.good("netns", "list-id", "target-nsid", "5"), want)

    def test_names_made_at_once_share_one_mount(self):
        # In mounts of its own, where no name has been made yet.
        text = 'mounts() { grep -c " /run/netns " /proc/self/mountinfo; }; mount -t tmpfs none /run; before=$(mounts); ' \
               'for n in 1 2 3 4; do "$0" netns add n$n & done; wait; echo $(($(mounts) - before)); "$0" netns list | wc -l'
        for _ in range(40):
            got = subprocess.run(["unshare", "-m", "sh", "-c", text, IP], capture_output=True, text=True, timeout=10)
            self.assertEqual((got.stdout.split(), got.stderr), (["1", "4"], ""))

    def test_tunnel_devices_are_those_of_the_namespace(self):
        # No files in /etc/netns are needed for it, and a batch is no different.
        self.good("tuntap", "add", "here0", "mode", "tap")
        try:
            self.good("-n", "one", "tuntap", "add", "there0", "mode", "tun")
            want = "there0: tun persist\n"
            self.assertEqual(self.good("-n", "one", "tuntap"), want)
            self.assertEqual(self.good("-n", "one", "-b", "-", data="tuntap\ntuntap show\n"), want * 2)
            self.assertEqual(self.good("tuntap"), "here0: tap persist\n")
        finally:
            self.good("tuntap", "del", "here0", "mode", "tap")

    def test_a_command_runs_inside(self):
        self.assertEqual(self.good("netns", "exec", "one", IP, "netns", "identify"), "one\n")
        self.assertEqual(self.good("-n", "one", "netns", "identify"), "one\n")
        self.assertEqual(ip("netns", "exec", "one", "sh", "-c", "exit 7"), (7, "", ""))
        self.assertEqual(self.good("netns", "exec", "one", "cat", data="in\n"), "in\n")
        got = ip("netns", "exec", "one", "/nosuch")
        self.assertEqual(got, (1, "", 'exec of "/nosuch" failed: No such file or directory\n'))
        # This process stays where it was.
        self.assertEqual(self.good("netns", "identify"), "\n")
        self.assertEqual(self.good("netns", "identify", str(os.getpid())), "\n")

    def test_a_command_sees_the_devices_and_files_of_its_namespace(self):
        self.good("-n", "one", "link", "add", "d0", "type", "dummy")
        self.assertIn("d0", self.good("netns", "exec", "one", "ls", "/sys/class/net").split())
        self.assertNotIn("d0", os.listdir("/sys/class/net"))
        (FILES / "one").mkdir()
        (FILES / "one/hosts").write_text("127.5.0.1 inside\n")
        before = Path("/etc/hosts").read_text()
        self.assertEqual(self.good("netns", "exec", "one", "cat", "/etc/hosts"), "127.5.0.1 inside\n")
        self.good("-n", "one", "addr", "add", "127.5.0.1/24", "dev", "d0")
        self.assertIn(" inside/24 ", self.good("-n", "one", "-r", "addr", "show", "d0"))
        self.assertEqual(Path("/etc/hosts").read_text(), before)

        (FILES / "one/nosuch").write_text("")
        status, out, err = ip("netns", "exec", "one", "echo", "on")
        want = "Bind /etc/netns/one/nosuch -> /etc/nosuch failed: No such file or directory\n"
        self.assertEqual((status, out, err), (0, "on\n", want))
        for name in ("hosts", "nosuch"):
            (FILES / "one" / name).unlink()
        (FILES / "one").rmdir()

    def test_every_namespace_in_turn(self):
        out = self.good("-all", "netns", "exec", "sh", "-c", "echo here; exit 3")

        self.assertEqual(sorted(out.split()), ["here", "here", "netns:", "netns:", "one", "two"])

    def test_a_batch_comes_back(self):
        lines = "netns exec one true\nnetns identify\nnetns exec one false\nnetns identify\n"
        self.assertEqual(ip("-b", "-", data=lines), (1, "\n", "Command failed -:3\n"))
        got = ip("-force", "-b", "-", data=lines + "netns exec nosuch true\nnetns identify\n")
        no = 'Cannot open network namespace "nosuch": No such file or directory\n'
        self.assertEqual(got, (1, "\n\n\n", f"Command failed -:3\n{no}Command failed -:5\n"))
        lines = "netns add three\nnetns exec three true\nnetns delete three\n"
        self.assertEqual(self.good("-b", "-", data=lines), "")

    def test_processes(self):
        command = [IP, "netns", "exec", "one", "sh", "-c", "echo; read line"]
        with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as inside:
            inside.stdout.readline()
            self.assertEqual(self.good("netns", "pids", "one"), f"{inside.pid}\n")
            self.assertEqual(self.good("netns", "identify", str(inside.pid)), "one\n")
            self.good("netns", "attach", "again", str(inside.pid))
            inside.communicate(b"\n")
        # The name keeps what the process was in.
        self.good("-n", "again", "link", "show", "lo")
        self.assertEqual(self.good("netns", "pids", "one"), "")

    def test_a_link_names_the_namespace_of_its_peer(self):
        self.good("link", "add", "v0", "type", "veth", "peer", "name", "v1", "netns", "one")
        self.assertTrue(self.good("link", "show", "v0").endswith(" link-netns one\n"))
        self.good("-n", "one", "link", "set", "v1", "netns", "two")
        self.assertTrue(self.good("link", "show", "v0").endswith(" link-netns two\n"))
        self.good("link", "delete", "v0")

    def test_a_name_stays_in_its_directory(self):
        victim = Path("/run/victim")
        victim.write_text("")
        for words in (["delete"], ["add"], ["pids"], ["exec"]):
            got = ip("netns", *words, "../victim", "true")
            self.assertEqual(got, (255, "", 'Invalid netns name "../victim"\n'))
        self.assertTrue(victim.exists())
        got = ip("-n", "/run/netns/one", "link")
        no = 'Cannot open network namespace "/run/netns/one": No such file or directory\n'
        self.assertEqual(got, (255, "", no))

    def test_a_name_that_is_taken_stays(self):
        got = ip("netns", "add", "one")
        self.assertEqual(got, (1, "", 'Cannot create namespace file "/run/netns/one": File exists\n'))
        self.good("-n", "one", "link", "show", "lo")

    def test_a_user_changes_nothing(self):
        def user(*args):
            got = subprocess.run([IP, *args], capture_output=True, text=True, timeout=10, user=1000)
            return got.returncode, got.stdout, got.stderr

        no = 'setting the network namespace "one" failed: Operation not permitted\n'
        self.assertEqual(user("netns", "exec", "one", "true"), (255, "", no))
        no = 'Cannot remove namespace file "/run/netns/one": Permission denied\n'
        self.assertEqual(user("netns", "delete", "one"), (1, "", no))
        no = "mount --make-shared /run/netns failed: Operation not permitted\n"
        self.assertEqual(user("netns", "add", "three"), (1, "", no))


if __name__ == "__main__":
    if os.environ.get("NETNS_TEST") != "inside":
        # A mount namespace of its own keeps these names from everyone else.
        os.environ["NETNS_TEST"] = "inside"
        inside = ["unshare", "--net", "--mount", sys.executable, *sys.argv]
        os.execvp(inside[0], inside)
    for at in ("/run", "/sys", "/etc/netns"):
        Path(at).mkdir(exist_ok=True)
        kind = "sysfs" if at == "/sys" else "tmpfs"
        subprocess.run(["mount", "-t", kind, "none", at], check=True)
    unittest.main()
