// JSON: a list of records is written, read, changed, and written again.
const say = globalThis.print ?? console.log;
const start = Date.now();
const records = [];
for (let i = 0; i < 20000; i++) {
  records.push({
    id: i,
    name: `record "${i}"`,
    price: i / 8,
    tags: ["one", "two\n", "žluťoučký"],
    size: { w: i % 100, h: i % 70, deep: { flag: i % 2 === 0, none: null } },
  });
}
let text = JSON.stringify(records);
let total = 0;
for (let round = 0; round < 4; round++) {
  const read = JSON.parse(text);
  for (const r of read) {
    total += r.size.w * r.size.h + (r.size.deep.flag ? 1 : 0);
    r.price += 0.1;
  }
  text = JSON.stringify(read);
}
const pretty = JSON.stringify(JSON.parse(text).slice(0, 5000), null, 2).length;
const some = JSON.stringify(records, ["id", "name"]).length;
const revived = JSON.parse(text, (k, v) => (k === "tags" ? v.length : v))[9].tags;
const result = `${text.length} ${total} ${pretty} ${some} ${revived}`;
say(`json ${Date.now() - start} ms: ${result}`);
