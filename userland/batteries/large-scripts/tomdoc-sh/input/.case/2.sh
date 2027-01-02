cd test; for t in *.t; do echo "== $t"; sh ./$t -v; echo "= $?"; done
