"""Stage man(7) pages and their whatis index for an image: install.py DESTINATION [MORE_PAGES]..."""
from pathlib import Path
import sys


def install(folders, destination):
    # Local authoring convention: one plain "name \- description" line
    # after .SH NAME. Reject mistakes here instead of shipping stale entries.
    # A page that is one ".so" line is another name for the page that it leads to.
    entries = []
    for page in sorted(page for pages in folders for page in pages.glob("man*/*")):
        name, section = page.name.rsplit(".", 1)
        data = page.read_bytes()
        source, own = page, data
        if data.startswith(b".so "):
            source = page.parents[1] / data[4:].decode().strip()
            if source.parent.name != page.parent.name or not source.is_file():
                raise ValueError(f"{page}: leads to no page of its section")
            own = source.read_bytes()
        named = source.name.rsplit(".", 1)[0]
        lines = own.splitlines()
        try:
            title = lines[lines.index(b".SH NAME") + 1]
        except (ValueError, IndexError):
            raise ValueError(f"{page}: missing NAME line") from None
        key, _, summary = title.partition(br" \- ")
        if (page.parent.name != "man" + section or key != named.encode()
                or not summary.strip() or b"\t" in title or b"\\" in summary):
            raise ValueError(f"{page}: expected plain NAME line for {name}({section})")
        output = destination / page.parent.name / page.name
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_bytes(data)
        entries.append(b"\t".join((name.encode(), section.encode(), summary)) + b"\n")
    if not entries:
        raise ValueError("no manual pages")
    (destination / "whatis").write_bytes(b"".join(sorted(entries)))


if __name__ == "__main__":
    if "--help" in sys.argv[1:]:
        print(__doc__)
        sys.exit()
    if len(sys.argv) < 2 or sys.argv[1].startswith("-"):
        sys.exit(__doc__)
    install([Path(__file__).with_name("pages"), *map(Path, sys.argv[2:])], Path(sys.argv[1]))
