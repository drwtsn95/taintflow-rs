function outer(a) {
  "use strict";
  var self = this;
  function inner() { return arguments.length + self.x; }
  return inner.apply(null, arguments);
}
var fe = function named(n) { return n ? n * named(n - 1) : 1; };
try { throw new Error("e"); } catch (e) { log(e.message); } finally { done(); }
with (o) { p = q; }
