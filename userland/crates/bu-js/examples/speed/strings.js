// Strings: words put together, taken apart, searched, and read character by character.
const say = globalThis.print ?? console.log;
const start = Date.now();
const syllables = ["ka", "to", "mi", "re", "no", "su", "é", "ß"];
let text = "";
for (let i = 0; i < 200000; i++) {
  text += syllables[(i * i) % 8];
  if (i % 5 === 4) text += i % 60 === 59 ? "\n" : " ";
}
let hash = 0;
for (let i = 0; i < text.length; i++) hash = (hash * 31 + text.charCodeAt(i)) | 0;
let vowels = 0;
for (const c of text) if ("aeiou".includes(c)) vowels++;
const words = text.split(/\s/).filter(Boolean);
const upper = words.map((w) => w[0].toUpperCase() + w.slice(1).padEnd(12, ".")).join(",");
let found = 0;
for (let at = text.indexOf("mire"); at >= 0; at = text.indexOf("mire", at + 1)) found++;
const swapped = text.replaceAll("ka", "KA").toLowerCase() === text.toLowerCase();
const back = [...text.slice(0, 100000)].reverse().join("").length;
const result = `${hash} ${vowels} ${words.length} ${upper.length} ${found} ${swapped} ${back}`;
say(`strings ${Date.now() - start} ms: ${result}`);
