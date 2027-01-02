./shdoc < examples/readme-example.sh; ./shdoc < src 2>/dev/null; gawk -f shdoc < shdoc | head -50
