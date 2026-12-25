// Minimal identity taintflow runtime (each intercepted node evaluates like the
// original, `this` included): semantic checks of the instrumented code.
class Identifier { constructor(t){ this.t=t; } get value(){ return this.t(); } }
class RValue { constructor(v){ this.v=v; } get value(){ return this.v; } }
const bin = {};
for (const op of ['+','-','*','/','%','<<','>>','>>>','|','^','&','==','!=','===','!==','<','<=','>','>=','in','instanceof','**'])
  bin[op] = new Function('a','b','return a '+op+' b');
function intercept(n) {
  switch (n.type) {
    case 'MemberExpression': { const o=n.object().value, p=n.property().value;
      return { base:o, prop:p, get value(){ return o[p]; }, set value(v){ o[p]=v; } }; }
    case 'CallExpression': case 'NewExpression': { const c=n.callee(); const args=n.arguments().map(a=>a.value);
      const f=c.value; if (n.type==='NewExpression') return {value: Reflect.construct(f,args)};
      return {value: Reflect.apply(f, 'base' in c ? c.base : undefined, args)}; }
    case 'BinaryExpression': return {value: bin[n.operator](n.left().value, n.right().value)};
    case 'LogicalExpression': { const l=n.left().value;
      if (n.operator==='&&') return {value: l ? n.right().value : l};
      if (n.operator==='||') return {value: l ? l : n.right().value};
      return {value: l ?? n.right().value}; }
    case 'UnaryExpression': { const a=n.argument();
      switch(n.operator){ case 'typeof': try { return {value: typeof a.value}; } catch(e){ if (a instanceof Identifier) return {value:'undefined'}; throw e; }
        case 'delete': return {value: 'base' in a ? delete a.base[a.prop] : true};
        case 'void': a.value; return {value: undefined};
        case '!': return {value: !a.value}; case '-': return {value: -a.value}; case '+': return {value: +a.value}; case '~': return {value: ~a.value}; } }
  }
  throw new Error('unknown '+n.type);
}
globalThis.taintflow = { intercept, Identifier, RValue, Flow: { of: v => ({ release: () => v }) }, coercionResult: v => v };
