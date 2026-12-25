'use strict';
// A minimal taintflow runtime for behavioural tests: no taint tracking, only the
// evaluation contract of the descriptions (`intercept`, `Identifier`, `RValue`,
// `Flow.of(…).release()`, `prepareEval`, `prepareEvalStrict`, `forInObject`, `forInKey`). A failed assignment or `delete` throws a TypeError when the
// description says `strict: true`, as the strict original does.
function createRuntime() {
  class Identifier {
    constructor(read) { this.read = read; }
    get value() { return this.read(); }
  }
  class RValue {
    constructor(v) { this.v = v; }
    get value() { return this.v; }
  }
  const value = (quoted) => quoted().value;
  const BINARY = {
    '==': (a, b) => a == b, '!=': (a, b) => a != b, '===': (a, b) => a === b, '!==': (a, b) => a !== b,
    '<': (a, b) => a < b, '<=': (a, b) => a <= b, '>': (a, b) => a > b, '>=': (a, b) => a >= b,
    '+': (a, b) => a + b, '-': (a, b) => a - b, '*': (a, b) => a * b, '/': (a, b) => a / b, '%': (a, b) => a % b,
    '|': (a, b) => a | b, '&': (a, b) => a & b, '^': (a, b) => a ^ b,
    '<<': (a, b) => a << b, '>>': (a, b) => a >> b, '>>>': (a, b) => a >>> b,
    in: (a, b) => a in b, instanceof: (a, b) => a instanceof b,
  };
  const UNARY = { '!': (a) => !a, '-': (a) => -a, '+': (a) => +a, '~': (a) => ~a, void: () => undefined };
  class Member {
    constructor(d) {
      this.object = value(d.object);
      this.property = value(d.property);
      this.strict = d.strict === true;
    }
    get value() { return this.object[this.property]; }
    set value(v) {
      if (!Reflect.set(Object(this.object), this.property, v, this.object) && this.strict) {
        throw new TypeError(`Cannot assign to read only property '${String(this.property)}'`);
      }
    }
  }
  function intercept(d) {
    switch (d.type) {
      case 'MemberExpression':
        return new Member(d);
      case 'CallExpression':
      case 'NewExpression': {
        const callee = d.callee();
        const fn = callee.value;
        const args = d.arguments().map((a) => a.value);
        if (d.type === 'NewExpression') return new RValue(Reflect.construct(fn, args));
        return new RValue(Reflect.apply(fn, callee instanceof Member ? callee.object : undefined, args));
      }
      case 'BinaryExpression':
        return new RValue(BINARY[d.operator](value(d.left), value(d.right)));
      case 'LogicalExpression': {
        const l = value(d.left);
        const pick = d.operator === '&&' ? !l : d.operator === '||' ? !!l : l != null;
        return new RValue(pick ? l : value(d.right));
      }
      case 'UnaryExpression': {
        if (d.operator === 'delete') {
          const arg = d.argument();
          if (!(arg instanceof Member)) return new RValue(true);
          const ok = Reflect.deleteProperty(Object(arg.object), arg.property);
          if (!ok && d.strict === true) throw new TypeError(`Cannot delete property '${String(arg.property)}'`);
          return new RValue(ok);
        }
        if (d.operator === 'typeof') {
          try { return new RValue(typeof value(d.argument)); } catch (e) {
            // By name: the error may come from another realm (a vm context).
            if (e && e.name === 'ReferenceError') return new RValue('undefined');
            throw e;
          }
        }
        return new RValue(UNARY[d.operator](value(d.argument)));
      }
      default:
        throw new Error(`stub runtime: unexpected description ${d.type}`);
    }
  }
  // The argument of a direct eval: the code as it is (no instrumentation of eval code).
  const prepareEval = (code) => code;
  // No wrappers: a for-in enumerates the object itself, the keys are plain.
  const forInObject = (v) => v;
  const forInKey = (o, k) => k;
  return { intercept, Identifier, RValue, prepareEval, prepareEvalStrict: prepareEval, forInObject, forInKey,
    Flow: { of: (v) => ({ release: () => v }) } };
}

module.exports = { createRuntime };
