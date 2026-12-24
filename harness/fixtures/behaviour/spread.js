function sum(...xs) { return xs.reduce((s, x) => s + x, 0); }
const arr = [1, 2, 3];
console.log(sum(...arr), sum(0, ...arr, 4), [...arr, ...[5, 6]].join(","));
const base = { a: 1, b: 2 };
const ext = { ...base, b: 3, c: 4 };
console.log(JSON.stringify(ext), Math.max(...arr));
const parts = [...location.hash.slice(1)];
console.log(parts.length);
// (`[...parts].join("")` of tainted characters joins the runtime's boxes into
// "[object Object]…" after either lowering, so the code is taken directly.)
const code = location.hash.slice(1);
// `eval(...xs)` lowers to `eval.apply(…)`: the runtime hands the tainted box to
// native eval (both lowerings) — so the sinks are reached through a spread call.
function sinks(c, h) { eval(c); document.write(h); }
sinks(...[code, "<b>" + location.hash + "</b>"]);
console.log("END");
