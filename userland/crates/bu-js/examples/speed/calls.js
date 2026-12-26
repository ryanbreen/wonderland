// Calls: Fibonacci, the function of Ackermann, and eight queens.
const say = globalThis.print ?? console.log;
const start = Date.now();
function fib(n) {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}
function ackermann(m, n) {
  if (m === 0) return n + 1;
  if (n === 0) return ackermann(m - 1, 1);
  return ackermann(m - 1, ackermann(m, n - 1));
}
function queens(size, row, columns, left, right) {
  if (row === size) return 1;
  let count = 0;
  for (let c = 0; c < size; c++) {
    const bit = 1 << c;
    if (columns & bit || left & (1 << (row + c)) || right & (1 << (row - c + size))) continue;
    count += queens(size, row + 1, columns | bit, left | (1 << (row + c)), right | (1 << (row - c + size)));
  }
  return count;
}
const result = `${fib(31)} ${ackermann(2, 700)} ${queens(8, 0, 0, 0, 0)}`;
say(`calls ${Date.now() - start} ms: ${result}`);
