// Sorting: with the library, with and without a function, and with one written here.
const say = globalThis.print ?? console.log;
const start = Date.now();
let seed = 7;
const random = () => (seed = (seed * 1103515245 + 12345) % 2147483648);
const numbers = Array.from({ length: 100000 }, random);
const byLibrary = numbers.toSorted((a, b) => a - b);
const byText = numbers.toSorted();
const people = numbers.map((n) => ({ name: "n" + (n % 1000), age: n % 90 }));
people.sort((a, b) => a.age - b.age || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
function quick(a, low, high) {
  while (low < high) {
    const pivot = a[(low + high) >> 1];
    let i = low, j = high;
    while (i <= j) {
      while (a[i] < pivot) i++;
      while (a[j] > pivot) j--;
      if (i <= j) {
        [a[i], a[j]] = [a[j], a[i]];
        i++;
        j--;
      }
    }
    if (j - low < high - i) {
      quick(a, low, j);
      low = i;
    } else {
      quick(a, i, high);
      high = j;
    }
  }
}
const own = [...numbers];
quick(own, 0, own.length - 1);
const same = own.every((n, i) => n === byLibrary[i]);
const result = `${same} ${byText[500]} ${people[777].name} ${people[99999].age}`;
say(`sorting ${Date.now() - start} ms: ${result}`);
