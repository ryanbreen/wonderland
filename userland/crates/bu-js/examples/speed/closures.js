// Closures: counters, functions that make functions, the methods of arrays, and generators.
const say = globalThis.print ?? console.log;
const start = Date.now();
function counter() {
  let n = 0;
  return { up: () => ++n, get: () => n };
}
const counters = Array.from({ length: 100 }, counter);
for (let i = 0; i < 1000000; i++) counters[i % 100].up();
const compose = (...fs) => (x) => fs.reduce((v, f) => f(v), x);
const f = compose((x) => x + 1, (x) => x * 2, (x) => x - 3);
let sum = 0;
for (let i = 0; i < 100000; i++) sum += f(i);
const list = Array.from({ length: 200000 }, (_, i) => i);
const even = list.map((x) => x * 3).filter((x) => x % 2 === 0).reduce((a, b) => a + b, 0);
function* take(n, from) {
  for (const x of from) {
    if (n-- <= 0) return;
    yield x;
  }
}
function* naturals() {
  for (let i = 0; ; i++) yield i;
}
let made = 0;
for (const x of take(200000, naturals())) made += x;
const cache = new Map();
const slow = (n) => (n < 2 ? n : memo(n - 1) + memo(n - 2));
const memo = (n) => {
  if (!cache.has(n)) cache.set(n, slow(n));
  return cache.get(n);
};
for (let i = 0; i < 1000; i++) {
  cache.clear();
  memo(60);
}
const result = `${counters[7].get()} ${sum} ${even} ${made} ${memo(60)}`;
say(`closures ${Date.now() - start} ms: ${result}`);
