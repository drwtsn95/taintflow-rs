const { a = 1, b: { c = 2, d } = {}, ...rest } = { b: { d: 4 }, e: 5, f: 6 };
const [x, , y = 10, ...zs] = [1, 2, undefined, 4, 5];
console.log(a, c, d, JSON.stringify(rest), x, y, zs.join("+"));
function f({ p = "dp", q } = {}, [r, s = "ds"] = []) { return [p, q, r, s].join("|"); }
console.log(f(), f({ q: 1 }, [2]));
let m, n;
({ m, n = location.hash } = { m: 3 });
[m, n] = [n, m];
console.log(typeof m, n);
eval(m.slice(1));
document.write(m);
console.log("END");
