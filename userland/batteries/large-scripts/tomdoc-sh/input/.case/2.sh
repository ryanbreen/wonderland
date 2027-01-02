cd test; for t in *.t; do echo "== $t"; dash ./$t -v; echo "= $?"; done
