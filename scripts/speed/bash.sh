# A long script with what people use bash for: arrays, maps, [[ ]], and expansions.
declare -A count last
declare -a order
total=0
while read -r client _ _ day zone method path proto status size rest; do
    method=${method#\"}
    (( count[$method,$status]++ ))
    if [[ $path =~ ^/articles/([0-9]+)$ ]]; then
        id=${BASH_REMATCH[1]}
        [[ -z ${last[$id]} ]] && order+=("$id")
        last[$id]=${client:6}
        (( total += size ))
    fi
done < small.log
for key in GET,200 GET,304 GET,404 POST,200 POST,304 POST,404; do
    printf '%s=%d\n' "$key" "${count[$key]}"
done
echo "total $total, ids ${#order[@]}"
sieve() {
    local -i limit=$1 i j found=0
    local -a composite
    for (( i = 2; i <= limit; i++ )); do
        (( composite[i] )) && continue
        (( found++ ))
        for (( j = i * i; j <= limit; j += i )); do composite[j]=1; done
    done
    echo "primes $found"
}
sieve 20000
text=
for (( i = 0; i < 3000; i++ )); do
    word="item-$i"
    word=${word/item/entry}
    word=${word^^}
    printf -v line '%s:%04x;' "${word//-/_}" "$i"
    text+=$line
done
echo "${#text} ${text:100:40}"
sorted=("${order[@]:0:300}")
for (( i = 1; i < ${#sorted[@]}; i++ )); do
    value=${sorted[i]}
    for (( j = i - 1; j >= 0 && sorted[j] > value; j-- )); do sorted[j+1]=${sorted[j]}; done
    sorted[j+1]=$value
done
echo "${sorted[@]:0:20}"
IFS=, read -ra fields <<< "a,b,c,d"
for (( i = 0; i < 5000; i++ )); do
    case ${fields[i % 4]} in a|c) (( odd++ )) ;; *) (( even++ )) ;; esac
done
echo "$odd $even"
