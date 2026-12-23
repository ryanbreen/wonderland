"""bu holds every command package of the workspace, and its generated files are current."""

import importlib.util
from pathlib import Path
import subprocess
import sys
import unittest


CRATES = Path(__file__).resolve().parents[1] / "userland/crates"


def generator():
    spec = importlib.util.spec_from_file_location("bu_generate", CRATES / "bu/generate.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class BuTable(unittest.TestCase):
    def test_every_command_package_is_in_bu_on_every_host(self):
        module = generator()
        rows = module.TABLE.read_text().splitlines()
        self.assertEqual([row for row in rows if "cfg" in row], [])
        names = {row.split('"')[1] for row in rows if row.startswith('    ("')}
        self.assertEqual(module.packages() - names, set())

    def test_a_package_missing_from_bu_is_refused(self):
        module = generator()
        packages = module.packages()
        module.agree(packages, packages, packages)
        for core, dependencies in [(packages - {"cron"}, packages), (packages, packages - {"cron"})]:
            with self.assertRaisesRegex(SystemExit, "cron"):
                module.agree(packages, core, dependencies)

    def test_generated_files_are_current(self):
        for name in ("bu", "bu-versions"):
            with self.subTest(name=name):
                subprocess.run([sys.executable, CRATES / name / "generate.py", "--check"], check=True)


if __name__ == "__main__":
    unittest.main()
