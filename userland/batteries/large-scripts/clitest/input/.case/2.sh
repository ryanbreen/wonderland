export PATH=/work/.case/bin:$PATH
./clitest --list examples/c*.md 2>/dev/null; for f in test/[a-hj-o]*.sh test/inline-match-[a-o]*.sh; do ./clitest "$f"; echo "= $? $f"; done
