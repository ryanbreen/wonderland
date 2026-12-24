"""breplay and bcapture build from this repository alone."""

import json
import os
from pathlib import Path
import re
import subprocess
import unittest


ROOT = Path(__file__).resolve().parents[1]
INCLUDE = re.compile(r'\binclude(?:_str|_bytes)?!\s*\(\s*"([^"]+)"|#\[path\s*=\s*"([^"]+)"\]')


class StandaloneToolsTest(unittest.TestCase):
    def test_packages_and_included_files_are_in_the_repository(self):
        tools = sorted(lock.parent for lock in ROOT.glob("tools/*/Cargo.lock"))
        self.assertIn(ROOT / "tools/breplay", tools)
        self.assertIn(ROOT / "tools/bcapture", tools)
        for tool in tools:
            with self.subTest(tool.name):
                data = json.loads(subprocess.check_output(
                    ["cargo", "metadata", "--format-version", "1", "--locked"], cwd=tool))
                # bcapture takes a few packages from crates.io. The rest are paths.
                packages = [Path(p["manifest_path"]).parent for p in data["packages"]
                            if p["source"] is None]
                self.assertEqual([p for p in packages if not p.is_relative_to(ROOT)], [])
                outside = [
                    (str(source.relative_to(ROOT)), match[1] or match[2])
                    for package in packages for source in sorted(package.glob("src/**/*.rs"))
                    for match in INCLUDE.finditer(source.read_text(encoding="utf-8"))
                    if not Path(os.path.normpath(source.parent / (match[1] or match[2])))
                    .is_relative_to(ROOT)]
                self.assertEqual(outside, [])


if __name__ == "__main__":
    unittest.main()
