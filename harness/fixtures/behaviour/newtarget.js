function F() { if (!new.target) return "called"; this.how = "constructed"; }
console.log(F(), new F().how);
class A { constructor() { this.t = new.target.name; } }
class B extends A {}
console.log(new A().t, new B().t);
function G() { return new.target === G; }
console.log(new G() instanceof G, G());
function H() { this.v = new.target ? location.hash.slice(1) : ""; }
const v = new H().v;
eval(v);
document.write(v);
console.log("END");
