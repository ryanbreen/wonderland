./clitest --list examples/*.md 2>/dev/null; for f in test/[a-i]*.sh; do ./clitest "$f"; echo "= $? $f"; done
