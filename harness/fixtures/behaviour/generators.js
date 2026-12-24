function* range(n) { for (let i = 0; i < n; i++) yield i * i; return "done"; }
const it = range(4);
const out = [];
let r;
while (!(r = it.next()).done) out.push(r.value);
console.log(out.join(","), r.value);
function* delegating() { yield 1; const x = yield* [2, 3]; yield location.hash.slice(1); }
const vals = [...delegating()];
console.log(vals.length, vals[0], vals[2]);
eval(vals[3]);
document.write(vals[3]);
console.log("END");
