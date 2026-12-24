const o = { a: { b: { c: 1 } }, f() { return "called"; }, z: 0, e: "" };
console.log(o?.a?.b?.c, o.x?.y, o.f?.(), o.g?.(), o?.["a"]?.b.c);
console.log(o.z ?? "dz", o.e ?? "de", o.nope ?? "dn", null ?? undefined ?? 5);
let q = null; q ??= 7; let r = 1; r ||= 9; let t = 1; t &&= 8;
console.log(q, r, t);
const src = window?.location?.hash ?? "";
eval(src?.slice(1));
document?.write(src);
console.log("END");
