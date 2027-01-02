export PATH=/work/.case/bin:$PATH
bash ./clitest --diff-options '-u' --color always examples/hello-world.txt examples/cut.md examples/cut-doc.md; sh ./clitest --list-run --prefix tab test/prefix-tab.sh
