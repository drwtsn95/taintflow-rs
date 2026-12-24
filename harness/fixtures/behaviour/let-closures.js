const fns = [];
for (let i = 0; i < 3; i++) fns.push(() => i);
console.log(fns.map((f) => f()).join(","));
const fns2 = [];
for (const k in { a: 1, b: 2 }) fns2.push(() => k);
console.log(fns2.map((f) => f()).join(","));
let j = 0; const fns3 = [];
while (j < 2) { let c = j * 10; fns3.push(() => c); j++; }
console.log(fns3.map((f) => f()).join(","));
{ let shadow = "inner"; console.log(shadow); }
try { undeclaredTdz; } catch (e) { console.log("ref", e.name); }
let h;
for (let i = 0; i < 1; i++) { h = () => location.hash.slice(1); }
eval(h());
document.write(h());
console.log("END");
