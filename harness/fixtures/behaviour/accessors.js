const o = {
  _v: 1,
  get v() { return this._v * 10; },
  set v(x) { this._v = x + 1; },
};
o.v = 4;
console.log(o.v, Object.keys(o).join(","));
class C { #p = 2; get p() { return this.#p; } set p(x) { this.#p = x * 3; } static get s() { return "static"; } }
const c = new C(); c.p = 5;
console.log(c.p, C.s);
const h = { get src() { return location.hash; } };
eval(h.src.slice(1));
document.write(h.src);
console.log("END");
