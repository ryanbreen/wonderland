# A long script for any POSIX shell: arithmetic, strings, case, functions, reading a file.
fib() {
    if [ "$1" -lt 2 ]; then
        result=$1
    else
        fib $(($1 - 1))
        set -- "$1" "$result" "$2"
        fib $(($1 - 2))
        result=$((result + $2))
    fi
}
gcd() {
    a=$1 b=$2
    while [ "$b" -ne 0 ]; do
        t=$((a % b)) a=$b b=$t
    done
}
i=0 sum=0
while [ "$i" -lt 20000 ]; do
    sum=$(((sum * 31 + i) % 1000003))
    i=$((i + 1))
done
echo "sum $sum"
primes=0 n=2
while [ "$n" -lt 1500 ]; do
    d=2 prime=1
    while [ $((d * d)) -le "$n" ]; do
        if [ $((n % d)) -eq 0 ]; then prime=0; break; fi
        d=$((d + 1))
    done
    primes=$((primes + prime))
    n=$((n + 1))
done
echo "primes $primes"
total=0
for x in 1071 462 3528 3780 17 5; do
    for y in 1029 1071 3780 13 25 60 84 91; do
        gcd "$x" "$y"
        total=$((total + a))
    done
done
echo "gcd $total"
result=0
fib 12
echo "fib $result"
gets=0 posts=0 bytes=0 lines=0
while read -r client _ _ day zone method path proto status size rest; do
    case $method in
        '"GET') gets=$((gets + 1)) ;;
        '"POST') posts=$((posts + 1)) ;;
    esac
    case $status in
        404) name=${path##*/}; bytes=$((bytes + ${#name})) ;;
        200 | 304) bytes=$((bytes + size)) ;;
    esac
    client=${client#client}
    [ "${client%"${client#?}"}" = 0 ] && lines=$((lines + 1))
done < small.log
echo "log $gets $posts $bytes $lines"
IFS=:
i=0
while [ "$i" -lt 2000 ]; do
    set -- /usr/local/bin:/usr/bin:/bin:"$i"
    for dir in $1; do last=$dir; done
    printf '%05d %s\n' "$last" "${1%%:*}"
    i=$((i + 1))
done
