import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))

import translations

# The same text as in the tests of userland/crates/bu-messages/src/help.rs, which takes it apart alike.
HELP = """Usage: list [OPTION]... [FILE]...
       list --all
Show files. The default is the folder
that you are in.

  -a, --all       Show all of them, also those with a name
                  that begins with a period
  -l              Show details
  --help, --version
  -x
      Do nothing at all, and
      say so

With -a, more is shown.
"""


class TranslationsTest(unittest.TestCase):
    def test_help_is_taken_apart_as_the_programs_do_it(self):
        self.assertEqual(translations.parts_of_help(HELP), [
            "Usage:", "OPTION", "FILE",
            "Show files. The default is the folder that you are in.",
            "Show all of them, also those with a name that begins with a period",
            "Show details", "Do nothing at all, and say so", "With -a, more is shown.",
        ])

    def entries(self, *pairs):
        with tempfile.TemporaryDirectory() as folder:
            text = "".join(f'msgid "{one}"\nmsgstr "{other}"\n\n' for one, other in pairs)
            Path(folder, "a.po").write_text(text, encoding="utf-8")
            return translations.language(Path(folder))

    def test_parts_have_to_be_those_of_the_message(self):
        entries, wrong = self.entries(
            ("%s is in %s", "in %2$s ist %1$s"), ("read %s", "%s lesen"), ("still to do %s", ""))
        self.assertEqual((len(entries), wrong), (3, []))
        for message, text in [("%s: %d", "%s: %s"), ("%s", "nothing"), ("one", "%s"), ("%s %s", "%1$s %s"),
                              ("plain", r"two\nlines")]:
            self.assertEqual(len(self.entries((message, text))[1]), 1, message)


if __name__ == "__main__":
    unittest.main()
