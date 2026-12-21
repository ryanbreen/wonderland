"""Check the CI workflows: actions pinned by commit, a read-only token, and no secrets."""
import re
from pathlib import Path
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github/workflows"
PINNED = re.compile(r"^\s*(?:-\s+)?uses: [\w.-]+/[\w./-]+@[0-9a-f]{40} # v\d+\.\d+\.\d+$")


class CiPinsTest(unittest.TestCase):
    def workflows(self):
        found = sorted(WORKFLOWS.glob("*.y*ml"))
        self.assertTrue(found, "no workflow files")
        return [(path.name, path.read_text(encoding="utf-8")) for path in found]

    def test_every_action_is_pinned_by_commit(self):
        for name, text in self.workflows():
            uses = [line for line in text.splitlines() if "uses:" in line]
            for line in uses:
                self.assertRegex(line, PINNED, f"{name}: {line.strip()}")

    def test_token_is_read_only_and_no_secret_is_used(self):
        for name, text in self.workflows():
            self.assertRegex(text, r"(?m)^permissions:\n  contents: read$", name)
            self.assertNotRegex(text, r"(?i)secrets\.|pull_request_target|:\s*write\b", name)

    def test_checkout_keeps_no_credentials(self):
        for name, text in self.workflows():
            lines = text.splitlines()
            for index, line in enumerate(lines):
                if "actions/checkout@" in line:
                    self.assertIn("persist-credentials: false", "\n".join(lines[index:index + 4]),
                                  name)

    def test_toolchain_is_the_pinned_nightly(self):
        pin = tomllib.loads((ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))
        self.assertRegex(pin["toolchain"]["channel"], r"^nightly-\d{4}-\d{2}-\d{2}$")
        for name, text in self.workflows():
            self.assertNotRegex(text, r"rustup (?:default|toolchain install) \S", name)


if __name__ == "__main__":
    unittest.main()
