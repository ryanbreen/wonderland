export PATH=/work/.case/bin:$PATH
./clitest --list examples/c*.md 2>/dev/null; for f in $(grep -L -e --perl -e --regex test/[a-o]*.sh); do ./clitest "$f"; echo "= $? $f"; done
