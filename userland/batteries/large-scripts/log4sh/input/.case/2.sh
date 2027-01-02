cd examples; for f in hello_world test-prop; do for s in dash bash; do echo "== $s $f"; LOG4SH=../log4sh $s ./$f; echo "= $?"; done; done; ls; cat test.log 2>/dev/null | head
