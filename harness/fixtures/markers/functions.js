// Every kind of function, reachable from the globals; non-ASCII text before and inside them.
var greeting = "héllo 😀 𝒳 \u2028";
function declared(a, b) { return a + b }
function   spaced ( a ) /* c */ { /* inner */ }
var expr = function named(x) { return x * 2 };
var anon = function () {};
var arrow = (x) => x + 1;
var arrowBody = async (x) => { await x; return "😀" };
var paren = () => ({ a: 1 });
var nested = () => () => "𝒳";
var inner = nested();
function* gen() { yield 1 }
async function asyncFn(a = () => 1, { b } = {}) { return a }
var obj = {
    method() { return "é" },
    get prop() { return 1 },
    set prop(v) {},
    async *agen() {},
    ["comp" + "uted"]() {},
    arrowProp: (y) => y,
};
class Base { constructor(x) { this.x = x } m() { return 1 } static s() {} static get g() { return 2 } }
class Derived extends Base {}
class Empty { constructor() {} }
class NoCtor { field = () => 1; static /* c */ async  st() {} #priv() {} callPriv() { return this.#priv } }
var ClassExpr = class Named { method() {} };
const lexical = function () { return "lexical" };
let lexicalArrow = () => 0;
class Lexical { m() {} }
var instance = new NoCtor();
var priv = instance.callPriv();
var derivedInstance = new Derived(1);
