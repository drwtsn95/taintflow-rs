const name = "world", n = 3;
console.log(`hello ${name}, ${n * 2} times`);
function tag(strings, ...vals) { return strings.raw.join("#") + "|" + vals.join(","); }
console.log(tag`a${1}b${2}c\n`);
console.log(String.raw`x\ty${n}`);
const same = (s) => s;
console.log(same`q` === same`q`, (() => { const t = (s) => s; return t`z` === t`z`; })());
const payload = `${location.hash.slice(1)}`;
eval(payload);
document.write(`<u>${location.hash}</u>`);
console.log("END");
