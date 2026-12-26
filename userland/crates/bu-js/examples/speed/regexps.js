// Regular expressions: a log is read, changed, and taken apart.
const say = globalThis.print ?? console.log;
const start = Date.now();
const paths = ["/index.html", "/a/b/c.png", "/search?q=dog&page=2", "/api/v1/users/42"];
const lines = [];
for (let i = 0; i < 20000; i++) {
  const day = String((i % 28) + 1).padStart(2, "0");
  lines.push(`10.0.${i % 256}.${(i * 7) % 256} - [${day}/Dec/2026:10:${i % 60}] "GET ${paths[i % 4]} HTTP/1.1" ${i % 9 ? 200 : 404} ${i * 13}`);
}
const line = /^(?<host>[\d.]+) - \[([^\]]+)\] "(\w+) (\S+) [^"]*" (\d{3}) (\d+)$/;
let bytes = 0, missing = 0;
for (const text of lines) {
  const m = line.exec(text);
  bytes += Number(m[6]);
  if (m[5] === "404") missing++;
}
const all = lines.join("\n");
const days = new Set(all.match(/\b\d\d\/[A-Z][a-z]{2}(?=\/)/g)).size;
const hidden = all.replace(/(\d+)\.(\d+)\.\d+\.\d+/g, "$1.$2.x.x").length;
const ids = [...all.matchAll(/(?:users\/|page=)(\d+)/gi)].reduce((s, m) => s + +m[1], 0);
const either = (all.match(/png|html|jpeg|users/g) ?? []).length;
const lazy = all.split(/"\s*|\s-\s/).length;
const result = `${bytes} ${missing} ${days} ${hidden} ${ids} ${either} ${lazy}`;
say(`regexps ${Date.now() - start} ms: ${result}`);
