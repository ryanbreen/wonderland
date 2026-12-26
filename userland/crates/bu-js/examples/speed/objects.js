// Objects: a search tree of class instances, moving points, and names as keys.
const say = globalThis.print ?? console.log;
const start = Date.now();
class Node {
  constructor(key) {
    this.key = key;
    this.left = null;
    this.right = null;
  }
}
class Tree {
  root = null;
  size = 0;
  add(key) {
    if (this.root === null) {
      this.root = new Node(key);
      this.size++;
      return;
    }
    let at = this.root;
    for (;;) {
      if (key === at.key) return;
      const side = key < at.key ? "left" : "right";
      if (at[side] === null) {
        at[side] = new Node(key);
        this.size++;
        return;
      }
      at = at[side];
    }
  }
}
let seed = 42;
const random = () => (seed = (seed * 1103515245 + 12345) % 2147483648);
const tree = new Tree();
for (let i = 0; i < 100000; i++) tree.add(random());
const points = Array.from({ length: 1000 }, (_, i) => ({ x: i, y: -i, vx: i % 7, vy: i % 5 }));
for (let step = 0; step < 500; step++) {
  for (const p of points) {
    p.x += p.vx;
    p.y += p.vy;
  }
}
const counts = {};
for (let i = 0; i < 300000; i++) {
  const key = "k" + (random() % 5000);
  counts[key] = (counts[key] ?? 0) + 1;
}
const sum = points.reduce((s, p) => s + p.x + p.y, 0);
const result = `${tree.size} ${sum} ${Object.keys(counts).length}`;
say(`objects ${Date.now() - start} ms: ${result}`);
