// Coercion methods (with `coercionMethods` their results go through the runtime; the
// markers stay where they are).
var co = {
    toString() { return "co" },
    valueOf: function () { return 1 },
    toJSON: () => ({ j: 1 }),
    [Symbol.toPrimitive]: (hint) => hint === "number" ? 2 : "p",
    "toString2": () => 0,
};
class Coerced {
    constructor(v) { this.v = v }
    toString() { if (this.v) { return "v" } return "none" }
    static valueOf() { return 3 }
    toJSON = () => this.v;
    [Symbol.toPrimitive](h) { return h }
}
var assigned = {};
assigned.toString = function () { return "a" };
assigned["valueOf"] = (x) => x;
var coercedText = String(co) + JSON.stringify(co) + String(new Coerced(1)) + String(assigned);
