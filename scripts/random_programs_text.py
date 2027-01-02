"""The folders and the programs of random-programs.py, each made from a seed.

A program is made from templates. ‹a¦b¦c› is one of a, b, and c, ‹2-9› is a number, and ‹name› is what G says for the
name. An entry that stands several times is taken more often. What a person would write is what most of them say.
"""
import base64, functools, gzip, json, random, re

KINDS = ("pipe", "pipe", "pipe", "pipe", "script", "script", "script", "script", "awk", "sed", "jq")
G = {}


# ---------------------------------------------------------------- templates
@functools.lru_cache(None)
def parse(template):
    parts, options, stack = [], None, []
    for piece in re.split("([‹¦›])", template.replace("⏎", "\n")):
        if piece == "‹":
            stack.append((parts, options))
            parts, options = [], []
        elif piece == "¦" and stack:
            options.append(parts)
            parts = []
        elif piece == "›":
            options.append(parts)
            (parts, above), done = stack.pop(), options
            parts.append(tuple(done))
            options = above
        elif piece:
            parts.append(piece)
    return parts


def x(r, template):
    return fill(r, parse(template))


def fill(r, parts):
    out = []
    for p in parts:
        if isinstance(p, str):
            out.append(p)
        elif len(p) == 1 and len(p[0]) == 1 and isinstance(p[0][0], str):
            name = p[0][0]
            g = G.get(name)
            if g is None:
                low, high = name.rsplit("-", 1)
                out.append(str(r.randint(int(low), int(high))))
            else:
                out.append(x(r, r.choice(g)) if isinstance(g, list) else x(r, g) if isinstance(g, str) else g(r))
        else:
            out.append(fill(r, r.choice(p)))
    return "".join(out)


def lines_of(text):
    """Weighted templates, one in a line: `3 TEXT` stands three times."""
    out = []
    for l in text.strip("\n").split("\n"):
        m = re.match(r"(\d+) (.*)", l)
        out += [m[2]] * int(m[1]) if m else []
    return out


# ---------------------------------------------------------------- the folders
WORDS = "the of and a to in is you that it he was for on are as with his they I at be this have from or one had by word but not what all were we when your can said there use an each which she do how their if will up other about out many then them these so some her would make like him into time has look two more write go see number no way could people my than first water been call who oil its now find long down day did get come made may part error warning server user Apple apple banana Zebra zebra".split()
NAMES = "Alice Bob Carol Dave Erin Frank Grace Heidi Ivan Judy Mallory Niaj Olivia Peggy Rupert Sybil Trent Victor Walter Zoë José Müller Ødegård Łukasz".split()
CITIES = ["Boston", "New York", "São Paulo", "Zürich", "Oslo", "Paris", "Tōkyō", "Reykjavík", "Austin", "San José"]
LANGS = ["Ελληνικά κείμενα εδώ", "Привет, мир", "日本語のテキスト", "中文字符測試", "한국어 문장", "שלום עולם", "مرحبا بالعالم", "naïve café déjà vu", "Straße ÄÖÜ ß", "e\u0301te\u0301 combining", "emoji 😀 👩‍👩‍👧 🇳🇴", "ＦＵＬＬ width", "İstanbul ıssız", "ﬁ ligature ½ ²"]
PATHS = "/ /index.html /about /login /api/users /api/users/42 /img/logo.png /static/app.js /search?q=a+b /docs/a%20b.html /admin /feed.xml /api/orders?id=7&x=1".split()
AGENTS = ["Mozilla/5.0 (X11; Linux x86_64) Firefox/120.0", "curl/8.14.1", "Googlebot/2.1", "-", "Wget/1.25"]
MODULES = "auth db http cache worker mail".split()
MONTHS = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split()


@functools.lru_cache(3)
def folder(seed):
    r, out = random.Random(f"folder {seed}"), []
    clock = lambda: 1.6e9 + r.randrange(10**8)

    def f(name, data, mode=0o644):
        data = "\n".join(data) + "\n" if isinstance(data, list) else data
        out.append(("f", name, data.encode() if isinstance(data, str) else data, float(int(clock())), mode))

    def d(name, mode=0o755):
        out.append(("d", name, None, float(int(clock())), mode))
    ip = lambda: f"{r.choice((10, 192, 203))}.{r.randrange(3)}.{r.randrange(4)}.{r.randrange(1, 30)}"
    words = lambda a, b: " ".join(r.choice(WORDS) for _ in range(r.randint(a, b)))
    n = r.choice((30, 60, 120, 400))

    def access(n):
        t = 0
        for _ in range(n):
            t += r.randrange(400)
            size = "-" if r.random() < 0.06 else r.choice((0, 7, 512, 1024, 4096)) if r.random() < 0.4 else r.randrange(10**5)
            yield f'{ip()} - {r.choice(("-", "-", "-", "alice", "bob"))} [{1 + t // 86400:02}/Mar/2024:{t // 3600 % 24:02}:{t // 60 % 60:02}:{t % 60:02} +0000] "{r.choice(("GET", "GET", "GET", "POST", "HEAD", "PUT"))} {r.choice(PATHS)} HTTP/1.1" {r.choice((200, 200, 200, 200, 301, 304, 404, 404, 403, 500, 502))} {size} "-" "{r.choice(AGENTS)}"'

    def app(n):
        t = 0
        for _ in range(n):
            t += r.randrange(300)
            yield f"2024-03-{1 + t // 86400:02} {t // 3600 % 24:02}:{t // 60 % 60:02}:{t % 60:02},{r.randrange(1000):03} {r.choice(('INFO', 'INFO', 'INFO', 'DEBUG', 'WARN', 'ERROR'))} [{r.choice(MODULES)}] {r.choice(('user=%s login ok', 'request took %s ms', 'connection to 10.0.0.%s failed: timed out', 'cache miss for key \"k%s\"', 'retry %s of 5', 'job %s done in 0.25s')) % r.randrange(1, 99)}"
            if r.random() < 0.05:
                yield "    at com.example.Main.run(Main.java:%d)" % r.randrange(999)
    f("access.log", list(access(n * 2)))
    d("logs")
    f("logs/app.log", list(app(n)))
    f("logs/app.log.1", list(app(n // 2)))
    f("logs/old.log.gz", gzip.compress(("\n".join(access(20)) + "\n").encode(), mtime=0))
    d("etc")
    users = [(u.lower(), 1000 + i) for i, u in enumerate(NAMES[:r.choice((6, 12, 19))])]
    f("etc/passwd", [f"{u}:x:{i}:{i}:{d}:{h}:{s}" for u, i, d, h, s in [("root", 0, "root", "/root", "/bin/bash"), ("daemon", 1, "daemon", "/usr/sbin", "/usr/sbin/nologin"), ("www-data", 33, "www-data", "/var/www", "/usr/sbin/nologin")] + [(u, i, r.choice((u.title() + " Smith,,,", "", u.title())), "/home/" + u, r.choice(("/bin/bash", "/bin/bash", "/bin/sh", "/usr/bin/zsh", "/bin/false"))) for u, i in users]])
    f("etc/group", [f"{g}:x:{i}:{','.join(u for u, _ in users if r.random() < 0.3)}" for g, i in (("root", 0), ("adm", 4), ("sudo", 27), ("users", 100), ("docker", 999))])
    f("etc/app.conf", f"# settings\n[server]\nhost = localhost\nport={r.randrange(1000, 9999)}\n\n; old\n[client]\n  name =  {r.choice(NAMES)} \npath=/usr/local/bin:/usr/bin\nempty=\nquoted=\"a b  c\"\n")
    f("etc/.env", f"DB_HOST=localhost\nDB_PASS='p@ss w0rd$'\nDEBUG=1\nexport NAME=\"{r.choice(NAMES)}\"\n")
    d("data")
    items = ["widget", "gadget", "bolt M4", "nut", "câble", "screw, long", "tape 1/2\""]
    quote = lambda s: '"' + s.replace('"', '""') + '"' if re.search('[,"]', s) else s
    f("data/sales.csv", ["date,region,item,qty,price"] + [f"2024-{r.randint(1, 12):02}-{r.randint(1, 28):02},{r.choice(('north', 'south', 'east', 'West', ''))},{quote(r.choice(items))},{r.randrange(1, 50)},{r.randrange(10**4) / 100:.2f}" for _ in range(n)])
    f("data/few.csv", out[-1][2].decode().split("\n")[:r.randint(5, 14)])
    f("data/people.csv", "\r\n".join(["id,name,city,email"] + [f"{i},{r.choice(NAMES)},{r.choice(CITIES)},u{i}@example.{r.choice(('com', 'org'))}" for i in range(1, 15)]) + "\r\n")
    f("data/stock.tsv", ["sku\tname\tcount\tcost"] + [f"{r.choice('ABC')}-{r.randrange(1000):03}\t{r.choice(items)}\t{r.randrange(500)}\t{r.choice(('', '1.5', '20', '3.25', '100'))}" for _ in range(12)])
    people = [{"id": i, "name": r.choice(NAMES), "email": f"u{i}@example.com", "age": r.choice((None, 17, 25, 31, 42, 64)), "active": r.random() < 0.6, "score": r.choice((0, 1.5, 88.25, 100, -3, 1e3)), "tags": r.sample(("admin", "dev", "ops", "été", "new user"), r.randrange(4)), "address": {"city": r.choice(CITIES), "zip": f"{r.randrange(99999):05}"}, "joined": f"20{r.randint(18, 24)}-{r.randint(1, 12):02}-{r.randint(1, 28):02}T{r.randrange(24):02}:30:00Z"} for i in range(1, r.choice((4, 9, 30)))]
    f("data/users.json", json.dumps(people, indent=2, ensure_ascii=r.random() < 0.5) + "\n")
    f("data/events.jsonl", [json.dumps({"ts": 1709251200 + i * r.randrange(1, 9000), "type": r.choice(("click", "view", "buy")), "user": r.randrange(1, 9), **({"amount": r.randrange(1, 10**4) / 100} if r.random() < 0.5 else {}), **({"meta": {"ref": r.choice((None, "ad", "mail")), "n": [1, 2, [3]]}} if r.random() < 0.3 else {})}) for i in range(n // 2)])
    f("data/config.json", json.dumps({"name": "app", "version": "1.10.2", "debug": False, "ports": [80, 443, 8080], "db": {"host": "localhost", "opts": {"ssl": True, "timeout": 2.50}}, "limits": {"cpu": 0.5, "mem": "512M", "big": 12345678901234567890}, "empty": {}, "list": [], "nothing": None, "text": "a\tb\n\"q\" \u00e9 \\ /"}))
    d("mail")
    f("mail/inbox", "\n".join(f"From u{i}@example.com Mon Mar  {i % 9 + 1} 10:{i:02}:00 2024\nFrom: {r.choice(NAMES)} <u{i}@example.com>\nTo: list@example.org\nSubject: {r.choice(('Re: ', '', 'Fwd: '))}{words(1, 6)}\nDate: Mon, {i % 9 + 1} Mar 2024 10:{i:02}:00 +0100\n\n{words(5, 40)}\n> {words(3, 12)}\n>From here\n-- \n{r.choice(NAMES)}\n" for i in range(r.randint(3, 9))))
    d("src")
    d("src/lib")
    f("src/main.c", '#include <stdio.h>\n#include "util.h"\n\n/* entry\n * point */\nint main(int argc, char **argv)\n{\n\tint i;\n\tfor (i = 1; i < argc; i++) {\n\t\tif (argv[i][0] == \'-\')\n\t\t\tcontinue;   // TODO: options\n\t\tprintf("%s\\n", argv[i]);\n\t}\n\treturn add(0, 0);\n}\n')
    f("src/util.c", '#include "util.h"\n\nint add(int a, int b)\n{\n    return a + b;\n}\n\nstatic int unused(void) { return 0; }  \n/* FIXME */\n')
    f("src/util.h", "#ifndef UTIL_H\n#define UTIL_H\nint add(int a, int b);\n#endif\n")
    f("src/app.py", "#!/usr/bin/env python3\nimport os, sys\n\ndef main():\n    # TODO: tidy\n    for a in sys.argv[1:]:\n        print(a.upper())\n\nif __name__ == '__main__':\n    main()", 0o755)
    f("src/Makefile", "CC ?= cc\nOBJS = main.o util.o\n\nall: prog\n\nprog: $(OBJS)\n\t$(CC) -o $@ $^\n\n%.o: %.c util.h\n\t$(CC) -c $<\n\n.PHONY: all clean\nclean:\n\trm -f prog $(OBJS)\n")
    f("src/lib/run.sh", "#!/bin/sh\nset -e\necho \"running $0 with $# arguments\"\nfor i in \"$@\"; do echo \"[$i]\"; done\n", 0o755)
    d("docs")
    f("docs/README.md", f"# Title\n\n{words(20, 60)}\n\n## Usage\n\n* one\n* two `code`\n\n1. {words(3, 9)}\n2. {words(3, 9)}\n\n```sh\nmake all\n```\n\n[link](http://example.com/a_b) and **bold**\n")
    f("docs/unicode.txt", r.sample(LANGS, r.randint(6, 14)))
    f("few.txt", [words(0, 7) for _ in range(r.randint(4, 9))])
    f("notes.txt", [words(0, 14) if r.random() < 0.85 else "" for _ in range(r.randint(8, 40))])
    f("long.txt", [words(60, 200), "", words(1, 3), "x" * r.choice((80, 500, 9000))])
    f("words.txt", [r.choice(WORDS + NAMES) for _ in range(n * 3)])
    f("numbers.txt", [str(r.choice((r.randrange(-50, 1000), r.randrange(1000), round(r.random() * 100, 2)))) for _ in range(n)])
    f("sizes.txt", [f"{r.choice(('1K', '23M', '1.5G', '512', '9.9K', '2T', '100M', '0'))}\t./{r.choice(WORDS)}/{r.choice(WORDS)}" for _ in range(15)])
    f("versions.txt", [f"pkg-{r.randrange(3)}.{r.randrange(12)}.{r.randrange(12)}{r.choice(('', '-rc1', '~beta', '+deb1', 'a'))}" for _ in range(14)])
    f("dates.txt", [f"{r.choice(MONTHS)} {r.randint(1, 28):2} {r.randrange(24):02}:{r.randrange(60):02}:00 host{r.randrange(4)} {r.choice(('sshd', 'cron', 'kernel'))}[{r.randrange(99, 9999)}]: {words(2, 7)}" for _ in range(n)])
    f("table.txt", ["NAME       CPU  MEM    STATE"] + [f"{r.choice(NAMES).lower():<10} {r.randrange(100):>3}  {r.randrange(9999):>5}  {r.choice(('run', 'sleep', 'stop'))}" for _ in range(14)])
    for name in ("left.txt", "right.txt"):
        f(name, [f"{k} {r.choice(WORDS)} {r.randrange(99)}" for k in sorted({f"k{r.randrange(40):02}" for _ in range(20)})])
    f("empty.txt", "")
    f("nonl.txt", "first line\nsecond line\nno newline at the end")
    f("crlf.txt", "one\r\ntwo words\r\n\r\nthree\r\n")
    f("tabs.txt", "a\tb\tc\n\tindented\n  two  spaces\t \nx\t\ty\ntrail  \n\n\n\nend\n")
    f("bytes.bin", bytes(r.randrange(256) for _ in range(300)) + b"\0text in here\0more text\0\n")
    f("latin1.txt", "caf\xe9 na\xefve\nplain\n\xfcber\n".encode("latin-1"))
    f("my notes.txt", [words(2, 9) for _ in range(5)])
    f("-dash.txt", "dash file\nsecond\n")
    f("café.txt", "un café\ndeux\n")
    f("it's.txt", "quote\n")
    f("a[1].txt", "bracket\n")
    f(".hidden", "secret word\n")
    f("run me.sh", "#!/bin/sh\necho \"me: $*\"\nexit 3\n", 0o755)
    d("My Documents")
    f("My Documents/résumé 2024.txt", "Work\nSchool\n")
    f("My Documents/list (copy).txt", [r.choice(WORDS) for _ in range(6)])
    f("My Documents/日本語.txt", "こんにちは\n")
    d("pics")
    for i in range(1, r.choice((4, 12))):
        f(f"pics/IMG_{i:04}.JPG" if r.random() < 0.7 else f"pics/img{i}.png", bytes(r.randrange(256) for _ in range(r.choice((0, 10, 2000)))))
    d("empty dir")
    d("out")
    out.append(("l", "link.txt", "notes.txt", 1.65e9))
    out.append(("l", "broken", "no/such/file", 1.65e9))
    out.append(("l", "current", "logs", 1.65e9))
    out.append(("h", "hard.txt", "words.txt"))
    if seed % 12 == 5:
        big = [l for _ in range(4) for l in access(4000)]
        f("big.log", big * r.choice((1, 2, 9)))
    return out


# ---------------------------------------------------------------- words of all the languages
G.update({
    "n": "‹1¦2¦3¦5¦10¦4¦20¦1-30›", "word": "‹the¦error¦user¦a¦apple¦water¦ERROR¦GET¦two words¦an¦or¦in›", "ext": "‹txt¦log¦c¦h¦json¦csv¦sh¦md¦py¦JPG¦gz›",
    "log": "‹access.log¦access.log¦access.log¦big.log›", "app": "‹logs/app.log¦logs/app.log¦logs/app.log.1¦logs/app.log logs/app.log.1›", "pw": "‹etc/passwd¦etc/passwd¦etc/group›",
    "csv": "data/‹sales¦sales¦people›.csv", "txt": "‹notes.txt¦notes.txt¦words.txt¦words.txt¦docs/README.md¦docs/unicode.txt¦long.txt¦nonl.txt¦crlf.txt¦tabs.txt¦'my notes.txt'¦./-dash.txt¦café.txt¦mail/inbox¦src/main.c¦table.txt¦dates.txt¦left.txt¦sizes.txt¦versions.txt¦etc/app.conf¦numbers.txt¦link.txt¦empty.txt¦data/stock.tsv¦\"it's.txt\"¦latin1.txt¦src/Makefile›",
    "file": "‹‹txt›¦‹txt›¦‹txt›¦‹log›¦‹app›¦‹pw›¦‹csv›¦nosuch.txt¦src¦bytes.bin›", "dir": "‹.¦.¦src¦logs¦data¦docs¦'My Documents'¦pics¦etc¦'empty dir'¦current/¦nosuch›",
    "bre": "‹‹word›¦^‹a¦t¦#¦1›¦[0-9][0-9]*$¦^$¦e.$¦[[:upper:]]\\{2,\\}¦\\(a\\)\\1¦\\<the\\>¦[^a-z ]¦a\\|b¦o\\+¦ERROR\\|WARN¦\\.txt$¦^.\\{3\\}$¦é¦\\bin\\b¦w\\w*›",
    "ere": "‹‹word›¦^(‹a¦the¦t›|‹b¦of¦1›)¦[0-9]+$¦^[[:space:]]*$¦(ERROR|WARN)¦[A-Z]{2,}¦(.)\\1¦\\b[a-z]{3}\\b¦^[^ ]+ [^ ]+$¦[aeiou]{2}¦([0-9]{1,3}\\.){3}[0-9]{1,3}¦ (4|5)[0-9]{2} ¦https?://[^ )]+¦^.{10,20}$¦[[:punct:]]+$¦é|ü¦\\w+@\\w+\\.com¦a?b*c›",
    "pcre": "‹\\d{3}¦(?i)error¦\\b(\\w)\\w*\\1\\b¦(?<=user=)\\d+¦^(?!#).*=¦\\s+$¦[^\\x00-\\x7F]¦\"[^\"]*\"¦(?<y>\\d{4})-(?&y)?¦\\d+(?= ms)¦\\p{Lu}\\w+¦.*\\K/¦(a|e)(?:x)?¦^\\S+›",
    "glob": "‹*.txt¦*.‹ext›¦*.log*¦[a-m]*¦*[0-9]*¦?????*¦*.[ch]¦IMG_*¦*é*¦* *¦.*¦*¦src/*›",
    "sort": "sort‹¦¦ -r¦ -n¦ -rn¦ -u¦ -f¦ -V¦ -h¦ -k2¦ -k2,2¦ -k2n¦ -k1,1 -k2,2nr¦ -nr -k‹1-4›¦ -b¦ -s -k1,1¦ -M¦ -d¦ -t. -k1,1n -k2,2n¦ -fu¦ -k3,3rn -k1¦ -g¦ -R --random-source=bytes.bin¦ -c¦ -t/ -k2¦ -k2.2,2.3›",
    "cutc": "-c‹1-3¦1¦5-¦-10¦2,4,6¦1-5,10-20›", "rep": "‹X¦[&]¦¦-¦_¦<&>¦\\\\n¦é¦&&¦ ›", "clr": "‹C¦C.UTF-8¦en_US.UTF-8›", "sum": "‹md5sum¦sha1sum¦sha256sum¦cksum¦sha512sum¦b2sum¦sum¦sha224sum -b¦md5sum --tag¦cksum -a sha256¦sum -s¦cksum -a crc›",
    "fmtnum": "‹%d¦%5d¦%05d¦%-5d|¦%x¦%o¦%+d¦%.2f¦%8.3f¦%e¦%g¦%s¦%10s¦%-10s|¦%.3s¦%c¦%%¦%i¦%#x¦% d¦%X¦%G¦%5.1f%%›",
    "dfmt": "‹%Y-%m-%d¦%F %T¦%s¦%a %b %e¦%j¦%d/%m/%y¦%A, %B %d¦%H:%M:%S.%3N¦%I:%M %p¦%U-%u¦%G-W%V¦%c¦%x %X¦%Z %z¦%-d.%-m.¦%y%m%d¦%N¦%^a¦%_H¦%D¦%R¦%r¦%C¦%h¦%q¦%:z›",
    "day": "‹2024-02-29¦2024-03-10 02:30¦2023-12-31 23:59:59¦@1709251200¦2024-03-01 +1 month¦2024-01-31 1 month¦2024-07-04 next friday¦2024-03-01 yesterday¦2024-06-01 12:00 UTC¦1970-01-01¦20240301¦Mar 1 2024¦2024-03-01T10:20:30Z¦2024-03-01 3 days ago¦2024-11-03 01:30 EDT¦bogus¦1 Apr 2024 noon¦2024-05-05 last monday›",
})

# ---------------------------------------------------------------- pipelines: what each kind of text is good for
SOURCES = {t: lines_of(s) for t, s in {
    "log": "4 cat ‹log›\n3 grep ‹¦-i¦-v¦-F¦-a› '‹404¦POST¦ 500 ¦bob¦GET /¦api›' ‹log›\n1 tail -n ‹20-90› ‹log›\n1 zcat logs/old.log.gz\n1 gzip -dc logs/old.log.gz\n1 head -n ‹5-60› ‹log›\n1 sed -n '‹1-9›,‹10-90›p' ‹log›",
    "app": "4 cat ‹app›\n3 grep -h‹¦i¦v¦w¦n¦c¦E› 'ERROR' ‹app›\n1 grep -‹A1¦B1¦C2¦A2 -n¦B2 --no-group-separator› WARN logs/app.log\n1 cat logs/app.log{,.1}\n1 tail -n +‹2-9› logs/app.log\n1 tac logs/app.log",
    "pw": "3 cat etc/passwd\n1 grep -v nologin etc/passwd\n1 cat etc/group\n1 getent passwd root\n1 sort -t: -k3n etc/passwd\n1 cat -- etc/passwd etc/group",
    "csv": "3 cat data/sales.csv\n2 tail -n +2 data/sales.csv\n1 sed 1d data/sales.csv\n1 tr -d '\\r' < data/people.csv\n1 cat data/people.csv",
    "words": "3 cat words.txt\n2 tr -s ‹' '¦'[:space:]'¦' \\t'› '\\n' < ‹notes.txt¦docs/README.md¦'my notes.txt'›\n1 grep -oE '‹\\w+¦[[:alpha:]]+¦[a-z]{4,}›' ‹txt›\n1 tr -cs 'A-Za-z' '\\n' < ‹txt›\n1 grep -o‹¦w¦i¦b¦n› '‹bre›' ‹txt›\n1 cut -d' ' -f1 ‹txt›\n1 printf '%s\\n' ‹word› b a \"c d\" *.txt\n1 awk '{for(i=1;i<=NF;i++)print $i}' ‹txt›\n1 fold -w‹1-9› ‹table.txt¦left.txt¦etc/app.conf›\n1 xargs -n1 < notes.txt\n1 strings ‹-n 4¦-t d¦› bytes.bin",
    "nums": "3 cat numbers.txt\n2 seq ‹1-50›\n1 seq ‹1¦0¦-5› ‹2¦3¦0.5› ‹10-40›\n1 seq -w ‹1-12›\n1 seq -f '%0‹3-5›g' ‹3-9›\n1 seq -s, ‹2-9›\n1 awk -F, 'NR>1{print $(NF-1)}' data/sales.csv\n1 cut -d: -f3 etc/passwd\n1 shuf -i 1-‹5-50› --random-source=bytes.bin\n1 echo ‹1-99› ‹1-99› ‹1-99› | tr ' ' '\\n'\n1 wc -‹l¦c¦w¦m¦L› *.txt\n1 printf '%d\\n' 0x1f 010 \"'a\" 7\n1 factor ‹2-999› ‹1000-99999›\n1 cut -f3 data/stock.tsv\n1 ls | awk '{print length($0)}'",
    "cols": "3 cat table.txt\n2 cat left.txt\n1 cat dates.txt\n1 cat sizes.txt\n1 paste left.txt right.txt\n1 ls -l‹a¦A¦n¦h¦S¦r¦G¦t¦R¦p¦F¦d› ‹--time-style=long-iso ¦--time-style=+%F ¦› src\n1 wc ‹*.txt¦src/*.c¦-l logs/*¦-c *.txt›\n1 join left.txt right.txt\n1 join -a1 -a2 -e- -o 0,1.2,2.2 left.txt right.txt\n1 du -ab ‹dir›\n1 stat -c '%s %A %n %Y' *.txt\n1 find ‹dir› -type f -printf '%s %TY-%Tm %p\\n'\n1 nl ‹txt›\n1 ls -s --block-size=1 src/*.c",
    "names": "5 find ‹dir› ‹¦-type f¦-type d¦-maxdepth ‹1-2›¦-mindepth 1¦-not -path './src/*'› ‹¦-name '‹glob›'¦-iname '*.‹ext›'¦-size +‹1-3›‹k¦c¦›¦-newer notes.txt¦-empty¦-perm -u+x¦-name '*.c' -o -name '*.h'¦! -name '*.txt'¦-mtime +‹1-900›¦-path '*s*' -prune -o -print¦-type l¦-samefile words.txt¦-regex '.*[0-9].*'›\n3 ls‹¦ -1¦ -A¦ -t¦ -S¦ -r¦ -R¦ -X¦ -v¦ -d */¦ -p¦ -F¦ -Q¦ -m¦ -b¦ -C -w 60¦ -x -w 50¦ --group-directories-first¦ -q¦ -N› ‹¦¦src¦pics¦'My Documents'¦logs data›\n2 grep -rl‹¦i¦w¦E¦F› '‹word›' ‹dir›\n1 printf '%s\\n' ‹*¦*.txt¦src/*¦*/¦.[!.]*¦pics/*.???›\n1 find . -name '*.‹ext›' | sort\n1 tar cf - ‹src¦logs¦docs¦'My Documents'› | tar tf -\n1 grep -L 'the' *.txt\n1 cd src && ls\n1 du -a ‹src¦docs› | cut -f2\n1 echo *",
    "text": "5 cat ‹txt›\n1 cat ‹file› ‹file›\n1 head -n‹n› ‹file›\n1 tail -n‹n› ‹txt› ‹txt›\n1 echo \"‹word› and ‹word›\"\n1 sed 's/‹bre›/‹rep›/‹g¦¦2›' ‹txt›\n1 expand ‹txt›\n1 iconv -f latin1 -t utf-8 latin1.txt\n1 grep -v '^$' ‹txt›\n1 grep '‹bre›' ‹txt› ‹txt›\n1 diff ‹¦-u¦-c¦-y -W 70¦-i¦-w¦-e¦-n¦-q¦-s¦-rq¦--normal› ‹left.txt right.txt¦'my notes.txt' notes.txt¦logs/app.log logs/app.log.1¦src/util.c src/util.h¦src data›\n1 printf '%s\\t%s\\n' a b ‹word› 'd e'\n1 jq -r '.[] | \"\\(.name)\\t\\(.age)\"' data/users.json\n1 od -An -t‹x1¦c¦d2¦x1z¦o1› -N‹16-64› ‹file›\n1 hexdump -C ‹file›\n1 xxd ‹file›\n1 sort -u ‹txt› ‹txt›\n1 comm ‹¦-12¦-3¦-23¦--total¦-1› left.txt right.txt\n1 file ‹*.txt¦src/*¦data/*¦pics/*¦*›\n1 nl -ba ‹-w3¦-s: ¦-v0¦-n rz› ‹txt›\n1 pr -‹2¦3¦t¦n› -t ‹words.txt¦notes.txt›\n1 m4 src/util.h\n1 fmt -w ‹20-90› ‹txt›",
}.items()}
STAGES = {t: [l.rsplit(" -> ", 1) for l in lines_of(s)] for t, s in {
    "log": "4 awk '{print $‹1¦7¦9¦1¦4›}' -> words\n2 cut -d' ' -f‹1¦7¦1,9¦9-10¦6-› -> words\n1 cut -d'\"' -f‹2¦6¦1,3› -> text\n2 grep ‹¦-v¦-i¦-E› '\" ‹404¦[45]..¦200› ' -> log\n1 awk '$9 ‹>=¦==¦<¦!=› ‹400¦404¦300› {‹print $7¦n++; s+=$10›} END {‹print NR¦print n, s¦printf \"%.1f\\n\", s/(n?n:1)›}' -> words\n1 awk '{s[$1]+=$10} END {for (i in s) print s[i], i}' | sort -rn -> counts\n1 sed -E 's/.*\"([A-Z]+) ([^ ]+).*/\\1 \\2/' -> cols\n1 awk -F'[][ ]' '{print $5}' -> words\n1 sed 's/\\[\\([^:]*\\):.*\\] /\\1 /' -> text\n1 awk '{c[$9]++} END {for (k in c) printf \"%-5s %5d %5.1f%%\\n\", k, c[k], 100*c[k]/NR}' | sort -> cols\n1 awk -F'\"' '{print $6}' -> text\n1 grep -oE '([0-9]{1,3}\\.){3}[0-9]+' -> words",
    "app": "2 awk '{print $‹3¦4¦2¦NF›}' -> words\n1 cut -d' ' -f3- -> text\n2 grep -‹c¦i¦v¦n¦E¦o› '‹error¦ERROR|WARN¦timed¦\\[db\\]¦[0-9]* ms›' -> text\n1 sed -n 's/.*\\[\\(.*\\)\\].*/\\1/p' -> words\n1 sed -E 's/^[^ ]+ ([0-9]+):.*(INFO|WARN|ERROR).*/\\1 \\2/' -> cols\n1 awk '/took/ {s+=$(NF-1); n++} END {if (n) print s/n}' -> nums\n1 grep -oP '‹(?<=user=)\\d+¦\\d+(?= ms)¦\\[\\K\\w+¦key \"\\K[^\"]+›' -> words\n1 cut -c1-‹13¦16¦10› -> words\n1 awk -F'[][]' '{print $2}' -> words\n1 sed '/^ /d' -> app",
    "pw": "3 cut -d: -f‹1¦7¦1,7¦1,3-4¦5¦1,6›‹¦¦ --output-delimiter=' '¦ -s› -> cols\n2 awk -F: '{print $‹1¦7¦NF¦6›}' -> words\n1 awk -F: '$3 >= 1000 {print $1, $3}' -> cols\n1 awk -F: -v OFS='‹,¦\\t¦ -> ›' '{print $1, $3, $7}' -> text\n1 sort -t: -k‹3n¦7,7 -k1,1¦4rn¦5› -> pw\n1 awk 'BEGIN{FS=\":\"} {a[$7]++} END {for (s in a) print a[s], s}' | sort -rn -> counts\n1 tr ':' '‹\\t¦\\n¦,› ' -> text\n1 column -t -s: -> text\n1 sed 's/:.*//' -> words\n1 grep -‹v¦c¦E› '‹bash$¦nologin|false›' -> pw\n1 column -s: -t -N ‹a,b,c¦user,x,uid,gid,name,home,shell› ‹¦-R 3¦-H x¦-o ' | '¦-T name› -> text\n1 awk -F: '{printf \"%-12s|%6d\\n\", $1, $3}' -> cols\n1 while IFS=: read -r u x id rest; do echo \"$id $u\"; done -> cols",
    "csv": "3 cut -d, -f‹2¦3¦2,4¦1¦1-3¦4-› -> text\n2 awk -F, '{print $‹2¦1¦4¦3›}' -> words\n1 awk -F, 'NR>1 {s[$2]+=$4*$5} END {for (k in s) printf \"%s,%.2f\\n\", k, s[k]}' | sort -t, -k2 -n‹¦r› -> text\n1 sort -t, -k‹2,2¦4,4n¦5rn¦1.6,1.7n -k2›‹¦ -u¦ -s› -> csv\n1 tr ',' '‹\\t¦\\n¦;›' -> text\n1 column -s, -t -> text\n1 awk -F, -v OFS=, '{t=$1; $1=$2; $2=t; print}' -> csv\n1 awk -F, '{print NF}' -> nums\n1 sed 's/\"\\([^\"]*\\)\"/<\\1>/g' -> csv\n1 gawk -v FPAT='([^,]*)|(\"[^\"]*\")' '{print $3, NF}' -> text\n1 sed -E 's/^([0-9]+)-([0-9]+)-([0-9]+)/\\3.\\2.\\1/' -> text\n1 jq -R 'split(\",\")‹¦ | .[1]¦ | length› ' -> text",
    "words": "5 sort | uniq -c -> counts\n3 ‹sort› -> words\n2 tr ‹A-Z a-z¦'[:upper:]' '[:lower:]'¦a-z A-Z¦-d 'aeiou'¦-d '\\r'¦'a-y' 'b-z'¦-s 'a-z'¦-cd '[:alnum:]\\n'¦'[:punct:]' _› -> words\n1 uniq‹¦ -d¦ -u¦ -i¦ -c¦ -D¦ -w2¦ -cd› -> words\n1 grep -‹v¦i¦E¦x¦w¦c¦n› '‹bre›' -> words\n1 awk '{print length($0), $0}' -> counts\n1 awk '!s[$0]++' -> words\n1 rev -> words\n1 paste -s‹¦d,¦d+¦d' '¦d'\\n\\t'› -> text\n1 paste - - ‹-¦› -> cols\n1 sort -u -> words\n1 sed 's/^‹.¦[aeiou]›//' -> words\n1 cut ‹cutc› -> words\n1 xargs ‹¦-n3¦-n 2 echo¦-I{} echo \"<{}>\"¦-L2¦-d '\\n'¦-n1 echo x› -> text\n1 shuf --random-source=bytes.bin ‹¦-n 5› -> words\n1 column‹¦ -c 60¦ -x -c 50› -> text\n1 pr -‹2¦3¦4› -t -l‹5-20› ‹¦-w 60¦-s,¦-a› -> text\n1 comm -‹12¦3¦23¦› - <(sort words.txt) 2>/dev/null -> words\n1 sed 's/./\\U&/' -> words\n1 awk '{a[NR]=$0} END {for (i=NR;i>0;i--) print a[i]}' -> words\n1 split -l 10 - out/part- && ls out -> names\n1 tsort 2>/dev/null -> words\n1 look a - 2>/dev/null; cat -> words\n1 csplit -s -f out/x - 3 '{1}' && cat out/x01 -> words\n1 sed = | sed 'N;s/\\n/ /' -> counts",
    "counts": "5 sort -rn‹¦¦ -k1,1¦k1,1 -k2¦ -s› -> counts\n3 sort -k1,1nr -k2‹,2¦›‹¦f¦r› -> counts\n3 head‹¦ -n ‹n›¦ -‹n›¦ -n -‹1-3›› -> counts\n2 awk '{print $2, $1}' -> cols\n1 awk '$1 > ‹1-9›' -> counts\n1 awk '{s+=$1} END {print s}' -> nums\n1 sed 's/^ *//' -> cols\n1 awk '{printf \"%-20s %s\\n\", $2, $1}' -> cols\n1 tr -s ' ' | cut -d' ' -f‹2¦3¦2,3› -> words\n1 while read -r n w; do printf '%3d:%s\\n' \"$n\" \"$w\"; done -> text\n1 awk '{for(i=0;i<$1&&i<40;i++)printf \"#\"; print \" \" $2}' -> text\n1 tail -n ‹n› -> counts",
    "nums": "3 sort -‹n¦rn¦g¦nu¦h› -> nums\n2 awk '{s+=$1} END {‹print s¦print s/NR¦printf \"%.2f\\n\", s¦print NR, s, s/NR›}' -> nums\n2 paste -sd+ ‹-¦› | bc‹¦ -l› -> nums\n1 awk 'NR==1||$1>m{m=$1} END{print m}' -> nums\n1 numfmt --to=‹si¦iec¦iec-i›‹¦ --suffix=B¦ --padding=8¦ --format='%.1f'¦ --round=down› 2>/dev/null -> words\n1 xargs -n‹2-5› -> cols\n1 awk '{print $1 ‹%¦*¦/¦^¦+¦-› ‹2-7›}' -> nums\n1 tr '\\n' ' ' -> text\n1 awk '{printf \"‹fmtnum›\\n\", $1}' -> text\n1 xargs printf '‹fmtnum›\\n' 2>&1 -> text\n1 sed 's/$/*2/' | bc -> nums\n1 awk '{a[NR]=$1} END {print a[int((NR+1)/2)]}' -> nums\n1 sort -n | awk '{a[NR]=$1} END {n=asort(a,b); print b[1], b[n], n}' -> cols\n1 jq -s ‹add¦'add/length'¦'sort|.[0:3]'¦max¦-c 'map(.*2)'¦length› -> text\n1 factor 2>&1 -> text\n1 while read -r n; do echo $((${n%%.*} * 2)); done -> nums\n1 numfmt --grouping -> words\n1 dc -e '? p [z 0 <a p] sa ? p' 2>&1 -> text\n1 ‹head¦tail› -n ‹n› -> nums\n1 awk '$1 > 50 && $1 % 2 == 0' -> nums\n1 pr -‹3¦5› -t -l10 -> text",
    "cols": "4 awk '{print $‹1¦2¦3¦NF¦1, $3¦2, $1¦NF-1›}' -> words\n2 sort -k‹1¦2¦3n¦2,2n¦2nr¦3,3h¦2,2 -k1,1r› -> cols\n2 column -t‹¦¦ -o ' | '¦ -R 2¦ -N a,b,c¦ -J -N a,b¦ -H 1 -N a,b› -> text\n1 tr -s ' ' -> cols\n1 tr -s ' ' '\\t' -> text\n1 cut ‹cutc› -> text\n1 awk 'NR>1 {s+=$‹2¦3›} END {print s}' -> nums\n1 sed -E 's/^([^ ]+) +([^ ]+)/\\2 \\1/' -> cols\n1 awk '{$1=\"\"; print}' -> text\n1 awk '{$2=$2+1; print}' OFS=\"‹\\t¦,¦ ›\" -> text\n1 while read -r a b c; do echo \"$c|$a\"; done -> text\n1 head -n ‹n› -> cols\n1 awk 'NF{NF--}1' -> text\n1 expand -t‹4¦8¦2,10› -> text\n1 unexpand -a‹¦ -t4› -> text\n1 join -‹1 1¦o 1.1,2.2¦v1¦a1› - right.txt 2>&1 -> text\n1 grep -‹v¦i¦c¦w› ‹word› -> cols\n1 sed -n '2,$p' -> cols\n1 uniq -f1 ‹-c¦› -> text\n1 awk '{m[$1]=m[$1] \" \" $2} END {for (k in m) print k \":\" m[k]}' | sort -> text",
    "names": "3 sort‹¦ -r¦ -V¦ -f¦ -t/ -k2¦ -u› -> names\n2 xargs ‹¦-d '\\n' ¦-r ¦-n1 ¦-I{} -d '\\n' ›‹wc -l¦ls -d¦echo¦basename -a¦dirname¦grep -l the¦head -n1¦file -b¦stat -c %s¦md5sum¦cat› 2>&1 -> text\n1 tr '\\n' '\\0' | xargs -0 ‹wc -c¦ls -ld --time-style=+%s¦grep -c e¦printf '[%s]\\n'¦du -b¦sha1sum¦realpath --relative-to=.¦-n2 echo¦cat› 2>&1 -> text\n1 sed 's/.*\\.//' -> words\n1 sed -E 's|.*/||; s/\\.[^.]*$//' -> words\n1 awk -F. 'NF>1 {print $NF}' -> words\n1 awk -F/ '{print NF-1, $NF}' -> counts\n1 while IFS= read -r f; do ‹[ -f \"$f\" ] && echo \"$f\"¦echo \"${f##*/}\"¦echo \"${f%.*}\"¦printf '%s %s\\n' \"$(wc -c < \"$f\" 2>/dev/null)\" \"$f\"¦[[ -d $f ]] && echo \"d $f\" || echo \"- $f\"¦dirname \"$f\"¦echo \"${#f} $f\"¦test -x \"$f\" && echo \"x $f\"›; done -> text\n1 grep -‹v¦E¦i¦c› '‹\\.txt$¦(c|h)$¦s›' -> names\n1 tar cf - ‹¦--sort=name ›-T - 2>/dev/null | tar tvf - | awk '{print $1, $3, $NF}' -> cols\n1 wc -l -> nums\n1 cpio -o‹¦ -H newc› 2>/dev/null | cpio -it‹¦v› 2>&1 | sort -> names\n1 xargs -d '\\n' -I% sh -c 'echo \"$1\" | tr a-z A-Z' _ % -> names\n1 head -n‹n› -> names\n1 nl -> counts\n1 sed 's/[^/]*\\//  /g' -> text",
    "text": "3 head‹¦ -n ‹n›¦ -c ‹1-300›¦ -n -‹n›› -> text\n2 tail‹¦ -n ‹n›¦ -c ‹1-300›¦ -n +‹n›› -> text\n3 grep ‹¦-i¦-v¦-n¦-c¦-w¦-x¦-in¦-vn¦--color=always¦-m2¦-A1¦-b¦-o¦-T› '‹bre›' -> text\n2 grep -E‹¦i¦v¦o¦n¦c¦ow¦x› '‹ere›' -> text\n1 grep -P‹¦o¦v¦n¦on› '‹pcre›' -> text\n3 sed ‹'s/‹bre›/‹rep›/‹¦g¦2¦gI›'¦-n '/‹bre›/p'¦'/‹bre›/d'¦-E 's/‹ere›/‹rep›/g'¦'‹n›,‹n›d'¦'$d'¦'1!G;h;$!d'¦'y/abc/xyz/'¦'/^$/d'¦-n '$='¦'s/^[ \\t]*//;s/[ \\t]*$//'¦'n;d'¦'/‹bre›/,/‹bre›/s/a/b/'¦-s '1i\\--'¦'2q'¦'0~3a\\==='¦-e '/‹bre›/{' -e 's/$/ <-/' -e '}'¦'$!N;P;D'¦l¦-n l¦'s/\\(.*\\) \\(.*\\)/\\2 \\1/'¦'=' › -> text\n2 tr ‹a-z A-Z¦-d '[:digit:]'¦-s ' '¦-s '\\n'¦' ' '\\n'¦-cd '[:print:]\\n'¦'\\t' ' '¦-d '\\n'¦'\\n' ','¦-c '[:alnum:]' '[\\n*]'› -> text\n1 wc‹¦ -l¦ -w¦ -c¦ -m¦ -L¦ -lw› -> nums\n1 cat -‹n¦A¦b¦s¦E¦T¦v¦ns¦et› -> text\n1 nl ‹-ba¦-bt¦-b'p‹a¦t›'¦-s' '¦-nln¦-i2¦-w3› -> text\n1 fold -‹w ‹5-60›¦sw ‹10-70›¦bw 20› -> text\n1 fmt‹¦ -w ‹10-80›¦ -s¦ -u¦ -t¦ -c› -> text\n1 rev -> text\n1 tac‹¦ -s ' '¦ -b› -> text\n1 cut ‹‹cutc›¦-d' ' -f‹1¦2-¦1,3¦-2›¦-b1-9¦-f1¦-d: -f2 -s¦--complement -c1-3› -> text\n1 awk ‹'NR%2'¦'{print NR\": \"$0}'¦'length > ‹10-70›'¦'{$1=$1}1'¦'NF'¦'/‹a¦e¦[0-9]+›/{n++} END{print n+0}'¦'{gsub(/‹[aeiou]¦ +¦[[:punct:]]›/,\"‹-¦¦<&>›\")}1'¦'{print toupper(substr($0,1,1)) substr($0,2)}'¦'{w+=NF} END{print w, NR}'¦-v n=‹2-5› 'NR%n==1{print \"--\"} {print}'¦'{print $NF}'¦'BEGIN{RS=\"\"}{print NR, $1, NF}'¦'{l[NR%3]=$0} END{for(i=1;i<=3;i++)print l[(NR+i)%3]}'› -> text\n1 ‹base64¦base64 -w‹0-40›¦base32¦xxd -p¦od -An -tx1 -v¦od -c¦xxd¦hexdump -C¦od -tx2z¦od -A d -t u1¦hexdump -e '8/1 \"%02x \" \"\\n\"'› -> text\n1 ‹gzip | gunzip¦gzip -9 | zcat¦xz | xz -d¦zstd -q | zstd -dc¦bzip2 | bzip2 -d¦base64 | base64 -d¦xxd | xxd -r¦openssl enc -base64 | openssl enc -base64 -d¦iconv -f utf-8 -t utf-16 | iconv -f utf-16 -t utf-8¦uuencode -m x 2>/dev/null | uudecode -o - 2>/dev/null¦xxd -p | xxd -r -p¦lzma | unlzma¦iconv -c -t ascii¦iconv -f utf-8 -t ascii//TRANSLIT 2>&1¦split -b 100 - out/p. ; cat out/p.*¦cat > out/t; cat out/t¦tee out/copy | cat› -> text\n1 ‹sum› -> text\n1 column -t -> text\n1 expand -t ‹1-9› -> text\n1 unexpand ‹-a¦--first-only¦-t 4› -> text\n1 paste -‹sd' '¦d'|' - -¦s› ‹¦-› -> text\n1 sort -> text\n1 tee out/‹a¦b› -> text\n1 colrm ‹2-9› ‹10-20› -> text\n1 col -b‹¦x› -> text\n1 ‹sort› -> text\n1 openssl dgst -‹md5¦sha256¦sha1› -> text\n1 pr‹ -h x -l 30 | tail -n +4¦ -t -n¦ -T -o 4¦ -t -2 -w 70¦ -t -d› -> text\n1 dd bs=‹1-50› count=‹1-9› ‹¦skip=1 ¦conv=ucase ¦conv=swab ›iflag=fullblock 2>/dev/null -> text\n1 diff - ‹txt› -> text\n1 { t=$(mktemp); cat > $t; printf '%s\\n' 1,2d 's/a/b/' ,p ‹Q¦w¦wq¦.=› | ed‹¦ -s› $t 2>&1; rm $t; } -> text\n1 envsubst -> text\n1 tr -d '\\0' | less -> text\n1 sed 's/‹a¦e¦the¦ ›/\\n/' -> text\n1 ts 2>/dev/null | cut -c17- -> text",
}.items()}
SINKS = lines_of("""
4 > out/r.txt; cat out/r.txt
2 | tee out/copy.txt | wc -l; cmp out/copy.txt notes.txt
2 | while IFS= read -r l; do ‹echo "[$l]"¦printf '%s\\n' "${l^^}"¦[ -n "$l" ] && echo "${#l}"¦echo $l¦set -- $l; echo $#› ; done
2 >> out/new.txt 2>&1; wc out/new.txt
2 2>/dev/null; echo "status ${PIPESTATUS[*]}"
2 ; echo "$?"
1 | { read -r a; echo "first: $a"; cat | wc -l; }
1 | (read a b; echo "$b"; tail -n1)
1 | xargs -d '\\n' printf '%s;'
1 | mapfile -t m; echo "${#m[@]}"
1 | sed 's,^/*,,' | tar cf - -T - 2>/dev/null | tar xf - -C out 2>/dev/null; find out | sort
1 | tee >(sort > out/s) > out/u; sleep 0.05; cmp out/s out/u | head -c 30
1 && echo yes || echo no
1 | cat > "out/a b.txt"; ls -l --time-style=+ out
1 | split -l ‹3-20› ‹-d ¦-a3 ¦--additional-suffix=.t ¦›- out/p; wc -l out/p*
1 | sh -c 'cat; echo "$0 $#"' me one
""")
WHOLE = lines_of("""
4 diff ‹¦-u --label a --label b¦-y -W 60¦--suppress-common-lines -y¦-c --label a --label b› <(‹src›) <(‹src›)
4 comm ‹-12¦-23¦-13¦-3¦¦--output-delimiter=:› <(‹wsrc› | sort‹¦ -u›) <(‹wsrc› | sort‹¦ -u›)
3 join ‹¦-t: ¦-i ¦-a1 ¦-v2 ¦-o 1.1,2.2 ¦-j1 -a1 -a2 -e NA -o auto ›<(sort ‹left.txt¦words.txt¦table.txt›) <(sort ‹right.txt¦left.txt¦etc/group›)
3 paste ‹¦-d, ¦-s ›<(‹src›) <(‹wsrc›)
3 tar c‹z¦J¦¦j¦v›f out/a.tar ‹src docs¦'My Documents'¦--exclude='*.c' src¦-C src .¦logs pics --exclude-vcs¦*.txt› 2>&1; tar t‹v¦¦› --full-time -f out/a.tar | sed 's/ 20[0-9-]* [0-9:.]*//'; mkdir out/d && tar xf out/a.tar -C out/d‹¦ --strip-components=1¦ --wildcards '*.txt'¦ --no-same-permissions› 2>&1; find out/d -printf '%y %m %s %p\\n' | sort
2 (cd ‹src¦docs¦'My Documents'› && tar cf - .) | (cd out && tar xf‹v¦p¦› -) ; diff -r ‹src¦docs› out | sort
2 find ‹src¦docs¦. -name '*.txt'› -print0 | sort -z | xargs -0 ‹sum› | sort -k2‹¦ | tee out/sums¦ | awk '{print $NF}'›
2 md5sum *.txt > out/sums; echo x >> notes.txt; md5sum -c‹¦ --quiet¦ --status› out/sums; echo $?
2 cat <<‹EOF¦'EOF'¦-EOF› | ‹sort¦tr a-z A-Z¦sed 's/a/b/g'¦wc¦cat -A¦awk '{print $2}'›⏎‹b a¦\t$HOME x›⏎a $((1+2)) `echo hi` \\$x⏎‹c\\¦tab\there¦"q"›⏎d é⏎EOF
2 diff -u src/util.c src/util.h > out/p; cp src/util.c out/u.c; patch ‹¦-s ¦-b ¦--dry-run ›out/u.c out/p; ‹cmp out/u.c src/util.h¦patch -R out/u.c out/p; cmp out/u.c src/util.c¦ls out›
2 find . -name '*.‹c¦txt¦h¦sh›' -exec ‹grep -l ‹the¦a› {} +¦wc -l {} +¦basename {} \\;¦sh -c 'for f; do echo "${f%.*}"; done' _ {} +¦ls -l --time-style=+ {} \\;¦head -n1 {} +¦cp -t out {} +› | sort
2 for f in ‹*.txt¦src/*¦*¦pics/*¦logs/*.log›; do ‹[ -s "$f" ] || continue; echo "$f: $(wc -l < "$f")"¦cp "$f" out/"${f##*/}.bak"¦mv "$f" "out/$(basename "$f" | tr ' A-Z' '_a-z')"¦gzip -k "$f"¦echo ${f%.*}¦head -n1 "$f" | tr -d '\\0'¦stat -c '%n %s %F' "$f"¦ln -s "../$f" out/¦[ "$f" -nt notes.txt ] && echo "$f"›; done 2>&1‹¦; ls -l --time-style=+ out› | sort
2 cp -‹r¦a¦rL¦rp¦rs¦al¦ru› ‹src¦docs¦'My Documents'¦logs src›‹¦/.› out‹¦/new› 2>&1 | sort; find out -printf '%y %m %n %s %f %l\\n' | sort; diff -r src out/src 2>&1 | head
1 rsync -a‹v¦¦r -n -i¦ --delete -i¦ --exclude='*.c' -i› src/ out/ | sed '/bytes/d;/speedup/d'; rsync -ai src/ out/; ls -R out
1 zip -qr out/a.zip ‹src¦'My Documents'¦*.txt¦docs -x '*.md'› && unzip -‹l¦Z1¦qo› out/a.zip ‹¦-d out› | sed 's/20..-..-.. ..:../T/' | sort; unzip -p out/a.zip ‹'*.c'¦'*.txt'› | wc; find out | sort
1 find src docs -depth -print | cpio -pd‹m¦u¦v› out 2>&1 | sort; find out -type f | sort | xargs cat | md5sum
1 cat ‹src/main.c¦notes.txt› | openssl enc -aes-256-cbc -pbkdf2 -k secret | openssl enc -d -aes-256-cbc -pbkdf2 -k secret | cmp - ‹src/main.c¦notes.txt› && echo same
1 sed -i‹¦.bak¦ -E› ‹'s/‹a¦the›/‹rep›/g'¦'/^$/d'¦'1i\\top'¦'$a\\end'¦'2d'› ‹notes.txt src/*.c¦'my notes.txt'¦link.txt¦*.txt›; ls -l --time-style=+ *.txt* | head -30; md5sum *.txt src/*
1 mkdir -p out/‹a/b/c¦{x,y}/{1,2}¦'sp ace'/d› && touch -d 2024-01-02 out/‹a¦*¦f{1..5}› && ls -lR --time-style=long-iso out; rm -r‹f¦v¦› out/*; ls out | wc -l
1 mv ‹*.txt¦src docs¦notes.txt¦"my notes.txt"› out‹¦/new.txt› 2>&1; ls out . | sort | uniq -c
1 n=$(‹wsrc› | wc -l); echo "$n"; ‹wsrc› | sed -n "$((n/2)),\\$p" | tail -n 3
1 exec 3< notes.txt; read -r a <&3; read -r b <&3; echo "$b/$a"; cat <&3 | wc -l; exec 3<&-
1 head -c ‹10-5000› big.log 2>/dev/null | md5sum; sort ‹-n ¦-u ¦-k9 -s ¦-r ›big.log 2>/dev/null | md5sum; awk '{c[$1]++} END{for(k in c)print c[k],k}' big.log 2>/dev/null | sort -rn | head -n 3
1 ls nosuch ‹notes.txt¦src› 2>&1 >out/o | sed 's/^/E: /'; cat out/o
1 make -C src -n ‹all¦clean¦prog¦nosuch¦-B¦› 2>&1 | sed 's/make\\[[0-9]*\\]/make/'
1 curl -s ‹file:///w/notes.txt¦-o out/c file:///w/src/main.c -w '%{size_download} %{http_code}\\n'¦file:///w/nosuch¦-I file:///w/notes.txt¦http://127.0.0.1:1/¦-r 0-20 file:///w/long.txt› | tail -n 5; echo "${PIPESTATUS[0]}"
1 timeout ‹1¦0.1¦5› ‹sleep 0.3¦cat notes.txt¦sh -c 'exit 7'¦sleep 0›; echo $?
1 yes ‹a b¦¦"$(echo x)"› | head -n ‹1-9999› | ‹wc¦md5sum¦uniq -c¦tail -n1›
1 grep -rn‹¦i¦w¦H¦Z¦c› ‹--include='*.‹c¦txt¦h¦py›' ¦--exclude-dir=src ¦-I ¦›'‹TODO¦int¦the¦FIXME¦é›' . | sort‹¦ | cut -d: -f1 | uniq -c¦ | tr '\\0' ':'›
1 csplit -‹k¦s¦z¦n3¦sf out/m-› ‹mail/inbox '/^From /' '{*}'¦docs/README.md '/^#/' '{1}'¦words.txt 10 '{3}'¦notes.txt %the% 2›; ls; head -n2 xx0* 2>/dev/null
1 bc‹¦ -l› <<< '‹scale=‹1-20›; ‹22/7¦e(1)¦sqrt(2)¦4*a(1)¦2^0.5¦10/3*3¦s(1)¦1/0¦-7%3¦2^100¦l(10)›¦obase=16; 255; 1024¦ibase=2; 1011; obase=8; 777¦x=5; while (x>0) { x; x-=2 }¦define f(n) { if (n<2) return 1; return n*f(n-1) } f(20)¦a[1]=3; a[1]^2; length(12.345); scale(1.50)›'
1 dc -e '‹2 3+p¦5k 2v p¦16o 255p¦[la1+dsap10>b]sb0salbx¦10 3 ~ p p f¦1 2 3 r f¦_5 3 % p¦2 200 ^ p¦8i 17 p¦[hi]P 1 0 / p›'
""")
POSIX_ONLY = re.compile(r"<\(|>\(|\[\[|<<<|\$'|PIPESTATUS|mapfile|\{1\.\.|\{x,|\{,|\^\^|,,")


def source_of(r, kind):
    return x(r, r.choice(SOURCES[kind]))


G["src"] = lambda r: source_of(r, r.choice(list(SOURCES))) + (x(r, " | ") + x(r, r.choice(STAGES["text"])[0]) if r.random() < 0.4 else "")
G["wsrc"] = lambda r: source_of(r, r.choice(("words", "words", "names", "nums")))


def pipe(r):
    if r.random() < 0.3:
        return [x(r, r.choice(WHOLE))]
    kind = r.choice(list(SOURCES))
    stages = [source_of(r, kind)]
    for _ in range(r.choice((1, 1, 2, 2, 3, 3, 4, 5, 6))):
        t, kind = r.choice(STAGES[kind if kind == "text" or r.random() < 0.85 else "text"])
        stages.append(x(r, t))
    nodes = [stages[0]]
    for i, s in enumerate(stages[1:], 1):
        nodes.append(f" | {s}" if r.random() < 0.02 else f" | /n/tee -p /s/{i} | {s}")
    if r.random() < 0.4:
        nodes.append(" " + x(r, r.choice(SINKS)))
    if r.random() < 0.1:
        nodes.insert(0, x(r, "‹LC_ALL=C; ¦export LC_ALL=‹clr›; ¦set -o pipefail; ¦cd src; ¦set -f; ¦IFS=:; ¦umask 077; ¦export TZ=Asia/Tokyo; ›"))
    return nodes


# ---------------------------------------------------------------- scripts
G.update({
    "sv": "‹name¦line¦path¦str¦msg¦e›", "nv": "‹i¦n¦count¦total›", "av": "‹arr¦list›", "pat": "‹*‹.¦/¦ ¦a¦o›¦‹.¦/¦ ¦a¦o›*¦?¦[a-m]*¦*[0-9]¦*[[:space:]]*¦*.*¦é*¦[!a-z]›",
    "str": "‹‹word›¦hello world¦  padded  ¦/usr/local/lib/file.tar.gz¦a:b::c¦*.txt¦naïve café¦x=1;y=2¦it is 5 o'clock¦¦-n¦tab\there¦2024-03-01¦back\\\\slash¦UPPER lower¦42¦007¦‹1-99›.‹1-9››",
    "exp": "‹${‹sv›}¦$‹sv›¦${‹sv›:-none}¦${‹sv›:+set}¦${#‹sv›}¦${‹sv›‹#¦##¦%¦%%›‹pat›}¦${undefined:-${‹sv›}}¦${‹sv›-x}¦$((‹ar›))¦$(echo \"$‹sv›\" | ‹tr a-z A-Z¦wc -c¦sed 's/a/b/'¦cut -c1-3›)¦$#¦$*¦$@¦$1¦${2:-two}¦$?¦${undefined=new}¦$(printf '‹fmtnum›' ‹1-99›)¦$(basename \"$path\")›",
    "bexp": "‹${‹sv›‹/¦//¦/#¦/%›‹a¦o¦ ¦?¦[aeiou]¦*.¦e›/‹X¦¦&&¦$n¦-›}¦${‹sv›:‹0-3›}¦${‹sv›:‹0-3›:‹1-4›}¦${‹sv›: -‹1-3›}¦${‹sv›‹^^¦,,¦^¦,¦^^[aeiou]¦~~›}¦${‹sv›@‹Q¦U¦u¦L¦E¦A›}¦${‹av›[‹0¦1¦-1¦i›]}¦${‹av›[@]}¦${‹av›[*]}¦${#‹av›[@]}¦${!‹av›[@]}¦${‹av›[@]:‹0-2›:‹1-2›}¦${‹av›[@]‹/a/b¦#*.¦%e*¦^^¦@Q›}¦${map[‹one¦two¦a b¦none›]}¦${#map[@]}¦${!ref}¦${!na*}¦${*:2}¦${@: -1}¦$'‹a\\tb¦\\x41¦\\u00e9¦it\\'s¦\\n›'¦${map[one]:-d}¦${‹sv›:-${arr[0]}}›",
    "ar": "‹‹at›¦‹at› ‹+¦-¦*¦/¦%¦<<¦>>¦&¦|¦^¦<¦>=¦==¦!=¦&&¦||› ‹at›¦(‹at› + ‹at›) * ‹at›¦‹nv› ‹+=¦-=¦*=¦=› ‹at›¦!‹at›¦~‹at›¦‹at› ? ‹at› : ‹at›¦-‹at›¦‹at› % ‹2-9›¦0x1f + 010›", "at": "‹‹nv›¦‹nv›¦$‹nv›¦‹0-20›¦‹1-9›¦(‹nv› - 1)¦1000000›",
    "bar": "‹‹ar›¦‹ar›¦‹at› ** ‹0-5›¦‹nv›++¦++‹nv›¦‹nv›--¦16#ff - 2#101¦${#str} + 1¦arr[0] + 1¦‹nv›, ‹nv› + 1¦${#arr[@]} * 2›",
    "test": "‹-‹z¦n› \"$‹sv›\"¦\"$‹sv›\" ‹=¦!=› \"‹str›\"¦$‹nv› -‹eq¦ne¦lt¦gt¦le¦ge› ‹0-20›¦-‹f¦d¦e¦s¦r¦x¦L¦h› ‹notes.txt¦src¦nosuch¦link.txt¦broken¦empty.txt¦'run me.sh'¦\"$path\"›¦! -e nosuch¦$# -gt ‹0-3›¦\"$‹sv›\"›",
    "btest": "‹$‹sv› == ‹pat›¦$‹sv› =~ ‹^[a-z]+$¦([0-9]+)[.:-]([0-9]+)¦(.)(.*)¦^.{3}¦[[:upper:]]¦o›¦-n $‹sv› && $‹nv› -gt ‹0-9›¦$‹sv› < $‹sv›¦-v ‹undefined¦name¦arr¦map[one]›¦! $‹sv› == *a*¦$‹sv› == \"$‹sv›\" || -d src¦notes.txt -nt src¦( $n -lt 5 && -z $e ) || $str != x›",
    "out": "‹echo \"‹exp›\"¦echo \"‹exp› ‹exp›\"¦printf '<%s>\\n' \"‹exp›\"¦printf '<%s>\\n' ‹exp›¦printf '[%s]' \"$@\"; echo¦echo ‹exp›¦printf '‹fmtnum›\\n' \"‹exp›\" 2>/dev/null¦printf '%s=%d\\n' ‹nv› \"$‹nv›\"¦echo -n \"‹exp›\"¦echo \"‹nv›=$‹nv›\"¦printf '%b' 'a\\tb\\n'¦echo 'single $‹sv›'›",
    "bout": "‹echo \"‹bexp›\"¦echo \"‹bexp› ‹exp›\"¦printf '<%s>' \"‹bexp›\"; echo¦printf '<%s>' ‹bexp›; echo¦echo ‹bexp›¦printf '%q ' \"‹exp›\" \"‹bexp›\"; echo¦declare -p ‹‹sv›¦‹nv›¦‹av›¦map¦ref¦nosuch› 2>&1¦echo {‹a,b¦1..5¦a..e¦01..10..3¦{a,b}{1,2}¦5..1›}‹¦x¦.txt›¦printf -v str '%03d-%s' \"$n\" \"$name\"¦echo \"${BASH_REMATCH[1]}\"¦echo -e \"‹exp›\\tx\"¦(( ‹bar› )); echo \"$? $‹nv›\"¦echo \"$(( ‹bar› ))\"¦printf '%(%F)T\\n' ‹0-99999999›¦echo $'a\\nb' \"$‹sv›\"¦let '‹nv› = ‹at› + 2'; echo $‹nv››",
    "cmdline": "‹‹wsrc› | sort | head -n ‹1-5›¦ls ‹dir› 2>&1 | head -n ‹1-4›¦grep -c ‹word› ‹txt›¦wc -l < ‹txt›¦cat \"$path\" 2>&1 | head -n 2¦date -u -d '‹day›' '+‹dfmt›' 2>&1¦basename \"$path\" .gz¦dirname \"$path\"¦find ‹dir› -name '‹glob›' 2>/dev/null | sort | head -n 5¦awk -v n=\"$n\" 'NR==n+1' ‹txt›¦tr -cd a-z < ‹txt› | head -c 20; echo¦mktemp -u out/XXXX | wc -c¦expr \"$n\" + ‹1-9›¦expr \"$str\" : '\\(.\\).*'¦seq \"$n\" 2>&1 | paste -sd, -¦test -f \"$path\"; echo $?¦cut -d: -f1 etc/passwd | sed -n ‹1-6›p¦tail -n1 ‹txt›¦realpath --relative-to=src ‹txt›¦readlink ‹link.txt¦current¦broken¦notes.txt›¦stat -c '%a %s' ‹txt›¦id -u¦du -b ‹txt›¦sed -n \"${n}p\" ‹txt›¦od -An -c ‹nonl.txt¦crlf.txt› | head -n 2›",
    "assign": "‹‹sv›=\"‹str›\"¦‹sv›='‹str›'¦‹sv›=\"‹exp›\"¦‹sv›=$(‹cmdline›)¦‹nv›=$((‹ar›))¦‹nv›=‹0-30›¦‹nv›=$((‹nv› + 1))¦‹sv›=$‹sv›‹word¦1-9›¦‹sv›=`echo ‹word›`›", "end": "‹¦¦¦ 2>/dev/null¦ 2>&1¦ > out/f; cat out/f¦ || echo failed¦ && echo ok¦ | tr a-z A-Z¦ >> out/log›",
    "bassign": "‹‹av›+=(\"‹str›\")¦‹av›=(‹word› \"‹str›\" ‹glob›)¦‹av›[‹0-6›]=\"‹exp›\"¦map[‹one¦two¦a b¦$name›]=\"‹exp›\"¦unset '‹av›[‹0-2›]'¦read -ra ‹av› <<< \"$‹sv›\"¦IFS=‹,¦:¦/¦.› read -r ‹sv› ‹sv› <<< \"$‹sv›\"¦mapfile -t ‹av› < ‹txt›; ‹av›=(\"${‹av›[@]:0:4}\")¦‹sv›+=\"‹str›\"¦((‹nv› ‹+=¦-=¦*=¦|=› ‹at›))¦declare -‹i¦u¦l› v‹1-3›=\"‹str›\" 2>&1¦readarray -t -n 3 ‹av› < <(‹wsrc›)¦‹av›=($(echo \"$‹sv›\"))¦read -r -d '' ‹sv› <<< \"‹str›\"¦read -rN 3 ‹sv› <<< \"‹str›\"¦ref=‹sv›¦local_x=(\"${‹av›[@]}\")¦‹av›=(\"${‹av›[@]/%/x}\")¦set -- \"${‹av›[@]}\"›",
})
STATEMENTS = lines_of("""
9 ‹out›‹end›
6 ‹assign›
6 ‹cmdline›‹end›
2 set -- ‹word› "‹str›" ‹exp›
1 shift‹¦ 2› 2>/dev/null
1 echo "status $?"
1 false || echo "‹exp›"
1 [ ‹test› ] && ‹out›
1 test ‹test›; echo $?
1 IFS=‹:¦,¦' '›; ‹out›; unset IFS
1 ( cd ‹src¦nosuch¦/¦'My Documents'› 2>/dev/null && pwd; ‹assign›; ‹out› )‹end›
1 { ‹out›; ‹cmdline›; }‹end›
1 ‹sv›=‹word› sh -c 'echo "$‹sv› $0"' x
1 ‹f1¦f2›‹¦ ‹exp›¦ "‹exp›" ‹word››‹end›
1 ‹sv›=$(‹f1¦f2› "‹exp›"); echo "$? $‹sv›"
1 cat <<‹E¦'E'¦"E"¦\\E›‹end›⏎a ‹exp› "‹exp›"⏎ \\$x \\\\ `echo b` $(echo "c d")⏎E
1 trap '‹echo bye¦echo "exit $?"¦rm -f out/f; echo cleaned›' ‹EXIT¦EXIT¦0¦TERM¦INT›
1 trap 'echo got' USR1; kill -USR1 $$; echo after
1 eval "‹sv›=\\"‹word›\\"; echo \\$‹sv›"
1 eval 'echo ‹exp›'
1 set ‹-e¦-u¦+e¦+u¦-f¦+f¦-x¦+x¦-eu¦-v¦-a¦-C›
1 (set -n; ‹out›)
1 unset ‹sv›
1 readonly R=‹word›; (R=2) 2>/dev/null; echo "$? $R"
1 ‹wsrc› > out/list‹¦; sort -o out/list out/list¦; wc -l out/list¦; cmp out/list words.txt›
1 (sleep 0.0‹1-5›; exit ‹0-9›) & wait $!; echo "waited $?"
1 { echo a; sleep 0.03; echo b; } > out/bg & wait; cat out/bg
1 command -v ‹echo¦cd¦f1¦if¦nosuch›; echo $?
1 type ‹f2¦cd¦nosuch¦if› 2>&1 | head -n 3
1 : "${‹sv›:=‹word›}"; echo "$‹sv›"
1 (: "${undefined:?‹is not set¦›}") 2>&1; echo $?
1 echo ‹glob› "‹glob›"
1 ‹nosuchcmd¦./run\\ me.sh a b¦"./run me.sh"¦./notes.txt¦src¦/w/src›; echo $?
1 exec 3> out/three; echo "‹exp›" >&3; exec 3>&-; cat out/three
1 return ‹0-3› 2>/dev/null; echo "after $?"
1 exit ‹0-9¦›
1 umask; umask ‹022¦077¦u=rwx,go=rx›; umask -S
1 cp notes.txt out/n && rm -f out/n; ls out
1 echo
1 echo "a'b" 'c"d' e\\ f "g\\"h" \\\\ "\\\\n" '\\n'
1 echo ~ ~root "~" ‹sv›=~
1 printf '%s %s\\n' ‹1-9› ‹word› 'x y' 4 5
1 printf '‹%-8s|%8s|¦%c%c¦%5.2f¦%s\\0end¦\\101\\x41\\n¦%*d¦%b¦%.*s¦%x %o %X›\\n' ‹1-99› "‹str›" ‹1-9› 2>&1
1 ‹times¦hash -r¦ulimit -n¦alias x=y; alias› > /dev/null; echo $?
1 getopts ab:c o -‹a¦b x¦bx¦ab y¦z¦b¦ac›; echo "$? $o $OPTARG $OPTIND"
1 test "$‹sv›" ‹=¦!=› ‹word› -‹a¦o› -n "$name"; echo $?
1 [ "$‹sv›" -gt ‹0-9› ] 2>&1; echo $?
""")
BASH = lines_of("""
9 ‹bout›‹end›
6 ‹bassign›
2 [[ ‹btest› ]]; echo "$? ${BASH_REMATCH[*]}"
2 shopt -s ‹nullglob¦extglob¦globstar¦nocasematch¦dotglob¦failglob¦nocaseglob¦lastpipe¦inherit_errexit›
1 shopt -u nullglob; echo ‹**/*.c¦!(*.txt)¦+([a-z]).txt¦@(notes|words).*¦*.nosuch¦?(a)*›
1 echo ‹**/*.c¦src/**¦!(*.txt|*.log)¦*.nosuch¦@(notes|words)*¦[[:upper:]]*¦{notes,words}.t?t›
1 cat <<< "‹bexp›"‹end›
1 for k in "${!map[@]}"; do echo "$k=${map[$k]}"; done | sort
1 for k in "${‹av›[@]}"; do ‹bout›; done
1 ‹wsrc› | sort | while read -r line; do ((count++)); done; echo "$count"
1 while read -r line; do ((count++)); done < <(‹wsrc›); echo "$count"
1 ‹cmdline› | ‹cmdline›; echo "${PIPESTATUS[@]}"
1 trap 'echo "err $LINENO"' ERR; false; trap - ERR
1 set -o pipefail; false | true; echo $?; set +o pipefail
1 (set -euo pipefail; ‹cmdline› | cat; echo "$undefined"; echo no) 2>&1; echo $?
1 pushd src > /dev/null; dirs; popd; echo "${PWD##*/}"
1 local z=1 2>&1; declare -f f1 | head -n 4
1 declare -n nr=‹sv›; echo "$nr"; nr=‹word›; echo "$‹sv›"; unset -n nr
1 (RANDOM=42; echo $(( RANDOM >= 0 ))); echo "${#SECONDS} $BASH_SUBSHELL ${FUNCNAME[0]}"
1 IFS=‹,¦-¦:›; echo "${arr[*]}" ${arr[*]}; unset IFS
1 case "$‹sv›" in ‹pat›) echo one ;;& *) echo two ;& x) echo three ;; esac
1 coproc cat; echo hi >&${COPROC[1]}; read -r line <&${COPROC[0]}; echo "$line"; exec {COPROC[1]}>&-; wait
1 exec {fd}< notes.txt; read -r -u $fd line; echo "$line"; exec {fd}<&-
1 printf '%s\\n' "${arr[@]}" | sort‹¦ -r¦ -n› | paste -sd ' '
1 time -p true 2>/dev/null; [[ -o errexit ]]; echo $?
1 ‹printf '%s\\n' "${arr[@]}"¦compgen -W 'one two three' t¦enable -n test; type test; enable test¦type -t f1 cd if ls nosuch¦hash -t ls¦caller¦echo "${BASH_VERSINFO[0]}"¦set -o | head -n 3¦shopt | head -n 3¦declare -a | tail -n 1¦builtin echo hi¦printf '%s\\n' "$-"›
1 sleep 0.02 & p=$!; wait -n; echo $?; jobs; [[ $p -gt 0 ]] && echo ok
1 a=(3 1 2); printf '%s\\n' "${a[@]}" | sort -n; a[5]=x; echo "${!a[@]} ${#a[@]}"
1 declare -A m2=([x]=1 [y]="2 3"); for k in x y z; do echo "$k ${m2[$k]-unset}"; done
""")
BLOCKS = lines_of("""
3 for ‹sv› in ‹‹glob›¦a b "c d"¦"$@"¦$(seq ‹2-4›)¦$‹sv›¦"$‹sv›" x¦$(‹wsrc› | head -n 3)›; do§§done‹end›
2 while IFS=‹¦:¦,› read -r ‹sv›‹¦ ‹sv›¦ rest›; do§§done < ‹few.txt¦few.txt¦etc/app.conf¦data/few.csv› | head -n ‹3-9›
2 if [ ‹test› ]; then§§fi
1 if [ ‹test› ]; then§echo yes§else⏎echo "no ‹exp›"⏎fi
1 if ‹grep -q ‹word› ‹txt›¦! true¦cmp -s notes.txt words.txt¦cd nosuch 2>/dev/null›; then§§elif [ ‹test› ]; then⏎echo elif⏎else⏎echo else⏎fi
2 ¿=0; while [ "$¿" -lt ‹2-5› ]; do⏎¿=$((¿+1)) i=$¿§§done‹end›
1 ¿=0; until [ "$¿" -ge ‹2-5› ]; do⏎¿=$((¿+1)); i=$¿§§done
2 case "$‹sv›" in⏎‹pat›|‹word›)§§;;⏎[0-9]*) echo num ;;⏎"") echo empty ;;⏎*) echo "other $‹sv›" ;;⏎esac
1 (§§)‹end›
1 {§§}‹end›
1 ‹wsrc› | head -n ‹2-6› | while read -r ‹sv›; do§§done
1 for ‹sv› in 1 2 3 4; do⏎[ "$‹sv›" = ‹1-4› ] && ‹continue¦break¦exit 4¦continue 2›§§done
""")
BBLOCKS = lines_of("""
2 for ((¿ = ‹0-3›; ¿ < ‹4-7›; ¿++)); do⏎i=$¿§§done‹end›
2 if [[ ‹btest› ]]; then§§else⏎echo not⏎fi
1 ¿=‹4-9›; while (( ¿-- > ‹0-5› )) && (( count++ < 20 )); do⏎n=$¿§§done
1 for ‹sv› in "${‹av›[§]}" {1..2}; do§§done‹end›
1 while IFS=, read -r date region item qty price; do⏎[[ $qty =~ ^[0-9]+$ ]] || continue⏎map[${region:-none}]=$(( ${map[${region:-none}]:-0} + qty ))§§done < data/few.csv
1 if (( ‹bar› )); then§§fi
1 function g1 {⏎local -a v=("$@")§§}; g1 ‹word› "‹str›"
""")
OPTS = """while getopts ‹":¦›‹"abo:v"¦ab:o:vh› opt‹¦ -a -o file rest¦ -bx -v -- -q¦ -o¦ -z -a¦ "$@"›; do
case $opt in
a|v) echo "flag $opt" ;;
o|b) echo "$opt=$OPTARG" ;;
:) echo "needs $OPTARG" ;;
\\?) echo "bad $OPTARG" ;;
esac
done; shift $((OPTIND - 1)); echo "left $# $*"
"""


def block(r, bash, depth=0):
    if r.random() < (0.22 if depth < 3 else 0):
        head, first, *tail = x(r, r.choice(BBLOCKS if bash and r.random() < 0.4 else BLOCKS)).replace("¿", f"q{r.randint(1, 99)}").split("§")
        inner = [block(r, bash, depth + 1) for _ in range(r.choice((1, 1, 2, 2, 3)))]
        return (head, ([first] if first else []) + inner, "\n".join(tail))
    return x(r, r.choice(BASH if bash and r.random() < 0.45 else STATEMENTS))


def script(r, bash):
    nodes = []
    if r.random() < 0.4:
        nodes.append(x(r, "set -‹e¦u¦eu¦euo pipefail¦x¦f¦o pipefail›" if bash else "set -‹e¦u¦eu¦x¦f›"))
    for v in ("name", "line", "path", "str", "msg"):
        nodes.append(v + x(r, "='‹str›'").replace("o'c", "o c"))
    nodes += [x(r, "path=‹notes.txt¦/usr/share/doc/a.tar.gz¦src/main.c¦'my notes.txt'¦./x/../y›"), x(r, "i=0 n=‹0-9› count=‹1-20› total=0 e=")]
    if bash:
        nodes += [x(r, "arr=(‹word› \"b c\" ‹1-9› é) list=(‹one two three¦$(seq 4)¦*.txt¦›)"), "declare -A map=([one]=1 [two]='2 x' ['a b']=c); ref=name"]
    nodes.append(("f1() {", [x(r, "local a=\"${1:-none}\" ‹b¦b=2¦name=inner›")] + [b for b in (block(r, bash, 2) for _ in range(r.choice((1, 2)))) if not re.search("f[12]", str(b))] + [x(r, "‹return ‹0-5›¦echo \"$a\"¦[ \"$a\" = x ]¦echo \"$# $a\"; return $#›")], "}"))
    nodes.append(("f2() {", [x(r, "‹out›"), x(r, "‹[ \"${1:-0}\" -gt 0 ] 2>/dev/null && f2 $(($1 - 1))¦echo \"f2: $*\"¦f1 \"$@\"¦(exit 2)›")], "}"))
    if r.random() < 0.12:
        nodes.append(x(r, OPTS))
    size = r.choice((3, 5, 8, 12, 20, 35))
    nodes += [block(r, bash) for _ in range(size)]
    return nodes


# ---------------------------------------------------------------- awk, sed, and jq
AWKDATA = {"access.log": ("", ["$1", "$7", "$9", "$6"], ["$9", "$10", "NF"]), "logs/app.log": ("", ["$3", "$4", "$NF", "$1"], ["$(NF-1)", "NF", "length($2)"]), "etc/passwd": ("FS = \":\"", ["$1", "$7", "$5"], ["$3", "$4", "length($6)"]),
           "data/sales.csv": ("FS = \",\"", ["$2", "$3", "$1"], ["$4", "$5", "$4 * $5"]), "data/stock.tsv": ("FS = OFS = \"\\t\"", ["$1", "$2"], ["$3", "$4"]), "notes.txt": ("", ["$1", "$2", "$NF"], ["NF", "length"]), "mail/inbox": ("RS = \"\"; FS = \"\\n\"", ["$1", "$2", "$4"], ["NF", "length($0)"]),
           "table.txt": ("", ["$1", "$4"], ["$2", "$3"]), "docs/unicode.txt": ("", ["$1", "$0"], ["length($1)", "NF"]), "numbers.txt": ("", ["$1", "$0"], ["$1", "$1 * 2"]), "src/main.c": ("", ["$1", "$0"], ["NF", "length"]), "data/people.csv": ("FS = \",\"; RS = \"\\r\\n\"", ["$2", "$3", "$4"], ["$1", "NF"])}
AWK = {
    "ns": "‹‹nf›¦‹nf›¦n¦NR¦FNR¦sum[‹sf›]¦cnt[‹sf›]¦length(‹ss›)¦int(‹nf› / ‹2-9›)¦‹nf› ‹+¦-¦*¦%¦/¦^› ‹2-4›¦index(‹ss›, \"‹a¦/¦e›\")¦(‹ns› + ‹ns›)¦max(‹ns›, ‹ns›)¦split(‹ss›, parts, \"‹/¦.¦ ¦¦-›\")¦split(‹ss›, parts, /‹are›/)¦match(‹ss›, /‹are›/)¦‹0-100›¦1e3¦0.1¦-‹ns›¦sqrt(‹1-99›)¦gsub(/‹are›/, \"‹-¦<&>¦¦\\\\&›\")¦strtonum(\"0x‹1-9›f\")¦and(‹ns›, 12)¦x++¦n += 2¦exp(0)¦substr(‹ss›, 1, 2) + 0¦!‹ns›¦!(‹cond›)¦(‹cond›) ? ‹ns› : ‹ns›¦log(10)¦sin(1)¦atan2(0, -1)¦lshift(1, ‹1-8›)¦length(sum)¦asort(cnt, srt)¦mktime(\"2024 03 01 10 20 30\")¦systime() > 0›",
    "ss": "‹‹sf›¦‹sf›¦‹sf›¦$0¦\"‹str›\"¦substr(‹ss›, ‹1-4›)¦substr(‹ss›, ‹-1-5›, ‹1-6›)¦toupper(‹sf›)¦tolower(‹ss›)¦‹ss› \"‹-¦ ¦:›\" ‹ss›¦sprintf(\"‹fmtnum›\", ‹ns›)¦sprintf(\"‹%5s¦%-8s|¦%.2s¦%s/%s›\", ‹ss›, ‹ns›)¦trim(‹ss›)¦last¦gensub(/‹are›/, \"‹<&>¦\\\\1¦\\\\0\\\\0¦›\", \"‹g¦1¦2›\", ‹ss›)¦rep(\"‹*¦ab›\", ‹1-5›)¦parts[1]¦FILENAME¦strftime(\"‹%F¦%H:%M¦%a %j¦%c›\", ‹0-9›00000, 1)¦substr($0, RSTART, RLENGTH)¦(‹cond› ? ‹ss› : \"no\")¦ENVIRON[\"TZ\"]¦typeof(‹ns›)¦last = ‹sf››",
    "are": "‹[0-9]+¦^‹a¦t¦#¦[A-Z]›¦[aeiou]¦‹e¦r›$¦(‹a¦er¦1›|‹b¦the¦0›)¦[[:space:]]+¦[^a-zA-Z]+¦.¦\\.¦(.)(.)¦[[:upper:]][[:lower:]]*¦a*¦\\/¦é¦[0-9]{2,3}¦\\<t¦o\\y¦\\w+›",
    "cond": "‹‹ns› ‹>¦<¦==¦>=¦!=› ‹ns›¦‹sf› ‹==¦!=¦<› \"‹word›\"¦‹ss› ~ /‹are›/¦‹ss› !~ /‹are›/¦/‹are›/¦‹sf› in cnt¦NR > ‹1-9› && ‹cond›¦‹cond› || NF > ‹2-9›¦!(‹sf› in seen)¦NF¦(‹cond›)¦‹ss› == ‹ss›¦‹sf› ~ \"^[‹a-k¦A-Z¦A-k¦0-9a-f›]\"›",
    "ast": "‹print ‹ss›, ‹ns›¦print ‹ss›, ‹ns›¦print ‹ss›¦print¦printf \"%-‹5-20›s %6d\\n\", ‹ss›, ‹ns›¦printf \"‹%s¦%5.1f¦%g¦%08.3f¦%x›|%s\\n\", ‹ns›, ‹ss›¦sum[‹sf›] += ‹ns›¦cnt[‹sf›]++¦seen[‹sf›] = NR¦n++¦n = ‹ns›¦last = ‹ss›¦$‹1-3› = ‹ss›; print¦$(NF+2) = \"z\"; print NF \":\" $0¦NF = ‹1-4›; print¦sub(/‹are›/, \"‹[&]¦¦\\\\&&›\"); print¦gsub(/‹are›/, \"‹[&]¦¦X›\", $‹1-3›); print¦n = split(‹ss›, parts, \"‹ ¦/¦,›\"); for (j = n; j > 0; j--) printf \"%s%s\", parts[j], j > 1 ? \"-\" : \"\\n\"¦for (j = 1; j <= NF && j < 5; j++) s2 = s2 $j; print s2; s2 = \"\"¦grid[‹sf›, NR % 3] = ‹ns›¦delete seen[‹sf›]¦if (match(‹ss›, /(‹are›)(.*)/, parts)) print parts[1], parts[2], RSTART, RLENGTH¦print ‹ss› > \"out/awk.txt\"¦print ‹ss› | \"sort\"¦next¦if (NR > ‹5-50›) exit¦while (n > 20) n -= 7¦do { x++ } while (x < 3)¦print length(sum), x¦if ((getline line) > 0) print \"got \" line¦\"echo sub\" | getline line; close(\"echo sub\"); print line¦print ‹ns› > \"/dev/stderr\"¦switch (‹sf›) { case /‹are›/: print \"re\"; break; case \"‹word›\": print \"w\"; default: print \"d\" }¦print substr(‹ss›, ‹ns›, ‹ns›)¦print ‹ns› ‹ns›, -‹ns› \" \" ‹ns›¦print ‹cond›, ‹cond›¦printf \"%s %s %s\\n\", ‹ns›, ‹ns›, ‹ss›¦printf \"%c%c|%5c\\n\", ‹ns›, ‹ss›, \"é\"¦show(parts, 1)¦$0 = ‹ss›; print NF, $1¦print > (\"out/\" NR % 2)¦FS = \":\"¦nums[NR] = ‹ns›¦print index($0, ‹sf›), $1 $2›",
    "aend": "‹for (k in cnt) print k, cnt[k]¦for (k in sum) printf \"%-12s %8.2f\\n\", k, sum[k]¦m = asorti(cnt, keys); for (j = 1; j <= m; j++) print j, keys[j], cnt[keys[j]]¦m = asort(sum, vals); print m, vals[1], vals[m]¦for (k in grid) { split(k, two, SUBSEP); print two[1] \"/\" two[2], grid[k] }¦print NR, n, last, x+0¦print \"total\", sum[\"‹word›\"] + 0¦while ((getline l2 < \"left.txt\") > 0) c2++; print c2¦printf \"%d%%\\n\", 100 * n / (NR ? NR : 1)¦close(\"out/awk.txt\"); while ((getline l2 < \"out/awk.txt\") > 0) { print \"<\" l2; if (++c3 > 2) break }¦system(\"echo done\")¦exit ‹0-5›¦delete cnt; print length(cnt)¦asort(nums); for (j = 1; j in nums && j < 4; j++) print nums[j]¦print max(3, \"10\"), rep(\"=\", 10), trim(\"  x y \")¦printf \"%s\\n\", 1e6 \" \" 0.1 + 0.2 \" \" 1e300 * 1e300 \" \" 100000000000000000000 \" \" 3.0›",
}
AWKFUN = ["function max(a, b) { return a > b ? a : b }", "function trim(s) { gsub(/^[ \\t]+|[ \\t]+$/, \"\", s); return s }", "function rep(s, n,    r) { while (n-- > 0) r = r s; return r }", "function show(a, d,    i) { for (i = 1; i in a; i++) printf \"%d:%s \", d, a[i]; print \"\" }"]


def awk(r):
    data = r.choice(list(AWKDATA))
    begin, strings, numbers = AWKDATA[data]
    G.update(AWK)
    G["sf"], G["nf"] = (lambda r: r.choice(strings)), (lambda r: r.choice(numbers))
    first = [begin] if begin else []
    first += ["PROCINFO[\"sorted_in\"] = \"@‹ind_str_asc¦val_num_desc¦ind_str_desc¦ind_num_asc¦val_str_asc›\"", "‹OFS = \"‹ | ¦,¦\\t›\"¦n = 0¦ORS = \"\\n\"¦IGNORECASE = 1¦CONVFMT = \"%.3g\"¦OFMT = \"%.2f\"¦x = 3¦print \"start\"¦SUBSEP = \":\"¦printf \"%s\\n\", ARGC›"]
    nodes = [("BEGIN {", [x(r, f) for f in first], "}")] + AWKFUN

    def rule(depth):
        if depth < 3 and r.random() < 0.2:
            return (x(r, "‹if (‹cond›) {¦if (‹cond›) {¦for (j = 1; j <= NF && j < ‹3-6›; j++) {¦for (j = ‹2-4›; j > 0; j--) {›"), [rule(depth + 1) for _ in range(r.randint(1, 3))], x(r, "‹}¦}¦} # note›"))
        return x(r, "‹ast›")
    for _ in range(r.choice((1, 2, 3, 4, 6, 9, 14))):
        nodes.append((x(r, "‹¦‹cond›¦‹cond›¦NR == ‹1-20›¦NR == ‹1-9›, /‹are›/¦/‹are›/¦FNR > 1¦NR % ‹2-5› == 0¦/‹are›/, /‹are›/¦!seen[‹sf›]++› {"), [rule(0) for _ in range(r.choice((1, 2, 2, 3, 5)))], "}"))
    nodes.append(("END {", [x(r, "‹aend›") for _ in range(r.choice((1, 2, 3, 5)))] + ['close("sort")'], "}"))
    files = [data] + ([r.choice(list(AWKDATA))] if r.random() < 0.15 else [])
    return nodes, ["/usr/bin/" + r.choice(("awk", "awk", "gawk")), "-f", "/p/s"] + (["-v", x(r, "x=‹1-9›")] if r.random() < 0.1 else []) + files


G.update({
    "sad": "‹¦¦¦¦‹1-20›¦$¦/‹bre›/¦/‹bre›/¦‹1-9›,‹5-30›¦/‹bre›/,/‹bre›/¦‹1-9›,/‹bre›/¦0,/‹bre›/¦‹1-3›~‹2-5›¦$!¦/‹bre›/!¦1!¦/‹bre›/,+‹1-3›¦‹1-9›,~4¦/‹bre›/I¦2,$›",
    "scmd": "‹s/‹bre›/‹rep›/‹¦g¦g¦2¦p¦I¦gp¦3g¦w out/w›¦s/‹bre›/‹rep›/‹¦g›¦s|‹/¦,¦ ›|‹-¦\\n¦\\t¦\\|›|‹¦g›¦s/\\(‹[a-z]*¦.¦[^ ]*›\\)\\(‹ ¦.*¦[0-9]*›\\)/\\2‹-¦¦[\\1]›\\1/¦s/‹bre›/\\‹U¦u¦L¦l›&‹¦\\E!›/‹¦g›¦s/^/‹  ¦# ¦> ›/¦s/$/‹;¦ <¦\\r›/¦s/[ \\t]*$//¦d¦p¦=¦l¦l 20¦y/‹abc/ABC¦é/e¦ /_¦\\n/,›/¦n¦N¦D¦P¦g¦G¦h¦H¦x¦q¦q‹1-9›¦Q¦i\\⏎  inserted‹¦\\⏎two›¦a\\⏎appended \\t x¦a one line¦i\\  text¦c\\⏎changed¦r etc/group¦r nosuch¦R left.txt¦w out/w¦$!N¦$!{h;d}¦N;s/\\n/ /¦s/\\n/+/g¦F¦z¦e echo run¦s/a/b/;tq¦t¦b¦bq¦Tq¦s/.\\{‹5-30›\\}/&\\n/¦v›",
})
SEDIDIOMS = [":j\n/\\\\$/{\nN\ns/\\\\\\n//\nbj\n}", "/^$/N\n/\\n$/D", ":l\ns/^\\([0-9]*[0-9]\\)\\([0-9]\\{3\\}\\)/\\1,\\2/\ntl", "1!G\nh\n$!d", "/./{H;$!d}\nx\ns/\\n/|/g", "$!N\n/^\\(.*\\)\\n\\1$/!P\nD", "s/<[^>]*>//g", "/^From /,/^$/{\n/^Subject: /{\ns///\nh\n}\n}", "/\\n/!G\ns/\\(.\\)\\(.*\\n\\)/&\\2\\1/\n//D\ns/.//", ":i\ns/^\\(\\s*\\)\\t/\\1    /\nti", "H\n$!d\nx\ns/\\n/,/g\ns/^,//", "N\nN\ns/\\n/,/g", "x\np\nx", "/start/,/end/{//!d}"]


def sed(r):
    ext = r.random() < 0.3
    saved, G["bre"] = G["bre"], G["ere"] if ext else G["bre"]
    nodes = []

    def one(depth):
        if depth < 3 and r.random() < 0.12:
            return (x(r, "‹sad›{"), [one(depth + 1) for _ in range(r.randint(1, 4))], "}")
        t = x(r, "‹scmd›")
        if t[0] in "qQ=Fe" and r.random() < 0.97:  # one address at most
            return x(r, "‹‹1-20›¦$¦/‹bre›/›") + t
        t = t if t[0] in "$/0123456789" else x(r, "‹sad›") + t
        return re.sub(r"\\([()|+{}])", r"\1", t) if ext else t
    idioms = r.sample(SEDIDIOMS, len(SEDIDIOMS)) * 2
    for _ in range(r.choice((2, 4, 7, 10, 16, 25))):
        nodes.append(one(0) if r.random() < 0.9 or ext else idioms.pop())
    G["bre"] = saved
    nodes = [":a"] + nodes + [":q"]
    files = [r.choice(("notes.txt", "access.log", "logs/app.log", "data/sales.csv", "src/main.c", "mail/inbox", "docs/unicode.txt", "docs/README.md", "etc/passwd", "words.txt", "crlf.txt", "nonl.txt", "tabs.txt", "etc/app.conf", "left.txt", "latin1.txt", "numbers.txt")) for _ in range(r.choice((1, 1, 1, 2)))]
    return nodes, ["/usr/bin/sed"] + (["-E"] if ext else []) + r.choice(([], [], [], ["-n"], ["-s"], ["-i.bak"], ["-z"], ["-u"], ["--posix"], ["-l", "30"])) + ["-f", "/p/s"] + files


JQ = {
    "jn": "‹.age¦.score¦.id¦(.tags | length)¦(.name | length)¦(‹jn› ‹+¦-¦*¦/¦%› ‹jn›)¦‹0-50›¦(.score | floor)¦(.age // 0)¦(.address.zip | tonumber)¦([.score, .id] | ‹max¦min¦add›)¦(.score | sqrt)¦(.joined | fromdate)¦1.5¦(.id | -.)¦(.score | ‹round¦ceil¦fabs¦tostring | tonumber›)¦(.tags | index(\"dev\"))¦$n›",
    "js": "‹.name¦.email¦.address.city¦.joined¦(.name | ‹ascii_downcase¦ascii_upcase›)¦\"\\(.name) <\\(.email)>\"¦(.tags | join(\"‹,¦ ¦, ›\"))¦(.email | split(\"@\") | .[‹0-1›])¦(.joined | .[‹0-4›:‹5-10›])¦(.name | test(\"‹^[A-M]¦a¦é›\"‹¦; \"i\"›))¦(.name | ‹sub¦gsub›(\"‹(?<x>[aeiou])¦a¦.›\"; \"‹<\\(.x)>¦-¦›\"))¦(.joined | fromdate | strftime(\"‹%Y-%m¦%A %d %B¦%j %H:%M›\"))¦.address.zip¦(.name | explode | implode)¦(.name | ltrimstr(\"A\") | rtrimstr(\"e\"))¦(‹jn› | tostring)¦(.name + \"-\" + ‹js›)¦(.name * ‹2-3›)¦@‹base64¦uri¦html¦sh¦json¦text› \"v=\\(‹js›)\"¦(.name | @‹base64¦uri¦html¦sh¦json¦text›)¦(‹js› | ascii_downcase)¦(.name | ‹length¦utf8bytelength¦reverse¦startswith(\"A\")¦endswith(\"e\")¦type¦tojson¦@base64 | @base64d›)¦([.name | scan(\"[a-z]\")] | join(\"\"))¦$w¦(.name | ascii_downcase | capture(\"(?<first>.)(?<rest>.*)\"))¦(.email | splits(\"[@.]\"))¦(.address | keys_unsorted)¦(.name[1:3])¦(.joined | strptime(\"%Y-%m-%dT%H:%M:%SZ\") | mktime)¦(.name | trim)›",
    "jc": "‹.active¦.age != null¦‹jn› ‹>¦<¦==¦>=¦!=› ‹jn›¦‹js› ‹==¦<¦!=› ‹js›¦(.tags | contains([\"‹dev¦ops¦été›\"]))¦(.tags | any(. == \"admin\"))¦(.tags | all(length > 2))¦(‹jc› and ‹jc›)¦(‹jc› or ‹jc›)¦(‹jc› | not)¦(.name | inside(\"Alice Bob\"))¦has(\"‹age¦nosuch›\")¦(.address | has(\"zip\"))¦(.tags | index(\"dev\") != null)¦(.age | IN(17, 25, 42))¦(.tags | inside([\"admin\", \"dev\", \"ops\"]))›",
    "jo": "‹{name, v: ‹jn›}¦{id, (‹js› | tostring): ‹jn›}¦{name: ‹js›, n: ‹jn›, ok: (‹jc›)}¦[‹jn›, ‹js›]¦del(.‹tags¦address¦email, .age¦tags[0]›)¦(.tags |= ‹sort¦map(ascii_upcase)¦reverse¦. + [\"x\"]›)¦(.score ‹+=¦*=¦|= . +¦//=¦-=› ‹1-9›)¦(. + {extra: ‹jn›})¦(.address.city = ‹js›)¦with_entries(select(.value | type == \"‹string¦number¦boolean¦null›\"))¦to_entries‹¦[0]¦ | map(.key)¦ | length›¦(.address | to_entries | map(\"\\(.key)=\\(.value)\") | join(\"&\"))¦(. * {address: {zip: ‹jn›}})¦pick(.name, .address.city)¦[paths]‹¦ | length¦[0:3]›¦[paths(type == \"number\")]¦[leaf_paths | join(\".\")?]¦(.a.b.c = ‹jn› | .a)¦getpath([\"address\", \"city\"])¦setpath([\"address\", \"x\"]; ‹jn›)¦delpaths([[\"tags\"], [\"age\"]])¦tojson¦[.[] | type]¦[.. | numbers]¦[.. | strings | length]¦(if ‹jc› then ‹js› elif ‹jc› then ‹jn› else empty end)¦(try (‹js› | tonumber) catch \"bad: \\(.)\")¦(. as {name: $x, address: {city: $c}} | \"\\($x)/\\($c)\")¦(.tags as [$a, $b] | {$a, $b})¦limit(‹1-3›; .tags[], \"z\")¦first(.tags[]?, \"none\")¦[.tags[] as $t | {$t, n: ($t | length)}]¦(reduce .tags[] as $t (\"\"; . + $t[0:1]))¦[foreach .tags[] as $t (0; . + 1; [., $t])]¦(.score as $s | [range(‹0-2›; ‹3-6›; ‹1-2›)] | map(. * $s))¦[.tags | combinations(2)?] | length¦error(\"x\")?¦(label $out | .tags[] | if . == \"dev\" then ., break $out else . end)¦($__loc__ | .line)¦@csv \"\\([.id, .name, .active, .age])\"¦([.id, .name, .score] | @‹tsv¦csv¦json›)¦(.name | @json)¦tostream¦[splits(\"x\")?]¦ltrimstr(1)¦walk(if type == \"number\" then . + 1 else . end)›",
    "jl": "‹map(‹jo›)¦map(select(‹jc›))¦map(select(‹jc›))¦sort_by(‹jn›)¦sort_by(‹js›, ‹jn›)¦group_by(‹js›) | map({k: .[0].name, n: length})¦unique_by(‹js›)¦min_by(‹jn›), max_by(‹jn›)¦.[‹0-3›]¦.[‹1-3›:‹4-6›]¦.[-‹1-3›:]¦reverse¦length¦map(‹jn›) | add¦map(‹jn›) | add / length¦map(.tags[]) | group_by(.) | map({(.[0]): length}) | add¦INDEX(.id) | keys¦[.[] | ‹js›] | unique¦[limit(‹1-4›; .[])]¦map({(.name): .id}) | add¦[.[].tags] | flatten | unique¦any(‹jc›), all(‹jc›)¦to_entries | map(\"\\(.key): \\(.value.name)\")¦first, last¦[.[] | ‹jo›] | .[0:3]¦reduce .[] as $u ({}; .[$u.address.city] += 1)¦map(.age) | map(values) | sort¦[.[] | .name] | index(\"Bob\")¦(map(‹js›) | @‹csv¦tsv¦json¦sh›)¦map(has(\"age\"))¦[.[] | .address.zip | tonumber] | [min, max, add]¦transpose? // \"no\"¦.[] |= (.id | . * 2)¦del(.[] | select(‹jc›)) | length¦map(.name) | tojson | fromjson | .[0]¦. as $all | [range(length)] | map($all[.].name)¦(map(.name) | sort) as $s | ($s | bsearch(\"Bob\")), $s¦map(to_entries | .[0])¦nth(2; .[])¦[.[] | [.name, .id]] | transpose¦isempty(.[] | select(.id > 99))¦until(length < 2; .[1:])¦[while(length > 0; .[1:]) | length]¦splits(\"a\")¦group_by(.active) | map(length)¦add(.[].id)¦map(.score) | (add / length) as $m | map(. - $m | . * .) | add | sqrt¦[.[] | select(‹jc›) | ‹js›]›",
    "jany": "‹.‹name¦db.host¦ports¦ports[1:]¦db.opts.timeout¦limits¦nothing¦text¦empty¦list¦limits.big›¦keys¦paths | join(\"/\")?¦[paths(scalars)] | length¦.ports | map(. + 1) | @csv¦.db.opts | to_entries¦.. | numbers¦.version | split(\".\") | map(tonumber)¦del(.db, .ports)¦.limits.big + 1¦[.[] | type]¦tostream¦.text | @json, @html, @uri, @sh, @base64, length¦.ports as [$a] | $a¦to_entries | map(select(.value)) | from_entries | keys¦.db * {opts: {ssl: null}}¦.ports | contains([80])¦.limits.cpu * 3¦[.ports[] | select(. > 100)] | length¦getpath([\"db\", \"opts\"]) | keys¦.a[3] = 1 | .a¦.ports |= map(tostring) | .ports | join(\"+\")¦ascii¦.nosuch.deeper¦.name.x¦.ports[\"a\"]¦.ports | .[1.7], .[-1], .[9]¦input_line_number¦.text | test(\"Q\"; \"ix\"), [match(\"[a-z]\"; \"g\").offset]¦.ports | until(. == []; .[1:])¦.ports | tojson, tostring, (tojson | fromjson)¦@text, @json¦.db | map_values(type)›",
}


def jq(r):
    G.update(JQ)
    which = r.choice(("users", "users", "users", "users", "events", "config"))
    defs = ["def cap: (.[0:1] | ascii_upcase) + .[1:];", "def inc(f): f + 1;", "def fac: if . <= 1 then 1 else . * (. - 1 | fac) end;", "def rpad($n): . + \" \" * ($n - length);"]
    nodes = r.sample(defs, r.randint(0, 4))
    flags = r.choice(([], [], ["-c"], ["-c"], ["-r"], ["-S"], ["-rj"], ["--tab"], ["-a"], ["-C"], ["-e"], ["--indent", "1"], ["-cr"], ["--arg", "z", "q"]))
    if which == "users":
        for _ in range(r.choice((0, 1, 1, 2, 3))):
            nodes.append(x(r, "‹map(select(‹jc›))¦sort_by(‹jn›)¦map(. + {k: ‹jn›})¦map(.tags |= sort)¦. as $all | .¦.[0:‹2-9›]¦map(if ‹jc› then .score = 1 else . end)¦[.[] | .name |= ascii_upcase]›") + "\n|")
        parts = [x(r, "‹jl›") for _ in range(r.choice((1, 2, 3, 5)))]
        nodes += [p if p.startswith(".[] |=") else f"({p})" for p in parts[:1]] + [f", ({p})" for p in parts[1:]]
    elif which == "events":
        nodes.append(x(r, "‹select(.type == \"buy\")¦.¦. + {day: (.ts | todate | .[0:10])}¦select(.meta?.ref)¦{type, user, a: (.amount // 0)}¦(.meta.n? |= (flatten? // .))›") + "\n|")
        nodes.append(x(r, "‹.ts | todate¦.ts | gmtime | mktime¦[.type, .user, .amount] | @csv¦.amount¦.meta.n¦keys_unsorted¦.¦\"\\(.user)\\t\\(.amount)\"¦.ts | strftime(\"‹dfmt›\")¦.user as $u | $u * 2¦.ts | localtime | strftime(\"%H\")¦tojson | length¦.ts | strflocaltime(\"%F %T\")¦.ts | date, dateadd(\"seconds\"; 10)?¦.amount | tostring, (. * 100 | round)?›".replace("‹dfmt›", "‹%Y-%m-%d¦%a %e %b¦%H:%M:%S¦%j %U %w›")))
        if r.random() < 0.3:
            nodes, flags = ["[inputs | " + nodes[-1] + "] | length, .[0:2]"], flags + ["-n"]
        elif r.random() < 0.3:
            nodes, flags = [x(r, "group_by(.‹type¦user›) | map({k: .[0].type, n: length, s: (map(.amount // 0) | add)}) | sort_by(.‹n¦s¦k›) | .[]")], flags + ["-s"]
    else:
        parts = [x(r, "‹jany›") for _ in range(r.choice((1, 2, 4, 6)))]
        nodes += [f"({parts[0]})"] + [f", ({p})" for p in parts[1:]]
    return nodes, ["/usr/bin/jq", "-f", "/p/s"] + flags + ["--argjson", "n", str(r.randint(0, 40)), "--arg", "w", r.choice(("x y", "Bob", "é"))] + [{"users": "data/users.json", "events": "data/events.jsonl", "config": "data/config.json"}[which]]


# ---------------------------------------------------------------- one program
def wrap(kind, nodes, shell, lc, where, ident, argv=None, tz="UTC", args=(), joint="\n"):
    env = {"PATH": "/usr/bin:/bin", "HOME": "/home/ann", "LC_ALL": lc, "TZ": tz, "USER": "ann"}
    return {"kind": kind, "nodes": nodes, "argv": argv or ["/usr/bin/" + shell, "/p/s", *args], "env": env, "folder": where, "id": ident, "joint": joint}


def program(kind, seed, worker, number):
    r = random.Random(f"{kind}/{seed}/{worker}/{number}")
    lc, tz, argv, args, shell, joint = r.choice(("C", "C.UTF-8", "C.UTF-8", "en_US.UTF-8")), r.choice(("UTC", "UTC", "America/New_York", "Asia/Kolkata")), None, (), "bash", "\n"
    if kind == "pipe":
        nodes, joint = pipe(r), ""
        shell = "bash" if POSIX_ONLY.search("".join(nodes)) or r.random() < 0.6 else "sh"
    elif kind == "script":
        bash = r.random() < 0.65
        nodes, shell = script(r, bash), "bash" if bash else r.choice(("sh", "sh", "sh", "dash", "bash"))
        args = r.choice(((), (), ("one", "two words", "*"), ("-a", "-b", "x", "rest"), ("5", "", "é")))
    else:
        nodes, argv = {"awk": awk, "sed": sed, "jq": jq}[kind](r)
    return wrap(kind, nodes, shell, lc, seed % 1000 * 50 + (number // 40) % 50, f"{worker}/{number}", argv, tz, args, joint)
