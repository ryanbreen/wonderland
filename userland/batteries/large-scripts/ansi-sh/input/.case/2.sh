cd examples; for f in dice shift-right using-as-a-library; do [ -x $f ] && { echo "== $f"; timeout 3 ./$f 2 6 < /dev/null 2>/dev/null | head -c 20000; }; done
