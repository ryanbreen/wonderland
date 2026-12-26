// Loops over numbers: a sieve, and the numbers of steps to 1 by the rule of Collatz.
const say = globalThis.print ?? console.log;
const start = Date.now();
function sieve(n) {
  const composite = new Uint8Array(n + 1);
  let count = 0;
  for (let i = 2; i <= n; i++) {
    if (composite[i]) continue;
    count++;
    for (let j = i * i; j <= n; j += i) composite[j] = 1;
  }
  return count;
}
function longest(n) {
  let best = 0, at = 0;
  for (let i = 1; i < n; i++) {
    let x = i, steps = 0;
    while (x !== 1) {
      x = x % 2 === 0 ? x / 2 : 3 * x + 1;
      steps++;
    }
    if (steps > best) {
      best = steps;
      at = i;
    }
  }
  return at;
}
const result = `${sieve(3000000)} ${longest(100000)}`;
say(`loops ${Date.now() - start} ms: ${result}`);
