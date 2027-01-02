awk -f gron.awk -- -u g; for f in $(find test_data -type f ! -name 'big*' | sort | head -80); do echo "== $f"; awk -f gron.awk $f 2>&1 | head -50; done
