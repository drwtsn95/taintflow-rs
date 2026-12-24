var o = {a: {b: 1}};
var x = o.a.b + o["a"]["b"] + o[1 + 1];
o.a.b = 2;
o["c"] = o.a;
delete o.c;
delete o[x];
for (var k in o.a) x = k;
for (o.k in o) {}
