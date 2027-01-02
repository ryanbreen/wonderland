cd examples; for f in *.sh; do echo "== $f"; sh ./$f --help; sh ./$f -v --flag-a --param=5 x y; sh ./$f --nosuch; echo "= $?"; done
