const s = Symbol("desc");
console.log(typeof s, s.toString(), s.description, typeof Symbol.iterator);
console.log(typeof 1, typeof "x", typeof undefined, typeof null, typeof {}, typeof (() => 1), typeof 1n);
const iterable = { *[Symbol.iterator]() { yield 1; yield 2; } };
console.log([...iterable].join(","));
const tagged = { [Symbol.toStringTag]: "Custom" };
console.log(Object.prototype.toString.call(tagged));
console.log(typeof undeclaredVariable, typeof location.hash);
const h = location.hash;
if (typeof h === "string") { eval(h.slice(1)); document.write(h); }
console.log("END");
