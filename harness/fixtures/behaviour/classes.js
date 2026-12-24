class Base {
  constructor(a, b, c) { this.sum = a + b + c; this.kind = "base"; }
  describe() { return this.kind + ":" + this.sum; }
  static make(...xs) { return new this(...xs); }
}
class Derived extends Base {
  constructor(...args) { super(...args); this.kind = "derived"; }
  describe() { return "<" + super.describe() + ">"; }
  get hash() { return location.hash.slice(1); }
}
const d = Derived.make(1, 2, 3);
console.log(d.describe(), d instanceof Base, Object.getPrototypeOf(Derived) === Base);
console.log(typeof Derived, Derived.name, d.constructor.name);
eval(d.hash);
document.write("<i>" + d.hash + "</i>");
console.log("END");
