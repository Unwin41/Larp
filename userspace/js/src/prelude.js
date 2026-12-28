// Yerleşik kitaplığın betik işlevi çağıran bölümü. `N`, Rust'taki yardımcılardır
// (bkz. builtins/). Sayfa Array.prototype'ı değiştirse bile bozulmaması için
// burada hazır yöntemler değil `call(işlev, this, …)` ve `N` kullanılır.
(function (N) {
  "use strict";
  const { call, def, define, callable, species, object, length, toLength, toInteger, items, store } = N;
  const { iterator, asyncIterator, species: SPECIES } = Symbol;
  const G = globalThis, isArray = Array.isArray, has = N.has, mathMin = Math.min, mathMax = Math.max;
  const MAX = Number.MAX_SAFE_INTEGER;

  // ───────────────────────────── Array ─────────────────────────────

  const relative = (v, n, d) => {
    if (v === undefined) return d;
    v = toInteger(v);
    return v < 0 ? mathMax(n + v, 0) : mathMin(v, n);
  };

  // Kararlı birleştirmeli sıralama; tanımsızlar sona
  const mergeSort = (list, f) => {
    let a = [], n = 0, undef = 0;
    const len = length(list);
    for (let i = 0; i < len; i++) if (list[i] === undefined) undef++; else define(a, n++, list[i]);
    // Kısa parçalar araya sokmayla
    for (let s = 0; s < n; s += 8) {
      const e = mathMin(s + 8, n);
      for (let i = s + 1; i < e; i++) {
        const v = a[i];
        let j = i;
        while (j > s && +f(a[j - 1], v) > 0) { a[j] = a[j - 1]; j--; }
        a[j] = v;
      }
    }
    let b = items(a, true);
    for (let w = 8; w < n; w *= 2) {
      for (let s = 0; s < n; s += 2 * w) {
        const m = mathMin(s + w, n), e = mathMin(s + 2 * w, n);
        let i = s, j = m, k = s;
        while (i < m && j < e) b[k++] = +f(a[i], a[j]) > 0 ? a[j++] : a[i++];
        while (i < m) b[k++] = a[i++];
        while (j < e) b[k++] = a[j++];
      }
      const t = a; a = b; b = t;
    }
    for (let i = 0; i < undef; i++) define(a, n + i, undefined);
    return a;
  };

  const compareArg = (f) => {
    if (f !== undefined && !N.isCallable(f)) throw new TypeError("the comparison function must be either a function or undefined");
  };

  const sorted = (list, f) => {
    if (f !== undefined) return mergeSort(list, f);
    let undef = 0, n = 0;
    const a = [], len = length(list);
    for (let i = 0; i < len; i++) if (list[i] === undefined) undef++; else define(a, n++, list[i]);
    const r = N.sortPlain(a);
    for (let i = 0; i < undef; i++) define(r, n + i, undefined);
    return r;
  };

  const flatten = (to, from, n, depth, at, f, t) => {
    for (let i = 0; i < n; i++) {
      if (!has(from, i)) continue;
      let v = from[i];
      if (f) v = call(f, t, v, i, from);
      if (depth > 0 && isArray(v)) at = flatten(to, v, length(v), depth - 1, at);
      else {
        if (at >= MAX) throw new TypeError("array is too long");
        define(to, at++, v);
      }
    }
    return at;
  };

  const finder = (step, wantIndex) => (o, f, t) => {
    o = object(o);
    const n = length(o);
    callable(f);
    for (let i = step > 0 ? 0 : n - 1; step > 0 ? i < n : i >= 0; i += step) {
      const v = o[i];
      if (call(f, t, v, i, o)) return wantIndex ? i : v;
    }
    return wantIndex ? -1 : undefined;
  };
  const find = finder(1, false), findIndex = finder(1, true), findLast = finder(-1, false), findLastIndex = finder(-1, true);

  const arrayMethods = {
    forEach(f) {
      const o = object(this), n = length(o), t = arguments[1];
      callable(f);
      for (let i = 0; i < n; i++) if (has(o, i)) call(f, t, o[i], i, o);
    },
    map(f) {
      const o = object(this), n = length(o), t = arguments[1];
      callable(f);
      const r = species(o, n);
      for (let i = 0; i < n; i++) if (has(o, i)) define(r, i, call(f, t, o[i], i, o));
      return r;
    },
    filter(f) {
      const o = object(this), n = length(o), t = arguments[1];
      callable(f);
      const r = species(o, 0);
      let k = 0;
      for (let i = 0; i < n; i++) {
        if (has(o, i)) {
          const v = o[i];
          if (call(f, t, v, i, o)) define(r, k++, v);
        }
      }
      return r;
    },
    some(f) {
      const o = object(this), n = length(o), t = arguments[1];
      callable(f);
      for (let i = 0; i < n; i++) if (has(o, i) && call(f, t, o[i], i, o)) return true;
      return false;
    },
    every(f) {
      const o = object(this), n = length(o), t = arguments[1];
      callable(f);
      for (let i = 0; i < n; i++) if (has(o, i) && !call(f, t, o[i], i, o)) return false;
      return true;
    },
    reduce(f) {
      const o = object(this), n = length(o);
      callable(f);
      let i = 0, a;
      if (arguments.length > 1) a = arguments[1];
      else {
        while (i < n && !has(o, i)) i++;
        if (i >= n) throw new TypeError("reduce of empty array with no initial value");
        a = o[i++];
      }
      for (; i < n; i++) if (has(o, i)) a = f(a, o[i], i, o);
      return a;
    },
    reduceRight(f) {
      const o = object(this), n = length(o);
      callable(f);
      let i = n - 1, a;
      if (arguments.length > 1) a = arguments[1];
      else {
        while (i >= 0 && !has(o, i)) i--;
        if (i < 0) throw new TypeError("reduce of empty array with no initial value");
        a = o[i--];
      }
      for (; i >= 0; i--) if (has(o, i)) a = f(a, o[i], i, o);
      return a;
    },
    find(f) { return find(this, f, arguments[1]); },
    findIndex(f) { return findIndex(this, f, arguments[1]); },
    findLast(f) { return findLast(this, f, arguments[1]); },
    findLastIndex(f) { return findLastIndex(this, f, arguments[1]); },
    flat() {
      const o = object(this), n = length(o);
      let d = arguments[0];
      d = d === undefined ? 1 : toInteger(d);
      const r = species(o, 0);
      flatten(r, o, n, d, 0);
      return r;
    },
    flatMap(f) {
      const o = object(this), n = length(o);
      callable(f);
      const r = species(o, 0);
      flatten(r, o, n, 1, 0, f, arguments[1]);
      return r;
    },
    sort(f) {
      compareArg(f);
      const o = object(this), n = length(o);
      return store(o, sorted(items(o, false), f), n);
    },
    toSorted(f) {
      compareArg(f);
      const o = object(this);
      if (length(o) > 4294967295) throw new RangeError("invalid array length");
      return sorted(items(o, true), f);
    },
    toLocaleString() {
      const o = object(this), n = length(o);
      let s = "";
      for (let i = 0; i < n; i++) {
        if (i) s += ",";
        const v = o[i];
        if (v !== undefined && v !== null) s += N.toString(v.toLocaleString());
      }
      return s;
    },
    toString() {
      const o = object(this), j = o.join;
      return N.isCallable(j) ? call(j, o) : call(objectToString, o);
    },
  };
  const objectToString = Object.prototype.toString;
  def(Array.prototype, arrayMethods);
  const unscopables = { __proto__: null, at: true, copyWithin: true, entries: true, fill: true, find: true, findIndex: true, findLast: true, findLastIndex: true, flat: true, flatMap: true, includes: true, keys: true, toReversed: true, toSorted: true, toSpliced: true, values: true };
  Object.defineProperty(Array.prototype, Symbol.unscopables, { value: unscopables, configurable: true });

  const method = (o, k) => {
    const f = o[k];
    if (f === undefined || f === null) return undefined;
    return callable(f);
  };
  const isObject = (v) => (typeof v === "object" && v !== null) || typeof v === "function";
  const closeQuietly = (it) => { try { const f = method(it, "return"); if (f) call(f, it); } catch {} };
  const nextOf = (it, next) => {
    const r = call(next, it);
    if (!isObject(r)) throw new TypeError("iterator result is not an object");
    return r;
  };

  def(Array, {
    from(src) {
      const C = this, f = arguments[1], t = arguments[2];
      if (f !== undefined) callable(f);
      const g = method(src, iterator);
      const ctor = N.constructor(C);
      if (g) {
        const r = ctor ? new C() : [];
        const it = call(g, src);
        if (!isObject(it)) throw new TypeError("result of the Symbol.iterator method is not an object");
        const next = it.next;
        let i = 0;
        for (;;) {
          const e = nextOf(it, next);
          if (e.done) break;
          let v = e.value;
          try {
            if (f !== undefined) v = call(f, t, v, i);
            define(r, i, v);
          } catch (x) {
            closeQuietly(it);
            throw x;
          }
          i++;
        }
        r.length = i;
        return r;
      }
      const o = object(src), n = length(o);
      const r = ctor ? new C(n) : new Array(n);
      for (let i = 0; i < n; i++) define(r, i, f !== undefined ? call(f, t, o[i], i) : o[i]);
      r.length = n;
      return r;
    },
    of() {
      const n = arguments.length;
      const r = N.constructor(this) ? new this(n) : [];
      for (let i = 0; i < n; i++) define(r, i, arguments[i]);
      r.length = n;
      return r;
    },
    async fromAsync(src) {
      const C = this, f = arguments[1], t = arguments[2];
      if (f !== undefined) callable(f);
      let g = method(src, asyncIterator);
      const sync = g ? undefined : method(src, iterator);
      if (g || sync) {
        const r = N.constructor(C) ? new C() : [];
        let i = 0;
        for await (let v of { [asyncIterator]: g ? () => call(g, src) : undefined, [iterator]: () => call(sync, src) }) {
          if (f !== undefined) v = await call(f, t, v, i);
          define(r, i++, v);
        }
        r.length = i;
        return r;
      }
      const o = object(src), n = length(o);
      const r = N.constructor(C) ? new C(n) : [];
      for (let i = 0; i < n; i++) {
        let v = await o[i];
        if (f !== undefined) v = await call(f, t, v, i);
        define(r, i, v);
      }
      r.length = n;
      return r;
    },
  });

  // ───────────────────────────── Gezginler ─────────────────────────────

  const IteratorProto = N.proto("iterator");
  const AsyncIteratorProto = N.proto("asyncIterator");

  const Iterator = function Iterator() {
    if (new.target === undefined || new.target === Iterator) throw new TypeError("abstract class Iterator cannot be constructed directly");
  };
  Object.defineProperty(Iterator, "prototype", { value: IteratorProto, writable: false });
  def(G, { Iterator });
  // Uyumluluk: atanabilir ama ilkörneğin kendisini değiştirmez
  const weird = (k, v) => {
    const s = {
      get() { return v; },
      set(x) {
        if (!isObject(this)) throw new TypeError("receiver is not an object");
        if (this === IteratorProto) throw new TypeError("cannot assign to this property");
        if (Object.hasOwn(this, k)) this[k] = x; else Object.defineProperty(this, k, { value: x, writable: true, enumerable: true, configurable: true });
      },
    };
    const name = typeof k === "symbol" ? "[" + k.description + "]" : k;
    Object.defineProperty(s.get, "name", { value: "get " + name, configurable: true });
    Object.defineProperty(s.set, "name", { value: "set " + name, configurable: true });
    Object.defineProperty(IteratorProto, k, { get: s.get, set: s.set, enumerable: false, configurable: true });
  };
  weird(Symbol.toStringTag, "Iterator");
  weird("constructor", Iterator);

  const direct = (o) => {
    if (!isObject(o)) throw new TypeError("receiver is not an object");
    return { it: o, next: o.next };
  };
  const helperState = new WeakMap(), wmGet = WeakMap.prototype.get, wmSet = WeakMap.prototype.set;
  const genNext = Object.getPrototypeOf(function* () {}).prototype.next, genReturn = Object.getPrototypeOf(function* () {}).prototype.return;
  const HelperProto = {
    __proto__: IteratorProto,
    next() {
      const s = call(wmGet, helperState, this);
      if (!s) throw new TypeError("not an Iterator Helper");
      s.started = true;
      return call(genNext, s.gen);
    },
    return() {
      const s = call(wmGet, helperState, this);
      if (!s) throw new TypeError("not an Iterator Helper");
      if (!s.started) {
        s.started = true;
        call(genReturn, s.gen);
        const f = method(s.src, "return");
        if (f && !isObject(call(f, s.src))) throw new TypeError("iterator result is not an object");
        return { value: undefined, done: true };
      }
      return call(genReturn, s.gen);
    },
  };
  hide(HelperProto);
  Object.defineProperty(HelperProto, Symbol.toStringTag, { value: "Iterator Helper", configurable: true });
  function hide(o) {
    const keys = Reflect.ownKeys(o);
    for (let i = 0; i < length(keys); i++) Object.defineProperty(o, keys[i], { enumerable: false });
  }
  const helper = (src, gen) => {
    const h = { __proto__: HelperProto };
    call(wmSet, helperState, h, { __proto__: null, src, gen, started: false });
    return h;
  };
  // Dış yineleme: hata ve erken bitişte kaynağı kapatır
  const walk = (o) => ({
    [iterator]() { return { __proto__: null, next: () => nextOf(o.it, o.next), return: () => { const f = method(o.it, "return"); return f ? call(f, o.it) : {}; } }; },
  });
  const flattenable = (v, strings) => {
    if (!isObject(v) && !(strings && typeof v === "string")) throw new TypeError("value is not an object");
    const f = method(v, iterator);
    const it = f ? call(f, v) : v;
    if (!isObject(it)) throw new TypeError("iterator is not an object");
    return { it, next: it.next };
  };
  const count = (o, v) => {
    let n;
    try {
      n = +v;
      if (n !== n) throw new RangeError("limit must be a number");
      n = toInteger(n);
      if (n < 0 || n > MAX && n < Infinity) throw new RangeError("limit is out of range");
    } catch (e) {
      closeQuietly(o);
      throw e;
    }
    return n;
  };
  const checked = (o, f) => {
    if (!isObject(o)) throw new TypeError("receiver is not an object");
    if (!N.isCallable(f)) {
      closeQuietly(o);
      callable(f);
    }
  };
  def(IteratorProto, {
    map(f) {
      checked(this, f);
      const o = direct(this);
      return helper(this, (function* () { let i = 0; for (const v of walk(o)) yield f(v, i++); })());
    },
    filter(f) {
      checked(this, f);
      const o = direct(this);
      return helper(this, (function* () { let i = 0; for (const v of walk(o)) if (f(v, i++)) yield v; })());
    },
    take(limit) {
      if (!isObject(this)) throw new TypeError("receiver is not an object");
      const n = count(this, limit), o = direct(this);
      return helper(this, (function* () {
        let left = n;
        const w = walk(o)[iterator]();
        if (left === 0) { if (!isObject(w.return())) throw new TypeError("iterator result is not an object"); return; }
        for (const v of walk(o)) { yield v; if (--left === 0) return; }
      })());
    },
    drop(limit) {
      if (!isObject(this)) throw new TypeError("receiver is not an object");
      const n = count(this, limit), o = direct(this);
      return helper(this, (function* () {
        let left = n;
        for (; left > 0; left--) if (nextOf(o.it, o.next).done) return;
        for (const v of walk(o)) yield v;
      })());
    },
    flatMap(f) {
      checked(this, f);
      const o = direct(this);
      return helper(this, (function* () { let i = 0; for (const v of walk(o)) for (const x of walk(flattenable(f(v, i++), false))) yield x; })());
    },
    reduce(f) {
      checked(this, f);
      const o = direct(this);
      let a, i = 0;
      if (arguments.length > 1) a = arguments[1];
      else {
        const e = nextOf(o.it, o.next);
        if (e.done) throw new TypeError("reduce of empty iterator with no initial value");
        a = e.value;
        i = 1;
      }
      for (const v of walk(o)) a = f(a, v, i++);
      return a;
    },
    toArray() {
      const o = direct(this), r = [];
      let i = 0;
      for (const v of walk(o)) define(r, i++, v);
      return r;
    },
    forEach(f) {
      checked(this, f);
      let i = 0;
      for (const v of walk(direct(this))) f(v, i++);
    },
    some(f) {
      checked(this, f);
      let i = 0;
      for (const v of walk(direct(this))) if (f(v, i++)) return true;
      return false;
    },
    every(f) {
      checked(this, f);
      let i = 0;
      for (const v of walk(direct(this))) if (!f(v, i++)) return false;
      return true;
    },
    find(f) {
      checked(this, f);
      let i = 0;
      for (const v of walk(direct(this))) if (f(v, i++)) return v;
    },
  });
  const wrapped = new WeakMap();
  const WrapProto = {
    __proto__: IteratorProto,
    next() { const o = call(wmGet, wrapped, this); return call(o.next, o.it); },
    return() {
      const o = call(wmGet, wrapped, this), f = method(o.it, "return");
      return f ? call(f, o.it) : { value: undefined, done: true };
    },
  };
  hide(WrapProto);
  def(Iterator, {
    from(v) {
      const o = flattenable(v, true);
      if (Reflect.apply(Function.prototype[Symbol.hasInstance], Iterator, [o.it])) return o.it;
      const w = { __proto__: WrapProto };
      call(wmSet, wrapped, w, o);
      return w;
    },
  });

  // Eşzamanlı gezgini async yapan sarmalayıcı (`for await`, `yield*`)
  const settle = (it, r, close) => {
    const done = !!r.done, v = r.value;
    let p;
    try { p = resolved(v); } catch (e) { if (!done && close) closeQuietly(it); throw e; }
    return then(p, (v) => ({ value: v, done }), (e) => { if (!done && close) closeQuietly(it); throw e; });
  };
  Object.defineProperty(AsyncIteratorProto, "%fromSync", { configurable: false, value: (it, next) => ({
    __proto__: AsyncIteratorProto,
    next(v) {
      const n = arguments.length;
      return new PromiseCtor((ok) => {
        const r = n ? call(next, it, v) : call(next, it);
        if (!isObject(r)) throw new TypeError("iterator result is not an object");
        ok(settle(it, r, true));
      });
    },
    return(v) {
      const n = arguments.length;
      return new PromiseCtor((ok) => {
        const f = method(it, "return");
        if (!f) return ok({ value: v, done: true });
        const r = n ? call(f, it, v) : call(f, it);
        if (!isObject(r)) throw new TypeError("iterator result is not an object");
        ok(settle(it, r, false));
      });
    },
    throw(v) {
      return new PromiseCtor((ok) => {
        const f = method(it, "throw");
        if (!f) {
          closeQuietly(it);
          throw new TypeError("iterator does not have a throw method");
        }
        const r = call(f, it, v);
        if (!isObject(r)) throw new TypeError("iterator result is not an object");
        ok(settle(it, r, true));
      });
    },
  }) });
  Object.defineProperty(AsyncIteratorProto, "%after", { value: async (list, f) => {
    for (let i = 0; i < length(list); i++) await list[i];
    return f();
  } });

  // ───────────────────────────── Promise ─────────────────────────────

  const PromiseCtor = Promise, PromiseProto = Promise.prototype;
  const capability = (C) => {
    if (!N.constructor(C)) throw new TypeError("receiver is not a constructor");
    const c = { __proto__: null, promise: undefined, ok: undefined, no: undefined };
    if (C === PromiseCtor) {
      c.promise = new C((ok, no) => { c.ok = ok; c.no = no; });
      return c;
    }
    c.promise = new C(function (ok, no) {
      if (c.ok !== undefined || c.no !== undefined) throw new TypeError("promise executor has already been invoked");
      c.ok = ok;
      c.no = no;
    });
    callable(c.ok);
    callable(c.no);
    return c;
  };
  const speciesOf = (o, d) => {
    const c = o.constructor;
    if (c === undefined) return d;
    if (!isObject(c)) throw new TypeError("constructor is not an object");
    const s = c[SPECIES];
    if (s === undefined || s === null) return d;
    if (!N.constructor(s)) throw new TypeError("species is not a constructor");
    return s;
  };
  const resolveWith = (C, v) => {
    if (N.isPromise(v) && v.constructor === C) return v;
    const c = capability(C);
    call(c.ok, undefined, v);
    return c.promise;
  };
  const resolved = (v) => resolveWith(PromiseCtor, v);
  // Kullanıcının `then`ine bakmadan
  const then = (p, ok, no) => {
    const c = capability(PromiseCtor);
    N.react(p, ok, no, c.ok, c.no);
    return c.promise;
  };
  def(PromiseProto, {
    then(ok, no) {
      if (!N.isPromise(this)) throw new TypeError("receiver is not a promise");
      const c = capability(speciesOf(this, PromiseCtor));
      N.react(this, ok, no, c.ok, c.no);
      return c.promise;
    },
    catch(no) { return this.then(undefined, no); },
    finally(f) {
      if (!isObject(this)) throw new TypeError("receiver is not an object");
      const C = speciesOf(this, PromiseCtor);
      if (!N.isCallable(f)) return this.then(f, f);
      return this.then(
        (v) => resolveWith(C, f()).then(() => v),
        (e) => resolveWith(C, f()).then(() => { throw e; }),
      );
    },
  });
  const combine = (body) => function (list) {
    const C = this, c = capability(C);
    let it, live = false;
    try {
      const resolve = callable(C.resolve);
      const g = method(list, iterator);
      if (!g) throw new TypeError(typeof list + " is not iterable");
      it = call(g, list);
      if (!isObject(it)) throw new TypeError("result of the Symbol.iterator method is not an object");
      const next = it.next;
      const s = body(c, C);
      for (let i = 0; ; i++) {
        const e = nextOf(it, next);
        if (e.done) break;
        const v = e.value;
        live = true;
        s.each(call(resolve, C, v), i);
        live = false;
      }
      s.end();
    } catch (e) {
      if (live) closeQuietly(it);
      call(c.no, undefined, e);
    }
    return c.promise;
  };
  const once = (f) => { let done = false; return function (v) { if (done) return undefined; done = true; return f(v); }; };
  const nameless = (f) => { Object.defineProperty(f, "name", { value: "", configurable: true }); return f; };
  const gather = (wrapOk, wrapNo) => (c) => {
    const out = [];
    let left = 1;
    const put = (i, v) => {
      define(out, i, v);
      if (--left === 0) call(c.ok, undefined, out);
    };
    return {
      each(p, i) {
        left++;
        let done = false;
        const once = (w) => nameless((v) => { if (done) return; done = true; return put(i, w(v)); });
        define(out, i, undefined);
        p.then(once(wrapOk), wrapNo ? once(wrapNo) : c.no);
      },
      end() { if (--left === 0) call(c.ok, undefined, out); },
    };
  };
  const statics = {
    all: combine(gather((v) => v)),
    allSettled: combine(gather((value) => ({ status: "fulfilled", value }), (reason) => ({ status: "rejected", reason }))),
    any: combine((c) => {
      const errors = [];
      let left = 1;
      const fail = () => {
        const e = new AggregateError([], "all promises were rejected");
        Object.defineProperty(e, "errors", { value: errors, writable: true, enumerable: false, configurable: true });
        call(c.no, undefined, e);
      };
      return {
        each(p, i) {
          left++;
          define(errors, i, undefined);
          p.then(c.ok, nameless(once((e) => { define(errors, i, e); if (--left === 0) fail(); })));
        },
        end() { if (--left === 0) fail(); },
      };
    }),
    race: combine((c) => ({ each(p) { p.then(c.ok, c.no); }, end() {} })),
  };
  // `new` ile çağrılamayan yöntemler olsunlar
  def(PromiseCtor, {
    all(list) { return call(statics.all, this, list); },
    allSettled(list) { return call(statics.allSettled, this, list); },
    any(list) { return call(statics.any, this, list); },
    race(list) { return call(statics.race, this, list); },
    resolve(v) {
      if (!isObject(this)) throw new TypeError("receiver is not an object");
      return resolveWith(this, v);
    },
    reject(e) {
      const c = capability(this);
      call(c.no, undefined, e);
      return c.promise;
    },
    withResolvers() {
      const c = capability(this);
      return { promise: c.promise, resolve: c.ok, reject: c.no };
    },
    try(f, ...args) {
      if (!isObject(this)) throw new TypeError("receiver is not an object");
      const c = capability(this);
      try { call(c.ok, undefined, f(...args)); } catch (e) { call(c.no, undefined, e); }
      return c.promise;
    },
  });
  const getSpecies = { get [SPECIES]() { return this; } };
  def(PromiseCtor, getSpecies);
  def(G, { queueMicrotask(f) { callable(f); then(resolved(), () => { f(); }); } });

  // ───────────────────────────── Map, Set, Object ─────────────────────────────

  const mapForEach = (isMap) => (o, f, t) => {
    const w = N.walker(o, isMap);
    callable(f);
    for (let e; (e = N.step(w)); ) call(f, t, e[1], e[0], o);
  };
  const eachOfMap = mapForEach(true), eachOfSet = mapForEach(false);
  def(Map.prototype, { forEach(f) { eachOfMap(this, f, arguments[1]); } });
  def(Set.prototype, { forEach(f) { eachOfSet(this, f, arguments[1]); } });

  const groups = (src, f, key) => {
    if (src === undefined || src === null) throw new TypeError("value is not iterable");
    callable(f);
    const m = new Map(), get = mapGet, set = mapSet;
    let i = 0;
    for (const v of src) {
      const k = key(f(v, i++));
      const l = call(get, m, k);
      if (l) define(l, l.length, v); else call(set, m, k, [v]);
    }
    return m;
  };
  const { get: mapGet, set: mapSet } = Map.prototype;
  const setProto = Set.prototype, { has: setHas, add: setAdd, delete: setDelete } = setProto;
  const setSize = Object.getOwnPropertyDescriptor(setProto, "size").get;
  def(Map, { groupBy(src, f) { return groups(src, f, (k) => (k === 0 ? 0 : k)); } });
  def(Object, {
    groupBy(src, f) {
      const o = { __proto__: null };
      eachOfMap(groups(src, f, (k) => (typeof k === "symbol" ? k : N.toString(k))), (v, k) => define(o, k, v));
      return o;
    },
    fromEntries(src) {
      if (src === undefined || src === null) throw new TypeError("value is not iterable");
      const o = {};
      for (const e of src) {
        if (!isObject(e)) throw new TypeError("iterator value is not an entry object");
        const k = e[0];
        define(o, k, e[1]);
      }
      return o;
    },
  });

  const record = (o) => {
    if (!isObject(o)) throw new TypeError("value is not an object");
    const n = +o.size;
    if (n !== n) throw new TypeError("size is not a number");
    const size = toInteger(n);
    if (size < 0) throw new RangeError("size must not be negative");
    const h = callable(o.has), k = callable(o.keys);
    return {
      size,
      has: (v) => !!call(h, o, v),
      each(f) {
        const it = call(k, o);
        if (!isObject(it)) throw new TypeError("keys() result is not an object");
        const next = it.next;
        for (;;) {
          const e = nextOf(it, next);
          if (e.done) return;
          if (f(e.value) === false) {
            const r = method(it, "return");
            if (r) call(r, it);
            return;
          }
        }
      },
    };
  };
  const copySet = (s) => { const r = new Set(); eachOfSet(s, (v) => call(setAdd, r, v)); return r; };
  const sizeOf = (s) => call(setSize, s);
  def(setProto, {
    union(o) {
      sizeOf(this);
      o = record(o);
      const r = copySet(this);
      o.each((v) => { call(setAdd, r, v); });
      return r;
    },
    intersection(o) {
      const n = sizeOf(this);
      o = record(o);
      const r = new Set();
      if (n <= o.size) eachOfSet(this, (v) => { if (o.has(v)) call(setAdd, r, v); });
      else o.each((v) => { if (call(setHas, this, v)) call(setAdd, r, v); });
      return r;
    },
    difference(o) {
      const n = sizeOf(this);
      o = record(o);
      const r = copySet(this);
      if (n <= o.size) eachOfSet(this, (v) => { if (o.has(v)) call(setDelete, r, v); });
      else o.each((v) => { call(setDelete, r, v); });
      return r;
    },
    symmetricDifference(o) {
      sizeOf(this);
      o = record(o);
      const r = copySet(this);
      o.each((v) => { if (call(setHas, this, v)) call(setDelete, r, v); else call(setAdd, r, v); });
      return r;
    },
    isSubsetOf(o) {
      const n = sizeOf(this);
      o = record(o);
      if (n > o.size) return false;
      const w = N.walker(this, false);
      for (let e; (e = N.step(w)); ) if (!o.has(e[0])) return false;
      return true;
    },
    isSupersetOf(o) {
      const n = sizeOf(this);
      o = record(o);
      if (n < o.size) return false;
      let ok = true;
      o.each((v) => (ok = call(setHas, this, v)));
      return ok;
    },
    isDisjointFrom(o) {
      const n = sizeOf(this);
      o = record(o);
      if (n <= o.size) {
        const w = N.walker(this, false);
        for (let e; (e = N.step(w)); ) if (o.has(e[0])) return false;
        return true;
      }
      let ok = true;
      o.each((v) => (ok = !call(setHas, this, v)));
      return ok;
    },
  });

  // Toplanan nesneleri bildirme zorunluluğu yoktur: hiç bildirilmez
  class FinalizationRegistry {
    #f;
    #tokens = new WeakMap();
    constructor(f) { this.#f = callable(f); }
    register(v, held, token) {
      this.#f;
      if (!isObject(v) && typeof v !== "symbol") throw new TypeError("target must be an object");
      if (v === held) throw new TypeError("target and holdings must not be the same");
      if (token !== undefined) call(wmSet, this.#tokens, token, true);
    }
    unregister(token) {
      const t = this.#tokens;
      if (!isObject(token) && typeof token !== "symbol") throw new TypeError("invalid unregister token");
      return call(wmDelete, t, token);
    }
  }
  const wmDelete = WeakMap.prototype.delete;
  Object.defineProperty(FinalizationRegistry.prototype.register, "length", { value: 2, configurable: true });
  Object.defineProperty(FinalizationRegistry.prototype, Symbol.toStringTag, { value: "FinalizationRegistry", configurable: true });
  def(G, { FinalizationRegistry });

  // ───────────────────────────── String ve RegExp ─────────────────────────────

  const str = (v) => {
    if (v === undefined || v === null) throw new TypeError("String.prototype method called on null or undefined");
    return N.toString(v);
  };
  const need = (v) => { if (v === undefined || v === null) throw new TypeError("String.prototype method called on null or undefined"); };
  const { slice: sslice, indexOf: sindex } = String.prototype;
  const cut = (s, a, b) => call(sslice, s, a, b);
  const hook = (v, k) => (isObject(v) ? method(v, k) : undefined);
  const RegExpCtor = RegExp;
  const replaceText = (s, find, to, all) => {
    const fn = N.isCallable(to);
    if (!fn) to = N.toString(to);
    const n = find.length, step = mathMax(1, n);
    let out = "", end = 0, at = call(sindex, s, find, 0);
    while (at !== -1) {
      const r = fn ? N.toString(call(to, undefined, find, at, s)) : N.substitute(find, s, at, undefined, undefined, to);
      out += cut(s, end, at) + r;
      end = at + n;
      if (!all || at + step > s.length) break;
      at = call(sindex, s, find, at + step);
    }
    return out + cut(s, end);
  };
  def(String.prototype, {
    replace(find, to) {
      need(this);
      const f = hook(find, Symbol.replace);
      if (f) return call(f, find, this, to);
      return replaceText(str(this), N.toString(find), to, false);
    },
    replaceAll(find, to) {
      need(this);
      if (isObject(find)) {
        if (N.isRegExp(find)) {
          const fl = find.flags;
          need(fl);
          if (call(sindex, N.toString(fl), "g") === -1) throw new TypeError("replaceAll must be called with a global RegExp");
        }
        const f = hook(find, Symbol.replace);
        if (f) return call(f, find, this, to);
      }
      return replaceText(str(this), N.toString(find), to, true);
    },
    match(re) {
      need(this);
      const f = hook(re, Symbol.match);
      if (f) return call(f, re, this);
      const s = str(this), r = new RegExpCtor(re);
      return r[Symbol.match](s);
    },
    matchAll(re) {
      need(this);
      if (isObject(re)) {
        if (N.isRegExp(re)) {
          const fl = re.flags;
          need(fl);
          if (call(sindex, N.toString(fl), "g") === -1) throw new TypeError("matchAll must be called with a global RegExp");
        }
        const f = hook(re, Symbol.matchAll);
        if (f) return call(f, re, this);
      }
      const s = str(this), r = new RegExpCtor(re, "g");
      return r[Symbol.matchAll](s);
    },
    search(re) {
      need(this);
      const f = hook(re, Symbol.search);
      if (f) return call(f, re, this);
      const s = str(this), r = new RegExpCtor(re);
      return r[Symbol.search](s);
    },
    split(sep, limit) {
      need(this);
      const f = hook(sep, Symbol.split);
      if (f) return call(f, sep, this, limit);
      const s = str(this), lim = limit === undefined ? 4294967295 : limit >>> 0, t = N.toString(sep);
      if (lim === 0) return [];
      if (sep === undefined) return [s];
      return N.splitText(s, t, lim);
    },
  });
  const tag = (name, el, attr) => ({ [name](v) {
    let o = "<" + el;
    const s = str(this);
    if (attr) o += " " + attr + '="' + replaceText(N.toString(v), '"', "&quot;", true) + '"';
    return o + ">" + s + "</" + el + ">";
  } })[name];
  const htmlTags = { anchor: ["a", "name"], big: ["big"], blink: ["blink"], bold: ["b"], fixed: ["tt"], fontcolor: ["font", "color"], fontsize: ["font", "size"], italics: ["i"], link: ["a", "href"], small: ["small"], strike: ["strike"], sub: ["sub"], sup: ["sup"] };
  for (const k in htmlTags) {
    const f = tag(k, htmlTags[k][0], htmlTags[k][1]);
    Object.defineProperty(f, "length", { value: htmlTags[k][1] ? 1 : 0, configurable: true });
    def(String.prototype, { [k]: f });
  }

  const self = (o) => { if (!isObject(o)) throw new TypeError("receiver is not an object"); return o; };
  const unicodeFlag = (f) => call(sindex, f, "u") !== -1 || call(sindex, f, "v") !== -1;
  const iterProto = N.regexpIterator, iterState = new WeakMap();
  def(iterProto, {
    next() {
      const s = isObject(this) ? call(wmGet, iterState, this) : undefined;
      if (!s) throw new TypeError("not a RegExp String Iterator");
      if (s.done) return { value: undefined, done: true };
      const m = N.exec(s.re, s.s);
      if (m === null) { s.done = true; return { value: undefined, done: true }; }
      if (!s.global) { s.done = true; return { value: m, done: false }; }
      if (N.toString(m[0]) === "") s.re.lastIndex = N.advance(s.s, toLength(s.re.lastIndex), s.unicode);
      return { value: m, done: false };
    },
  });
  def(RegExpCtor.prototype, {
    [Symbol.match](s) {
      const re = self(this);
      s = N.toString(s);
      const fast = N.matchFast(re, s);
      if (fast !== undefined) return fast;
      const fl = N.toString(re.flags);
      if (call(sindex, fl, "g") === -1) return N.exec(re, s);
      const u = unicodeFlag(fl), out = [];
      re.lastIndex = 0;
      for (let n = 0; ; n++) {
        const m = N.exec(re, s);
        if (m === null) return n ? out : null;
        const t = N.toString(m[0]);
        define(out, n, t);
        if (t === "") re.lastIndex = N.advance(s, toLength(re.lastIndex), u);
      }
    },
    [Symbol.matchAll](s) {
      const re = self(this);
      s = N.toString(s);
      const C = speciesOf(re, RegExpCtor), fl = N.toString(re.flags), r = new C(re, fl);
      r.lastIndex = toLength(re.lastIndex);
      const it = { __proto__: iterProto };
      call(wmSet, iterState, it, { __proto__: null, re: r, s, global: call(sindex, fl, "g") !== -1, unicode: unicodeFlag(fl), done: false });
      return it;
    },
    [Symbol.replace](s, to) {
      const re = self(this);
      s = N.toString(s);
      const fn = N.isCallable(to);
      if (!fn) {
        to = N.toString(to);
        const fast = N.replaceFast(re, s, to);
        if (fast !== undefined) return fast;
      }
      const fl = N.toString(re.flags), g = call(sindex, fl, "g") !== -1, u = unicodeFlag(fl);
      if (g) re.lastIndex = 0;
      const found = [];
      let count = 0;
      for (;;) {
        const m = N.exec(re, s);
        if (m === null) break;
        define(found, count++, m);
        if (!g) break;
        if (N.toString(m[0]) === "") re.lastIndex = N.advance(s, toLength(re.lastIndex), u);
      }
      let out = "", end = 0;
      for (let i = 0; i < count; i++) {
        const m = found[i], n = mathMax(length(m) - 1, 0), t = N.toString(m[0]);
        const at = mathMax(mathMin(toInteger(m.index), s.length), 0);
        const caps = [];
        for (let j = 1; j <= n; j++) {
          const c = m[j];
          define(caps, j - 1, c === undefined ? c : N.toString(c));
        }
        let groups = m.groups, r;
        if (fn) {
          const args = [t];
          for (let j = 0; j < n; j++) define(args, j + 1, caps[j]);
          define(args, n + 1, at);
          define(args, n + 2, s);
          if (groups !== undefined) define(args, n + 3, groups);
          r = N.toString(to(...args));
        } else {
          if (groups !== undefined) groups = object(groups);
          r = N.substitute(t, s, at, caps, groups, to);
        }
        if (at >= end) {
          out += cut(s, end, at) + r;
          end = at + t.length;
        }
      }
      return end >= s.length ? out : out + cut(s, end);
    },
    [Symbol.search](s) {
      const re = self(this);
      s = N.toString(s);
      const old = re.lastIndex;
      if (!Object.is(old, 0)) re.lastIndex = 0;
      const m = N.exec(re, s), now = re.lastIndex;
      if (!Object.is(now, old)) re.lastIndex = old;
      return m === null ? -1 : m.index;
    },
    [Symbol.split](s, limit) {
      const re = self(this);
      s = N.toString(s);
      if (limit === undefined || typeof limit === "number") {
        const fast = N.splitFast(re, s, limit === undefined ? 4294967295 : limit >>> 0);
        if (fast !== undefined) return fast;
      }
      const C = speciesOf(re, RegExpCtor), fl = N.toString(re.flags), u = unicodeFlag(fl);
      const r = new C(re, call(sindex, fl, "y") === -1 ? fl + "y" : fl);
      const out = [], lim = limit === undefined ? 4294967295 : limit >>> 0, n = s.length;
      let k = 0;
      if (lim === 0) return out;
      if (n === 0) {
        if (N.exec(r, s) === null) define(out, 0, s);
        return out;
      }
      let p = 0, q = 0;
      while (q < n) {
        r.lastIndex = q;
        const m = N.exec(r, s);
        let e;
        if (m === null || (e = mathMin(toLength(r.lastIndex), n)) === p) { q = N.advance(s, q, u); continue; }
        define(out, k++, cut(s, p, q));
        if (k === lim) return out;
        p = e;
        const c = mathMax(length(m) - 1, 0);
        for (let i = 1; i <= c; i++) {
          define(out, k++, m[i]);
          if (k === lim) return out;
        }
        q = p;
      }
      define(out, k, cut(s, p));
      return out;
    },
  });
  def(RegExpCtor, {
    escape(s) {
      if (typeof s !== "string") throw new TypeError("argument must be a string");
      let out = "";
      for (let i = 0; i < s.length; ) {
        const c = s.codePointAt(i), ch = String.fromCodePoint(c);
        i += ch.length;
        const hex = () => c < 256 ? "\\x" + (c < 16 ? "0" : "") + c.toString(16) : "\\u" + ("000" + c.toString(16)).slice(-4);
        if (out === "" && /[0-9a-zA-Z]/.test(ch)) out += hex();
        else if (/[\^$\\.*+?()[\]{}|\/]/.test(ch)) out += "\\" + ch;
        else if ("\t\n\v\f\r".includes(ch)) out += "\\" + "tnvfr"["\t\n\v\f\r".indexOf(ch)];
        else if (/[,\-=<>#&!%:;@~'`"\s]/.test(ch) || (c >= 0xd800 && c < 0xe000)) out += hex();
        else out += ch;
      }
      return out;
    },
  });

  // ───────────────────────────── Türlü diziler ─────────────────────────────

  const T = N.TypedArray, TP = T.prototype, tlen = N.typed;
  const makeTyped = (C, args) => {
    const r = new C(...args);
    const n = tlen(r);
    if (args.length === 1 && typeof args[0] === "number" && n < args[0]) throw new TypeError("species result is too small");
    return r;
  };
  const typedSpecies = (o, args) => makeTyped(speciesOf(o, G_typed[N.typedName(o)]), args);
  const G_typed = { __proto__: null, Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array };
  const A = Array.prototype;
  const onTyped = (names) => {
    for (let i = 0; i < names.length; i++) {
      const f = A[names[i]], k = names[i];
      const m = { [k](...args) { tlen(this); return call(f, this, ...args); } }[k];
      Object.defineProperty(m, "length", { value: f.length, configurable: true });
      def(TP, { [k]: m });
    }
  };
  onTyped(["at", "every", "find", "findIndex", "findLast", "findLastIndex", "forEach", "includes", "indexOf", "join", "lastIndexOf", "reduce", "reduceRight", "some", "toLocaleString"]);
  def(TP, { toString: A.toString });
  const typedCompare = (f) => (a, b) => { const v = +f(a, b); return v !== v ? 0 : v; };
  def(TP, {
    map(f) {
      const n = tlen(this), t = arguments[1];
      callable(f);
      const r = typedSpecies(this, [n]);
      for (let i = 0; i < n; i++) r[i] = call(f, t, this[i], i, this);
      return r;
    },
    filter(f) {
      const n = tlen(this), t = arguments[1], keep = [];
      callable(f);
      let k = 0;
      for (let i = 0; i < n; i++) { const v = this[i]; if (call(f, t, v, i, this)) define(keep, k++, v); }
      const r = typedSpecies(this, [k]);
      for (let i = 0; i < k; i++) r[i] = keep[i];
      return r;
    },
    slice(a, b) {
      const n = tlen(this), s = relative(a, n, 0), e = relative(b, n, n), c = mathMax(e - s, 0);
      const r = typedSpecies(this, [c]);
      for (let i = 0; i < c; i++) r[i] = this[s + i];
      return r;
    },
    subarray(a, b) {
      const n = tlen(this), s = relative(a, n, 0), e = relative(b, n, n), c = mathMax(e - s, 0);
      const name = N.typedName(this), size = G_typed[name].BYTES_PER_ELEMENT;
      return makeTyped(speciesOf(this, G_typed[name]), [this.buffer, this.byteOffset + s * size, c]);
    },
    sort(f) {
      compareArg(f);
      const n = tlen(this);
      if (f === undefined) return N.sortTyped(this);
      const r = mergeSort(items(this, true), typedCompare(f));
      for (let i = 0; i < n; i++) this[i] = r[i];
      return this;
    },
    toSorted(f) {
      compareArg(f);
      const r = new G_typed[N.typedName(this)](this);
      return call(TP.sort, r, f);
    },
    toReversed() {
      const r = new G_typed[N.typedName(this)](this);
      return call(TP.reverse, r);
    },
    with(i, v) {
      const n = tlen(this);
      i = toInteger(i);
      if (i < 0) i += n;
      v = +v;
      if (i < 0 || i >= n) throw new RangeError("index out of range");
      const r = new G_typed[N.typedName(this)](this);
      r[i] = v;
      return r;
    },
  });
  def(T, {
    from(src) {
      const C = this, f = arguments[1], t = arguments[2];
      if (!N.constructor(C)) throw new TypeError("receiver is not a constructor");
      if (f !== undefined) callable(f);
      const g = method(src, iterator);
      let list;
      if (g) {
        list = [];
        const it = call(g, src);
        if (!isObject(it)) throw new TypeError("result of the Symbol.iterator method is not an object");
        const next = it.next;
        for (let i = 0; ; i++) { const e = nextOf(it, next); if (e.done) break; define(list, i, e.value); }
      } else list = object(src);
      const n = length(list), r = makeTyped(C, [n]);
      for (let i = 0; i < n; i++) r[i] = f !== undefined ? call(f, t, list[i], i) : list[i];
      return r;
    },
    of() {
      const n = arguments.length;
      if (!N.constructor(this)) throw new TypeError("receiver is not a constructor");
      const r = makeTyped(this, [n]);
      for (let i = 0; i < n; i++) r[i] = arguments[i];
      return r;
    },
  });
})
