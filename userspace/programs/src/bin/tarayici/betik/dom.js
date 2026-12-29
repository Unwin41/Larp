// Belge nesne modelinin betik tarafı. `N`: Rust'taki ilkeller (dugum.rs,
// gorunum.rs, yukle.rs, mod.rs). Döndürdüğü nesnenin işlevlerini Rust çağırır.
// Hata metinleri yayımlanmış tarayıcılardaki gibi İngilizcedir.
(function (N) {
  "use strict";
  const G = globalThis;
  const { create, defineProperty, defineProperties, getOwnPropertyDescriptors, setPrototypeOf, assign, keys } = Object;
  const L = Symbol("dinleyiciler"), S = Symbol("durum"), CODE = Symbol("öznitelik işlevleri"), CE = Symbol("özel öğe"), STYLE = Symbol("stil"), SHEET = Symbol("sayfa");
  const hide = (o, k, v) => defineProperty(o, k, { value: v, writable: true, configurable: true, enumerable: false });
  const mix = (o, m) => defineProperties(o, getOwnPropertyDescriptors(m));
  const str = (v) => `${v}`;
  const lower = (s) => str(s).toLowerCase();

  // ───────────────────────────── Hatalar ─────────────────────────────

  const CODES = { IndexSizeError: 1, HierarchyRequestError: 3, WrongDocumentError: 4, InvalidCharacterError: 5, NotFoundError: 8, NotSupportedError: 9, InvalidStateError: 11, SyntaxError: 12, InvalidModificationError: 13, NamespaceError: 14, InvalidAccessError: 15, TypeMismatchError: 17, SecurityError: 18, NetworkError: 19, AbortError: 20, QuotaExceededError: 22, TimeoutError: 23, DataCloneError: 25 };
  class DOMException extends Error {
    constructor(message = "", name = "Error") {
      super(message);
      defineProperty(this, "name", { value: str(name), configurable: true });
      defineProperty(this, "code", { value: CODES[name] ?? 0, configurable: true });
    }
  }
  const fault = (name, message) => new DOMException(message, name);
  const illegal = () => { throw new TypeError("Illegal constructor"); };

  // ───────────────────────────── Olaylar ─────────────────────────────

  const start = N.uptime();
  const nowMs = () => N.uptime() - start;

  class Event {
    constructor(type, init) {
      if (arguments.length === 0) throw new TypeError("1 argument required, but only 0 present.");
      this.type = str(type);
      this.bubbles = !!init?.bubbles;
      this.cancelable = !!init?.cancelable;
      this.composed = !!init?.composed;
      this.target = this.currentTarget = this.srcElement = null;
      this.eventPhase = 0;
      this.defaultPrevented = false;
      this.isTrusted = false;
      this.timeStamp = nowMs();
      hide(this, S, { stop: 0, passive: false, path: null });
    }
    preventDefault() { if (this.cancelable && !this[S].passive) this.defaultPrevented = true; }
    stopPropagation() { this[S].stop ||= 1; }
    stopImmediatePropagation() { this[S].stop = 2; }
    composedPath() { return this[S].path ? this[S].path() : []; }
    get cancelBubble() { return this[S].stop > 0; }
    set cancelBubble(v) { if (v) this.stopPropagation(); }
    get returnValue() { return !this.defaultPrevented; }
    set returnValue(v) { if (!v) this.preventDefault(); }
    initEvent(type, bubbles, cancelable) { this.type = str(type); this.bubbles = !!bubbles; this.cancelable = !!cancelable; }
  }
  for (const [i, k] of ["NONE", "CAPTURING_PHASE", "AT_TARGET", "BUBBLING_PHASE"].entries()) {
    defineProperty(Event, k, { value: i });
    defineProperty(Event.prototype, k, { value: i });
  }
  // (ad, üst sınıf, öntanımlı alanlar)
  const kind = (name, Base, fields) => {
    const names = keys(fields);
    const C = { [name]: class extends Base {
      constructor(type, init) {
        super(type, init);
        for (let i = 0; i < names.length; i++) {
          const k = names[i], v = init?.[k];
          this[k] = v === undefined ? fields[k] : v;
        }
      }
    } }[name];
    return C;
  };
  const CustomEvent = class CustomEvent extends Event {
    constructor(type, init) { super(type, init); this.detail = init?.detail ?? null; }
    initCustomEvent(t, b, c, d) { this.initEvent(t, b, c); this.detail = d; }
  };
  const UIEvent = kind("UIEvent", Event, { view: null, detail: 0, which: 0 });
  const mods = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
  const hasMod = { getModifierState(k) { return !!{ Control: this.ctrlKey, Shift: this.shiftKey, Alt: this.altKey, Meta: this.metaKey }[k]; } };
  const MouseEvent = kind("MouseEvent", UIEvent, { screenX: 0, screenY: 0, clientX: 0, clientY: 0, button: 0, buttons: 0, relatedTarget: null, movementX: 0, movementY: 0, ...mods });
  mix(MouseEvent.prototype, hasMod);
  mix(MouseEvent.prototype, {
    get x() { return this.clientX; }, get y() { return this.clientY; },
    get pageX() { return this.clientX + G.scrollX; }, get pageY() { return this.clientY + G.scrollY; },
    get offsetX() { return this.target?.nodeType === 1 ? this.clientX - N.rect(this.target)[0] : this.clientX; },
    get offsetY() { return this.target?.nodeType === 1 ? this.clientY - N.rect(this.target)[1] : this.clientY; },
    get layerX() { return this.pageX; }, get layerY() { return this.pageY; },
    initMouseEvent(t, b, c, view, detail, sx, sy, cx, cy, ctrlKey, altKey, shiftKey, metaKey, button, relatedTarget) {
      this.initEvent(t, b, c);
      assign(this, { view, detail, screenX: sx, screenY: sy, clientX: cx, clientY: cy, ctrlKey, altKey, shiftKey, metaKey, button, relatedTarget });
    },
  });
  const PointerEvent = kind("PointerEvent", MouseEvent, { pointerId: 0, width: 1, height: 1, pressure: 0, tiltX: 0, tiltY: 0, twist: 0, tangentialPressure: 0, pointerType: "", isPrimary: false });
  mix(PointerEvent.prototype, { getCoalescedEvents() { return [this]; }, getPredictedEvents() { return []; } });
  const DragEvent = kind("DragEvent", MouseEvent, { dataTransfer: null });
  const WheelEvent = kind("WheelEvent", MouseEvent, { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 });
  mix(WheelEvent.prototype, { get wheelDelta() { return this.wheelDeltaY || this.wheelDeltaX; }, get wheelDeltaY() { return -this.deltaY; }, get wheelDeltaX() { return -this.deltaX; } });
  const KeyboardEvent = kind("KeyboardEvent", UIEvent, { key: "", code: "", location: 0, repeat: false, isComposing: false, charCode: 0, keyCode: 0, ...mods });
  mix(KeyboardEvent.prototype, hasMod);
  for (const C of [WheelEvent, KeyboardEvent]) for (const [i, k] of (C === WheelEvent ? ["DOM_DELTA_PIXEL", "DOM_DELTA_LINE", "DOM_DELTA_PAGE"] : ["DOM_KEY_LOCATION_STANDARD", "DOM_KEY_LOCATION_LEFT", "DOM_KEY_LOCATION_RIGHT", "DOM_KEY_LOCATION_NUMPAD"]).entries()) defineProperty(C, k, { value: i });
  const FocusEvent = kind("FocusEvent", UIEvent, { relatedTarget: null });
  const InputEvent = kind("InputEvent", UIEvent, { data: null, inputType: "", isComposing: false, dataTransfer: null });
  const CompositionEvent = kind("CompositionEvent", UIEvent, { data: "" });
  const TouchEvent = kind("TouchEvent", UIEvent, { touches: [], targetTouches: [], changedTouches: [], ...mods });
  const SubmitEvent = kind("SubmitEvent", Event, { submitter: null });
  const MessageEvent = kind("MessageEvent", Event, { data: null, origin: "", lastEventId: "", source: null, ports: [] });
  const ProgressEvent = kind("ProgressEvent", Event, { lengthComputable: false, loaded: 0, total: 0 });
  const PopStateEvent = kind("PopStateEvent", Event, { state: null, hasUAVisualTransition: false });
  const HashChangeEvent = kind("HashChangeEvent", Event, { oldURL: "", newURL: "" });
  const ErrorEvent = kind("ErrorEvent", Event, { message: "", filename: "", lineno: 0, colno: 0, error: null });
  const PromiseRejectionEvent = kind("PromiseRejectionEvent", Event, { promise: null, reason: undefined });
  const StorageEvent = kind("StorageEvent", Event, { key: null, oldValue: null, newValue: null, url: "", storageArea: null });
  const PageTransitionEvent = kind("PageTransitionEvent", Event, { persisted: false });
  const TransitionEvent = kind("TransitionEvent", Event, { propertyName: "", elapsedTime: 0, pseudoElement: "" });
  const AnimationEvent = kind("AnimationEvent", Event, { animationName: "", elapsedTime: 0, pseudoElement: "" });
  const ClipboardEvent = kind("ClipboardEvent", Event, { clipboardData: null });
  const ToggleEvent = kind("ToggleEvent", Event, { oldState: "", newState: "" });
  const MediaQueryListEvent = kind("MediaQueryListEvent", Event, { media: "", matches: false });
  const FormDataEvent = kind("FormDataEvent", Event, { formData: null });
  const CloseEvent = kind("CloseEvent", Event, { wasClean: false, code: 0, reason: "" });

  const report = (e) => {
    const text = N.describe(e);
    const at = /\(?([^\s()]+?):(\d+)(?::(\d+))?\)?\s*$/m.exec(e?.stack ?? "") ?? [];
    const ev = new ErrorEvent("error", { cancelable: true, message: `Uncaught ${text.split("\n")[0]}`, filename: at[1] ?? "", lineno: +at[2] || 0, colno: +at[3] || 0, error: e });
    if (!report.busy) {
      report.busy = true;
      try { dispatch(G, ev); } catch { }
      report.busy = false;
    }
    if (!ev.defaultPrevented) { if (N.info("worker")) N.failed(ev.message, ev.filename, ev.lineno); else N.log("!", text); }
  };

  const listenersOf = (o) => {
    if (!Object.hasOwn(o, L)) hide(o, L, create(null));
    return o[L];
  };
  const options = (o) => typeof o === "boolean" ? { capture: o } : o ?? {};

  class EventTarget {
    addEventListener(type, f, opt) {
      if (f == null) return;
      type = str(type);
      const o = this ?? G, { capture = false, once = false, passive = false, signal } = options(opt);
      if (signal?.aborted) return;
      const map = listenersOf(o), list = map[type] ??= [];
      for (let i = 0; i < list.length; i++) if (list[i].f === f && list[i].capture === !!capture) return;
      list.push({ f, capture: !!capture, once: !!once, passive: !!passive, dead: false, on: false });
      N.listen(type, 1);
      signal?.addEventListener("abort", () => o.removeEventListener(type, f, capture), { once: true });
    }
    removeEventListener(type, f, opt) {
      const o = this ?? G, list = o[L]?.[type], capture = !!options(opt).capture;
      if (!list || !Object.hasOwn(o, L)) return;
      const i = list.findIndex((l) => l.f === f && l.capture === capture && !l.on);
      if (i >= 0) { list[i].dead = true; o[L][type] = list.toSpliced(i, 1); N.listen(type, -1); }
    }
    dispatchEvent(e) {
      if (!(e instanceof Event)) throw new TypeError("parameter 1 is not of type 'Event'.");
      e.isTrusted = false;
      if (e.type === "click" && this?.nodeType === 1) return clicked(this, e, true);
      return dispatch(this ?? G, e);
    }
  }

  // `onclick` ve benzerleri: öznitelikteki metin ilk gerektiğinde derlenir
  const fromAttr = (o, type) => {
    const code = o.nodeType === 1 ? o.getAttribute("on" + type) : null;
    const seen = o[CODE]?.[type];
    if (code === (seen ?? null)) return;
    // Öznitelik değişti: son yazılan geçerlidir
    if (!o[CODE]) hide(o, CODE, create(null));
    o[CODE][type] = code;
    const own = o[L]?.[type]?.some((l) => l.on);
    if (code === null) return setHandler(o, type, null);
    let f = null;
    try {
      const names = type === "error" && o === document.body ? "event, source, lineno, colno, error" : "event";
      f = Function(`return function on${type}(${names}) { with (document) with (this.form ?? {}) with (this) {\n${code}\n} }`)();
    } catch (e) { report(e); }
    setHandler(o, type, f);
    const list = o[L]?.[type], i = list?.findIndex((l) => l.on) ?? -1;
    // Öznitelik öğeyle birlikte vardı: sonradan eklenen dinleyicilerden önce çalışır
    if (i > 0 && !own) o[L][type] = [list[i], ...list.toSpliced(i, 1)];
  };
  const setHandler = (o, type, f) => {
    if (typeof f !== "function" && (typeof f !== "object" || !f)) f = null;
    const map = listenersOf(o), list = map[type] ??= [];
    const i = list.findIndex((l) => l.on);
    if (i >= 0) {
      if (f) list[i].f = f;
      else { list[i].dead = true; map[type] = list.toSpliced(i, 1); N.listen(type, -1); }
    } else if (f) { list.push({ f, capture: false, once: false, passive: false, dead: false, on: true }); N.listen(type, 1); }
  };
  const handlers = (proto, names) => {
    for (const n of names.split(" ")) {
      defineProperty(proto, "on" + n, {
        configurable: true, enumerable: true,
        get() { const o = this ?? G; if (o.nodeType === 1) fromAttr(o, n); return o[L]?.[n]?.find((l) => l.on)?.f ?? null; },
        set(f) { const o = this ?? G; if (o.nodeType === 1) fromAttr(o, n); setHandler(o, n, f); },
      });
    }
  };

  const invoke = (o, e, capture, atTarget) => {
    const list = o[L]?.[e.type];
    if (!list || list.length === 0) return;
    e.currentTarget = o;
    // Dağıtım sırasında eklenenler çağrılmaz
    for (let i = 0, n = list.length; i < n; i++) {
      const l = list[i];
      if (l.dead || l.capture !== capture) continue;
      if (l.once) o.removeEventListener(e.type, l.f, l.capture);
      e[S].passive = l.passive;
      const old = G.event;
      G.event = e;
      try {
        if (l.on) {
          const isError = e.type === "error" && e instanceof ErrorEvent && o === G;
          const r = isError ? l.f.call(o, e.message, e.filename, e.lineno, e.colno, e.error) : (typeof l.f === "function" ? l.f : l.f.handleEvent).call(o, e);
          if (isError ? r === true : r === false) e.preventDefault();
          else if (e.type === "beforeunload" && r != null) e.preventDefault();
        } else if (typeof l.f === "function") l.f.call(o, e);
        else l.f.handleEvent(e);
      } catch (err) { report(err); }
      G.event = old;
      e[S].passive = false;
      if (e[S].stop === 2) return;
    }
  };

  const dispatch = (t, e) => {
    const s = e[S];
    let path;
    if (N.isNode(t)) {
      path = N.path(t, e.type);
      for (let i = 0; i < path.length; i++) if (path[i].nodeType === 1) fromAttr(path[i], e.type);
      if (path[0] !== t) path.unshift(t);
      if (e.type !== "load" && path.at(-1) === document) path.push(G);
      s.path = () => { const v = []; for (let n = t; n; n = n.parentNode) v.push(n); if (v.at(-1) === document) v.push(G); return v; };
    } else { path = [t]; s.path = () => [t]; }
    e.target = e.srcElement = t;
    s.stop = 0;
    e.eventPhase = 1;
    for (let i = path.length - 1; i > 0 && !s.stop; i--) invoke(path[i], e, true);
    if (!s.stop) { e.eventPhase = 2; invoke(t, e, true); if (s.stop < 2) invoke(t, e, false); }
    if (e.bubbles) {
      e.eventPhase = 3;
      for (let i = 1; i < path.length && !s.stop; i++) invoke(path[i], e, false);
    }
    e.eventPhase = 0;
    e.currentTarget = null;
    s.path = null;
    return !e.defaultPrevented;
  };
  const trusted = (e) => { e.isTrusted = true; return e; };
  const fire = (t, type, init, C = Event) => dispatch(t, trusted(new C(type, init)));

  const GLOBAL_EVENTS = "abort animationcancel animationend animationiteration animationstart auxclick beforeinput beforetoggle blur cancel canplay canplaythrough change click close contextmenu copy cuechange cut dblclick drag dragend dragenter dragleave dragover dragstart drop durationchange emptied ended error focus formdata gotpointercapture input invalid keydown keypress keyup load loadeddata loadedmetadata loadstart lostpointercapture mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste pause play playing pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup progress ratechange reset resize scroll scrollend securitypolicyviolation seeked seeking select selectionchange selectstart slotchange stalled submit suspend timeupdate toggle touchcancel touchend touchmove touchstart transitioncancel transitionend transitionrun transitionstart volumechange waiting wheel";
  const WINDOW_EVENTS = "afterprint beforeprint beforeunload hashchange languagechange message messageerror offline online pagehide pageshow popstate rejectionhandled storage unhandledrejection unload";

  // ───────────────────────────── Değişiklik gözlemcileri ─────────────────────────────

  let watchers = []; // {o, target, opt}
  const queued = new Set();
  const note = (type, target, extra) => {
    let first = true, rec;
    for (const w of watchers) {
      const { opt } = w;
      if (w.target !== target && !(opt.subtree && w.target.contains(target))) continue;
      if (type === "childList" ? !opt.childList : type === "attributes" ? !opt.attributes || opt.attributeFilter && !opt.attributeFilter.includes(extra.attributeName) : !opt.characterData) continue;
      if (w.o[S].records.at(-1) === rec && !first) continue;
      if (first) {
        rec = { type, target, addedNodes: [], removedNodes: [], previousSibling: null, nextSibling: null, attributeName: null, attributeNamespace: null, oldValue: null, ...extra };
        setPrototypeOf(rec, MutationRecord.prototype);
        first = false;
      }
      const old = type === "attributes" ? opt.attributeOldValue : opt.characterDataOldValue;
      w.o[S].records.push(old || type === "childList" || rec.oldValue === null ? rec : setPrototypeOf({ ...rec, oldValue: null }, MutationRecord.prototype));
      if (queued.size === 0) queueMicrotask(deliver);
      queued.add(w.o);
    }
  };
  const deliver = () => {
    const list = [...queued];
    queued.clear();
    for (const o of list) {
      const r = o.takeRecords();
      if (r.length) try { o[S].f.call(o, r, o); } catch (e) { report(e); }
    }
  };
  class MutationRecord { constructor() { illegal(); } }
  class MutationObserver {
    constructor(f) {
      if (typeof f !== "function") throw new TypeError("parameter 1 is not a function");
      hide(this, S, { f, records: [] });
    }
    observe(target, opt = {}) {
      if (!N.isNode(target)) throw new TypeError("parameter 1 is not of type 'Node'.");
      opt = { ...opt };
      if (opt.attributes === undefined && (opt.attributeOldValue !== undefined || opt.attributeFilter)) opt.attributes = true;
      if (opt.characterData === undefined && opt.characterDataOldValue !== undefined) opt.characterData = true;
      if (!opt.childList && !opt.attributes && !opt.characterData) throw new TypeError("The options object must set at least one of 'attributes', 'characterData', or 'childList' to true.");
      watchers = watchers.filter((w) => w.o !== this || w.target !== target);
      watchers.push({ o: this, target, opt });
    }
    disconnect() { watchers = watchers.filter((w) => w.o !== this); this[S].records = []; queued.delete(this); }
    takeRecords() { const r = this[S].records; this[S].records = []; return r; }
  }

  // ───────────────────────────── Özel öğeler ─────────────────────────────

  const customs = new Map(), byClass = new Map(), whenDefined = new Map(), making = [];
  let customNames = "";
  const react = (el, name, args) => {
    const f = el[CE]?.[name];
    if (f) try { f.apply(el, args); } catch (e) { report(e); }
  };
  const upgrade = (el) => {
    const def = customs.get(el.localName);
    if (!def || el[CE]) return;
    hide(el, CE, def);
    setPrototypeOf(el, def.C.prototype);
    making.push(el);
    try { new def.C(); } catch (e) { report(e); }
    if (making.at(-1) === el) making.pop();
    if (def.watch.size) for (const k of el.getAttributeNames()) if (def.watch.has(k)) react(el, "changed", [k, null, el.getAttribute(k), null]);
  };
  // Alt ağaçtaki özel öğeler
  const customsIn = (n) => {
    if (n.nodeType !== 1 && n.nodeType !== 11) return [];
    const v = customNames ? [...n.querySelectorAll(customNames)] : [];
    if (n.nodeType === 1 && customs.has(n.localName)) v.unshift(n);
    return v;
  };
  const connect = (n) => { for (const el of customsIn(n)) { upgrade(el); if (el.isConnected) react(el, "connected", []); } };
  const disconnect = (n) => { for (const el of customsIn(n)) react(el, "disconnected", []); };
  class CustomElementRegistry {
    define(name, C, opt) {
      name = str(name);
      if (typeof C !== "function") throw new TypeError("parameter 2 is not a constructor");
      if (!/^[a-z][^\sA-Z/>]*-[^\sA-Z/>]*$/.test(name)) throw fault("SyntaxError", `"${name}" is not a valid custom element name`);
      if (customs.has(name) || byClass.has(C)) throw fault("NotSupportedError", `the name "${name}" or the constructor has already been used with this registry`);
      const p = C.prototype;
      const def = { name: opt?.extends ?? name, C, connected: p.connectedCallback, disconnected: p.disconnectedCallback, adopted: p.adoptedCallback, changed: p.attributeChangedCallback, watch: new Set(p.attributeChangedCallback ? [...(C.observedAttributes ?? [])].map(lower) : []) };
      byClass.set(C, def);
      if (opt?.extends) return;
      customs.set(name, def);
      customNames = [...customs.keys()].join(",");
      for (const el of document.querySelectorAll(name)) { upgrade(el); react(el, "connected", []); }
      whenDefined.get(name)?.resolve(C);
    }
    get(name) { return customs.get(name)?.C; }
    getName(C) { return byClass.get(C)?.name ?? null; }
    whenDefined(name) {
      if (customs.has(name)) return Promise.resolve(customs.get(name).C);
      if (!whenDefined.has(name)) whenDefined.set(name, Promise.withResolvers());
      return whenDefined.get(name).promise;
    }
    upgrade(root) { customsIn(root).forEach(upgrade); }
  }

  // ───────────────────────────── Ağaç işlemleri ─────────────────────────────

  const toNode = (v) => N.isNode(v) ? v : N.create(2, str(v));
  const insert = (p, c, b = null) => {
    if (!N.isNode(c)) throw new TypeError("parameter 1 is not of type 'Node'.");
    if (b !== null && b !== undefined && b.parentNode !== p) throw fault("NotFoundError", "The node before which the new node is to be inserted is not a child of this node.");
    b ??= null;
    if (b === c) b = c.nextSibling;
    const slow = watchers.length > 0 || customs.size > 0;
    const list = c.nodeType === 11 ? [...c.childNodes] : [c];
    if (list.length === 0) return c;
    if (slow && list[0] === c && c.parentNode) detach(c);
    const previousSibling = slow ? b ? b.previousSibling : p.lastChild : null;
    const bits = N.insert(p, c, b);
    if (bits < 0) throw fault("HierarchyRequestError", "The new child element contains the parent.");
    if (slow) {
      if (watchers.length) note("childList", p, { addedNodes: list, previousSibling, nextSibling: b });
      if (bits & 4) list.forEach(connect);
    }
    if (bits & 1) for (const x of list) runScripts(x);
    if (bits & 2) for (const x of list) {
      if (x.localName === "img") picture(x);
      else if (x.nodeType === 1 && x.firstChild) for (const i of x.querySelectorAll("img")) picture(i);
    }
    return c;
  };
  const runScripts = (n) => { try { N.runScripts(n, n[S]?.ordered === true); } catch (e) { report(e); } };
  const detach = (c) => {
    const p = c.parentNode;
    if (!p) return c;
    const slow = watchers.length > 0, live = customs.size > 0 && c.isConnected;
    const extra = slow ? { removedNodes: [c], previousSibling: c.previousSibling, nextSibling: c.nextSibling } : null;
    N.remove(c);
    if (slow) note("childList", p, extra);
    if (live) disconnect(c);
    return c;
  };
  const clear = (n) => {
    if (watchers.length || customs.size) {
      const old = [...n.childNodes], live = customs.size > 0 && n.isConnected;
      N.setText(n, "");
      if (watchers.length && old.length) note("childList", n, { removedNodes: old });
      if (live) old.forEach(disconnect);
    } else N.setText(n, "");
  };
  const fragment = (nodes) => {
    if (nodes.length === 1) return toNode(nodes[0]);
    const f = N.create(4);
    for (const n of nodes) N.insert(f, toNode(n), null);
    return f;
  };
  const fromHtml = (html, context) => {
    const f = N.parse(html, context);
    N.muteScripts(f);
    return f;
  };
  const CX = Symbol("canvas"), RESET = Symbol("reset");
  const setAttr = (n, k, v) => {
    const old = N.setAttr(n, k, v);
    attrChanged(n, k, old, v);
  };
  const attrChanged = (n, k, old, v) => {
    if (watchers.length) note("attributes", n, { attributeName: k, oldValue: old });
    if (n[CE]?.watch.has(k)) react(n, "changed", [k, old, v, null]);
    if (k === "src" || k === "srcset") {
      const t = n.localName;
      if (t === "img") picture(n);
      else if (t === "script" && k === "src" && n.isConnected) runScripts(n);
    } else if (k[0] === "o" && k[1] === "n" && old === null && v !== null) N.listen(k.slice(2), 1);
    if (n[CX] && (k === "width" || k === "height")) n[CX][RESET]();
  };
  const delAttr = (n, k) => {
    const old = N.delAttr(n, k);
    if (old !== null) attrChanged(n, k, old, null);
    return old;
  };

  // Resimler: yüklenince `load`
  const awaited = new Map();
  const picture = (img) => {
    const src = img.currentSrc;
    if (!src) return;
    const s = N.picture(src);
    if (s === undefined) {
      const set = awaited.get(src) ?? new Set();
      awaited.set(src, set.add(img));
      N.ask("picture", src);
    } else later(() => { if (img.currentSrc === src) fire(img, s ? "load" : "error"); });
  };
  const later = (f) => { timers.set(N.timer(0, false), { f, args: [] }); };

  // ───────────────────────────── Listeler ─────────────────────────────

  const AP = Array.prototype;
  const listLike = (C, extra) => {
    mix(C.prototype, extra);
    for (const k of ["entries", "keys", "values", "forEach"]) if (extra.all || k === "values") hide(C.prototype, k, AP[k]);
    delete C.prototype.all;
    hide(C.prototype, Symbol.iterator, AP.values);
    defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
  };
  class NodeList { constructor() { illegal(); } }
  listLike(NodeList, { all: true, get length() { return N.count(this); }, item(i) { return this[i >>> 0] ?? null; } });
  class HTMLCollection { constructor() { illegal(); } }
  listLike(HTMLCollection, { get length() { return N.count(this); }, item(i) { return this[i >>> 0] ?? null; }, namedItem(k) { return this[k] ?? null; } });
  delete HTMLCollection.prototype.values;
  class DOMTokenList { constructor() { illegal(); } }
  const token = (t) => {
    t = str(t);
    if (t === "") throw fault("SyntaxError", "The token provided must not be empty.");
    if (/\s/.test(t)) throw fault("InvalidCharacterError", "The token provided contains HTML space characters, which are not valid in tokens.");
    return t;
  };
  const retoken = (l, op, t) => {
    const slow = watchers.length > 0 || N.tokenNode(l)[CE] !== undefined;
    const n = slow ? N.tokenNode(l) : null, old = slow ? n.getAttribute("class") : null;
    if (N.token(l, op, t) && slow) attrChanged(n, "class", old, n.getAttribute("class"));
  };
  listLike(DOMTokenList, {
    all: true,
    get length() { return N.tokenCount(this); },
    get value() { return N.tokenNode(this).getAttribute("class") ?? ""; },
    set value(v) { setAttr(N.tokenNode(this), "class", str(v)); },
    item(i) { return this[i >>> 0] ?? null; },
    contains(t) { return N.token(this, 0, str(t)); },
    add(...t) { for (const x of t.map(token)) retoken(this, 1, x); },
    remove(...t) { for (const x of t.map(token)) retoken(this, 2, x); },
    toggle(t, force) {
      t = token(t);
      const has = N.token(this, 0, t), want = force === undefined ? !has : !!force;
      if (want !== has) retoken(this, want ? 1 : 2, t);
      return want;
    },
    replace(a, b) { a = token(a); b = token(b); if (!N.token(this, 0, a)) return false; this.value = this.value.split(/\s+/).map((x) => x === a ? b : x).filter((x, i, v) => x && v.indexOf(x) === i).join(" "); return true; },
    supports() { return true; },
    toString() { return this.value; },
  });
  class Attr { constructor() { illegal(); } }
  const attrNode = (el, name, value) => {
    const a = create(Attr.prototype);
    hide(a, S, { el, name, value });
    return a;
  };
  mix(Attr.prototype, {
    get name() { return this[S].name; }, get localName() { return this[S].name.split(":").at(-1); }, get nodeName() { return this[S].name; },
    get prefix() { return this[S].name.includes(":") ? this[S].name.split(":")[0] : null; }, get namespaceURI() { return null; }, get specified() { return true; }, get nodeType() { return 2; },
    get ownerElement() { return this[S].el; }, get ownerDocument() { return document; },
    get value() { const { el, name, value } = this[S]; return el ? el.getAttribute(name) ?? value : value; },
    set value(v) { const { el, name } = this[S]; if (el) setAttr(el, name, str(v)); else this[S].value = str(v); },
    get nodeValue() { return this.value; }, set nodeValue(v) { this.value = v; }, get textContent() { return this.value; }, set textContent(v) { this.value = v; },
    cloneNode() { return attrNode(null, this.name, this.value); },
  });
  class NamedNodeMap { constructor() { illegal(); } }
  const attrMap = (el) => {
    const m = create(NamedNodeMap.prototype), names = el.getAttributeNames();
    hide(m, S, el);
    for (let i = 0; i < names.length; i++) {
      const a = attrNode(el, names[i], el.getAttribute(names[i]));
      m[i] = a;
      if (!(names[i] in m)) hide(m, names[i], a);
    }
    hide(m, "length", names.length);
    return m;
  };
  listLike(NamedNodeMap, {
    item(i) { return this[i >>> 0] ?? null; },
    getNamedItem(k) { return this[S].getAttributeNode(k); },
    setNamedItem(a) { return this[S].setAttributeNode(a); },
    removeNamedItem(k) { const a = this[S].getAttributeNode(k); if (!a) throw fault("NotFoundError", `No item with name '${k}' was found.`); this[S].removeAttribute(k); return a; },
  });
  delete NamedNodeMap.prototype.values;

  // ───────────────────────────── Düğümler ─────────────────────────────

  class Node extends EventTarget { constructor() { illegal(); } }
  const TYPES = { ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4, ENTITY_REFERENCE_NODE: 5, ENTITY_NODE: 6, PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9, DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11, NOTATION_NODE: 12, DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2, DOCUMENT_POSITION_FOLLOWING: 4, DOCUMENT_POSITION_CONTAINS: 8, DOCUMENT_POSITION_CONTAINED_BY: 16, DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32 };
  for (const k in TYPES) for (const o of [Node, Node.prototype]) defineProperty(o, k, { value: TYPES[k], enumerable: true });
  mix(Node.prototype, N.node);
  mix(Node.prototype, {
    appendChild(c) { return insert(this, c); },
    insertBefore(c, b) { return insert(this, c, b); },
    removeChild(c) {
      if (!N.isNode(c)) throw new TypeError("parameter 1 is not of type 'Node'.");
      if (c.parentNode !== this) throw fault("NotFoundError", "The node to be removed is not a child of this node.");
      return detach(c);
    },
    replaceChild(c, old) {
      if (old?.parentNode !== this) throw fault("NotFoundError", "The node to be replaced is not a child of this node.");
      if (c === old) return old;
      let next = old.nextSibling;
      if (next === c) next = c.nextSibling;
      detach(old);
      insert(this, c, next);
      return old;
    },
    cloneNode(deep = false) {
      const c = N.copy(this, !!deep);
      if (customs.size) customsIn(c).forEach(upgrade);
      return c;
    },
    get ownerDocument() { return this === document ? null : document; },
    get nodeValue() { return this.nodeType === 3 || this.nodeType === 8 ? N.data(this) : null; },
    set nodeValue(v) { if (this.nodeType === 3 || this.nodeType === 8) this.data = v; },
    get textContent() { return this.nodeType === 9 ? null : N.text(this); },
    set textContent(v) {
      const t = this.nodeType;
      if (t === 9) return;
      if (t === 3 || t === 8) { this.data = v; return; }
      v = v == null ? "" : str(v);
      if (watchers.length || customs.size) { clear(this); if (v) insert(this, N.create(2, v)); } else N.setText(this, v);
    },
    get baseURI() { return N.info("base"); },
    normalize() {
      for (let c = this.firstChild; c;) {
        const next = c.nextSibling;
        if (c.nodeType === 3) {
          if (c.data === "") detach(c);
          else if (next?.nodeType === 3) { c.data += next.data; detach(next); continue; }
        } else c.normalize();
        c = next;
      }
    },
    isSameNode(o) { return this === o; },
    isEqualNode(o) { return !!o && this.nodeType === o.nodeType && (this.nodeType === 1 ? this.outerHTML === o.outerHTML : this.nodeValue === o.nodeValue && this.textContent === o.textContent); },
    lookupNamespaceURI() { return null; }, lookupPrefix() { return null; }, isDefaultNamespace() { return true; },
  });

  // Öğe, yorum ve metinlerde ortak
  const childMethods = {
    remove() { detach(this); },
    before(...v) { const p = this.parentNode; if (p) insert(p, fragment(v), this); },
    after(...v) { const p = this.parentNode; if (p) { const b = this.nextSibling; insert(p, fragment(v), v.includes(b) ? null : b); } },
    replaceWith(...v) { const p = this.parentNode; if (p) { const b = this.nextSibling; detach(this); if (v.length) insert(p, fragment(v), v.includes(b) ? null : b); } },
  };
  const parentMethods = {
    append(...v) { if (v.length) insert(this, fragment(v)); },
    prepend(...v) { if (v.length) insert(this, fragment(v), this.firstChild); },
    replaceChildren(...v) { const f = v.length ? fragment(v) : null; clear(this); if (f) insert(this, f); },
  };

  class CharacterData extends Node { constructor() { illegal(); } }
  mix(CharacterData.prototype, childMethods);
  mix(CharacterData.prototype, {
    get data() { return N.data(this); },
    set data(v) {
      const old = watchers.length ? N.data(this) : null;
      N.setData(this, v === null ? "" : str(v));
      if (watchers.length) note("characterData", this, { oldValue: old });
    },
    get length() { return this.data.length; },
    get nextElementSibling() { let n = this.nextSibling; while (n && n.nodeType !== 1) n = n.nextSibling; return n; },
    get previousElementSibling() { let n = this.previousSibling; while (n && n.nodeType !== 1) n = n.previousSibling; return n; },
    substringData(a, n) { return this.data.substr(a, n); },
    appendData(s) { this.data += s; },
    insertData(a, s) { this.replaceData(a, 0, s); },
    deleteData(a, n) { this.replaceData(a, n, ""); },
    replaceData(a, n, s) { const d = this.data; if (a > d.length) throw fault("IndexSizeError", "The offset is larger than the node's length."); this.data = d.slice(0, a) + s + d.slice(a + n); },
  });
  class Text extends CharacterData {
    constructor(t = "") { return N.create(2, str(t)); }
    splitText(i) {
      const d = this.data, t = N.create(2, d.slice(i));
      this.data = d.slice(0, i);
      if (this.parentNode) insert(this.parentNode, t, this.nextSibling);
      return t;
    }
    get wholeText() { let a = this, s = ""; while (a.previousSibling?.nodeType === 3) a = a.previousSibling; for (; a?.nodeType === 3; a = a.nextSibling) s += a.data; return s; }
  }
  class Comment extends CharacterData { constructor(t = "") { return N.create(3, str(t)); } }

  class Element extends Node { constructor() { illegal(); } }
  mix(Element.prototype, N.element);
  mix(Element.prototype, N.parent);
  delete Element.prototype.getElementById;
  mix(Element.prototype, childMethods);
  mix(Element.prototype, parentMethods);
  const innerGet = Object.getOwnPropertyDescriptor(Element.prototype, "innerHTML").get;
  const outerGet = Object.getOwnPropertyDescriptor(Element.prototype, "outerHTML").get;
  const reflect = (proto, names, make) => { for (const n of names.split(" ")) { const [p, a = lower(p)] = n.split("="); defineProperty(proto, p, { configurable: true, enumerable: true, ...make(a) }); } };
  const asText = (a) => ({ get() { return this.getAttribute(a) ?? ""; }, set(v) { setAttr(this, a, str(v)); } });
  const asFlag = (a) => ({ get() { return this.hasAttribute(a); }, set(v) { if (v) setAttr(this, a, ""); else delAttr(this, a); } });
  const asUrl = (a) => ({ get() { const v = this.getAttribute(a); return v === null ? "" : N.url(v, null)?.[0] ?? v; }, set(v) { setAttr(this, a, str(v)); } });
  const asNumber = (d) => (a) => ({ get() { const v = parseInt(this.getAttribute(a)); return v !== v ? d : v; }, set(v) { setAttr(this, a, str(+v || 0)); } });
  reflect(Element.prototype, "id className=class slot", asText);
  mix(Element.prototype, {
    get prefix() { return null; },
    get attributes() { return attrMap(this); },
    get classList() { return N.tokens(this); },
    set classList(v) { this.className = v; },
    set innerHTML(v) {
      const box = N.content(this) ?? this;
      v = v == null ? "" : str(v);
      const f = v === "" ? null : fromHtml(v, this.localName);
      clear(box);
      if (f) insert(box, f);
    },
    get innerHTML() { return innerGet.call(this); },
    get outerHTML() { return outerGet.call(this); },
    set outerHTML(v) {
      const p = this.parentNode;
      if (!p) return;
      const f = fromHtml(str(v), p.localName ?? "body"), b = this.nextSibling;
      detach(this);
      insert(p, f, b);
    },
    setAttribute(k, v) {
      k = str(k);
      if (!/^[^\s"'>/=\0]+$/.test(k)) throw fault("InvalidCharacterError", `'${k}' is not a valid attribute name.`);
      setAttr(this, lower(k), str(v));
    },
    removeAttribute(k) { delAttr(this, lower(k)); },
    toggleAttribute(k, force) {
      const has = this.hasAttribute(k), want = force === undefined ? !has : !!force;
      if (want !== has) { if (want) this.setAttribute(k, ""); else this.removeAttribute(k); }
      return want;
    },
    getAttributeNS(ns, k) { return this.getAttribute(k) ?? this.getAttribute("xlink:" + k); },
    setAttributeNS(ns, k, v) { this.setAttribute(k, v); },
    removeAttributeNS(ns, k) { this.removeAttribute(this.hasAttribute(k) ? k : "xlink:" + k); },
    hasAttributeNS(ns, k) { return this.hasAttribute(k) || this.hasAttribute("xlink:" + k); },
    getAttributeNode(k) { k = lower(k); const v = this.getAttribute(k); return v === null ? null : attrNode(this, k, v); },
    setAttributeNode(a) { const old = this.getAttributeNode(a.name); this.setAttribute(a.name, a.value); a[S].el = this; return old; },
    removeAttributeNode(a) { this.removeAttribute(a.name); return a; },
    getElementsByTagNameNS(ns, k) { return this.getElementsByTagName(k); },
    webkitMatchesSelector(s) { return this.matches(s); },
    insertAdjacentElement(where, el) {
      const p = this.parentNode;
      switch (lower(where)) {
        case "beforebegin": return p ? insert(p, el, this) : null;
        case "afterbegin": return insert(this, el, this.firstChild);
        case "beforeend": return insert(this, el);
        case "afterend": return p ? insert(p, el, this.nextSibling) : null;
      }
      throw fault("SyntaxError", `The value provided ('${where}') is not one of 'beforeBegin', 'afterBegin', 'beforeEnd', or 'afterEnd'.`);
    },
    insertAdjacentText(where, t) { this.insertAdjacentElement(where, N.create(2, str(t))); },
    insertAdjacentHTML(where, html) {
      const outside = /^(beforebegin|afterend)$/i.test(where);
      this.insertAdjacentElement(where, fromHtml(str(html), (outside ? this.parentNode?.localName : this.localName) ?? "body"));
    },
    getBoundingClientRect() { return new DOMRect(...N.rect(this)); },
    getClientRects() { return N.hasBox(this) ? [this.getBoundingClientRect()] : []; },
    get clientLeft() { return N.metric(this, 0); }, get clientTop() { return N.metric(this, 1); },
    get clientWidth() { return N.metric(this, 2); }, get clientHeight() { return N.metric(this, 3); },
    get scrollWidth() { return N.metric(this, 4); }, get scrollHeight() { return N.metric(this, 5); },
    get scrollLeft() { return isPage(this) ? G.scrollX : N.metric(this, 6); }, set scrollLeft(v) { this.scrollTo(+v || 0, this.scrollTop); },
    get scrollTop() { return isPage(this) ? G.scrollY : N.metric(this, 7); }, set scrollTop(v) { this.scrollTo(this.scrollLeft, +v || 0); },
    scrollTo(x, y) {
      if (typeof x === "object" && x) { y = x.top ?? this.scrollTop; x = x.left ?? this.scrollLeft; }
      if (isPage(this)) G.scrollTo(x, y); else if (N.scrollNode(this, +x || 0, +y || 0)) later(() => fire(this, "scroll"));
    },
    scroll(x, y) { this.scrollTo(x, y); },
    scrollBy(x, y) { if (typeof x === "object" && x) { y = x.top ?? 0; x = x.left ?? 0; } this.scrollTo(this.scrollLeft + x, this.scrollTop + y); },
    scrollIntoView(opt) {
      for (let p = this.parentElement; p; p = p.parentElement) {
        if (isPage(p) || p.scrollHeight <= p.clientHeight || !N.hasBox(p)) continue;
        const a = N.rect(this), b = N.rect(p);
        if (a[1] < b[1] || a[1] + a[3] > b[1] + b[3]) p.scrollTop += a[1] - b[1];
      }
      const [, y, , h] = N.rect(this), vh = G.innerHeight, block = opt === false ? "end" : opt?.block ?? "start";
      if (block === "nearest" && y >= 0 && y + h <= vh) return;
      G.scrollTo(G.scrollX, G.scrollY + (block === "center" ? y - (vh - h) / 2 : block === "end" || block === "nearest" && y > 0 ? y + h - vh : y));
    },
    scrollIntoViewIfNeeded() { this.scrollIntoView({ block: "nearest" }); },
    checkVisibility() { return N.hasBox(this) && N.computed(this, "", "visibility") !== "hidden"; },
    getAnimations() { return [...moving.values()].filter((a) => a.effect.target === this); },
    animate(frames, opt) { return new Animation(new KeyframeEffect(this, frames, opt), null, SECRET); },
    setPointerCapture() { }, releasePointerCapture() { }, hasPointerCapture() { return false; },
    requestPointerLock() { }, requestFullscreen() { return Promise.reject(new TypeError("fullscreen is not supported")); },
    get shadowRoot() { return null; }, get assignedSlot() { return null; }, get part() { return N.tokens(this); },
  });

  // ───────────────────────────── Canlandırma ─────────────────────────────

  const moving = new Map(), SECRET = {};
  const DIRECTIONS = ["normal", "reverse", "alternate", "alternate-reverse"], FILLS = ["none", "backwards", "forwards", "both"];
  const kebab = (k) => k.startsWith("--") ? k : k === "cssFloat" ? "float" : k === "cssOffset" ? "offset" : k.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
  class KeyframeEffect {
    #frames = []; #timing;
    constructor(target, frames, opt) {
      if (target instanceof KeyframeEffect) { this.#frames = target.getKeyframes(); this.#timing = target.getTiming(); this.target = target.target; return; }
      this.target = target; this.pseudoElement = opt?.pseudoElement ?? null; this.composite = opt?.composite ?? "replace"; this.setKeyframes(frames);
      const o = typeof opt === "number" ? { duration: opt } : opt ?? {};
      this.#timing = { delay: 0, direction: "normal", duration: "auto", easing: "linear", endDelay: 0, fill: "auto", iterationStart: 0, iterations: 1 };
      this.updateTiming(o);
    }
    setKeyframes(frames) {
      let l = [];
      if (frames && typeof frames[Symbol.iterator] === "function") l = [...frames].map((f) => ({ ...f }));
      else if (frames) {
        const { offset, easing, composite, ...props } = frames, at = [].concat(offset ?? []), ease = [].concat(easing ?? []), slots = new Map();
        for (const k in props) {
          const v = [].concat(props[k]);
          v.forEach((x, i) => { const o = at[i] ?? (v.length === 1 ? 1 : i / (v.length - 1)); if (!slots.has(o)) slots.set(o, { offset: o }); slots.get(o)[k] = x; });
        }
        l = [...slots.values()].sort((a, b) => a.offset - b.offset);
        if (ease.length) l.forEach((f, i) => { f.easing = ease[i % ease.length]; });
      }
      // Yeri verilmeyenler aralarına eşit dağılır
      if (l.length) { l.at(-1).offset ??= 1; if (l.length > 1) l[0].offset ??= 0; }
      for (let i = 0; i < l.length; i++) if (l[i].offset == null) { let j = i; while (l[j].offset == null) j++; const a = l[i - 1].offset, n = j - i + 1; for (let k = i; k < j; k++) l[k].offset = a + (l[j].offset - a) * (k - i + 1) / n; }
      for (const f of l) { f.offset = +f.offset; if (!(f.offset >= 0 && f.offset <= 1)) throw new TypeError("Keyframe offsets must be in the range [0, 1]"); f.easing ??= "linear"; f.composite ??= "auto"; }
      this.#frames = l;
    }
    getKeyframes() { return this.#frames.map((f) => ({ computedOffset: f.offset, ...f })); }
    getTiming() { return { ...this.#timing }; }
    getComputedTiming() { const t = this.#timing, d = t.duration === "auto" ? 0 : t.duration, active = d * t.iterations || 0; return { ...t, duration: d, fill: t.fill === "auto" ? "none" : t.fill, activeDuration: active, endTime: t.delay + active + t.endDelay, localTime: null, progress: null, currentIteration: null }; }
    updateTiming(o) {
      for (const k in this.#timing) if (o?.[k] !== undefined) this.#timing[k] = o[k];
      const t = this.#timing;
      if (t.duration !== "auto" && !(t.duration >= 0) || !(t.iterations >= 0)) throw new TypeError("Invalid animation timing");
    }
    get css() { return this.#frames.map((f) => { let s = `${f.offset * 100}%{animation-timing-function:${f.easing};`; for (const k in f) if (k !== "offset" && k !== "easing" && k !== "composite" && k !== "computedOffset") s += `${kebab(k)}:${f[k]};`; return s + "}"; }).join(""); }
    get props() { return [...new Set(this.#frames.flatMap((f) => Object.keys(f)))].filter((k) => k !== "offset" && k !== "easing" && k !== "composite" && k !== "computedOffset"); }
  }
  class Animation extends EventTarget {
    #id = 0; #state = "idle"; #done = Promise.withResolvers(); #rate = 1; #timer = 0; #hold = null;
    constructor(effect = null, timeline, key) {
      super();
      assign(this, { effect, id: "", onfinish: null, oncancel: null, onremove: null, replaceState: "active", pending: false, timeline: document.timeline });
      this.#done.promise.catch(() => { });
      if (key === SECRET) this.play();
    }
    #start() {
      const e = this.effect, t = e?.getComputedTiming();
      if (!e?.target) return;
      let dir = DIRECTIONS.indexOf(t.direction);
      if (this.#rate < 0) dir ^= 1;
      const speed = Math.abs(this.#rate) || 1;
      this.#id = N.animate(e.target, e.css, t.duration / speed, t.delay / speed, t.easing, t.iterations, dir, FILLS.indexOf(t.fill), "linear");
      moving.set(this.#id, this);
      // Kutusu olmayan öğede canlandırma işlemez, ama biter
      if (!e.target.isConnected || !N.hasBox(e.target)) this.#timer = G.setTimeout(() => this.#end(), t.endTime / speed);
    }
    #end() {
      if (this.#state === "finished" || this.#state === "idle") return;
      this.#state = "finished"; this.#done.resolve(this);
      const f = this.effect?.getComputedTiming().fill;
      if (f !== "forwards" && f !== "both") moving.delete(this.#id);
      const e = new AnimationPlaybackEvent("finish", { currentTime: this.currentTime });
      this.#tell(e);
    }
    [SECRET]() { this.#end(); }
    #tell(e) { later(() => { dispatch(this, trusted(e)); this["on" + e.type]?.call(this, e); }); }
    #again() { if (this.#state === "finished") this.#done = Promise.withResolvers(); }
    get playState() { return this.#state; }
    get finished() { return this.#done.promise; } get ready() { return Promise.resolve(this); }
    get startTime() { return this.#state === "running" ? nowMs() - (this.currentTime ?? 0) : null; } set startTime(v) { }
    get playbackRate() { return this.#rate; } set playbackRate(v) { this.updatePlaybackRate(v); }
    get currentTime() {
      if (this.#state === "idle") return this.#hold;
      const end = this.effect?.getComputedTiming().endTime ?? 0;
      if (this.#state === "finished") return this.#rate < 0 ? 0 : end;
      const t = N.animationTime(this.#id);
      return t == null ? null : Math.min(Math.max(t * Math.abs(this.#rate || 1), 0), end);
    }
    set currentTime(v) { if (v == null) return; if (!this.#id) { this.#start(); this.pause(); } if (this.#state === "finished") { this.#again(); this.#state = "running"; } N.animation(this.#id, 4, +v / Math.abs(this.#rate || 1)); }
    play() {
      if (this.#state === "running") return;
      const from = this.#state; this.#again(); this.#state = "running";
      if (from === "paused") N.animation(this.#id, 2, 0);
      else { if (this.#id) { N.animation(this.#id, 0, 0); moving.delete(this.#id); } this.#start(); }
    }
    pause() { if (!this.#id) this.#start(); this.#state = "paused"; G.clearTimeout(this.#timer); N.animation(this.#id, 1, 0); }
    finish() { if (this.#state === "finished") return; if (!this.#id) this.#start(); if (this.#state === "idle") this.#state = "running"; N.animation(this.#id, 3, 0); this.#end(); }
    cancel() {
      if (this.#id) { N.animation(this.#id, 0, 0); moving.delete(this.#id); }
      G.clearTimeout(this.#timer); const was = this.#state; this.#id = 0; this.#state = "idle";
      if (was === "idle" || was === "finished") return;
      this.#done.reject(new DOMException("The user aborted a request.", "AbortError")); this.#done = Promise.withResolvers(); this.#done.promise.catch(() => { });
      this.#tell(new AnimationPlaybackEvent("cancel"));
    }
    reverse() { this.updatePlaybackRate(-this.#rate); this.play(); }
    updatePlaybackRate(v) {
      v = +v; if (v === this.#rate) return;
      const t = this.currentTime, end = this.effect?.getComputedTiming().endTime ?? 0, flip = v < 0 !== this.#rate < 0, live = this.#state === "running" || this.#state === "paused";
      this.#rate = v;
      if (!live) return;
      N.animation(this.#id, 0, 0); moving.delete(this.#id); this.#start();
      if (t != null) N.animation(this.#id, 4, (flip ? end - t : t) / Math.abs(v || 1));
      if (this.#state === "paused" || v === 0) N.animation(this.#id, 1, 0);
    }
    commitStyles() { const t = this.effect?.target; if (t?.style) for (const k of this.effect.props) t.style.setProperty(kebab(k), N.computed(t, "", kebab(k))); }
    persist() { this.replaceState = "persisted"; }
  }
  const AnimationPlaybackEvent = kind("AnimationPlaybackEvent", Event, { currentTime: null, timelineTime: null });
  const ARIA = "ariaLabel=aria-label ariaHidden=aria-hidden ariaExpanded=aria-expanded ariaSelected=aria-selected ariaChecked=aria-checked ariaDisabled=aria-disabled ariaPressed=aria-pressed ariaCurrent=aria-current ariaLive=aria-live role";
  reflect(Element.prototype, ARIA, (a) => ({ get() { return this.getAttribute(a); }, set(v) { if (v == null) delAttr(this, a); else setAttr(this, a, str(v)); } }));
  const isPage = (n) => n === document.documentElement || n === document.body && N.metric(n, 5) <= N.metric(n, 3);

  // ───────────────────────────── Stil ─────────────────────────────

  const camel = (s) => s.startsWith("-ms-") ? camel(s.slice(1)) : s.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
  const parseStyle = (text) => {
    const m = new Map();
    let from = 0, depth = 0, quote = 0;
    const plain = !/["'(]/.test(text);
    const add = (d) => {
      const i = d.indexOf(":");
      if (i < 0) return;
      let k = d.slice(0, i).trim(), v = d.slice(i + 1).trim(), important = "";
      if (!k.startsWith("--")) k = k.toLowerCase();
      if (/!\s*important$/i.test(v)) { v = v.replace(/\s*!\s*important$/i, ""); important = "important"; }
      if (v !== "") { m.delete(k); m.set(k, [v, important]); }
    };
    if (plain) { text.split(";").forEach(add); return m; }
    for (let i = 0; i < text.length; i++) {
      const c = text.charCodeAt(i);
      if (quote) { if (c === 92) i++; else if (c === quote) quote = 0; }
      else if (c === 34 || c === 39) quote = c;
      else if (c === 40) depth++;
      else if (c === 41) depth--;
      else if (c === 59 && depth <= 0) { add(text.slice(from, i)); from = i + 1; }
    }
    add(text.slice(from));
    return m;
  };
  const writeStyle = (m) => { let s = ""; for (const [k, [v, i]] of m) s += `${s ? " " : ""}${k}: ${v}${i ? " !important" : ""};`; return s; };
  // Durum: {el, text, map} satır içi, {el, pseudo} hesaplanmış, {rule, map} kural
  const declared = (s) => {
    if (s.el) {
      const t = s.el.getAttribute("style") ?? "";
      if (t !== s.text) { s.text = t; s.map = parseStyle(t); }
    }
    return s.map;
  };
  const styled = (s) => {
    const t = writeStyle(s.map);
    if (s.el) { s.text = t; if (t || s.el.hasAttribute("style")) setAttr(s.el, "style", t); } else s.changed();
  };
  const SIDES = ["top", "right", "bottom", "left"];
  class CSSStyleDeclaration { constructor() { illegal(); } }
  mix(CSSStyleDeclaration.prototype, {
    getPropertyValue(k) {
      const s = this[S];
      k = str(k);
      if (!k.startsWith("--")) k = k.toLowerCase();
      if (s.pseudo !== undefined) return N.computed(s.el, s.pseudo, k);
      const m = declared(s), v = m.get(k);
      if (v) return v[0];
      // `margin: 1px 2px` yazılmışken `margin-top`
      const p = /^(margin|padding)-(\w+)$/.exec(k);
      if (p && m.has(p[1])) { const w = m.get(p[1])[0].split(/\s+/), i = SIDES.indexOf(p[2]); return w[i] ?? w[i - 2] ?? w[0]; }
      return "";
    },
    getPropertyPriority(k) { return this[S].pseudo === undefined ? declared(this[S]).get(lower(k))?.[1] ?? "" : ""; },
    setProperty(k, v, important = "") {
      const s = this[S];
      if (s.pseudo !== undefined) throw fault("NoModificationAllowedError", "These styles are computed, and therefore the property is read-only.");
      k = str(k);
      if (!k.startsWith("--")) k = k.toLowerCase();
      v = v == null ? "" : str(v).trim();
      if (v === "") return void this.removeProperty(k);
      if (!known(k)) return;
      const m = declared(s), old = m.get(k);
      important = important ? "important" : "";
      if (old && old[0] === v && old[1] === important) return;
      m.set(k, [v, important]);
      styled(s);
    },
    removeProperty(k) {
      const s = this[S], m = declared(s);
      k = str(k);
      const old = m.get(k)?.[0] ?? "";
      if (m.delete(k)) styled(s);
      return old;
    },
    get cssText() { return this[S].pseudo === undefined ? writeStyle(declared(this[S])) : ""; },
    set cssText(v) { const s = this[S]; if (s.pseudo === undefined) { s.map = parseStyle(str(v)); styled(s); } },
    get length() { return this[S].pseudo === undefined ? declared(this[S]).size : N.styleNames().length; },
    item(i) { return (this[S].pseudo === undefined ? [...declared(this[S]).keys()] : N.styleNames())[i] ?? ""; },
    get parentRule() { return this[S].rule ?? null; },
    [Symbol.iterator]() { return (this[S].pseudo === undefined ? [...declared(this[S]).keys()] : N.styleNames())[Symbol.iterator](); },
  });
  const names = new Set([...N.styleNames(), ...("all accent-color align-content align-items align-self animation animation-delay animation-direction animation-duration animation-fill-mode animation-iteration-count animation-name animation-play-state animation-timing-function appearance aspect-ratio backdrop-filter backface-visibility background background-attachment background-blend-mode background-clip background-color background-image background-origin background-position background-position-x background-position-y background-repeat background-size border border-block border-bottom border-bottom-color border-bottom-left-radius border-bottom-right-radius border-bottom-style border-bottom-width border-collapse border-color border-image border-inline border-left border-left-color border-left-style border-left-width border-radius border-right border-right-color border-right-style border-right-width border-spacing border-style border-top border-top-color border-top-left-radius border-top-right-radius border-top-style border-top-width border-width bottom box-shadow box-sizing break-after break-before break-inside caret-color clear clip clip-path color color-scheme column-count column-fill column-gap column-rule column-span column-width columns contain container container-name container-type content content-visibility counter-increment counter-reset cursor direction display dominant-baseline empty-cells fill fill-opacity fill-rule filter flex flex-basis flex-direction flex-flow flex-grow flex-shrink flex-wrap float font font-family font-feature-settings font-size font-stretch font-style font-variant font-variant-numeric font-weight gap grid grid-area grid-auto-columns grid-auto-flow grid-auto-rows grid-column grid-column-end grid-column-start grid-gap grid-row grid-row-end grid-row-start grid-template grid-template-areas grid-template-columns grid-template-rows height hyphens image-rendering inline-size block-size inset inset-block inset-inline isolation justify-content justify-items justify-self left letter-spacing line-height list-style list-style-image list-style-position list-style-type margin margin-block margin-block-end margin-block-start margin-bottom margin-inline margin-inline-end margin-inline-start margin-left margin-right margin-top mask mask-image max-height max-width min-height min-width mix-blend-mode object-fit object-position offset opacity order orphans outline outline-color outline-offset outline-style outline-width overflow overflow-anchor overflow-wrap overflow-x overflow-y overscroll-behavior padding padding-block padding-block-end padding-block-start padding-bottom padding-inline padding-inline-end padding-inline-start padding-left padding-right padding-top page-break-after page-break-before page-break-inside perspective perspective-origin place-content place-items place-self pointer-events position quotes resize right rotate row-gap scale scroll-behavior scroll-margin scroll-margin-top scroll-padding scroll-snap-align scroll-snap-type scrollbar-color scrollbar-gutter scrollbar-width shape-outside stroke stroke-dasharray stroke-dashoffset stroke-linecap stroke-linejoin stroke-opacity stroke-width tab-size table-layout text-align text-align-last text-anchor text-decoration text-decoration-color text-decoration-line text-decoration-style text-decoration-thickness text-indent text-overflow text-rendering text-shadow text-transform text-underline-offset text-wrap top touch-action transform transform-box transform-origin transform-style transition transition-behavior transition-delay transition-duration transition-property transition-timing-function translate unicode-bidi user-select vertical-align view-transition-name visibility white-space widows width will-change word-break word-spacing word-wrap writing-mode z-index zoom -webkit-appearance -webkit-backdrop-filter -webkit-box-orient -webkit-font-smoothing -webkit-line-clamp -webkit-mask -webkit-mask-image -webkit-overflow-scrolling -webkit-tap-highlight-color -webkit-text-fill-color -webkit-text-stroke -webkit-text-size-adjust -webkit-transform -webkit-user-select").split(" ")]);
  const known = (k) => k.startsWith("--") || names.has(k);
  for (const k of names) {
    const d = { configurable: true, enumerable: true, get() { return this.getPropertyValue(k); }, set(v) { this.setProperty(k, v); } };
    const c = camel(k);
    defineProperty(CSSStyleDeclaration.prototype, c, d);
    if (c !== k) defineProperty(CSSStyleDeclaration.prototype, k, { ...d, enumerable: false });
  }
  defineProperty(CSSStyleDeclaration.prototype, "cssFloat", { configurable: true, get() { return this.getPropertyValue("float"); }, set(v) { this.setProperty("float", v); } });
  const declaration = (s) => { const d = create(CSSStyleDeclaration.prototype); hide(d, S, s); return d; };
  const styleOf = {
    get style() { if (!this[STYLE]) hide(this, STYLE, declaration({ el: this, text: null, map: null })); return this[STYLE]; },
    set style(v) { this.style.cssText = v; },
  };
  const getComputedStyle = (el, pseudo) => {
    if (el?.nodeType !== 1) throw new TypeError("parameter 1 is not of type 'Element'.");
    return declaration({ el, pseudo: pseudo && /^::?(before|after)$/.test(pseudo) ? str(pseudo) : "" });
  };

  // <style> ve <link>in kural listesi
  class StyleSheet { get type() { return "text/css"; } }
  class CSSStyleSheet extends StyleSheet {
    constructor(opt) { super(); hide(this, S, { owner: null, text: null, rules: [], extra: false }); this.disabled = !!opt?.disabled; }
    get ownerNode() { return this[S].owner; }
    get href() { return this[S].owner?.href || null; }
    get title() { return this[S].owner?.title ?? null; }
    get media() { return this[S].owner?.media ?? ""; }
    get cssRules() {
      const s = this[S];
      if (s.owner && !s.extra) {
        const t = s.owner.localName === "style" ? s.owner.textContent : "";
        if (t !== s.text) { s.text = t; s.rules = N.splitRules(t).map((r) => rule(r, this)); }
      }
      return s.rules;
    }
    get rules() { return this.cssRules; }
    insertRule(text, i = 0) {
      const v = this.cssRules, s = this[S];
      if (i > v.length) throw fault("IndexSizeError", `The index provided (${i}) is larger than the maximum index (${v.length}).`);
      const [r] = N.splitRules(str(text));
      if (!r) throw fault("SyntaxError", `Failed to parse the rule '${text}'.`);
      // Sona eklenen kural metne dokunmadan katılır
      const last = i === v.length;
      v.splice(i, 0, rule(r, this));
      s.dirty ||= !last;
      refresh(this);
      return i;
    }
    deleteRule(i) { if (i >= this.cssRules.length) throw fault("IndexSizeError", "The index is out of range."); this.cssRules.splice(i, 1); this[S].dirty = true; refresh(this); }
    addRule(sel, css, i) { return this.insertRule(`${sel} { ${css} }`, i ?? this.cssRules.length); }
    removeRule(i = 0) { this.deleteRule(i); }
    replaceSync(t) { this[S].rules = N.splitRules(str(t)).map((r) => rule(r, this)); this[S].extra = true; refresh(this); }
    replace(t) { this.replaceSync(t); return Promise.resolve(this); }
  }
  const refresh = (sheet) => {
    const s = sheet[S];
    if (s.owner?.localName === "style") {
      const n = N.splitRules(s.text ?? "").length;
      if (s.dirty) {
        // Özgün metin değiştirilir; elle eklenenler de içindedir
        s.extra = true;
        if (s.owner.firstChild) N.setText(s.owner, "");
        N.rules(s.owner, s.rules.map((r) => r.cssText).join("\n"));
      } else N.rules(s.owner, s.rules.slice(s.extra ? 0 : n).map((r) => r.cssText).join("\n"));
    }
    if (adopted.includes(sheet)) adopt();
  };
  let adopted = [];
  // Betiğin eklediği yazı tipleri de belgenin kendi stil metnine girer
  const faces = new Set();
  const adopt = () => N.rules(document, [...faces].map((f) => f[S].css()).join("\n") + adopted.filter((a) => !a.disabled).map((a) => a.cssRules.map((r) => r.cssText).join("\n")).join("\n"));
  class CSSRule { constructor() { illegal(); } }
  class CSSStyleRule extends CSSRule { }
  class CSSMediaRule extends CSSRule { }
  const rule = (text, sheet) => {
    const at = text.startsWith("@"), i = text.indexOf("{"), sel = i < 0 ? text : text.slice(0, i).trim(), body = i < 0 ? "" : text.slice(i + 1, text.lastIndexOf("}"));
    const r = create(at ? (sel.startsWith("@media") ? CSSMediaRule : CSSRule).prototype : CSSStyleRule.prototype);
    const plain = { parentStyleSheet: sheet, type: at ? sel.startsWith("@media") ? 4 : sel.startsWith("@font-face") ? 5 : sel.startsWith("@keyframes") ? 7 : sel.startsWith("@import") ? 3 : 0 : 1 };
    for (const k in plain) hide(r, k, plain[k]);
    if (at) {
      hide(r, "cssText", text);
      if (body.includes("{")) hide(r, "cssRules", N.splitRules(body).map((x) => rule(x, sheet)));
      hide(r, "conditionText", sel.replace(/^@\S+\s*/, ""));
      return r;
    }
    let style, name = sel;
    const changed = () => { sheet[S].dirty = true; refresh(sheet); };
    defineProperties(r, {
      selectorText: { configurable: true, enumerable: true, get: () => name, set(v) { name = str(v); changed(); } },
      style: { configurable: true, enumerable: true, get: () => style ??= declaration({ rule: r, map: parseStyle(body), changed }) },
      cssText: { configurable: true, get: () => style ? `${name} { ${writeStyle(style[S].map)} }` : text },
    });
    return r;
  };
  const sheetOf = (el) => {
    if (!el.isConnected) return null;
    if (!el[SHEET]) { const s = new CSSStyleSheet(); s[S].owner = el; hide(el, SHEET, s); }
    return el[SHEET];
  };

  // ───────────────────────────── HTML öğeleri ─────────────────────────────

  class HTMLElement extends Element {
    constructor() {
      if (making.length && making.at(-1)[CE]?.C === new.target) return making.pop();
      const def = byClass.get(new.target);
      if (!def) illegal();
      const el = N.create(0, def.name);
      hide(el, CE, def);
      setPrototypeOf(el, new.target.prototype);
      return el;
    }
  }
  const data = {
    get(el, k) { return typeof k === "string" ? el.getAttribute(dash(k)) ?? undefined : undefined; },
    set(el, k, v) { setAttr(el, dash(k), str(v)); return true; },
    has(el, k) { return typeof k === "string" && el.hasAttribute(dash(k)); },
    deleteProperty(el, k) { delAttr(el, dash(k)); return true; },
    ownKeys(el) { return el.getAttributeNames().filter((k) => k.startsWith("data-")).map((k) => camel(k.slice(5))); },
    getOwnPropertyDescriptor(el, k) { const v = this.get(el, k); return v === undefined ? undefined : { value: v, writable: true, enumerable: true, configurable: true }; },
  };
  const dash = (k) => "data-" + str(k).replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
  const FOCUSABLE = "a[href],area[href],button,input,select,textarea,summary,iframe,audio[controls],video[controls],[tabindex],[contenteditable]";
  const common = {
    get dataset() { const t = this; const p = new Proxy({}, { get: (_, k) => data.get(t, k), set: (_, k, v) => data.set(t, k, v), has: (_, k) => data.has(t, k), deleteProperty: (_, k) => data.deleteProperty(t, k), ownKeys: () => data.ownKeys(t), getOwnPropertyDescriptor: (_, k) => data.getOwnPropertyDescriptor(t, k) }); return p; },
    get tabIndex() { const v = parseInt(this.getAttribute("tabindex")); return v === v ? v : this.matches(FOCUSABLE) ? 0 : -1; },
    set tabIndex(v) { setAttr(this, "tabindex", str(v | 0)); },
    focus() { if (!this.isConnected || this.disabled || !this.matches(FOCUSABLE)) return; focusOn(this); },
    blur() { if (N.focused() === this) focusOn(null); },
    get nonce() { return this.getAttribute("nonce") ?? ""; }, set nonce(v) { setAttr(this, "nonce", v); },
  };
  mix(HTMLElement.prototype, styleOf);
  mix(HTMLElement.prototype, common);
  handlers(HTMLElement.prototype, GLOBAL_EVENTS);
  reflect(HTMLElement.prototype, "title lang dir accessKey inputMode enterKeyHint popover", asText);
  reflect(HTMLElement.prototype, "hidden inert autofocus", asFlag);
  mix(HTMLElement.prototype, {
    get innerText() { return N.shown(this); },
    set innerText(v) {
      const p = str(v).split("\n");
      this.textContent = p[0];
      for (const x of p.slice(1)) { insert(this, N.create(0, "br")); if (x) insert(this, N.create(2, x)); }
    },
    get outerText() { return this.innerText; },
    get offsetParent() { return N.offsetParent(this); },
    get offsetWidth() { return N.metric(this, 8); }, get offsetHeight() { return N.metric(this, 9); },
    get offsetLeft() { return N.metric(this, 10); }, get offsetTop() { return N.metric(this, 11); },
    get draggable() { return this.getAttribute("draggable") === "true"; }, set draggable(v) { setAttr(this, "draggable", str(!!v)); },
    get spellcheck() { return this.getAttribute("spellcheck") !== "false"; }, set spellcheck(v) { setAttr(this, "spellcheck", str(!!v)); },
    get translate() { return this.getAttribute("translate") !== "no"; }, set translate(v) { setAttr(this, "translate", v ? "yes" : "no"); },
    get contentEditable() { return this.getAttribute("contenteditable") ?? "inherit"; }, set contentEditable(v) { setAttr(this, "contenteditable", str(v)); },
    get isContentEditable() { return !!this.closest("[contenteditable]:not([contenteditable=false])"); },
    click() { if (!this.disabled) clicked(this, new PointerEvent("click", { bubbles: true, cancelable: true, composed: true, view: G, detail: 0 }), true); },
    attachInternals() { return { setFormValue() { }, setValidity() { }, states: new Set(), form: null, shadowRoot: null, checkValidity: () => true, reportValidity: () => true }; },
    showPopover() { setAttr(this, "open", ""); this.style.display = "block"; }, hidePopover() { delAttr(this, "open"); this.style.display = ""; }, togglePopover() { this.hasAttribute("open") ? this.hidePopover() : this.showPopover(); },
  });

  const protos = { "#text": Text, "#comment": Comment, "#html": HTMLElement };
  // Etiketlerin sınıfları: (ad, etiketler, metin, adres, bayrak, sayı öznitelikleri, ötekiler)
  const html = (name, tags, spec = {}, extra) => {
    const C = { [name]: class extends (spec.base ?? HTMLElement) { constructor(...a) { if (new.target === C) illegal(); super(...a); } } }[name];
    if (spec.text) reflect(C.prototype, spec.text, asText);
    if (spec.url) reflect(C.prototype, spec.url, asUrl);
    if (spec.flag) reflect(C.prototype, spec.flag, asFlag);
    if (spec.number) reflect(C.prototype, spec.number, asNumber(0));
    if (extra) mix(C.prototype, extra);
    for (const t of tags.split(" ")) if (t) protos[t] = C;
    classes[name] = C;
    return C;
  };
  const classes = {};
  html("HTMLUnknownElement", "#unknown");
  html("HTMLHtmlElement", "html");
  html("HTMLHeadElement", "head");
  html("HTMLBodyElement", "body");
  html("HTMLDivElement", "div", { text: "align" });
  html("HTMLSpanElement", "span");
  html("HTMLParagraphElement", "p", { text: "align" });
  html("HTMLHeadingElement", "h1 h2 h3 h4 h5 h6", { text: "align" });
  html("HTMLBRElement", "br");
  html("HTMLHRElement", "hr");
  html("HTMLPreElement", "pre");
  html("HTMLQuoteElement", "blockquote q", { url: "cite" });
  html("HTMLUListElement", "ul", { text: "type" });
  html("HTMLOListElement", "ol", { text: "type", flag: "reversed", number: "start" });
  html("HTMLLIElement", "li", { number: "value" });
  html("HTMLDListElement", "dl");
  html("HTMLModElement", "ins del", { text: "dateTime", url: "cite" });
  html("HTMLTimeElement", "time", { text: "dateTime" });
  html("HTMLDataElement", "data", { text: "value" });
  html("HTMLTitleElement", "title", {}, { get text() { return this.textContent; }, set text(v) { this.textContent = v; } });
  html("HTMLMetaElement", "meta", { text: "name content httpEquiv=http-equiv media" });
  html("HTMLBaseElement", "base", { text: "target", url: "href" });
  html("HTMLLinkElement", "link", { text: "rel type media as crossOrigin integrity sizes hreflang fetchPriority", url: "href", flag: "disabled" }, { get sheet() { return /\bstylesheet\b/i.test(this.rel) ? sheetOf(this) : null; }, get relList() { return new Tokens(this, "rel"); } });
  html("HTMLStyleElement", "style", { text: "media type", flag: "disabled" }, { get sheet() { return sheetOf(this); } });
  html("HTMLScriptElement", "script", { text: "type charset crossOrigin integrity referrerPolicy fetchPriority", url: "src", flag: "defer noModule" }, {
    get text() { return this.textContent; }, set text(v) { this.textContent = v; },
    get async() { return this[S]?.ordered ? false : this.hasAttribute("async") || !!this[S]?.made; },
    set async(v) { if (!this[S]) hide(this, S, {}); this[S].ordered = !v; if (v) setAttr(this, "async", ""); else delAttr(this, "async"); },
  });
  classes.HTMLScriptElement.supports = (t) => ["classic", "module", "importmap"].includes(t);
  html("HTMLTemplateElement", "template", {}, { get content() { return N.content(this); } });
  html("HTMLSlotElement", "slot", { text: "name" }, { assignedNodes() { return []; }, assignedElements() { return []; } });
  html("HTMLTableElement", "table", { text: "border cellPadding cellSpacing width" }, {
    get rows() { return N.list(this, "rows", ""); },
    get tBodies() { return [...this.children].filter((c) => c.localName === "tbody"); },
    get tHead() { return this.querySelector(":scope > thead"); }, get tFoot() { return this.querySelector(":scope > tfoot"); }, get caption() { return this.querySelector(":scope > caption"); },
    createTHead() { return this.tHead ?? insert(this, make("thead"), this.querySelector(":scope > tbody, :scope > tfoot, :scope > tr")); },
    createTBody() { return insert(this, make("tbody")); }, createTFoot() { return this.tFoot ?? insert(this, make("tfoot")); }, createCaption() { return this.caption ?? insert(this, make("caption"), this.firstChild); },
    deleteTHead() { this.tHead?.remove(); }, deleteTFoot() { this.tFoot?.remove(); },
    insertRow(i = -1) { const r = this.rows, tr = make("tr"), at = i < 0 ? null : r[i]; if (at) return insert(at.parentNode, tr, at); return insert(this.tBodies.at(-1) ?? this.createTBody(), tr); },
    deleteRow(i) { this.rows[i < 0 ? this.rows.length - 1 : i]?.remove(); },
  });
  html("HTMLTableSectionElement", "tbody thead tfoot", {}, { get rows() { return [...this.children].filter((c) => c.localName === "tr"); }, insertRow(i = -1) { return insert(this, make("tr"), this.rows[i] ?? null); }, deleteRow(i) { this.rows.at(i)?.remove(); } });
  html("HTMLTableRowElement", "tr", {}, {
    get cells() { return N.list(this, "cells", ""); }, get rowIndex() { return [...(this.closest("table")?.rows ?? [])].indexOf(this); }, get sectionRowIndex() { return [...(this.parentNode?.children ?? [])].indexOf(this); },
    insertCell(i = -1) { return insert(this, make("td"), this.cells[i] ?? null); }, deleteCell(i) { this.cells[i < 0 ? this.cells.length - 1 : i]?.remove(); },
  });
  html("HTMLTableCellElement", "td th", { text: "headers scope abbr" }, { get cellIndex() { return [...(this.parentNode?.cells ?? [])].indexOf(this); } });
  reflect(classes.HTMLTableCellElement.prototype, "colSpan rowSpan", asNumber(1));
  html("HTMLTableColElement", "col colgroup", { number: "span" });
  html("HTMLTableCaptionElement", "caption");
  html("HTMLMapElement", "map", { text: "name" });
  html("HTMLDetailsElement", "details", { text: "name", flag: "open" });
  html("HTMLDialogElement", "dialog", { flag: "open" }, {
    get returnValue() { return this[S]?.value ?? ""; }, set returnValue(v) { if (!this[S]) hide(this, S, {}); this[S].value = str(v); },
    show() { this.open = true; }, showModal() { if (this.open) throw fault("InvalidStateError", "The dialog is already open."); this.open = true; setAttr(this, "larp-modal", ""); this.querySelector("[autofocus],input,button,select,textarea")?.focus(); },
    close(v) { if (!this.open) return; this.open = false; delAttr(this, "larp-modal"); if (v !== undefined) this.returnValue = v; later(() => fire(this, "close")); },
  });
  html("HTMLIFrameElement", "iframe", { text: "name srcdoc allow loading width height", url: "src" }, { get contentWindow() { return this.isConnected ? windowOf(N.frame(this)) : null; }, get contentDocument() { return null; }, getSVGDocument() { return null; } });
  html("HTMLObjectElement", "object", { text: "type name", url: "data" });
  html("HTMLEmbedElement", "embed", { text: "type", url: "src" });
  html("HTMLSourceElement", "source", { text: "type srcset sizes media", url: "src" });
  html("HTMLTrackElement", "track", { text: "kind srclang label", url: "src" });
  html("HTMLPictureElement", "picture");
  html("HTMLImageElement", "img", { text: "alt srcset sizes useMap loading decoding crossOrigin referrerPolicy fetchPriority", url: "src", flag: "isMap" }, {
    get currentSrc() {
      const set = this.getAttribute("srcset");
      if (this.hasAttribute("src")) return this.src;
      return set ? N.url(set.trim().split(/[\s,]+/)[0], null)?.[0] ?? "" : "";
    },
    get naturalWidth() { return Math.round(N.picture(this.currentSrc)?.[0] ?? 0); }, get naturalHeight() { return Math.round(N.picture(this.currentSrc)?.[1] ?? 0); },
    get complete() { return !this.currentSrc || N.picture(this.currentSrc) !== undefined; },
    get width() { return N.hasBox(this) ? N.metric(this, 2) : parseInt(this.getAttribute("width")) || this.naturalWidth; }, set width(v) { setAttr(this, "width", str(v | 0)); },
    get height() { return N.hasBox(this) ? N.metric(this, 3) : parseInt(this.getAttribute("height")) || this.naturalHeight; }, set height(v) { setAttr(this, "height", str(v | 0)); },
    get x() { return this.getBoundingClientRect().x; }, get y() { return this.getBoundingClientRect().y; },
    decode() {
      if (this.complete) return this.naturalWidth ? Promise.resolve() : Promise.reject(fault("EncodingError", "The source image cannot be decoded."));
      return new Promise((ok, no) => { this.addEventListener("load", () => ok(), { once: true }); this.addEventListener("error", () => no(fault("EncodingError", "The source image cannot be decoded.")), { once: true }); });
    },
  });
  const media = html("HTMLMediaElement", "", { text: "preload crossOrigin", url: "src", flag: "autoplay controls loop defaultMuted=muted" }, {
    play() { return Promise.reject(fault("NotSupportedError", "The element has no supported sources.")); }, pause() { }, load() { }, canPlayType() { return ""; },
    get paused() { return true; }, get ended() { return false; }, get duration() { return NaN; }, get readyState() { return 0; }, get networkState() { return 3; }, get currentSrc() { return this.src; }, get error() { return null; },
    get buffered() { return { length: 0 }; }, addTextTrack() { return {}; }, get textTracks() { return []; },
    get currentTime() { return 0; }, set currentTime(v) { }, get volume() { return 1; }, set volume(v) { }, get muted() { return this.hasAttribute("muted"); }, set muted(v) { }, get playbackRate() { return 1; }, set playbackRate(v) { },
  });
  html("HTMLVideoElement", "video", { base: media, url: "poster", number: "width height", flag: "playsInline" }, { get videoWidth() { return 0; }, get videoHeight() { return 0; } });
  html("HTMLAudioElement", "audio", { base: media });
  html("HTMLCanvasElement", "canvas", {}, {
    getContext(kind, opt) {
      if (str(kind) !== "2d") return null;
      return this[CX] ??= new Drawing(this, opt);
    },
    toDataURL() {
      const b = pngOf(this);
      return b ? `data:image/png;base64,${base64(b)}` : "data:,";
    },
    toBlob(f) { const b = pngOf(this); later(() => f(b ? new Blob([b], { type: "image/png" }) : null)); },
    captureStream() { throw fault("NotSupportedError", "Canvas capture is not supported."); },
  });
  const extent = (d) => (a) => ({ get() { const m = /^\s*\+?(\d+)/.exec(this.getAttribute(a) ?? ""); return m ? +m[1] : d; }, set(v) { v = +v; setAttr(this, a, str(v > 0 && v < 2 ** 31 ? Math.trunc(v) : v >= 0 ? 0 : d)); } });
  reflect(classes.HTMLCanvasElement.prototype, "width", extent(300));
  reflect(classes.HTMLCanvasElement.prototype, "height", extent(150));

  // Bağlantıların adres parçaları
  const PARTS = ["href", "protocol", "host", "hostname", "port", "pathname", "search", "hash"];
  const linkParts = {
    toString() { return this.href; },
    get origin() { return N.url(this.getAttribute("href") ?? "", null)?.[8] ?? ""; },
    get text() { return this.textContent; }, set text(v) { this.textContent = v; },
    get relList() { return new Tokens(this, "rel"); },
  };
  PARTS.slice(1).forEach((k, i) => defineProperty(linkParts, k, { configurable: true, enumerable: true, get() { return this.hasAttribute("href") ? N.url(this.getAttribute("href"), null)?.[i + 1] ?? (i ? "" : ":") : ""; }, set(v) { try { const u = new URL(this.href); u[k] = v; this.href = u.href; } catch { } } }));
  const linkText = { text: "target download rel ping hreflang type referrerPolicy", url: "href" };
  html("HTMLAnchorElement", "a", linkText, linkParts);
  html("HTMLAreaElement", "area", { ...linkText, text: linkText.text + " alt coords shape" }, linkParts);
  // `rel` gibi sözcük listeleri
  class Tokens {
    constructor(el, attr) { hide(this, S, { el, attr }); }
    get value() { return this[S].el.getAttribute(this[S].attr) ?? ""; } set value(v) { setAttr(this[S].el, this[S].attr, v); }
    #list() { return this.value.split(/\s+/).filter(Boolean); }
    get length() { return this.#list().length; }
    contains(t) { return this.#list().includes(t); }
    add(...t) { this.value = [...new Set([...this.#list(), ...t])].join(" "); } remove(...t) { this.value = this.#list().filter((x) => !t.includes(x)).join(" "); }
    toggle(t) { const h = this.contains(t); h ? this.remove(t) : this.add(t); return !h; }
    supports(t) { return ["stylesheet", "icon", "noopener", "noreferrer", "modulepreload"].includes(t); }
    [Symbol.iterator]() { return this.#list()[Symbol.iterator](); }
    toString() { return this.value; }
  }

  // ───────────────────────────── Formlar ─────────────────────────────

  class ValidityState { }
  const validity = (el) => {
    const v = create(ValidityState.prototype), t = el.type, value = el.value ?? "", num = (a) => { const x = parseFloat(el.getAttribute(a)); return x === x ? x : null; };
    const bad = { valueMissing: false, typeMismatch: false, patternMismatch: false, tooLong: false, tooShort: false, rangeUnderflow: false, rangeOverflow: false, stepMismatch: false, badInput: false, customError: !!el[S]?.custom };
    const need = el.hasAttribute("required");
    if (t === "checkbox") bad.valueMissing = need && !el.checked;
    else if (t === "radio") bad.valueMissing = need && !group(el).some((r) => r.checked);
    else bad.valueMissing = need && value === "";
    if (value !== "" && el.localName === "input") {
      if (t === "email") bad.typeMismatch = !(el.multiple ? value.split(",") : [value]).every((x) => /^[\w.!#$%&'*+/=?^`{|}~-]+@[a-z\d](?:[a-z\d-]*[a-z\d])?(?:\.[a-z\d](?:[a-z\d-]*[a-z\d])?)*$/i.test(x.trim()));
      if (t === "url") bad.typeMismatch = !/^[a-z][a-z\d+.-]*:/i.test(value) || !N.url(value);
      const p = el.getAttribute("pattern");
      if (p) try { bad.patternMismatch = !new RegExp(`^(?:${p})$`, "v").test(value); } catch { }
      if (t === "number" || t === "range") {
        const x = parseFloat(value), min = num("min"), max = num("max"), step = el.getAttribute("step");
        bad.rangeUnderflow = min !== null && x < min;
        bad.rangeOverflow = max !== null && x > max;
        if (step !== "any") { const s = parseFloat(step) || 1, k = (x - (min ?? 0)) / s; bad.stepMismatch = Math.abs(k - Math.round(k)) > 1e-6; }
      }
    }
    if (value !== "" && (el.localName === "input" || el.localName === "textarea")) { const a = num("maxlength"), b = num("minlength"); bad.tooLong = a !== null && value.length > a; bad.tooShort = b !== null && value.length < b; }
    assign(v, bad);
    v.valid = !Object.values(bad).some(Boolean);
    return v;
  };
  const group = (r) => [...(r.form ?? document).querySelectorAll("input[type=radio]")].filter((x) => x.name === r.name && x.form === r.form && (r.name || x === r));
  const control = {
    get form() { return N.form(this); },
    get labels() { return [...document.querySelectorAll("label")].filter((l) => l.control === this); },
    get validity() { return validity(this); },
    get willValidate() { return !this.disabled && !["hidden", "button", "reset"].includes(this.type) && !this.readOnly; },
    get validationMessage() {
      if (this[S]?.custom) return this[S].custom;
      const v = this.validity;
      return v.valid ? "" : v.valueMissing ? N.say(0) : v.typeMismatch || v.patternMismatch ? N.say(1) : N.say(2);
    },
    checkValidity() { if (!this.willValidate || this.validity.valid) return true; fire(this, "invalid", { cancelable: true }); return false; },
    reportValidity() { const ok = this.checkValidity(); if (!ok) this.focus(); return ok; },
    setCustomValidity(m) { if (!this[S]) hide(this, S, {}); this[S].custom = str(m); },
  };
  const editing = {
    select() { this.setSelectionRange(0, this.value.length); fire(this, "select", { bubbles: true }); },
    setSelectionRange(a, b, dir) { if (!this[S]) hide(this, S, {}); const n = this.value.length; a = Math.min(a ?? 0, n); b = Math.min(b ?? 0, n); this[S].range = [Math.min(a, b), b, dir ?? "none"]; if (N.focused() === this) N.ask("select", this, this[S].range[0], b); },
    setRangeText(t, a = this.selectionStart, b = this.selectionEnd) { const v = this.value; this.value = v.slice(0, a) + t + v.slice(b); },
    get selectionStart() { return N.caret(this)?.[0] ?? this[S]?.range?.[0] ?? this.value.length; }, set selectionStart(v) { this.setSelectionRange(v, Math.max(v, this.selectionEnd)); },
    get selectionEnd() { return N.caret(this)?.[1] ?? this[S]?.range?.[1] ?? this.value.length; }, set selectionEnd(v) { this.setSelectionRange(Math.min(v, this.selectionStart), v); },
    get selectionDirection() { return this[S]?.range?.[2] ?? "none"; }, set selectionDirection(v) { },
  };
  const TYPESET = new Set(["hidden", "text", "search", "tel", "url", "email", "password", "date", "month", "week", "time", "datetime-local", "number", "range", "color", "checkbox", "radio", "file", "submit", "image", "reset", "button"]);
  const PLAIN = new Set(["hidden", "submit", "image", "reset", "button"]);
  const fields = { text: "name placeholder autocomplete", flag: "required disabled readOnly" };
  html("HTMLInputElement", "input", { text: fields.text + " accept min max step pattern alt formAction formMethod formTarget dirName defaultValue=value", flag: fields.flag + " multiple defaultChecked=checked formNoValidate", url: "src" });
  const input = classes.HTMLInputElement.prototype;
  mix(input, control);
  mix(input, editing);
  mix(input, {
    get type() { const t = lower(this.getAttribute("type") ?? "text"); return TYPESET.has(t) ? t : "text"; }, set type(v) { setAttr(this, "type", str(v)); },
    get value() {
      const t = this.type;
      if (t === "checkbox" || t === "radio") return this.getAttribute("value") ?? "on";
      if (PLAIN.has(t)) return this.getAttribute("value") ?? "";
      if (t === "file") return "";
      return N.value(this);
    },
    set value(v) {
      v = v === null ? "" : str(v);
      const t = this.type;
      if (t === "checkbox" || t === "radio" || PLAIN.has(t)) return setAttr(this, "value", v);
      if (t === "file") return;
      if (t === "number" && v !== "" && !/^-?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i.test(v)) v = "";
      N.setValue(this, v.replace(/[\r\n]/g, ""));
      if (this[S]?.range) this[S].range = [v.length, v.length, "none"];
    },
    get checked() { return N.checked(this); },
    set checked(v) { if (v && this.type === "radio") for (const r of group(this)) if (r !== this) N.setChecked(r, false); N.setChecked(this, !!v); },
    get valueAsNumber() { return this.value === "" ? NaN : ["date", "month", "datetime-local"].includes(this.type) ? Date.parse(this.value + (this.type === "datetime-local" ? "Z" : "")) : +this.value; }, set valueAsNumber(v) { this.value = v !== v ? "" : this.type === "date" ? new Date(v).toISOString().slice(0, 10) : str(v); },
    get valueAsDate() { const v = this.valueAsNumber; return v === v ? new Date(v) : null; }, set valueAsDate(d) { this.value = d ? d.toISOString().slice(0, 10) : ""; },
    stepUp(n = 1) { this.value = str((+this.value || 0) + n * (+this.step || 1)); }, stepDown(n = 1) { this.stepUp(-n); },
    get files() { return this.type === "file" ? this[S]?.files ?? [] : null; }, set files(v) { }, get list() { return document.getElementById(this.getAttribute("list") ?? ""); }, get indeterminate() { return !!this[S]?.mixed; }, set indeterminate(v) { if (!this[S]) hide(this, S, {}); this[S].mixed = !!v; },
    get width() { return N.metric(this, 8); }, get height() { return N.metric(this, 9); }, showPicker() { },
  });
  const limits = asNumber(-1);
  reflect(input, "maxLength minLength", limits);
  reflect(input, "size", asNumber(20));
  html("HTMLTextAreaElement", "textarea", { text: fields.text + " wrap", flag: fields.flag });
  const area = classes.HTMLTextAreaElement.prototype;
  mix(area, control);
  mix(area, editing);
  reflect(area, "maxLength minLength", limits);
  reflect(area, "rows", asNumber(2));
  reflect(area, "cols", asNumber(20));
  mix(area, {
    get type() { return "textarea"; }, get value() { return N.value(this).replace(/\r\n?/g, "\n"); }, set value(v) { v = v === null ? "" : str(v); N.setValue(this, v); if (this[S]?.range) this[S].range = [v.length, v.length, "none"]; },
    get defaultValue() { return this.textContent; }, set defaultValue(v) { this.textContent = v; }, get textLength() { return this.value.length; },
  });
  html("HTMLButtonElement", "button", { text: "name value formAction formMethod formTarget", flag: "disabled formNoValidate" });
  mix(classes.HTMLButtonElement.prototype, control);
  mix(classes.HTMLButtonElement.prototype, { get type() { const t = lower(this.getAttribute("type") ?? "submit"); return t === "button" || t === "reset" ? t : "submit"; }, set type(v) { setAttr(this, "type", str(v)); } });
  html("HTMLSelectElement", "select", { text: "name autocomplete", flag: "required disabled multiple" });
  const select = classes.HTMLSelectElement.prototype;
  mix(select, control);
  reflect(select, "size", asNumber(0));
  const picked = (s) => { const v = [...s.options], on = v.filter((o) => N.checked(o)); return s.multiple ? on : on.length ? [on.at(-1)] : s.size > 1 ? [] : v.filter((o) => !o.disabled).slice(0, 1); };
  mix(select, {
    get type() { return this.multiple ? "select-multiple" : "select-one"; },
    get options() { return N.list(this, "options", ""); },
    get length() { return this.options.length; }, set length(n) { const v = [...this.options]; v.slice(n).forEach((o) => o.remove()); for (let i = v.length; i < n; i++) insert(this, make("option")); },
    get selectedOptions() { return picked(this); },
    get selectedIndex() { const p = picked(this)[0]; return p ? [...this.options].indexOf(p) : -1; }, set selectedIndex(i) { [...this.options].forEach((o, k) => N.setChecked(o, k === +i)); },
    get value() { return picked(this)[0]?.value ?? ""; }, set value(v) { v = str(v); let hit = false; for (const o of this.options) { const on = !hit && o.value === v; hit ||= on; N.setChecked(o, on); } },
    add(o, b = null) { insert(this, o, typeof b === "number" ? this.options[b] ?? null : b); }, item(i) { return this.options[i] ?? null; }, namedItem(k) { return this.options[k] ?? null; },
    remove(i) { if (arguments.length) this.options[i]?.remove(); else detach(this); }, [Symbol.iterator]() { return [...this.options][Symbol.iterator](); }, showPicker() { },
  });
  html("HTMLOptionElement", "option", { flag: "disabled defaultSelected=selected" }, {
    get value() { return this.getAttribute("value") ?? this.text; }, set value(v) { setAttr(this, "value", str(v)); }, get text() { return this.textContent.trim().replace(/\s+/g, " "); }, set text(v) { this.textContent = v; },
    get label() { return this.getAttribute("label") ?? this.text; }, set label(v) { setAttr(this, "label", str(v)); }, get index() { return [...(this.closest("select")?.options ?? [])].indexOf(this); }, get form() { return this.closest("select")?.form ?? null; },
    get selected() { const s = this.closest("select"); return s ? picked(s).includes(this) : N.checked(this); },
    set selected(v) { const s = this.closest("select"); if (v && s && !s.multiple) for (const o of s.options) if (o !== this) N.setChecked(o, false); N.setChecked(this, !!v); },
  });
  html("HTMLOptGroupElement", "optgroup", { text: "label", flag: "disabled" });
  html("HTMLDataListElement", "datalist", {}, { get options() { return N.list(this, "options", ""); } });
  html("HTMLFieldSetElement", "fieldset", { text: "name", flag: "disabled" });
  mix(classes.HTMLFieldSetElement.prototype, control);
  mix(classes.HTMLFieldSetElement.prototype, { get type() { return "fieldset"; }, get elements() { return this.querySelectorAll("input,button,select,textarea,fieldset,output"); } });
  html("HTMLLegendElement", "legend");
  html("HTMLOutputElement", "output", { text: "name" });
  mix(classes.HTMLOutputElement.prototype, control);
  mix(classes.HTMLOutputElement.prototype, { get type() { return "output"; }, get value() { return this.textContent; }, set value(v) { this.textContent = v; } });
  html("HTMLLabelElement", "label", { text: "htmlFor=for" }, { get control() { const f = this.getAttribute("for"); return f !== null ? document.getElementById(f) : this.querySelector("input:not([type=hidden]),button,select,textarea,meter,output,progress"); }, get form() { return this.control?.form ?? null; } });
  const real = (d) => (a) => ({ get() { const v = parseFloat(this.getAttribute(a)); return v === v ? v : d; }, set(v) { setAttr(this, a, str(+v)); } });
  html("HTMLProgressElement", "progress", {}, { get position() { return this.hasAttribute("value") ? this.value / this.max : -1; } });
  html("HTMLMeterElement", "meter");
  for (const c of ["HTMLProgressElement", "HTMLMeterElement"]) { reflect(classes[c].prototype, "value min", real(0)); reflect(classes[c].prototype, "max low high optimum", real(1)); }
  html("HTMLFormElement", "form", { text: "name target enctype acceptCharset=accept-charset autocomplete encoding=enctype rel", flag: "noValidate" }, {
    get action() { return N.url(this.getAttribute("action") ?? "", null)?.[0] ?? ""; }, set action(v) { setAttr(this, "action", str(v)); },
    get method() { return lower(this.getAttribute("method") ?? "get") === "post" ? "post" : "get"; }, set method(v) { setAttr(this, "method", str(v)); },
    get elements() { return N.list(this, "controls", ""); }, get length() { return this.elements.length; }, [Symbol.iterator]() { return [...this.elements][Symbol.iterator](); },
    submit() { N.ask("submit", this, null); }, requestSubmit(b) { sendForm(this, b ?? null); },
    reset() { if (fire(this, "reset", { bubbles: true, cancelable: true })) for (const e of this.elements) { N.resetValue(e); if (e.localName === "select") for (const o of e.options) N.resetValue(o); } },
    checkValidity() { return [...this.elements].map((e) => e.checkValidity?.() ?? true).every(Boolean); }, reportValidity() { return validate(this); },
  });
  // `form.alan`: adıyla alanlara ulaşma
  const formGet = new Proxy(HTMLElement.prototype, {
    get(t, k, r) { if (typeof k === "string" && !(k in t) && r?.localName === "form") { const e = N.list(r, "controls", "")[k]; if (e) return e; } return Reflect.get(t, k, r); },
    has(t, k) { return k in t; },
  });
  setPrototypeOf(classes.HTMLFormElement.prototype, formGet);

  const validate = (form) => {
    const bad = [...form.elements].filter((e) => e.checkValidity && !e.checkValidity());
    if (bad[0]) { bad[0].focus(); N.ask("notice", bad[0].validationMessage); }
    return bad.length === 0;
  };
  // Doğrulama ve `submit` olayı; sayfa engellemezse gönderilir
  const sendForm = (form, button, native) => {
    if (!form.noValidate && !button?.formNoValidate && !validate(form)) return false;
    if (!fire(form, "submit", { bubbles: true, cancelable: true, submitter: button }, SubmitEvent)) return false;
    if (native) return true;
    if (form.isConnected) N.ask("submit", form, button);
    return false;
  };

  // SVG
  class SVGElement extends Element { constructor() { illegal(); } }
  mix(SVGElement.prototype, styleOf);
  mix(SVGElement.prototype, common);
  handlers(SVGElement.prototype, GLOBAL_EVENTS);
  const box = (x, y, w, h) => ({ x, y, width: w, height: h });
  mix(SVGElement.prototype, {
    get className() { const el = this; return { get baseVal() { return el.getAttribute("class") ?? ""; }, set baseVal(v) { setAttr(el, "class", v); }, get animVal() { return this.baseVal; }, toString() { return this.baseVal; } }; },
    get ownerSVGElement() { return this.parentNode?.closest?.("svg") ?? null; }, get viewportElement() { return this.ownerSVGElement; },
    getBBox() { const [, , w, h] = N.rect(this); return box(+this.getAttribute("x") || 0, +this.getAttribute("y") || 0, +this.getAttribute("width") || w, +this.getAttribute("height") || h); },
    getComputedTextLength() { return this.textContent.length * 7; }, getTotalLength() { return 0; }, getPointAtLength() { return { x: 0, y: 0 }; }, getScreenCTM() { return null; }, getCTM() { return null; },
    get href() { return { baseVal: this.getAttribute("href") ?? this.getAttribute("xlink:href") ?? "" }; },
  });
  class SVGSVGElement extends SVGElement { createSVGPoint() { return { x: 0, y: 0, matrixTransform() { return this; } }; } }
  protos["#svgel"] = SVGElement;
  protos["#svg"] = SVGSVGElement;

  // ───────────────────────────── Belge ─────────────────────────────

  class DocumentFragment extends Node { constructor() { return N.create(4); } }
  mix(DocumentFragment.prototype, N.parent);
  delete DocumentFragment.prototype.getElementsByTagName;
  delete DocumentFragment.prototype.getElementsByClassName;
  mix(DocumentFragment.prototype, parentMethods);
  class Document extends Node { constructor() { return blank(""); } }
  mix(Document.prototype, N.parent);
  mix(Document.prototype, parentMethods);
  handlers(Document.prototype, GLOBAL_EVENTS + " readystatechange visibilitychange DOMContentLoaded fullscreenchange pointerlockchange");
  class HTMLDocument extends Document { constructor() { illegal(); } }
  protos["#fragment"] = DocumentFragment;
  protos["#document"] = HTMLDocument;
  const make = (tag) => {
    tag = lower(tag);
    const def = customs.get(tag);
    if (def) try { return new def.C(); } catch (e) { report(e); }
    return N.create(0, tag);
  };
  const EVENTS = { Event, Events: Event, HTMLEvents: Event, UIEvent, UIEvents: UIEvent, MouseEvent, MouseEvents: MouseEvent, KeyboardEvent, CustomEvent, FocusEvent, MessageEvent, InputEvent };
  const childTag = (d, t) => [...(d.documentElement?.children ?? [])].find((c) => c.localName === t) ?? null;
  let designMode = "off";
  mix(Document.prototype, {
    get documentElement() { return this === document ? N.html() : this.firstElementChild; },
    get head() { return this === document ? N.head() : childTag(this, "head"); },
    get body() { return this === document ? N.body() : childTag(this, "body"); },
    set body(v) { const b = this.body; b.replaceWith(v); },
    createElement(t) {
      t = str(t);
      if (!/^[A-Za-z_][^\s/>\0]*$/.test(t)) throw fault("InvalidCharacterError", `The tag name provided ('${t}') is not a valid name.`);
      const el = make(t);
      if (el.localName === "script") hide(el, S, { made: true });
      return el;
    },
    createElementNS(ns, t) { return ns === "http://www.w3.org/2000/svg" ? N.create(1, str(t)) : make(str(t).split(":").at(-1)); },
    createTextNode(t) { return N.create(2, str(t)); }, createComment(t) { return N.create(3, str(t)); }, createDocumentFragment() { return N.create(4); }, createCDATASection(t) { return N.create(2, str(t)); }, createProcessingInstruction(t, d) { return N.create(3, `?${t} ${d}`); },
    createAttribute(k) { return attrNode(null, lower(k), ""); }, createAttributeNS(ns, k) { return attrNode(null, k, ""); },
    createEvent(t) { const C = EVENTS[t]; if (!C) throw fault("NotSupportedError", `The provided event type ('${t}') is invalid.`); return new C(""); },
    createRange() { return new Range(); }, createTreeWalker(root, what = 0xffffffff, filter = null) { return new TreeWalker(root, what, filter); }, createNodeIterator(root, what = 0xffffffff, filter = null) { return new NodeIterator(root, what, filter); },
    importNode(n, deep = false) { return N.copy(n, !!deep); }, adoptNode(n) { return detach(n); },
    getElementsByName(k) { return N.list(this, "name", str(k)); }, getElementsByTagNameNS(ns, k) { return this.getElementsByTagName(k); },
    elementFromPoint(x, y) { return N.at(+x, +y); }, elementsFromPoint(x, y) { const v = []; for (let n = N.at(+x, +y); n?.nodeType === 1; n = n.parentNode) v.push(n); return v; },
    get forms() { return N.list(this, "forms", ""); }, get images() { return N.list(this, "images", ""); }, get links() { return N.list(this, "links", ""); }, get scripts() { return N.list(this, "scripts", ""); }, get embeds() { return this.getElementsByTagName("embed"); }, get plugins() { return this.embeds; }, get anchors() { return this.querySelectorAll("a[name]"); }, get all() { return this.getElementsByTagName("*"); },
    get title() { const t = this.querySelector("title"); return t ? t.textContent.trim().replace(/\s+/g, " ") : ""; },
    set title(v) { let t = this.querySelector("title"); if (!t) t = insert(this.head, make("title")); t.textContent = v; if (this === document) N.ask("title", str(v)); },
    get readyState() { return ["loading", "interactive", "complete"][this === document ? N.phase() : 2]; },
    get currentScript() { return N.current(); }, get activeElement() { return N.focused() ?? this.body; }, hasFocus() { return true; },
    get URL() { return this === document ? N.info("url") : "about:blank"; }, get documentURI() { return this.URL; }, get referrer() { return N.info("referrer"); }, get domain() { return location.hostname; }, set domain(v) { }, get location() { return this === document ? location : null; }, set location(v) { location.href = v; },
    get cookie() { return N.cookie(); }, set cookie(v) { N.setCookie(str(v)); },
    get characterSet() { return N.info("charset"); }, get charset() { return this.characterSet; }, get inputEncoding() { return this.characterSet; }, get contentType() { return "text/html"; }, get compatMode() { return "CSS1Compat"; }, get lastModified() { return new Date().toLocaleString("en-US"); },
    get defaultView() { return this === document ? G : null; }, get visibilityState() { return "visible"; }, get hidden() { return false; }, get dir() { return this.documentElement.dir; }, set dir(v) { this.documentElement.dir = v; },
    get designMode() { return designMode; }, set designMode(v) { designMode = v; }, get scrollingElement() { return this.documentElement; }, get doctype() { return doctype; }, get implementation() { return implementation; },
    get styleSheets() { const v = [...this.querySelectorAll("style,link")].map((e) => e.sheet).filter(Boolean); v.item = (i) => v[i] ?? null; return v; },
    get adoptedStyleSheets() { return adopted; }, set adoptedStyleSheets(v) { adopted = [...v]; adopt(); },
    get fonts() { return fonts; }, get fullscreenElement() { return null; }, get fullscreenEnabled() { return false; }, get pointerLockElement() { return null; }, exitFullscreen() { return Promise.resolve(); }, exitPointerLock() { }, get timeline() { return { currentTime: nowMs() }; },
    write(...v) { const t = v.join(""); for (const n of N.write(t)) { if (customs.size) connect(n); if (n.nodeType === 1) { hide(n, S, n[S] ?? {}); n[S].ordered = true; runScripts(n); } } }, writeln(...v) { this.write(...v, "\n"); }, open() { if (N.phase() === 2) clear(this.body); return this; }, close() { },
    getSelection() { return selection; }, execCommand(c, _, v) { if (lower(c) === "copy") { const s = selection.toString() || document.activeElement?.value; if (s) N.ask("copy", s); return !!s; } return false; }, queryCommandSupported(c) { return lower(c) === "copy"; }, queryCommandEnabled() { return false; }, queryCommandState() { return false; },
    startViewTransition(f) { const p = Promise.resolve().then(typeof f === "function" ? f : f?.update); return { finished: p, ready: p, updateCallbackDone: p, skipTransition() { } }; }, getAnimations() { return [...moving.values()]; }, hasStorageAccess() { return Promise.resolve(true); },
  });
  let fontId = 0;
  const loadFont = (url) => fetch(url).then((r) => r.ok || !r.status ? r.arrayBuffer() : null).catch(() => null).then((b) => { if (!N.addFont(url, b)) throw fault("NetworkError", `Failed to load font: ${url}`); });
  class FontFace {
    constructor(family, source, d = {}) {
      let done, fail;
      const s = { loaded: new Promise((a, b) => { done = a; fail = b; }), started: false };
      s.loaded.catch(() => { });
      hide(this, S, s);
      assign(this, { family: str(family), style: "normal", weight: "normal", stretch: "normal", unicodeRange: "U+0-10FFFF", variant: "normal", featureSettings: "normal", variationSettings: "normal", display: "auto", ascentOverride: "normal", descentOverride: "normal", lineGapOverride: "normal", sizeAdjust: "100%" }, d);
      defineProperty(this, "status", { value: "unloaded", writable: true, enumerable: true });
      s.end = (e) => { this.status = e ? "error" : "loaded"; e ? fail(e) : done(this); };
      if (typeof source !== "string") {
        s.src = `url("data:font/larp,${++fontId}")`; s.started = true;
        s.end(N.addFont(`data:font/larp,${fontId}`, source) ? null : fault("SyntaxError", "The font data could not be parsed."));
      } else {
        // Adresler belgeye göre çözülür
        s.src = source.replace(/url\(\s*(["']?)(.*?)\1\s*\)/g, (_, q, u) => `url("${new URL(u, document.baseURI)}")`);
        s.urls = [...s.src.matchAll(/url\("(.*?)"\)/g)].map((m) => m[1]);
      }
      s.css = () => `@font-face{font-family:"${this.family.replace(/^["']|["']$/g, "").replace(/"/g, "")}";font-style:${this.style};font-weight:${this.weight};unicode-range:${this.unicodeRange};src:${s.src}}\n`;
    }
    get loaded() { return this[S].loaded; }
    load() {
      const s = this[S];
      if (!s.started) {
        s.started = true;
        this.status = "loading";
        s.urls.reduce((p, u) => p.catch(() => loadFont(u)), Promise.reject(fault("NetworkError", "A network error occurred."))).then(() => s.end(null), s.end);
      }
      return s.loaded;
    }
  }
  class FontFaceSet extends EventTarget {
    #busy = 0; #ready;
    get status() { return this.#busy ? "loading" : "loaded"; }
    get size() { return faces.size; }
    // Belge yüklenince, yazıların o ana dek istediği dosyalar da gelmiş olmalı
    get ready() { return this.#ready ??= new Promise((ok) => { const go = () => this.#wait(N.fontNeeds(null) || []).then(() => ok(this)); document.readyState === "complete" ? later(go) : G.addEventListener("load", go, { once: true }); }); }
    #wait(urls) {
      if (!urls.length) return Promise.resolve();
      if (!this.#busy++) fire(this, "loading");
      return Promise.allSettled(urls.map(loadFont)).then(() => { if (!--this.#busy) { fire(this, "loadingdone"); } });
    }
    #names(font) { const m = /(?:^|\s)[\d.]+\w*%?(?:\s*\/\s*[^\s]+)?\s+(.+)$/.exec(font); return m ? m[1].split(",").map((x) => lower(x.trim().replace(/^["']|["']$/g, ""))) : []; }
    async load(font, text = "BESbswy") {
      const names = this.#names(str(font)), own = [...faces].filter((f) => names.includes(lower(f.family.replace(/^["']|["']$/g, ""))));
      await Promise.all(own.map((f) => f.load()));
      const need = N.fontNeeds(str(font), str(text));
      if (need === null) throw fault("SyntaxError", `Could not resolve '${font}' as a font.`);
      if (!need) return own;
      await this.#wait(need);
      if (own.length) return own;
      const f = new FontFace(names[0] ?? "", "url(data:,)");
      f[S].started = true; f[S].end(null);
      return [f];
    }
    check(font, text = "BESbswy") {
      const need = N.fontNeeds(str(font), str(text));
      if (need === null) throw fault("SyntaxError", `Could not resolve '${font}' as a font.`);
      return !need || !need.length;
    }
    add(f) { if (!(f instanceof FontFace)) throw new TypeError("parameter 1 is not of type 'FontFace'."); if (!faces.has(f)) { faces.add(f); adopt(); N.fontNeeds(null); } return this; }
    delete(f) { const had = faces.delete(f); if (had) { adopt(); N.fontNeeds(null); } return had; }
    clear() { faces.clear(); adopt(); }
    has(f) { return faces.has(f); }
    forEach(f, t) { for (const x of faces) f.call(t, x, x, this); }
    keys() { return faces.keys(); } values() { return faces.values(); } entries() { return faces.entries(); } [Symbol.iterator]() { return faces.values(); }
  }
  handlers(FontFaceSet.prototype, "loading loadingdone loadingerror");
  const fonts = new FontFaceSet();
  const doctype = { name: "html", publicId: "", systemId: "", nodeType: 10, nodeName: "html", ownerDocument: null };
  const blank = (html) => {
    const d = N.create(5);
    const f = N.parse(html || "", "body"), h = N.create(0, "html"), b = N.create(0, "body"), head = N.create(0, "head");
    N.insert(d, h, null); N.insert(h, head, null); N.insert(h, b, null); N.insert(b, f, null);
    return d;
  };
  const implementation = { hasFeature: () => true, createHTMLDocument(t) { const d = blank(""); if (t !== undefined) d.title = t; return d; }, createDocument(ns, name) { const d = N.create(5); if (name) N.insert(d, document.createElementNS(ns, name), null); return d; }, createDocumentType: (name) => ({ ...doctype, name }) };
  class DOMParser {
    parseFromString(t, type) {
      t = str(t);
      if (type !== "text/html") { const d = N.create(5), f = N.parse(t.replace(/^\s*<\?xml[^>]*\?>/, "").replace(/<([\w:-]+)([^<>]*)\/>/g, "<$1$2></$1>"), type === "image/svg+xml" ? "svg" : "div"); N.insert(d, f.firstElementChild ?? f, null); return d; }
      const d = blank(""), take = (re) => { const m = re.exec(t); return m; };
      const head = take(/<head[^>]*>([\s\S]*?)<\/head>/i), body = take(/<body([^>]*)>([\s\S]*?)(?:<\/body>|$)/i);
      if (head) d.head.appendChild(fromHtml(head[1], "head"));
      const rest = body ? body[2] : t.replace(/<!doctype[^>]*>/i, "").replace(/<head[^>]*>[\s\S]*?<\/head>/i, "").replace(/<\/?html[^>]*>/gi, "");
      if (body?.[1]) { const x = fromHtml(`<div${body[1]}></div>`, "div").firstChild; for (const k of x.getAttributeNames()) N.setAttr(d.body, k, x.getAttribute(k)); }
      d.body.appendChild(fromHtml(rest, "body"));
      if (!head) for (const c of [...d.body.children]) { if (!["title", "meta", "link", "base", "style"].includes(c.localName) || c.previousElementSibling) break; d.head.appendChild(c); }
      return d;
    }
  }
  class XMLSerializer { serializeToString(n) { return n.nodeType === 9 ? n.documentElement.outerHTML : n.outerHTML ?? n.textContent; } }

  // Ağaçta gezenler
  const NodeFilter = { FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3, SHOW_ALL: 0xffffffff, SHOW_ELEMENT: 1, SHOW_TEXT: 4, SHOW_COMMENT: 128, SHOW_DOCUMENT: 256, SHOW_DOCUMENT_FRAGMENT: 1024 };
  const verdict = (w, n) => (w.whatToShow >>> (n.nodeType - 1)) & 1 ? !w.filter ? 1 : (typeof w.filter === "function" ? w.filter(n) : w.filter.acceptNode(n)) : 3;
  class TreeWalker {
    constructor(root, whatToShow, filter) { this.root = root; this.whatToShow = whatToShow; this.filter = filter; this.currentNode = root; }
    nextNode() {
      let n = this.currentNode, r = 1;
      for (; ;) {
        let next = r !== 2 ? n.firstChild : null;
        for (; !next; n = n.parentNode) { if (!n || n === this.root) return null; next = n.nextSibling; if (next) break; }
        n = next;
        r = verdict(this, n);
        if (r === 1) return this.currentNode = n;
      }
    }
    previousNode() {
      let n = this.currentNode;
      while (n && n !== this.root) {
        let p = n.previousSibling;
        if (p) { while (p.lastChild && verdict(this, p) !== 2) p = p.lastChild; n = p; } else n = n.parentNode;
        if (n && verdict(this, n) === 1) return this.currentNode = n;
      }
      return null;
    }
    parentNode() { for (let n = this.currentNode; n && n !== this.root;) { n = n.parentNode; if (n && verdict(this, n) === 1) return this.currentNode = n; } return null; }
    #child(first, side) { let n = first ? side ? this.currentNode.firstChild : this.currentNode.lastChild : side ? this.currentNode.nextSibling : this.currentNode.previousSibling; for (; n; n = side ? n.nextSibling : n.previousSibling) if (verdict(this, n) === 1) return this.currentNode = n; return null; }
    firstChild() { return this.#child(true, true); } lastChild() { return this.#child(true, false); } nextSibling() { return this.#child(false, true); } previousSibling() { return this.#child(false, false); }
  }
  class NodeIterator {
    #w; #begun = false;
    constructor(root, what, filter) { this.#w = new TreeWalker(root, what, filter); this.root = root; }
    nextNode() { if (!this.#begun) { this.#begun = true; if (verdict(this.#w, this.root) === 1) return this.root; } return this.#w.nextNode(); }
    previousNode() { return this.#w.previousNode(); } detach() { }
  }

  // Aralık ve seçim (metin ve düğüm sınırlarıyla)
  const lengthOf = (n) => n.nodeType === 3 || n.nodeType === 8 ? n.data.length : n.childNodes.length;
  const indexOf = (n) => { let i = 0; for (let p = n.previousSibling; p; p = p.previousSibling) i++; return i; };
  // Ağaçtaki iki sınırın sırası: -1, 0, 1
  const position = (a, i, b, j) => {
    if (a === b) return Math.sign(i - j);
    if (a.contains(b)) { let c = b; while (c.parentNode !== a) c = c.parentNode; return indexOf(c) < i ? 1 : -1; }
    if (b.contains(a)) return -position(b, j, a, i);
    return a.compareDocumentPosition(b) & 4 ? -1 : 1;
  };
  class Range {
    constructor() { this.startContainer = this.endContainer = document; this.startOffset = this.endOffset = 0; }
    get collapsed() { return this.startContainer === this.endContainer && this.startOffset === this.endOffset; }
    get commonAncestorContainer() { let n = this.startContainer; while (!n.contains(this.endContainer)) n = n.parentNode; return n; }
    setStart(n, i) { this.startContainer = n; this.startOffset = i; if (this.#after()) this.collapse(true); } setEnd(n, i) { this.endContainer = n; this.endOffset = i; if (this.#after()) this.collapse(false); }
    #after() { return position(this.startContainer, this.startOffset, this.endContainer, this.endOffset) > 0; }
    setStartBefore(n) { this.setStart(n.parentNode, indexOf(n)); } setStartAfter(n) { this.setStart(n.parentNode, indexOf(n) + 1); } setEndBefore(n) { this.setEnd(n.parentNode, indexOf(n)); } setEndAfter(n) { this.setEnd(n.parentNode, indexOf(n) + 1); }
    collapse(start = false) { if (start) { this.endContainer = this.startContainer; this.endOffset = this.startOffset; } else { this.startContainer = this.endContainer; this.startOffset = this.endOffset; } }
    selectNode(n) { this.setStartBefore(n); this.setEndAfter(n); } selectNodeContents(n) { this.startContainer = this.endContainer = n; this.startOffset = 0; this.endOffset = lengthOf(n); }
    cloneRange() { return assign(new Range(), { startContainer: this.startContainer, startOffset: this.startOffset, endContainer: this.endContainer, endOffset: this.endOffset }); }
    // Aralığın içeriği: `keep` ise kopyası, değilse kendisi (uçtaki öğeler bölünür)
    #take(keep) {
      const { startContainer: a, startOffset: i, endContainer: b, endOffset: j } = this, f = N.create(4);
      const slice = (n) => { const from = n === a ? i : 0, to = n === b ? j : n.data.length, t = n.cloneNode(false); N.setData(t, n.data.slice(from, to)); if (!keep) n.replaceData(from, to - from, ""); return t; };
      if (a === b && a.nodeType !== 1 && a.nodeType !== 11 && a.nodeType !== 9) { insert(f, slice(a)); return f; }
      const plan = (p) => [...p.childNodes].map((n, k) => {
        const s = position(p, k, a, i), e = position(p, k + 1, b, j);
        if (s >= 0 && e <= 0) return [n, 2];
        if (position(p, k + 1, a, i) <= 0 || position(p, k, b, j) >= 0) return null;
        return [n, n.nodeType === 1 ? plan(n) : 1];
      }).filter(Boolean);
      const run = (list, out) => { for (const [n, how] of list) if (how === 2) insert(out, keep ? n.cloneNode(true) : n); else if (how === 1) insert(out, slice(n)); else { const c = n.cloneNode(false); insert(out, c); run(how, c); } };
      run(plan(this.commonAncestorContainer), f);
      return f;
    }
    cloneContents() { return this.#take(true); } extractContents() { const f = this.#take(false); this.collapse(true); return f; } deleteContents() { this.extractContents(); }
    insertNode(n) { const { startContainer: a, startOffset: i } = this; if (a.nodeType === 3) insert(a.parentNode, n, i === 0 ? a : i >= a.length ? a.nextSibling : a.splitText(i)); else insert(a, n, a.childNodes[i] ?? null); }
    surroundContents(n) { const f = this.extractContents(); this.insertNode(n); insert(n, f); }
    createContextualFragment(html) { const c = this.startContainer; return N.parse(str(html), (c.nodeType === 1 ? c.localName : c.parentElement?.localName) ?? "body"); }
    toString() { return this.#take(true).textContent; }
    getBoundingClientRect() { const n = this.startContainer; return (n.nodeType === 1 ? n.childNodes[this.startOffset]?.getBoundingClientRect ? n.childNodes[this.startOffset] : n : n.parentElement)?.getBoundingClientRect() ?? new DOMRect(); } getClientRects() { return [this.getBoundingClientRect()]; }
    compareBoundaryPoints(how, r) { const p = (n, i) => [n, i], [a, b] = [how === 0 || how === 3 ? p(this.startContainer, this.startOffset) : p(this.endContainer, this.endOffset), how === 0 || how === 1 ? p(r.startContainer, r.startOffset) : p(r.endContainer, r.endOffset)]; return position(...a, ...b); }
    detach() { }
  }
  class Selection {
    #r = null;
    get rangeCount() { return this.#r ? 1 : 0; } getRangeAt(i) { if (!this.#r || i) throw fault("IndexSizeError", `${i} is not a valid index.`); return this.#r; }
    addRange(r) { this.#r ??= r; } removeRange() { this.#r = null; } removeAllRanges() { this.#r = null; } empty() { this.#r = null; }
    get isCollapsed() { return this.#r?.collapsed ?? true; } get type() { return !this.#r ? "None" : this.#r.collapsed ? "Caret" : "Range"; }
    get anchorNode() { return this.#r?.startContainer ?? null; } get anchorOffset() { return this.#r?.startOffset ?? 0; } get focusNode() { return this.#r?.endContainer ?? null; } get focusOffset() { return this.#r?.endOffset ?? 0; }
    collapse(n, i = 0) { if (!n) { this.#r = null; return; } this.#r = new Range(); this.#r.setStart(n, i); this.#r.collapse(true); } setPosition(n, i) { this.collapse(n, i); } collapseToEnd() { this.#r?.collapse(false); } collapseToStart() { this.#r?.collapse(true); }
    extend(n, i = 0) { this.#r?.setEnd(n, i); } setBaseAndExtent(a, i, b, j) { this.#r = new Range(); this.#r.setStart(a, i); this.#r.setEnd(b, j); }
    selectAllChildren(n) { this.#r = new Range(); this.#r.selectNodeContents(n); } deleteFromDocument() { this.#r?.deleteContents(); } containsNode(n) { return !!this.#r && this.#r.commonAncestorContainer.contains(n); } toString() { return this.#r ? this.#r.toString() : ""; }
  }
  const selection = new Selection();
  class DOMRectReadOnly {
    constructor(x = 0, y = 0, width = 0, height = 0) { this.x = x; this.y = y; this.width = width; this.height = height; }
    get left() { return Math.min(this.x, this.x + this.width); } get right() { return Math.max(this.x, this.x + this.width); } get top() { return Math.min(this.y, this.y + this.height); } get bottom() { return Math.max(this.y, this.y + this.height); }
    toJSON() { const { x, y, width, height, top, right, bottom, left } = this; return { x, y, width, height, top, right, bottom, left }; }
    static fromRect(r) { return new this(r?.x, r?.y, r?.width, r?.height); }
  }
  class DOMRect extends DOMRectReadOnly { }

  // ───────────────────────────── Tıklama ve odak ─────────────────────────────

  const toggle = (d) => { d.open = !d.open; later(() => fire(d, "toggle", { oldState: d.open ? "closed" : "open", newState: d.open ? "open" : "closed" }, ToggleEvent)); };
  const runUrl = (href) => { try { let code = href.trim().slice(11); try { code = decodeURIComponent(code); } catch { } (0, eval)(code); } catch (e) { report(e); } };
  // Tıklama ve öntanımlı davranışı. `self`: betikten geldi, bağlantı ve
  // gönderme de burada yapılır. `false`: tarayıcıya iş kalmadı.
  const clicked = (el, e, self) => {
    const act = el.closest("a[href],area[href],button,input,label,summary,option");
    const t = act?.localName === "input" ? act.type : "";
    const check = (t === "checkbox" || t === "radio") && !act.disabled;
    let undo;
    if (check) {
      const old = t === "radio" ? group(act).filter((r) => r.checked) : null, was = act.checked;
      if (t === "checkbox") act.checked = !was; else act.checked = true;
      undo = () => { if (old) { N.setChecked(act, false); old.forEach((r) => N.setChecked(r, true)); } else act.checked = was; };
      act[S] ??= {};
      if (was === act.checked) undo.same = true;
    }
    const ok = dispatch(el, e);
    if (check) {
      if (!ok) undo();
      else if (!undo.same && act.isConnected) { fire(act, "input", { bubbles: true, composed: true }); fire(act, "change", { bubbles: true }); }
      return self ? ok : false;
    }
    if (!ok || !act || act.disabled) return ok;
    switch (act.localName) {
      case "label": {
        const c = act.control;
        if (!c || c.disabled || c === el || c.contains(el) || el.closest("a[href],button,input,select,textarea") && el !== act && act.contains(el.closest("a[href],button,input,select,textarea"))) return ok;
        const ct = c.type;
        if (ct === "checkbox" || ct === "radio" || ct === "button" || ct === "submit") { c.click(); return self; }
        c.focus();
        return self;
      }
      case "summary": {
        const d = act.parentNode;
        if (d?.localName !== "details" || d.querySelector("summary") !== act) return ok;
        toggle(d);
        return self;
      }
      case "a": case "area": {
        const href = act.getAttribute("href");
        if (/^\s*javascript:/i.test(href)) { runUrl(href); return self; }
        if (self) { if (act.target && act.target !== "_self" && act.target !== "_top" && act.target !== "_parent") openWindow(act.href); else location.assign(act.href); }
        return true;
      }
      default: {
        const ty = act.type, form = act.form;
        if (ty === "submit" || ty === "image") { if (self && form) sendForm(form, act); return form ? true : self; }
        if (ty === "reset") { form?.reset(); return self; }
        return ty === "button" ? self : true;
      }
    }
  };
  const openWindow = (url) => { if (N.gesture()) N.ask("open", str(url)); };

  let before = null; // odaklanan alanın ilk değeri
  const isText = (n) => n && (n.localName === "textarea" || n.localName === "input" && !["checkbox", "radio", "button", "submit", "reset", "image", "file", "range", "color"].includes(n.type));
  const changedField = (n) => { if (before !== null && isText(n) && n.value !== before) { before = n.value; fire(n, "change", { bubbles: true }); } };
  const focusEvents = (a, b) => {
    if (a) { changedField(a); fire(a, "blur", { relatedTarget: b, composed: true }, FocusEvent); fire(a, "focusout", { bubbles: true, relatedTarget: b, composed: true }, FocusEvent); }
    before = isText(b) ? b.value : null;
    if (b) { fire(b, "focus", { relatedTarget: a, composed: true }, FocusEvent); fire(b, "focusin", { bubbles: true, relatedTarget: a, composed: true }, FocusEvent); }
  };
  const focusOn = (n) => {
    const old = N.focused();
    if (old === n) return;
    N.ask("focus", n);
    focusEvents(old, n);
  };

  // ───────────────────────────── Zamanlayıcılar ─────────────────────────────

  const timers = new Map(), frames = new Map();
  let frameId = 0;
  const run = (f, args) => { try { if (typeof f === "function") f.apply(G, args); else (0, eval)(str(f)); } catch (e) { report(e); } };
  const setTimer = (again) => (f, ms = 0, ...args) => {
    const id = N.timer(ms, again);
    timers.set(id, { f, args, again });
    return id;
  };
  const clearTimer = (id) => { if (timers.delete(+id)) N.untimer(id); };
  const idle = { didTimeout: false, timeRemaining: () => 20 };

  // ───────────────────────────── Adres, geçmiş, depo ─────────────────────────────

  const parts = () => N.url(N.info("url"));
  class Location { constructor() { illegal(); } }
  const location = create(Location.prototype);
  const go = (url, replace) => { if (!N.ask("navigate", str(url), replace)) throw fault("SyntaxError", `'${url}' is not a valid URL.`); };
  const locationProps = { toString: { value() { return this.href; } }, assign: { value(u) { go(u, false); } }, replace: { value(u) { go(u, true); } }, reload: { value() { N.ask("reload", ""); } }, origin: { enumerable: true, get: () => parts()[8] }, ancestorOrigins: { value: [] } };
  PARTS.forEach((k, i) => {
    locationProps[k] = {
      enumerable: true, get: () => parts()[i],
      set: (v) => {
        if (i === 0) {
          if (/^\s*javascript:/i.test(v)) return runUrl(str(v));
          return go(v, N.phase() < 2);
        }
        const u = new URL(parts()[0]), old = u.href;
        u[k] = v;
        if (u.href !== old || k !== "hash") go(u.href, false);
      },
    };
  });
  defineProperties(location, locationProps);
  const readState = () => { const t = N.info("state"); if (!t) return null; try { return JSON.parse(t); } catch { return null; } };
  let state = readState();
  const push = (replace) => function (s, _, url) {
    state = structuredClone(s ?? null);
    let text;
    try { text = JSON.stringify(state) ?? "null"; } catch { text = "null"; }
    if (!N.ask("push", url == null ? N.info("url") : str(url), replace, text)) throw fault("SecurityError", `A history state object with URL '${url}' cannot be created in a document with origin '${location.origin}'.`);
  };
  class History { constructor() { illegal(); } }
  mix(History.prototype, {
    get length() { return N.info("history"); }, get state() { return state; }, pushState: push(false), replaceState: push(true),
    go(n = 0) { if (n | 0) N.ask("travel", n | 0); else location.reload(); }, back() { this.go(-1); }, forward() { this.go(1); }, get scrollRestoration() { return "auto"; }, set scrollRestoration(v) { },
  });
  class Storage { constructor() { illegal(); } }
  mix(Storage.prototype, {
    get length() { return N.store(this[S], 4, "", "").length; }, key(i) { return N.store(this[S], 4, "", "")[i] ?? null; }, getItem(k) { return N.store(this[S], 0, str(k), ""); },
    setItem(k, v) { if (!N.store(this[S], 1, str(k), str(v))) throw fault("QuotaExceededError", `Setting the value of '${k}' exceeded the quota.`); }, removeItem(k) { N.store(this[S], 2, str(k), ""); }, clear() { N.store(this[S], 3, "", ""); },
  });
  const storage = (local) => {
    const t = create(Storage.prototype);
    hide(t, S, local);
    return new Proxy(t, {
      get(t, k) { if (typeof k !== "string" || k in Storage.prototype) return Reflect.get(t, k, t) instanceof Function ? Reflect.get(t, k, t).bind(t) : Reflect.get(t, k, t); return t.getItem(k) ?? undefined; },
      set(t, k, v) { t.setItem(k, v); return true; }, has(t, k) { return k in Storage.prototype || typeof k === "string" && t.getItem(k) !== null; }, deleteProperty(t, k) { t.removeItem(k); return true; },
      ownKeys: () => N.store(local, 4, "", ""), getOwnPropertyDescriptor(t, k) { const v = typeof k === "string" ? t.getItem(k) : null; return v === null ? undefined : { value: v, writable: true, enumerable: true, configurable: true }; },
    });
  };

  // ───────────────────────────── URL ─────────────────────────────

  const enc = (s) => encodeURIComponent(str(s).toWellFormed()).replace(/%20/g, "+").replace(/[!'()~]/g, (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase());
  const dec = (s) => { s = s.replace(/\+/g, " "); try { return decodeURIComponent(s); } catch { return s.replace(/(%[\da-f]{2})+/gi, (m) => N.decode(new Uint8Array(m.split("%").slice(1).map((h) => parseInt(h, 16))), "utf-8", false)); } };
  class URLSearchParams {
    #l = []; #u = null;
    constructor(init = "", owner) {
      if (owner) this.#u = owner;
      if (typeof init === "object" && init !== null) this.#l = (typeof init[Symbol.iterator] === "function" ? [...init] : Object.entries(init)).map((p) => { const [k, v, ...rest] = p; if (rest.length || v === undefined && [...p].length < 2) throw new TypeError("Each query pair must be an iterable [name, value] tuple"); return [str(k).toWellFormed(), str(v).toWellFormed()]; });
      else this.#l = str(init).replace(/^\?/, "").split("&").filter(Boolean).map((p) => { const i = p.indexOf("="); return i < 0 ? [dec(p), ""] : [dec(p.slice(0, i)), dec(p.slice(i + 1))]; });
    }
    #done() { if (this.#u) this.#u(this.toString()); }
    append(k, v) { this.#l.push([str(k), str(v)]); this.#done(); } delete(k, v) { this.#l = this.#l.filter((p) => p[0] !== str(k) || v !== undefined && p[1] !== str(v)); this.#done(); }
    get(k) { return this.#l.find((p) => p[0] === str(k))?.[1] ?? null; } getAll(k) { return this.#l.filter((p) => p[0] === str(k)).map((p) => p[1]); } has(k, v) { return this.#l.some((p) => p[0] === str(k) && (v === undefined || p[1] === str(v))); }
    set(k, v) { k = str(k); const i = this.#l.findIndex((p) => p[0] === k); if (i < 0) this.#l.push([k, str(v)]); else { this.#l[i] = [k, str(v)]; this.#l = this.#l.filter((p, j) => j <= i || p[0] !== k); } this.#done(); }
    sort() { this.#l.sort((a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0); this.#done(); }
    forEach(f, t) { for (const [k, v] of [...this.#l]) f.call(t, v, k, this); }
    get size() { return this.#l.length; } *entries() { for (let i = 0; i < this.#l.length; i++) yield [...this.#l[i]]; } *keys() { for (const [k] of this.entries()) yield k; } *values() { for (const [, v] of this.entries()) yield v; }
    [Symbol.iterator]() { return this.entries(); }
    toString() { return this.#l.map(([k, v]) => `${enc(k)}=${enc(v)}`).join("&"); }
  }
  const blobs = new Map();
  class URL {
    #p; #q = null;
    constructor(u, base) {
      this.#p = N.url(str(u), base === undefined ? undefined : str(base));
      if (!this.#p) throw new TypeError(`Failed to construct 'URL': Invalid URL '${u}'`);
    }
    #with(f) { const [, protocol, host, , , path, search, hash] = this.#p, p = { protocol, host, path, search, hash }; f(p); const n = N.url(`${p.protocol}${this.#p[2] || p.protocol === "file:" ? "//" : ""}${p.host}${p.path}${p.search}${p.hash}`); if (n) this.#p = n; }
    get href() { return this.#p[0]; } set href(v) { const p = N.url(str(v)); if (!p) throw new TypeError(`Invalid URL '${v}'`); this.#p = p; this.#q = null; }
    get protocol() { return this.#p[1]; } set protocol(v) { this.#with((p) => { p.protocol = str(v).replace(/:?.*$/, "") + ":"; if (/^[a-z][\w+.-]*/i.test(v)) p.protocol = /^[a-z][\w+.-]*/i.exec(v)[0] + ":"; }); }
    get host() { return this.#p[2]; } set host(v) { this.#with((p) => p.host = str(v)); } get hostname() { return this.#p[3]; } set hostname(v) { this.#with((p) => p.host = v + (this.port ? ":" + this.port : "")); }
    get port() { return this.#p[4]; } set port(v) { this.#with((p) => p.host = this.hostname + (v === "" ? "" : ":" + parseInt(v))); }
    get pathname() { return this.#p[5]; } set pathname(v) { this.#with((p) => p.path = (str(v).startsWith("/") ? "" : "/") + str(v).replace(/[?#]/g, encodeURIComponent)); }
    get search() { return this.#p[6]; } set search(v) { v = str(v); this.#with((p) => p.search = v && v !== "?" ? (v[0] === "?" ? "" : "?") + v.replace(/#/g, "%23") : ""); this.#q = null; }
    get hash() { return this.#p[7]; } set hash(v) { v = str(v); this.#with((p) => p.hash = v && v !== "#" ? (v[0] === "#" ? "" : "#") + v : ""); }
    get origin() { return this.#p[8]; } get username() { return ""; } get password() { return ""; }
    get searchParams() { return this.#q ??= new URLSearchParams(this.search, (s) => { const q = this.#q; this.search = s; this.#q = q; }); }
    toString() { return this.href; } toJSON() { return this.href; }
    static canParse(u, b) { return N.url(str(u), b === undefined ? undefined : str(b)) !== null; } static parse(u, b) { try { return new URL(u, b); } catch { return null; } }
    static createObjectURL(b) { const id = `blob:${location.origin}/${crypto.randomUUID()}`; blobs.set(id, b); return b instanceof Blob && b.size < 4e6 ? `data:${b.type || "application/octet-stream"};base64,${base64(b[S])}` : id; } static revokeObjectURL(u) { blobs.delete(u); }
  }

  // ───────────────────────────── İkili veri ─────────────────────────────

  const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const base64 = (b) => { const u = new Uint8Array(b); return u.toBase64 ? u.toBase64() : btoa(Array.from(u, (c) => String.fromCharCode(c)).join("")); };
  const btoa = (s) => {
    s = str(s);
    let o = "";
    for (let i = 0; i < s.length; i += 3) {
      const a = s.charCodeAt(i), b = s.charCodeAt(i + 1), c = s.charCodeAt(i + 2);
      if (a > 255 || b > 255 || c > 255) throw fault("InvalidCharacterError", "The string to be encoded contains characters outside of the Latin1 range.");
      const n = a << 16 | (b || 0) << 8 | (c || 0);
      o += B64[n >> 18] + B64[n >> 12 & 63] + (b !== b ? "=" : B64[n >> 6 & 63]) + (c !== c ? "=" : B64[n & 63]);
    }
    return o;
  };
  const atob = (s) => {
    s = str(s).replace(/[\t\n\f\r ]/g, "");
    if (s.length % 4 === 0) s = s.replace(/==?$/, "");
    if (s.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(s)) throw fault("InvalidCharacterError", "The string to be decoded is not correctly encoded.");
    let o = "", n = 0, bits = 0;
    for (let i = 0; i < s.length; i++) { n = n << 6 | B64.indexOf(s[i]); bits += 6; if (bits >= 8) { bits -= 8; o += String.fromCharCode(n >> bits & 255); n &= (1 << bits) - 1; } }
    return o;
  };
  const toBuffer = (v) => v instanceof ArrayBuffer ? v.slice(0) : ArrayBuffer.isView(v) ? v.buffer.slice(v.byteOffset, v.byteOffset + v.byteLength) : N.utf8(str(v).toWellFormed());
  const join = (list) => { const n = list.reduce((a, b) => a + b.byteLength, 0), o = new Uint8Array(n); let at = 0; for (const b of list) { o.set(new Uint8Array(b), at); at += b.byteLength; } return o.buffer; };
  class Blob {
    constructor(list = [], opt) { hide(this, S, join([...list].map((p) => p instanceof Blob ? p[S] : toBuffer(p)))); hide(this, "type", lower(opt?.type ?? "")); }
    get size() { return this[S].byteLength; } slice(a = 0, b = this.size, type = "") { return new Blob([this[S].slice(a, b)], { type }); }
    text() { return Promise.resolve(N.decode(this[S], "utf-8", false)); } arrayBuffer() { return Promise.resolve(this[S].slice(0)); } bytes() { return Promise.resolve(new Uint8Array(this[S].slice(0))); } stream() { return streamOf(this[S]); }
  }
  class File extends Blob { constructor(list, name, opt) { super(list, opt); this.name = str(name); this.lastModified = opt?.lastModified ?? Date.now(); } }
  class FileReader extends EventTarget {
    constructor() { super(); this.readyState = 0; this.result = null; this.error = null; }
    #read(b, f) { this.readyState = 1; later(() => { this.readyState = 2; this.result = f(b[S]); fire(this, "load", {}, ProgressEvent); fire(this, "loadend", {}, ProgressEvent); }); }
    readAsText(b, l = "utf-8") { this.#read(b, (x) => N.decode(x, l, false)); } readAsArrayBuffer(b) { this.#read(b, (x) => x.slice(0)); } readAsDataURL(b) { this.#read(b, (x) => `data:${b.type || "application/octet-stream"};base64,${base64(x)}`); } readAsBinaryString(b) { this.#read(b, (x) => Array.from(new Uint8Array(x), (c) => String.fromCharCode(c)).join("")); } abort() { }
  }
  handlers(FileReader.prototype, "load loadend loadstart progress error abort");
  class TextEncoder { get encoding() { return "utf-8"; } encode(s = "") { return new Uint8Array(N.utf8(str(s).toWellFormed())); } encodeInto(s, u) { const b = this.encode(s), n = Math.min(b.length, u.length); u.set(b.subarray(0, n)); return { read: s.length, written: n }; } }
  class TextDecoder {
    #rest = null;
    constructor(label = "utf-8", opt) { const l = lower(label).trim(); if (N.decode(new Uint8Array(0), l, false) === null) throw new RangeError(`The encoding label provided ('${label}') is invalid.`); hide(this, "encoding", /^(utf8|unicode-1-1-utf-8)$/.test(l) ? "utf-8" : l); hide(this, "fatal", !!opt?.fatal); hide(this, "ignoreBOM", !!opt?.ignoreBOM); }
    decode(b, opt) {
      let u = b === undefined ? new Uint8Array(0) : new Uint8Array(ArrayBuffer.isView(b) ? b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength) : b);
      if (this.#rest) { u = new Uint8Array(join([this.#rest, u.buffer])); this.#rest = null; }
      if (opt?.stream && this.encoding === "utf-8") { let k = u.length - 1; while (k >= 0 && k > u.length - 4 && (u[k] & 0xc0) === 0x80) k--; const need = u[k] >= 0xf0 ? 4 : u[k] >= 0xe0 ? 3 : u[k] >= 0xc0 ? 2 : 1; if (k >= 0 && u.length - k < need) { this.#rest = u.buffer.slice(k); u = u.subarray(0, k); u = new Uint8Array(u); } }
      const t = N.decode(u, this.encoding, this.fatal);
      if (t === undefined) throw new TypeError("The encoded data was not valid.");
      return !this.ignoreBOM && t.charCodeAt(0) === 0xfeff ? t.slice(1) : t;
    }
  }
  class ReadableStream {
    #q = []; #wait = []; #closed = false; #err; #src; #pulling = false;
    constructor(src = {}) {
      this.#src = src;
      hide(this, "locked", false);
      const c = { enqueue: (v) => { const w = this.#wait.shift(); if (w) w.resolve({ value: v, done: false }); else this.#q.push(v); }, close: () => { this.#closed = true; for (const w of this.#wait.splice(0)) w.resolve({ value: undefined, done: true }); }, error: (e) => { this.#err = { e }; for (const w of this.#wait.splice(0)) w.reject(e); }, desiredSize: 1 };
      hide(this, S, c);
      try { Promise.resolve(src.start?.(c)).catch(c.error); } catch (e) { c.error(e); }
    }
    #read() {
      if (this.#q.length) return Promise.resolve({ value: this.#q.shift(), done: false });
      if (this.#err) return Promise.reject(this.#err.e);
      if (this.#closed) return Promise.resolve({ value: undefined, done: true });
      const w = Promise.withResolvers();
      this.#wait.push(w);
      if (this.#src.pull && !this.#pulling) { this.#pulling = true; Promise.resolve(this.#src.pull(this[S])).then(() => { this.#pulling = false; }, this[S].error); }
      return w.promise;
    }
    getReader() { if (this.locked) throw new TypeError("ReadableStream is locked"); this.locked = true; const s = this, done = Promise.withResolvers(); return { read: () => s.#read().then((r) => { if (r.done) done.resolve(); return r; }), releaseLock() { s.locked = false; }, cancel: (r) => s.cancel(r), closed: done.promise }; }
    cancel(r) { this.#q = []; this[S].close(); return Promise.resolve(this.#src.cancel?.(r)); }
    tee() { const a = [], r = this.getReader(), out = [0, 1].map(() => new ReadableStream({ start(c) { a.push(c); } })); (async () => { for (; ;) { const { value, done } = await r.read(); if (done) return a.forEach((c) => c.close()); a.forEach((c) => c.enqueue(value)); } })().catch((e) => a.forEach((c) => c.error(e))); return out; }
    async *[Symbol.asyncIterator]() { const r = this.getReader(); for (; ;) { const { value, done } = await r.read(); if (done) return; yield value; } }
    pipeThrough(t) { this.pipeTo(t.writable); return t.readable; } async pipeTo(w) { const o = w.getWriter(); for await (const v of this) await o.write(v); await o.close(); }
  }
  class WritableStream { #s; constructor(s = {}) { this.#s = s; s.start?.({ error() { } }); } getWriter() { const s = this.#s; return { ready: Promise.resolve(), closed: Promise.resolve(), write: async (v) => { await s.write?.(v); }, close: async () => { await s.close?.(); }, abort: async (r) => { await s.abort?.(r); }, releaseLock() { } }; } }
  class TransformStream { constructor(t = {}) { let c; this.readable = new ReadableStream({ start(x) { c = x; } }); const ctl = { enqueue: (v) => c.enqueue(v), error: (e) => c.error(e), terminate: () => c.close() }; t.start?.(ctl); this.writable = new WritableStream({ write: (v) => t.transform ? t.transform(v, ctl) : c.enqueue(v), close: async () => { await t.flush?.(ctl); c.close(); } }); } }
  class TextDecoderStream extends TransformStream { constructor(l) { const d = new TextDecoder(l); super({ transform(v, c) { const t = d.decode(v, { stream: true }); if (t) c.enqueue(t); }, flush(c) { const t = d.decode(); if (t) c.enqueue(t); } }); } }
  const streamOf = (b) => new ReadableStream({ start(c) { if (b.byteLength) c.enqueue(new Uint8Array(b.slice(0))); c.close(); } });

  // ───────────────────────────── Ağ ─────────────────────────────

  class AbortSignal extends EventTarget {
    constructor() { illegal(); }
    throwIfAborted() { if (this.aborted) throw this.reason; }
    static abort(r) { const s = signal(); abortNow(s, r); return s; } static timeout(ms) { const s = signal(); setTimer(false)(() => abortNow(s, fault("TimeoutError", "signal timed out")), ms); return s; }
    static any(list) { const s = signal(); for (const x of list) { if (x.aborted) { abortNow(s, x.reason); break; } x.addEventListener("abort", () => abortNow(s, x.reason), { once: true }); } return s; }
  }
  handlers(AbortSignal.prototype, "abort");
  const signal = () => assign(create(AbortSignal.prototype), { aborted: false, reason: undefined });
  const abortNow = (s, r) => { if (s.aborted) return; s.aborted = true; s.reason = r === undefined ? fault("AbortError", "signal is aborted without reason") : r; fire(s, "abort"); };
  class AbortController { constructor() { hide(this, S, signal()); } get signal() { return this[S]; } abort(r) { abortNow(this[S], r); } }

  class Headers {
    #m = new Map();
    constructor(init) { if (init == null) return; for (const [k, v] of typeof init[Symbol.iterator] === "function" ? init : Object.entries(init)) this.append(k, v); }
    #name(k) { k = str(k); if (!/^[!#$%&'*+\-.^_`|~\w]+$/.test(k)) throw new TypeError(`Invalid header name '${k}'`); return k.toLowerCase(); }
    append(k, v) { k = this.#name(k); v = str(v).trim(); this.#m.set(k, this.#m.has(k) ? `${this.#m.get(k)}, ${v}` : v); } set(k, v) { this.#m.set(this.#name(k), str(v).trim()); } get(k) { return this.#m.get(this.#name(k)) ?? null; } has(k) { return this.#m.has(this.#name(k)); } delete(k) { this.#m.delete(this.#name(k)); }
    forEach(f, t) { for (const [k, v] of this) f.call(t, v, k, this); } getSetCookie() { return []; }
    entries() { return [...this.#m].sort((a, b) => a[0] < b[0] ? -1 : 1)[Symbol.iterator](); } *keys() { for (const [k] of this) yield k; } *values() { for (const [, v] of this) yield v; } [Symbol.iterator]() { return this.entries(); }
  }
  class FormData {
    #l = [];
    constructor(form, button) {
      if (!form) return;
      for (const e of form.elements) {
        const n = e.name, t = e.type;
        if (!n || e.disabled || e.closest("fieldset[disabled]") || (t === "checkbox" || t === "radio") && !e.checked || ["button", "reset", "submit", "image", "fieldset", "output"].includes(t) && e !== button) continue;
        if (e.localName === "select") for (const o of picked(e)) this.append(n, o.value);
        else if (t === "file") this.append(n, new File([], "", { type: "application/octet-stream" }));
        else this.append(n, e.value);
      }
      fire(form, "formdata", { bubbles: true, formData: this }, FormDataEvent);
    }
    #v(v, name) { return v instanceof Blob ? v instanceof File && name === undefined ? v : new File([v], name ?? v.name ?? "blob", { type: v.type }) : str(v); }
    append(k, v, n) { this.#l.push([str(k), this.#v(v, n)]); } set(k, v, n) { k = str(k); const i = this.#l.findIndex((p) => p[0] === k), e = [k, this.#v(v, n)]; if (i < 0) this.#l.push(e); else { this.#l[i] = e; this.#l = this.#l.filter((p, j) => j <= i || p[0] !== k); } }
    get(k) { return this.#l.find((p) => p[0] === str(k))?.[1] ?? null; } getAll(k) { return this.#l.filter((p) => p[0] === str(k)).map((p) => p[1]); } has(k) { return this.#l.some((p) => p[0] === str(k)); } delete(k) { this.#l = this.#l.filter((p) => p[0] !== str(k)); }
    forEach(f, t) { for (const [k, v] of this) f.call(t, v, k, this); } entries() { return this.#l.map((p) => [...p])[Symbol.iterator](); } *keys() { for (const [k] of this) yield k; } *values() { for (const [, v] of this) yield v; } [Symbol.iterator]() { return this.entries(); }
  }
  // Gövde → [ArrayBuffer | null, içerik türü]
  const bodyOf = (b) => {
    if (b == null) return [null, null];
    if (b instanceof Blob) return [b[S], b.type || null];
    if (b instanceof URLSearchParams) return [N.utf8(b.toString()), "application/x-www-form-urlencoded;charset=UTF-8"];
    if (b instanceof FormData) {
      const mark = "----larp" + Array.from(new Uint8Array(N.random(12)), (x) => x.toString(16).padStart(2, "0")).join(""), q = (s) => s.replace(/[\r\n"]/g, (c) => "%" + c.charCodeAt(0).toString(16).padStart(2, "0").toUpperCase()), list = [];
      for (const [k, v] of b) { const file = v instanceof Blob; list.push(N.utf8(`--${mark}\r\nContent-Disposition: form-data; name="${q(k)}"${file ? `; filename="${q(v.name)}"\r\nContent-Type: ${v.type || "application/octet-stream"}` : ""}\r\n\r\n`), file ? v[S] : N.utf8(v), N.utf8("\r\n")); }
      list.push(N.utf8(`--${mark}--\r\n`));
      return [join(list), `multipart/form-data; boundary=${mark}`];
    }
    if (b instanceof ArrayBuffer || ArrayBuffer.isView(b)) return [toBuffer(b), null];
    return [N.utf8(str(b).toWellFormed()), "text/plain;charset=UTF-8"];
  };
  const withBody = (C) => mix(C.prototype, {
    get bodyUsed() { return this[S].used; },
    get body() { const s = this[S]; if (s.stream) return s.stream; if (s.bytes === null) return null; s.used = true; return s.stream = streamOf(s.bytes); },
    async arrayBuffer() { const s = this[S]; if (s.used) throw new TypeError("body stream already read"); s.used = true; if (s.stream) { const v = []; for await (const c of s.stream) v.push(toBuffer(c)); return join(v); } return s.bytes ? s.bytes.slice(0) : new ArrayBuffer(0); },
    async text() { return N.decode(await this.arrayBuffer(), "utf-8", false).replace(/^\ufeff/, ""); }, async json() { return JSON.parse(await this.text()); }, async bytes() { return new Uint8Array(await this.arrayBuffer()); }, async blob() { return new Blob([await this.arrayBuffer()], { type: this.headers.get("content-type") ?? "" }); }, async formData() { return assign(new FormData(), {}); },
  });
  class Request {
    constructor(u, opt = {}) {
      const r = u instanceof Request ? u : null;
      this.url = r ? r.url : N.url(str(u), null)?.[0];
      if (!this.url) throw new TypeError(`Failed to parse URL from ${u}`);
      this.method = str(opt.method ?? r?.method ?? "GET");
      if (/^(get|head|post|put|delete|options|patch)$/i.test(this.method)) this.method = this.method.toUpperCase();
      this.headers = new Headers(opt.headers ?? r?.headers);
      for (const [k, d] of [["mode", "cors"], ["credentials", "same-origin"], ["cache", "default"], ["redirect", "follow"], ["referrer", "about:client"], ["integrity", ""], ["keepalive", false]]) this[k] = opt[k] ?? r?.[k] ?? d;
      this.signal = opt.signal ?? r?.signal ?? signal();
      const b = opt.body instanceof ReadableStream ? [null, null] : opt.body !== undefined ? bodyOf(opt.body) : [r?.[S].bytes ?? null, null];
      if (b[0] && (this.method === "GET" || this.method === "HEAD")) throw new TypeError("Request with GET/HEAD method cannot have body.");
      if (b[1] && !this.headers.has("content-type")) this.headers.set("content-type", b[1]);
      hide(this, S, { bytes: b[0], used: false });
    }
    clone() { return new Request(this); }
  }
  withBody(Request);
  class Response {
    constructor(body = null, opt = {}) {
      const s = opt.status ?? 200;
      if (s !== 0 && (s < 200 || s > 599)) throw new RangeError(`The status provided (${s}) is outside the range [200, 599].`);
      this.status = s; this.statusText = str(opt.statusText ?? ""); this.headers = new Headers(opt.headers); this.type = "default"; this.url = ""; this.redirected = false;
      const stream = body instanceof ReadableStream ? body : null, b = stream ? [null, null] : bodyOf(body);
      if (b[1] && !this.headers.has("content-type")) this.headers.set("content-type", b[1]);
      hide(this, S, { bytes: b[0], used: false, stream });
    }
    get ok() { return this.status >= 200 && this.status < 300; }
    clone() { if (this[S].used) throw new TypeError("Response body is already used"); const s = this[S], r = new Response(null, { status: this.status, statusText: this.statusText, headers: this.headers }); r[S].bytes = s.bytes; if (s.stream) [s.stream, r[S].stream] = s.stream.tee(); r.url = this.url; r.type = this.type; r.redirected = this.redirected; return r; }
    static json(v, opt) { const r = new Response(JSON.stringify(v), opt); if (!new Headers(opt?.headers).has("content-type")) r.headers.set("content-type", "application/json"); return r; } static error() { const r = new Response(null, { status: 0 }); r.type = "error"; return r; } static redirect(u, s = 302) { return new Response(null, { status: s, headers: { location: str(u) } }); }
  }
  withBody(Response);
  const requests = new Map();
  const send = (method, url, headers, body, credentials, mode, done) => {
    const id = N.fetch(method, url, headers, body, credentials, mode);
    if (typeof id === "string") { queueMicrotask(() => done(id)); return 0; }
    requests.set(id, done);
    return id;
  };
  const fetch = (u, opt) => new Promise((ok, no) => {
    const r = new Request(u, opt), s = r.signal;
    if (s?.aborted) return no(s.reason);
    const blob = r.url.startsWith("blob:") ? blobs.get(r.url) : null;
    if (blob) return ok(assign(new Response(blob), { url: r.url }));
    const list = [];
    for (const p of r.headers) list.push(...p);
    const id = send(r.method, r.url, list, r[S].bytes, r.credentials, r.mode, (err, status, text, url, heads, body, type) => {
      s?.removeEventListener("abort", stop);
      if (err !== null) { N.log("!", `fetch: ${err}`); return no(new TypeError("Failed to fetch")); }
      const p = new Response(null, { status: status || 200, statusText: text });
      if (!status) p.status = 0;
      for (let i = 0; i < heads.length; i += 2) p.headers.append(heads[i], heads[i + 1]);
      p[S].bytes = status === 204 || status === 304 ? null : body;
      p.url = url; p.type = type; p.redirected = url !== r.url.replace(/#.*/, "");
      ok(p);
    });
    const stop = () => { requests.delete(id); N.abort(id); no(s.reason); };
    s?.addEventListener("abort", stop, { once: true });
  });
  class XMLHttpRequestEventTarget extends EventTarget { }
  handlers(XMLHttpRequestEventTarget.prototype, "loadstart progress abort error load timeout loadend");
  class XMLHttpRequestUpload extends XMLHttpRequestEventTarget { }
  class XMLHttpRequest extends XMLHttpRequestEventTarget {
    #m = "GET"; #u = ""; #h = []; #id = 0; #b = null; #r = new Headers(); #t = 0; #mime = null; #cache;
    constructor() { super(); assign(this, { readyState: 0, status: 0, statusText: "", responseURL: "", responseType: "", timeout: 0, withCredentials: false }); this.upload = new XMLHttpRequestUpload(); }
    open(m, u, async = true) { if (!async) throw fault("InvalidAccessError", "synchronous requests are not supported"); this.abort(); this.#m = str(m); this.#u = str(u); this.#h = []; this.#b = null; this.#cache = undefined; this.#r = new Headers(); this.status = 0; this.#go(1); }
    #go(s) { this.readyState = s; fire(this, "readystatechange"); }
    setRequestHeader(k, v) { if (this.readyState !== 1) throw fault("InvalidStateError", "The object's state must be OPENED."); const old = this.#h.findIndex((x, i) => i % 2 === 0 && lower(x) === lower(k)); if (old >= 0) this.#h[old + 1] += `, ${v}`; else this.#h.push(str(k), str(v)); }
    overrideMimeType(m) { this.#mime = m; }
    getResponseHeader(k) { return this.#r.get(k); } getAllResponseHeaders() { return [...this.#r].map(([k, v]) => `${k}: ${v}\r\n`).join(""); }
    #end(type) { this.readyState = 4; fire(this, "readystatechange"); fire(this, type, {}, ProgressEvent); fire(this, "loadend", {}, ProgressEvent); }
    send(body = null) {
      if (this.readyState !== 1) throw fault("InvalidStateError", "The object's state must be OPENED.");
      const [bytes, type] = /^(get|head)$/i.test(this.#m) ? [null, null] : bodyOf(body?.nodeType === 9 ? body.documentElement.outerHTML : body);
      if (type && !this.#h.some((x, i) => i % 2 === 0 && lower(x) === "content-type")) this.#h.push("Content-Type", type);
      fire(this, "loadstart", {}, ProgressEvent);
      this.#id = send(this.#m, this.#u, this.#h, bytes, this.withCredentials ? "include" : "same-origin", "cors", (err, status, text, url, heads, b) => {
        clearTimer(this.#t);
        this.#id = 0;
        if (err !== null) { N.log("!", `XMLHttpRequest: ${err}`); return this.#end("error"); }
        for (let i = 0; i < heads.length; i += 2) this.#r.append(heads[i], heads[i + 1]);
        assign(this, { status, statusText: text, responseURL: url });
        this.#go(2);
        this.#b = b;
        this.#go(3);
        const n = b.byteLength;
        fire(this, "progress", { lengthComputable: true, loaded: n, total: n }, ProgressEvent);
        this.readyState = 4;
        fire(this, "readystatechange");
        fire(this, "load", { lengthComputable: true, loaded: n, total: n }, ProgressEvent);
        fire(this, "loadend", { lengthComputable: true, loaded: n, total: n }, ProgressEvent);
      });
      if (this.timeout > 0) this.#t = setTimer(false)(() => { if (this.#id) { N.abort(this.#id); requests.delete(this.#id); this.#id = 0; this.#end("timeout"); } }, this.timeout);
    }
    abort() { if (this.#id) { N.abort(this.#id); requests.delete(this.#id); this.#id = 0; this.#end("abort"); this.readyState = 0; } }
    get responseText() { if (this.responseType !== "" && this.responseType !== "text") throw fault("InvalidStateError", "The value is only accessible if the object's 'responseType' is '' or 'text'."); if (!this.#b) return ""; const c = /charset=["']?([^\s;"']+)/i.exec(this.#mime ?? this.#r.get("content-type") ?? "")?.[1]; return this.#cache ??= N.decode(this.#b, c ?? "utf-8", false) ?? N.decode(this.#b, "utf-8", false); }
    get response() {
      if (this.responseType === "" || this.responseType === "text") return this.responseText;
      if (this.readyState !== 4 || !this.#b) return null;
      if (this.#cache !== undefined) return this.#cache;
      const t = () => N.decode(this.#b, "utf-8", false);
      switch (this.responseType) { case "json": try { return this.#cache = JSON.parse(t()); } catch { return null; } case "arraybuffer": return this.#cache = this.#b; case "blob": return this.#cache = new Blob([this.#b], { type: this.#r.get("content-type") ?? "" }); case "document": return this.#cache = new DOMParser().parseFromString(t(), "text/html"); }
      return null;
    }
    get responseXML() { return /xml/.test(this.#r.get("content-type") ?? "") && this.#b ? new DOMParser().parseFromString(this.responseText, "text/xml") : null; }
  }
  handlers(XMLHttpRequest.prototype, "readystatechange");
  ["UNSENT", "OPENED", "HEADERS_RECEIVED", "LOADING", "DONE"].forEach((k, i) => { defineProperty(XMLHttpRequest, k, { value: i }); defineProperty(XMLHttpRequest.prototype, k, { value: i }); });

  // ───────────────────────────── İletiler ─────────────────────────────
  // Başka betik dünyasına (çerçeve, Worker) giden her şey baytlara çevrilir
  // (mesaj.rs). Bağ (`link`): karşı dünyaya bayt taşıyan `{ send }`.

  const uncloneable = (x) => fault("DataCloneError", `${typeof x === "function" ? "A function" : typeof x === "symbol" ? x.toString() : str(Object.prototype.toString.call(x))} could not be cloned.`);
  // Bağın karşısındaki kapıların buradaki vekilleri: numara → kapı
  const far = new Map();
  const PORT = Symbol("kapı");
  let lastPort = 0;
  class MessagePort extends EventTarget {
    constructor(key) { if (key !== PORT) illegal(); super(); hide(this, S, { other: null, queue: [], open: false, link: null, id: null, gone: false }); }
    postMessage(m, opt) {
      const list = transfers(opt);
      if (list.includes(this)) throw fault("DataCloneError", "The source port cannot be transferred through itself.");
      relay(this, m, list);
    }
    start() { const s = this[S]; if (s.open) return; s.open = true; for (const b of s.queue.splice(0)) heed(this, b); }
    close() { const o = this[S].other; this[S].other = null; if (o) { o[S].other = null; far.delete(o[S].id); } }
  }
  handlers(MessagePort.prototype, "message messageerror close");
  { // onmessage atamak kapıyı da açar
    const d = Object.getOwnPropertyDescriptor(MessagePort.prototype, "onmessage");
    defineProperty(MessagePort.prototype, "onmessage", { ...d, set(f) { d.set.call(this, f); this.start(); } });
  }
  const newPort = () => new MessagePort(PORT);
  const tie = (a, b) => { a[S].other = b; b[S].other = a; };
  const transfers = (o) => {
    const list = Array.isArray(o) ? o : [...(o?.transfer ?? [])];
    for (const x of list) if (!(x instanceof ArrayBuffer || x instanceof MessagePort) || x[S]?.gone) throw fault("DataCloneError", "Value at index 0 of the transfer list could not be transferred.");
    if (new Set(list).size !== list.length) throw fault("DataCloneError", "The transfer list contains a duplicate.");
    return list;
  };
  // Kapıyı bağın öteki ucuna verir: burada, eşine bağlı bir vekil kalır
  const give = (p, link) => {
    const s = p[S], next = newPort(), id = link ? `${N.info("uid")}.${++lastPort}` : null;
    if (s.other) tie(next, s.other);
    next[S].queue = s.queue.splice(0);
    s.other = null; s.gone = true;
    if (link) { assign(next[S], { link, id, open: true }); far.set(id, next); const list = next[S].queue.splice(0); if (list.length) later(() => { for (const b of list) arrive(next, b); }); }
    return next;
  };
  const pack = (v, list = [], link = null) => {
    const given = new Map();
    const bytes = N.pack(v, (x) => {
      if (x instanceof MessagePort) {
        if (!list.includes(x)) throw fault("DataCloneError", "A MessagePort could not be cloned because it was not transferred.");
        if (!given.has(x)) given.set(x, give(x, link));
        const p = given.get(x);
        return ["port", link ? p[S].id : (movers.push(p), movers.length - 1)];
      }
      if (x instanceof File) return ["file", [x[S], x.type, x.name, x.lastModified]];
      if (x instanceof Blob) return ["blob", [x[S], x.type]];
      if (x instanceof ImageData) return ["image", [x.data, x.width, x.height]];
      if (x instanceof DOMException) return ["fault", [x.message, x.name]];
      if (x === null || typeof x !== "object" || N.isNode(x) || x instanceof Promise || x instanceof WeakMap || x instanceof WeakSet || x === G || x instanceof EventTarget || x[S] !== undefined && !(x instanceof Error)) throw uncloneable(x);
    });
    for (const x of list) if (x instanceof ArrayBuffer) N.detach(x);
    return bytes;
  };
  const movers = [];
  const unpack = (bytes, link = null) => N.unpack(bytes, (tag, v) => {
    switch (tag) {
      case "port": {
        if (!link) return movers[v];
        const p = newPort(), stub = newPort();
        assign(stub[S], { link, id: v, open: true });
        far.set(v, stub);
        tie(p, stub);
        return p;
      }
      case "file": return new File([v[0]], v[2], { type: v[1], lastModified: v[3] });
      case "blob": return new Blob([v[0]], { type: v[1] });
      case "image": return new ImageData(v[0], v[1], v[2]);
      case "fault": return fault(v[1], v[0]);
    }
  });
  const portsIn = (list) => list.filter((x) => x instanceof MessagePort);
  // Aynı dünyada: [değer, kapılar]
  const copy = (v, list = []) => { const r = unpack(pack([v, portsIn(list)], list)); movers.length = 0; return r; };
  const structuredClone = (v, opt) => copy(v, transfers(opt))[0];
  // `p`den gönderilmiş gibi eşine iletir
  const relay = (p, m, list) => {
    const o = p[S].other;
    if (!o) { pack(m, list); movers.length = 0; return; }
    const { link, id } = o[S];
    if (link) link.send(pack(["p", id, m, portsIn(list)], list, link));
    else arrive(o, copy(m, list));
  };
  const arrive = (p, b) => {
    const s = p[S];
    if (s.link) return s.link.send(pack(["p", s.id, b[0], b[1]], b[1], s.link));
    if (!s.open) return s.queue.push(b);
    heed(p, b);
  };
  const heed = (p, b) => later(() => fire(p, "message", { data: b[0], ports: b[1] }, MessageEvent));
  // Bağdan gelen: kapı iletisiyse yerine gider, değilse [değer, kapılar]
  const receive = (bytes, link) => {
    const m = unpack(bytes, link);
    if (m.length !== 4) return m;
    const stub = far.get(m[1]);
    if (stub) relay(stub, m[2], m[3]);
    return null;
  };
  const hand = (target, bytes, link, init) => {
    let m;
    try { m = receive(bytes, link); } catch { fire(target, "messageerror", init, MessageEvent); return; }
    if (m) fire(target, "message", { ...init, data: m[0], ports: m[1] }, MessageEvent);
  };
  class MessageChannel { constructor() { const a = newPort(), b = newPort(); tie(a, b); defineProperty(this, "port1", { value: a, enumerable: true }); defineProperty(this, "port2", { value: b, enumerable: true }); } }
  const channels = new Set();
  class BroadcastChannel extends EventTarget {
    constructor(name) { super(); defineProperty(this, "name", { value: str(name) }); channels.add(this); }
    postMessage(m) { if (!channels.has(this)) throw fault("InvalidStateError", "The channel is closed."); const b = pack([m, []]); heardOn(this.name, b, this); N.broadcast(this.name, b); }
    close() { channels.delete(this); }
  }
  handlers(BroadcastChannel.prototype, "message messageerror");
  const heardOn = (name, b, from) => { for (const c of channels) if (c !== from && c.name === name) later(() => { if (channels.has(c)) fire(c, "message", { data: unpack(b)[0], origin: N.info("origin") }, MessageEvent); }); };

  // ───────────────────────────── WebSocket, EventSource ─────────────────────────────

  const wires = new Map();
  const SUBPROTOCOL = /^[!#$%&'*+\-.^_`|~\w]+$/;
  const ready = (C, names) => names.forEach((k, i) => { defineProperty(C, k, { value: i, enumerable: true }); defineProperty(C.prototype, k, { value: i, enumerable: true }); });
  class WebSocket extends EventTarget {
    #id; #state = 0; #left = 0; #protocol = ""; #kind = "blob"; #url;
    constructor(url, protocols = []) {
      super();
      let u;
      try { u = new URL(url, N.info("base")); } catch { throw fault("SyntaxError", `The URL '${url}' is invalid.`); }
      this.#url = u.href.replace(/^http/, "ws");
      if (!/^(wss?|https?):$/.test(u.protocol)) throw fault("SyntaxError", `The URL's scheme must be either 'http', 'https', 'ws', or 'wss'. '${u.protocol.slice(0, -1)}' is not allowed.`);
      if (u.hash || str(url).includes("#")) throw fault("SyntaxError", `The URL contains a fragment identifier. Fragment identifiers are not allowed in WebSocket URLs.`);
      const list = typeof protocols === "string" ? [protocols] : [...protocols].map(str);
      if (list.some((p, i) => !SUBPROTOCOL.test(p) || list.indexOf(p) !== i)) throw fault("SyntaxError", "The subprotocol list is invalid.");
      if (N.info("origin").startsWith("https:") && /^(ws|http):/.test(u.protocol)) throw fault("SecurityError", "An insecure WebSocket connection may not be initiated from a page loaded over HTTPS.");
      this.#id = N.socket("open", 0, this.#url.replace(/^ws/, "http"), list);
      wires.set(this.#id, (type, a, b, c) => {
        switch (type) {
          case "open": this.#protocol = a; this.#state = 1; fire(this, "open"); break;
          case "message": if (this.#state === 1) fire(this, "message", { data: typeof a === "string" || this.#kind === "arraybuffer" ? a : new Blob([a]), origin: new URL(this.#url).origin }, MessageEvent); break;
          case "sent": this.#left -= a; break;
          case "closing": if (this.#state < 2) this.#state = 2; break;
          case "close": this.#state = 3; wires.delete(this.#id); if (!c) fire(this, "error"); fire(this, "close", { code: a, reason: b, wasClean: c }, CloseEvent);
        }
      });
    }
    get url() { return this.#url; } get readyState() { return this.#state; } get bufferedAmount() { return this.#left; } get protocol() { return this.#protocol; } get extensions() { return ""; }
    get binaryType() { return this.#kind; } set binaryType(v) { if (v === "blob" || v === "arraybuffer") this.#kind = v; }
    send(v) {
      if (this.#state === 0) throw fault("InvalidStateError", "Failed to execute 'send' on 'WebSocket': Still in CONNECTING state.");
      const data = v instanceof Blob ? v[S] : v instanceof ArrayBuffer || ArrayBuffer.isView(v) ? v : str(v).toWellFormed();
      const n = typeof data === "string" ? N.utf8(data).byteLength : data.byteLength;
      this.#left += n;
      if (this.#state === 1) N.socket("send", this.#id, data);
    }
    close(code, reason = "") {
      if (code !== undefined && code !== 1000 && !(code >= 3000 && code <= 4999)) throw fault("InvalidAccessError", `The close code must be either 1000, or between 3000 and 4999. ${code} is neither.`);
      reason = str(reason).toWellFormed();
      if (N.utf8(reason).byteLength > 123) throw fault("SyntaxError", "The close reason must not be greater than 123 UTF-8 bytes.");
      if (this.#state >= 2) return;
      this.#state = 2;
      N.socket("close", this.#id, code ?? 1005, reason);
    }
  }
  ready(WebSocket, ["CONNECTING", "OPEN", "CLOSING", "CLOSED"]);
  handlers(WebSocket.prototype, "open message error close");

  class EventSource extends EventTarget {
    #id = 0; #state = 0; #url; #last = ""; #wait = 3000; #cookies; #rest = ""; #origin = ""; #timer = 0; #data = []; #type = ""; #given = "";
    constructor(url, opt) {
      super();
      try { this.#url = new URL(url, N.info("base")).href; } catch { throw fault("SyntaxError", `Cannot open an EventSource to '${url}'. The URL is invalid.`); }
      this.#cookies = !!opt?.withCredentials;
      this.#open();
    }
    #open() {
      this.#rest = ""; this.#data = []; this.#type = ""; this.#given = this.#last;
      this.#id = N.socket("stream", 0, this.#url, this.#cookies, this.#last);
      wires.set(this.#id, (type, a, b) => {
        if (type === "open") { this.#state = 1; this.#origin = a; fire(this, "open"); }
        else if (type === "message") this.#read(a);
        else if (type === "close") { wires.delete(this.#id); this.#lost(b); }
      });
    }
    #lost(final) {
      if (this.#state === 2) return;
      this.#state = final ? 2 : 0;
      if (final) N.log("!", `EventSource: ${final}`); else this.#timer = setTimer(false)(() => this.#open(), this.#wait);
      fire(this, "error");
    }
    #read(t) {
      t = this.#rest + t;
      // Sonda kalan \r'nin ardından \n gelebilir
      const lines = t.split(/\r\n|\n|\r(?!$)/);
      this.#rest = lines.pop();
      for (const l of lines) {
        if (this.#state === 2) return;
        if (l === "") {
          this.#last = this.#given;
          if (this.#data.length) fire(this, this.#type || "message", { data: this.#data.join("\n"), origin: this.#origin, lastEventId: this.#last }, MessageEvent);
          this.#data = []; this.#type = "";
          continue;
        }
        const i = l.indexOf(":"), k = i < 0 ? l : l.slice(0, i), v = i < 0 ? "" : l.slice(i + 1).replace(/^ /, "");
        if (k === "data") this.#data.push(v); else if (k === "event") this.#type = v; else if (k === "id" && !v.includes("\0")) this.#given = v; else if (k === "retry" && /^\d+$/.test(v)) this.#wait = +v;
      }
    }
    get url() { return this.#url; } get readyState() { return this.#state; } get withCredentials() { return this.#cookies; }
    close() { if (this.#state === 2) return; this.#state = 2; clearTimer(this.#timer); wires.delete(this.#id); N.socket("close", this.#id, 1000, ""); }
  }
  ready(EventSource, ["CONNECTING", "OPEN", "CLOSED"]);
  handlers(EventSource.prototype, "open message error");

  // ───────────────────────────── Worker ─────────────────────────────

  const workers = new Map();
  class Worker extends EventTarget {
    constructor(url, opt) {
      super();
      let u;
      try { u = new URL(url, N.info("base")); } catch { throw fault("SyntaxError", `The URL '${url}' is invalid.`); }
      if (!/^(data|blob):$/.test(u.protocol) && u.origin !== N.info("origin")) throw fault("SecurityError", `Script at '${u.href}' cannot be accessed from origin '${N.info("origin")}'.`);
      const b = blobs.get(u.href), id = N.worker("open", 0, u.href, opt?.type === "module", str(opt?.name ?? ""), b ? N.decode(b[S], "utf-8", false) : null);
      const link = { send: (b) => N.worker("post", id, b) };
      hide(this, S, { id, link });
      workers.set(id, this);
    }
    postMessage(m, opt) { const { link } = this[S], list = transfers(opt); link.send(pack([m, portsIn(list)], list, link)); }
    terminate() { N.worker("stop", this[S].id); workers.delete(this[S].id); }
  }
  handlers(Worker.prototype, "message messageerror error");

  // ───────────────────────────── Öteki pencereler ─────────────────────────────

  const ME = N.info("uid");
  const windows = new Map();
  const targetOrigin = (o) => { if (o === "*" || o === "/") return o; try { return new URL(o).origin; } catch { throw fault("SyntaxError", `Invalid target origin '${o}' in a call to 'postMessage'.`); } };
  const windowLink = (id) => ({ send: (b) => N.post(id, "*", b) });
  // Başka belgelerin pencereleri; köken aynı olsa da içlerine bakılamaz
  const windowOf = (id) => {
    if (!id) return null;
    if (id === ME) return G;
    if (windows.has(id)) return windows.get(id);
    const link = windowLink(id), nothing = () => { };
    const place = { replace(u) { N.steer(id, new URL(u, N.info("base")).href); }, assign(u) { this.replace(u); }, set href(u) { this.replace(u); } };
    const w = new Proxy(create(null), {
      get(_, k) {
        switch (k) {
          case "postMessage": return (m, o, t) => { const opt = typeof o === "object" && o ? o : { targetOrigin: o, transfer: t }, to = targetOrigin(str(opt.targetOrigin ?? "/")), list = transfers(opt); N.post(id, to, pack([m, portsIn(list)], list, link)); };
          case "location": return place; case "window": case "self": case "frames": return w; case "closed": return false; case "length": return 0;
          case "parent": case "top": return windowOf(N.above(id, k === "top")); case "opener": return null;
          case "focus": case "blur": case "close": return nothing;
          case "then": case Symbol.toStringTag: case Symbol.hasInstance: case Symbol.isConcatSpreadable: case Symbol.toPrimitive: return undefined;
        }
        throw fault("SecurityError", `Blocked a frame with origin "${N.info("origin")}" from accessing a cross-origin frame.`);
      },
      set(_, k, v) { if (k !== "location") throw fault("SecurityError", `Blocked a frame with origin "${N.info("origin")}" from accessing a cross-origin frame.`); place.replace(v); return true; },
      getPrototypeOf: () => null,
    });
    windows.set(id, w);
    return w;
  };

  // ───────────────────────────── Görünürlük gözlemcileri ─────────────────────────────

  const observers = new Set();
  const observed = () => { for (const o of [...observers]) o[S].check(); };
  class Observer {
    constructor(f) { if (typeof f !== "function") throw new TypeError("parameter 1 is not a function"); hide(this, S, { f, seen: new Map(), check: () => this.#check() }); }
    observe(el, opt) { if (el?.nodeType !== 1) throw new TypeError("parameter 1 is not of type 'Element'."); this[S].seen.set(el, { opt }); if (!observers.has(this)) { observers.add(this); N.listen("#observe", 1); } N.wantFrame(); }
    unobserve(el) { this[S].seen.delete(el); if (!this[S].seen.size) this.disconnect(); } disconnect() { this[S].seen.clear(); if (observers.delete(this)) N.listen("#observe", -1); } takeRecords() { return []; }
    #check() { const out = []; for (const [el, was] of this[S].seen) { const e = this.look(el, was); if (e) out.push(e); } if (out.length) try { this[S].f.call(this, out, this); } catch (e) { report(e); } }
  }
  class ResizeObserver extends Observer {
    look(target, was) {
      const [, , w, h] = N.rect(target), s = N.hasBox(target) ? ["left", "right", "top", "bottom"].map((k) => (parseFloat(N.computed(target, "", `padding-${k}`)) || 0) + (parseFloat(N.computed(target, "", `border-${k}-width`)) || 0)) : [0, 0, 0, 0];
      const cw = Math.max(0, w - s[0] - s[1]), ch = Math.max(0, h - s[2] - s[3]);
      if (was.w === cw && was.h === ch) return null;
      was.w = cw; was.h = ch;
      const size = [{ inlineSize: cw, blockSize: ch }];
      return { target, contentRect: new DOMRect(s[0], s[2], cw, ch), contentBoxSize: size, borderBoxSize: [{ inlineSize: w, blockSize: h }], devicePixelContentBoxSize: size };
    }
  }
  class IntersectionObserver extends Observer {
    constructor(f, opt = {}) { super(f); this.root = opt.root ?? null; this.rootMargin = opt.rootMargin ?? "0px 0px 0px 0px"; this.thresholds = [opt.threshold ?? 0].flat().sort((a, b) => a - b); }
    look(target, was) {
      const r = target.getBoundingClientRect(), rootBounds = this.root?.nodeType === 1 ? this.root.getBoundingClientRect() : new DOMRect(0, 0, G.innerWidth, G.innerHeight);
      const m = this.rootMargin.trim().split(/\s+/), px = (i, size) => { const v = m[i] ?? m[i - 2] ?? m[0], x = parseFloat(v) || 0; return v.endsWith("%") ? x * size / 100 : x; };
      const top = rootBounds.top - px(0, rootBounds.height), right = rootBounds.right + px(1, rootBounds.width), bottom = rootBounds.bottom + px(2, rootBounds.height), left = rootBounds.left - px(3, rootBounds.width);
      const x0 = Math.max(r.left, left), x1 = Math.min(r.right, right), y0 = Math.max(r.top, top), y1 = Math.min(r.bottom, bottom);
      const isIntersecting = N.hasBox(target) && x1 >= x0 && y1 >= y0, area = r.width * r.height, ratio = !isIntersecting ? 0 : area ? (x1 - x0) * (y1 - y0) / area : 1;
      const step = isIntersecting ? this.thresholds.findLastIndex((t) => ratio >= t) + 1 : -1;
      if (was.step === step) return null;
      was.step = step;
      return { target, isIntersecting, intersectionRatio: ratio, boundingClientRect: r, intersectionRect: isIntersecting ? new DOMRect(x0, y0, x1 - x0, y1 - y0) : new DOMRect(), rootBounds, time: nowMs() };
    }
  }
  const queries = new Set();
  class MediaQueryList extends EventTarget { get matches() { return N.media(this.media); } addListener(f) { this.addEventListener("change", f); } removeListener(f) { this.removeEventListener("change", f); } }
  handlers(MediaQueryList.prototype, "change");
  const matchMedia = (q) => { const m = new MediaQueryList(); m.media = str(q); hide(m, S, m.matches); queries.add(m); return m; };

  // ───────────────────────────── Konsol ─────────────────────────────

  const show = (v, depth = 0, seen = []) => {
    switch (typeof v) {
      case "string": return depth ? JSON.stringify(v) : v;
      case "bigint": return `${v}n`;
      case "symbol": return v.toString();
      case "function": return `${/^class\b/.test(Function.prototype.toString.call(v)) ? "class" : "ƒ"} ${v.name || "(anonymous)"}`;
      case "object": {
        if (v === null) return "null";
        if (v instanceof Error) return N.describe(v);
        if (N.isNode(v)) return v.nodeType === 1 ? `<${v.localName}${v.id ? `#${v.id}` : ""}${v.className && typeof v.className === "string" ? "." + v.className.trim().split(/\s+/).join(".") : ""}>` : v.nodeType === 3 ? JSON.stringify(v.data) : v.nodeName;
        if (v === G) return "Window";
        if (seen.includes(v)) return "[Circular]";
        if (depth > 2) return Array.isArray(v) ? "[…]" : "{…}";
        const s = [...seen, v], cut = (a, f) => a.slice(0, 50).map(f).join(", ") + (a.length > 50 ? ", …" : "");
        try {
          if (Array.isArray(v)) return `[${cut(v, (x) => show(x, depth + 1, s))}]`;
          if (v instanceof Date) return v.toString(); if (v instanceof RegExp) return str(v);
          if (v instanceof Map) return `Map(${v.size}) {${cut([...v], ([k, x]) => `${show(k, depth + 1, s)} => ${show(x, depth + 1, s)}`)}}`; if (v instanceof Set) return `Set(${v.size}) {${cut([...v], (x) => show(x, depth + 1, s))}}`;
          const c = Object.getPrototypeOf(v)?.constructor?.name;
          return `${c && c !== "Object" ? c + " " : ""}{${cut(keys(v), (k) => `${k}: ${show(v[k], depth + 1, s)}`)}}`;
        } catch { return "{…}"; }
      }
      default: return str(v);
    }
  };
  const format = (a) => {
    if (typeof a[0] === "string" && a[0].includes("%")) { let i = 1; const s = a[0].replace(/%([sdifoOc%])/g, (m, c) => c === "%" ? "%" : i >= a.length ? m : c === "c" ? (i++, "") : c === "d" || c === "i" ? str(parseInt(a[i++])) : c === "f" ? str(+a[i++]) : c === "s" ? show(a[i++]) : show(a[i++], 1)); return [s, ...a.slice(i).map((x) => show(x))].join(" "); }
    return a.map((x) => show(x)).join(" ");
  };
  const counts = new Map(), clocks = new Map();
  let indent = "";
  const say = (c) => (...a) => { N.log(c, indent + format(a)); };
  const console = {
    log: say(" "), info: say(" "), debug: say(" "), warn: say("?"), error: say("!"), trace: (...a) => N.log(" ", format(["Trace:", ...a]) + "\n" + (new Error().stack ?? "")), dir: say(" "), dirxml: say(" "), table: say(" "),
    assert: (v, ...a) => { if (!v) N.log("!", format(["Assertion failed:", ...a])); }, clear() { }, group: (...a) => { say(" ")(...a); indent += "  "; }, groupCollapsed: (...a) => { say(" ")(...a); indent += "  "; }, groupEnd: () => { indent = indent.slice(2); },
    count: (k = "default") => { counts.set(k, (counts.get(k) ?? 0) + 1); say(" ")(`${k}: ${counts.get(k)}`); }, countReset: (k = "default") => { counts.delete(k); }, time: (k = "default") => { clocks.set(k, nowMs()); }, timeLog: (k = "default", ...a) => { say(" ")(`${k}: ${(nowMs() - (clocks.get(k) ?? nowMs())).toFixed(2)} ms`, ...a); }, timeEnd: (k = "default") => { say(" ")(`${k}: ${(nowMs() - (clocks.get(k) ?? nowMs())).toFixed(2)} ms`); clocks.delete(k); }, timeStamp() { }, profile() { }, profileEnd() { },
  };

  // ───────────────────────────── Pencere ─────────────────────────────

  N.protos(Object.fromEntries([...Object.entries(protos).map(([k, C]) => [k, C.prototype]), ["#nodes", NodeList.prototype], ["#collection", HTMLCollection.prototype], ["#tokens", DOMTokenList.prototype]]));
  const document = N.document();

  const agent = N.info("agent"), language = Intl.DateTimeFormat().resolvedOptions().locale;
  class Navigator { constructor() { illegal(); } }
  mix(Navigator.prototype, {
    userAgent: agent, appVersion: agent.replace(/^Mozilla\//, ""), appName: "Netscape", appCodeName: "Mozilla", product: "Gecko", productSub: "20030107", vendor: "", vendorSub: "", platform: "Larp x86_64", language, languages: Object.freeze([...new Set([language, language.split("-")[0], "en"])]),
    onLine: true, cookieEnabled: true, doNotTrack: null, hardwareConcurrency: 1, maxTouchPoints: 0, deviceMemory: 1, webdriver: false, pdfViewerEnabled: false, plugins: [], mimeTypes: [], javaEnabled: () => false,
    sendBeacon(u, b) { const [bytes, type] = bodyOf(b); send("POST", str(u), type ? ["Content-Type", type] : [], bytes, "include", "no-cors", () => { }); return true; }, vibrate: () => false, registerProtocolHandler() { },
    clipboard: { writeText: (t) => { if (!N.gesture()) return Promise.reject(fault("NotAllowedError", "Write permission denied.")); N.ask("copy", str(t)); return Promise.resolve(); }, readText: () => Promise.reject(fault("NotAllowedError", "Read permission denied.")) }, permissions: { query: ({ name }) => Promise.resolve(assign(new EventTarget(), { name, state: "denied", onchange: null })) },
    storage: { estimate: () => Promise.resolve({ usage: 0, quota: 5 << 20 }), persist: () => Promise.resolve(false), persisted: () => Promise.resolve(false) },
  });
  const entries = [];
  class Performance extends EventTarget {
    now() { return nowMs(); } get timeOrigin() { return Date.now() - nowMs(); } get timing() { const t = this.timeOrigin; return { navigationStart: t, fetchStart: t, responseStart: t, responseEnd: t, domLoading: t, domInteractive: t, domContentLoadedEventStart: t, domContentLoadedEventEnd: t, domComplete: t, loadEventStart: t, loadEventEnd: t }; } get navigation() { return { type: 0, redirectCount: 0 }; } get memory() { return undefined; }
    mark(name, opt) { const e = { name, entryType: "mark", startTime: opt?.startTime ?? nowMs(), duration: 0, detail: opt?.detail ?? null }; entries.push(e); return e; }
    measure(name, a, b) { const at = (x, d) => typeof x === "string" ? entries.findLast((e) => e.name === x)?.startTime ?? 0 : x ?? d; if (typeof a === "object" && a) { b = a.end; a = a.start; } const s = at(a, 0), e = { name, entryType: "measure", startTime: s, duration: at(b, nowMs()) - s, detail: null }; entries.push(e); return e; }
    getEntries() { return [...entries]; } getEntriesByType(t) { return entries.filter((e) => e.entryType === t); } getEntriesByName(n) { return entries.filter((e) => e.name === n); } clearMarks(n) { this.#drop("mark", n); } clearMeasures(n) { this.#drop("measure", n); } clearResourceTimings() { } setResourceTimingBufferSize() { }
    #drop(t, n) { for (let i = entries.length - 1; i >= 0; i--) if (entries[i].entryType === t && (n === undefined || entries[i].name === n)) entries.splice(i, 1); } toJSON() { return {}; }
  }
  class PerformanceObserver { constructor() { } observe() { } disconnect() { } takeRecords() { return []; } } PerformanceObserver.supportedEntryTypes = [];
  const crypto = {
    getRandomValues(a) { if (a.byteLength > 65536) throw fault("QuotaExceededError", "The requested length exceeds 65536 bytes."); new Uint8Array(a.buffer, a.byteOffset, a.byteLength).set(new Uint8Array(N.random(a.byteLength))); return a; },
    randomUUID() { const b = new Uint8Array(N.random(16)); b[6] = b[6] & 15 | 64; b[8] = b[8] & 63 | 128; const h = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join(""); return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`; },
  };
  const Image = function Image(w, h) { const i = N.create(0, "img"); if (w !== undefined) i.width = w; if (h !== undefined) i.height = h; return i; };
  Image.prototype = classes.HTMLImageElement.prototype;
  const Option = function Option(t = "", v, d, s) { const o = N.create(0, "option"); if (t !== "") o.textContent = t; if (v !== undefined) o.value = v; if (d) o.defaultSelected = true; if (s) o.selected = true; return o; };
  Option.prototype = classes.HTMLOptionElement.prototype;
  const Audio = function Audio(src) { const a = N.create(0, "audio"); if (src !== undefined) a.src = src; return a; };
  Audio.prototype = classes.HTMLAudioElement.prototype;

  // ───────────────────────────── Tuval ─────────────────────────────

  const pngOf = (c) => {
    if (!c.width || !c.height) return null;
    const b = N.cvPng(c);
    if (b === null) throw fault("SecurityError", "Tainted canvases may not be exported.");
    return b ?? null;
  };
  // DOMMatrix: yalnızca iki boyutlu bölüm hesaplanır
  const matrix6 = (m) => m === undefined || m === null ? [1, 0, 0, 1, 0, 0] : [m.a ?? m.m11 ?? 1, m.b ?? m.m12 ?? 0, m.c ?? m.m21 ?? 0, m.d ?? m.m22 ?? 1, m.e ?? m.m41 ?? 0, m.f ?? m.m42 ?? 0].map(Number);
  const times = (p, q) => [p[0] * q[0] + p[2] * q[1], p[1] * q[0] + p[3] * q[1], p[0] * q[2] + p[2] * q[3], p[1] * q[2] + p[3] * q[3], p[0] * q[4] + p[2] * q[5] + p[4], p[1] * q[4] + p[3] * q[5] + p[5]];
  const turn = (deg) => { const r = deg * Math.PI / 180, c = Math.cos(r), s = Math.sin(r); return [c, s, -s, c, 0, 0]; };
  class DOMPointReadOnly {
    constructor(x = 0, y = 0, z = 0, w = 1) { assign(this, { x: +x, y: +y, z: +z, w: +w }); }
    static fromPoint(p) { return new this(p?.x, p?.y, p?.z, p?.w); }
    matrixTransform(m) { return new DOMMatrix(matrix6(m)).transformPoint(this); }
    toJSON() { return { x: this.x, y: this.y, z: this.z, w: this.w }; }
  }
  class DOMPoint extends DOMPointReadOnly { }
  class DOMMatrixReadOnly {
    constructor(v) {
      let m = [1, 0, 0, 1, 0, 0];
      if (typeof v === "string") {
        for (const [, name, args] of v.matchAll(/([\w-]+)\s*\(([^)]*)\)/g)) {
          const a = args.split(/[\s,]+/).filter(Boolean).map(parseFloat), rad = /rad/.test(args) ? 180 / Math.PI : 1;
          m = times(m, { matrix: a, translate: [1, 0, 0, 1, a[0], a[1] ?? 0], translateX: [1, 0, 0, 1, a[0], 0], translateY: [1, 0, 0, 1, 0, a[0]], scale: [a[0], 0, 0, a[1] ?? a[0], 0, 0], rotate: turn(a[0] * rad) }[name] ?? [1, 0, 0, 1, 0, 0]);
        }
      } else if (v?.length === 6) m = [...v].map(Number);
      else if (v?.length === 16) m = [v[0], v[1], v[4], v[5], v[12], v[13]].map(Number);
      else if (v !== undefined) throw new TypeError("Failed to construct 'DOMMatrix': The sequence must contain 6 elements for a 2D matrix or 16 elements for a 3D matrix.");
      hide(this, S, m);
    }
    static fromMatrix(m) { return new this(matrix6(m)); } static fromFloat32Array(a) { return new this(a); } static fromFloat64Array(a) { return new this(a); }
    get is2D() { return true; } get isIdentity() { return this[S].every((v, i) => v === (i === 0 || i === 3 ? 1 : 0)); }
    multiply(m) { return new DOMMatrix(times(this[S], matrix6(m))); }
    translate(x = 0, y = 0) { return new DOMMatrix(times(this[S], [1, 0, 0, 1, +x, +y])); }
    scale(x = 1, y = x, _z, ox = 0, oy = 0) { return new DOMMatrix(times(times(times(this[S], [1, 0, 0, 1, +ox, +oy]), [+x, 0, 0, +y, 0, 0]), [1, 0, 0, 1, -ox, -oy])); }
    rotate(x = 0, y, z) { return new DOMMatrix(times(this[S], turn(z ?? (y === undefined ? x : 0)))); }
    rotateFromVector(x = 0, y = 0) { return this.rotate(Math.atan2(y, x) * 180 / Math.PI); }
    skewX(a = 0) { return new DOMMatrix(times(this[S], [1, 0, Math.tan(a * Math.PI / 180), 1, 0, 0])); } skewY(a = 0) { return new DOMMatrix(times(this[S], [1, Math.tan(a * Math.PI / 180), 0, 1, 0, 0])); }
    flipX() { return this.scale(-1, 1); } flipY() { return this.scale(1, -1); }
    inverse() { const [a, b, c, d, e, f] = this[S], k = a * d - b * c; return new DOMMatrix(k ? [d / k, -b / k, -c / k, a / k, (c * f - d * e) / k, (b * e - a * f) / k] : [NaN, NaN, NaN, NaN, NaN, NaN]); }
    transformPoint(p = {}) { const m = this[S], x = p.x ?? 0, y = p.y ?? 0; return new DOMPoint(m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5], p.z ?? 0, p.w ?? 1); }
    toFloat32Array() { return new Float32Array(this.toFloat64Array()); } toFloat64Array() { const m = this[S]; return new Float64Array([m[0], m[1], 0, 0, m[2], m[3], 0, 0, 0, 0, 1, 0, m[4], m[5], 0, 1]); }
    toString() { return `matrix(${this[S].join(", ")})`; } toJSON() { const o = { is2D: true, isIdentity: this.isIdentity }; for (const k of "abcdef") o[k] = this[k]; return o; }
  }
  class DOMMatrix extends DOMMatrixReadOnly {
    #set(m) { this[S] = m[S]; return this; }
    multiplySelf(m) { return this.#set(this.multiply(m)); } preMultiplySelf(m) { this[S] = times(matrix6(m), this[S]); return this; } translateSelf(...a) { return this.#set(this.translate(...a)); } scaleSelf(...a) { return this.#set(this.scale(...a)); }
    rotateSelf(...a) { return this.#set(this.rotate(...a)); } rotateFromVectorSelf(...a) { return this.#set(this.rotateFromVector(...a)); } skewXSelf(a) { return this.#set(this.skewX(a)); } skewYSelf(a) { return this.#set(this.skewY(a)); }
    invertSelf() { return this.#set(this.inverse()); } setMatrixValue(s) { return this.#set(new DOMMatrix(s)); }
  }
  "abcdef".split("").forEach((k, i) => {
    for (const n of [k, ["m11", "m12", "m21", "m22", "m41", "m42"][i]]) {
      const get = { get() { return this[S][i]; }, configurable: true, enumerable: true };
      defineProperty(DOMMatrixReadOnly.prototype, n, get);
      defineProperty(DOMMatrix.prototype, n, { ...get, set(v) { this[S][i] = +v; } });
    }
  });

  class ImageData {
    constructor(a, b, c, d) {
      let data, w, h, opt;
      if (typeof a === "object") {
        [data, w, h, opt] = [a, b >>> 0, c, d];
        if (!w || data.length % (4 * w)) throw fault(w ? "InvalidStateError" : "IndexSizeError", "The input data length is not a multiple of (4 * width).");
        h ??= data.length / 4 / w;
        if (data.length !== w * h * 4) throw fault("IndexSizeError", "The input data length is not equal to (4 * width * height).");
      } else {
        [w, h, opt] = [a >>> 0, b >>> 0, c];
        if (!w || !h) throw fault("IndexSizeError", "The source width or height is zero.");
        data = new Uint8ClampedArray(w * h * 4);
      }
      for (const [k, v] of Object.entries({ data, width: w, height: h, colorSpace: opt?.colorSpace ?? "srgb" })) defineProperty(this, k, { value: v, enumerable: true, configurable: true });
    }
  }

  const fine = (...v) => { for (const x of v) if (!Number.isFinite(+x)) return false; return true; };
  const badRadius = (r) => { if (r < 0) throw fault("IndexSizeError", `The radius provided (${r}) is negative.`); };
  const radii = (r) => {
    const one = (v) => typeof v === "object" && v ? [+(v.x ?? 0), +(v.y ?? 0)] : [+v, +v];
    const l = (r === undefined ? [0] : typeof r === "object" && r?.[Symbol.iterator] ? [...r] : [r]).map(one);
    if (!l.length || l.length > 4) throw new RangeError(`${l.length} radii provided. Between one and four radii are necessary.`);
    if (l.some((p) => p[0] < 0 || p[1] < 0)) throw new RangeError("Radius value is negative.");
    const [a, b = a, c = a, d = b] = l;
    return [...a, ...b, ...c, ...d];
  };
  // Yol komutları `put(işlem, …sayılar)` üzerinden: bağlamda hemen, Path2D'de kayda
  const PathOps = (Base) => class extends Base {
    moveTo(x, y) { if (fine(x, y)) this[PUT](10, x, y); } lineTo(x, y) { if (fine(x, y)) this[PUT](11, x, y); }
    quadraticCurveTo(a, b, x, y) { if (fine(a, b, x, y)) this[PUT](12, a, b, x, y); }
    bezierCurveTo(a, b, c, d, x, y) { if (fine(a, b, c, d, x, y)) this[PUT](13, a, b, c, d, x, y); }
    rect(x, y, w, h) { if (fine(x, y, w, h)) this[PUT](14, x, y, w, h); }
    roundRect(x, y, w, h, r) { r = radii(r); if (fine(x, y, w, h, ...r)) this[PUT](19, x, y, w, h, ...r); }
    arc(x, y, r, a, b, back) { if (fine(x, y, r, a, b)) { badRadius(r); this[PUT](15, x, y, r, r, 0, a, b, back ? 1 : 0); } }
    ellipse(x, y, rx, ry, t, a, b, back) { if (fine(x, y, rx, ry, t, a, b)) { badRadius(rx); badRadius(ry); this[PUT](15, x, y, rx, ry, t, a, b, back ? 1 : 0); } }
    arcTo(a, b, c, d, r) { if (fine(a, b, c, d, r)) { badRadius(r); this[PUT](16, a, b, c, d, r); } }
    closePath() { this[PUT](17); }
  };
  const PUT = Symbol("put");
  class Path2D extends PathOps(Object) {
    constructor(p) { super(); hide(this, S, p instanceof Path2D ? [...p[S]] : p === undefined ? [] : [[0, str(p)]]); }
    [PUT](...a) { this[S].push(a); }
    addPath(p, m) { this[S].push([1, matrix6(m), [...p[S]]]); }
  }
  class CanvasGradient {
    constructor(k, v) { if (k === undefined) illegal(); hide(this, S, { k, v, stops: [] }); }
    addColorStop(t, c) {
      if (!(t >= 0 && t <= 1)) throw fault("IndexSizeError", `The provided value (${t}) is outside the range (0.0, 1.0).`);
      const v = N.color(str(c));
      if (!v) throw fault("SyntaxError", `The value provided ('${c}') could not be parsed as a color.`);
      this[S].stops.push(+t, v[0]);
    }
  }
  class CanvasPattern {
    constructor(v) { if (v === undefined) illegal(); hide(this, S, v); }
    setTransform(m) { this[S].m = matrix6(m); }
  }
  class TextMetrics { constructor(v) { if (v === undefined) illegal(); const k = ["width", "actualBoundingBoxLeft", "actualBoundingBoxRight", "actualBoundingBoxAscent", "actualBoundingBoxDescent", "fontBoundingBoxAscent", "fontBoundingBoxDescent"]; k.forEach((n, i) => this[n] = v[i]); assign(this, { emHeightAscent: v[5], emHeightDescent: v[6], alphabeticBaseline: 0, hangingBaseline: v[5] * 0.8, ideographicBaseline: -v[6] }); } }
  // Çizilebilen kaynak: öğenin kendisi ya da resim adresi
  const pictureOf = (v) => {
    if (v instanceof OffscreenCanvas || v instanceof ImageBitmap) return v[S];
    if (v?.[S] === undefined && !(v instanceof Node)) throw new TypeError("The provided value is not of type '(CSSImageValue or HTMLCanvasElement or HTMLImageElement or HTMLVideoElement or ImageBitmap or OffscreenCanvas or SVGImageElement or VideoFrame)'.");
    if (v instanceof classes.HTMLCanvasElement) return v;
    if (v instanceof classes.HTMLImageElement) return v.currentSrc;
    return null;
  };
  const sizeOf = (v, what) => {
    const p = pictureOf(v);
    if (p !== null && typeof p !== "string" && !(p.width && p.height)) throw fault("InvalidStateError", "The image argument is a canvas element with a width or height of 0.");
    if (typeof p === "string" && p && N.picture(p) === null) throw fault("InvalidStateError", `Failed to execute '${what}': The HTMLImageElement provided is in the 'broken' state.`);
    return [p, p ? N.cvSize(p) : null];
  };

  const START = { fillStyle: "#000000", strokeStyle: "#000000", globalAlpha: 1, globalCompositeOperation: "source-over", lineWidth: 1, lineCap: "butt", lineJoin: "miter", miterLimit: 10, lineDashOffset: 0, shadowColor: "rgba(0, 0, 0, 0)", shadowBlur: 0, shadowOffsetX: 0, shadowOffsetY: 0, imageSmoothingEnabled: true, imageSmoothingQuality: "low", font: "10px sans-serif", textAlign: "start", textBaseline: "alphabetic", direction: "ltr", filter: "none", letterSpacing: "0px", wordSpacing: "0px", fontKerning: "auto", fontStretch: "normal", fontVariantCaps: "normal", textRendering: "auto" };
  class CanvasRenderingContext2D extends PathOps(Object) {
    #c; #now = { ...START }; #dash = []; #stack = []; #opt;
    constructor(c, opt) { super(); if (new.target === CanvasRenderingContext2D) illegal(); this.#c = c; this.#opt = opt; }
    get canvas() { return this.#c[S]?.offscreen ?? this.#c; }
    getContextAttributes() { return { alpha: true, colorSpace: "srgb", desynchronized: false, willReadFrequently: !!this.#opt?.willReadFrequently }; }
    [PUT](op, ...a) { N.cv(this.#c, op, 0, ...a); }
    [RESET]() { N.cv(this.#c, 0); this.#now = { ...START }; this.#dash = []; this.#stack = []; }
    reset() { this[RESET](); } isContextLost() { return false; }
    save() { N.cv(this.#c, 1); this.#stack.push([{ ...this.#now }, this.#dash]); }
    restore() { if (this.#stack.length) { N.cv(this.#c, 2); [this.#now, this.#dash] = this.#stack.pop(); } }

    // Dönüşüm
    #turn(...m) { if (fine(...m)) N.cv(this.#c, 41, ...m); }
    transform(a, b, c, d, e, f) { this.#turn(a, b, c, d, e, f); } translate(x, y) { this.#turn(1, 0, 0, 1, x, y); } scale(x, y) { this.#turn(x, 0, 0, y, 0, 0); }
    rotate(r) { const c = Math.cos(r), s = Math.sin(r); this.#turn(c, s, -s, c, 0, 0); }
    setTransform(...a) { const m = a.length > 1 ? a.slice(0, 6) : matrix6(a[0]); if (fine(...m)) N.cv(this.#c, 40, ...m); }
    resetTransform() { N.cv(this.#c, 40, 1, 0, 0, 1, 0, 0); } getTransform() { return new DOMMatrix(N.cvMatrix(this.#c)); }

    // Renkler; geçiş ve desenler sonradan değişebildiği için çizerken aktarılır
    #style(k, i, v) {
      if (v instanceof CanvasGradient || v instanceof CanvasPattern) { this.#now[k] = v; return; }
      if (v === this.#now[k]) return;
      const c = N.color(str(v));
      if (c) { this.#now[k] = c[1]; N.cvInk(this.#c, i, c[0]); }
    }
    #ink(k, i) {
      const v = this.#now[k];
      if (typeof v === "string") return;
      const s = v[S];
      if (v instanceof CanvasGradient) N.cvBlend(this.#c, i, s.k, s.v, s.stops);
      else N.cvTile(this.#c, i, s.id, s.x, s.y, ...s.m);
    }
    get fillStyle() { return this.#now.fillStyle; } set fillStyle(v) { this.#style("fillStyle", 0, v); }
    get strokeStyle() { return this.#now.strokeStyle; } set strokeStyle(v) { this.#style("strokeStyle", 1, v); }
    get shadowColor() { return this.#now.shadowColor; } set shadowColor(v) { const c = N.color(str(v)); if (c) { this.#now.shadowColor = c[1]; N.cvInk(this.#c, 2, c[0]); } }
    createLinearGradient(...a) { return this.#grade(0, a, 4); }
    createRadialGradient(...a) { if (a[2] < 0 || a[5] < 0) throw fault("IndexSizeError", "The radius provided is less than 0."); return this.#grade(1, a, 6); }
    createConicGradient(...a) { return this.#grade(2, a, 3); }
    #grade(k, a, n) { a = a.slice(0, n).map(Number); if (a.length < n || !fine(...a)) throw new TypeError("The provided double value is non-finite."); return new CanvasGradient(k, a); }
    createPattern(v, how) {
      how = how === null || how === "" ? "repeat" : str(how);
      if (!["repeat", "repeat-x", "repeat-y", "no-repeat"].includes(how)) throw fault("SyntaxError", `The provided type ('${how}') is not one of 'repeat', 'no-repeat', 'repeat-x', or 'repeat-y'.`);
      const [p, size] = sizeOf(v, "createPattern"), id = size ? N.cvPattern(p) : null;
      return id === null ? null : new CanvasPattern({ id, x: how === "repeat" || how === "repeat-x" ? 1 : 0, y: how === "repeat" || how === "repeat-y" ? 1 : 0, m: [1, 0, 0, 1, 0, 0] });
    }

    // Yollar
    beginPath() { this[PUT](18); }
    /** Path2D geçici yola yeniden oynatılır; sonuç: yol numarası */
    #path(p) {
      if (!(p instanceof Path2D)) return 0;
      const c = this.#c, play = (l) => {
        for (const o of l) {
          if (o[0] === 0) N.cvData(c, o[1]);
          else if (o[0] === 1) { const old = N.cvMatrix(c); N.cv(c, 41, ...o[1]); play(o[2]); N.cv(c, 40, ...old); }
          else N.cv(c, o[0], 1, ...o.slice(1));
        }
      };
      N.cv(c, 18, 1);
      play(p[S]);
      return 1;
    }
    #paint(op, a) { const i = this.#path(a[0]); this.#ink("fillStyle", 0); N.cv(this.#c, op, i, a[i] === "evenodd" ? 1 : 0); }
    fill(...a) { this.#paint(20, a); }
    clip(...a) { const i = this.#path(a[0]); N.cv(this.#c, 22, i, a[i] === "evenodd" ? 1 : 0); }
    stroke(p) { const i = this.#path(p); this.#ink("strokeStyle", 1); N.cv(this.#c, 21, i); }
    isPointInPath(...a) { const i = this.#path(a[0]), [x, y, r] = a.slice(i); return fine(x, y) && !!N.cv(this.#c, 23, i, x, y, r === "evenodd" ? 1 : 0, 0); }
    isPointInStroke(...a) { const i = this.#path(a[0]), [x, y] = a.slice(i); return fine(x, y) && !!N.cv(this.#c, 23, i, x, y, 0, 1); }
    drawFocusIfNeeded() { }
    fillRect(x, y, w, h) { if (fine(x, y, w, h)) { this.#ink("fillStyle", 0); N.cv(this.#c, 30, x, y, w, h); } }
    strokeRect(x, y, w, h) { if (fine(x, y, w, h)) { this.#ink("strokeStyle", 1); N.cv(this.#c, 31, x, y, w, h); } }
    clearRect(x, y, w, h) { if (fine(x, y, w, h)) N.cv(this.#c, 32, x, y, w, h); }
    setLineDash(v) { v = [...v].map(Number); if (v.some((x) => !(x >= 0 && x < Infinity))) return; this.#dash = v.length % 2 ? [...v, ...v] : v; N.cvDash(this.#c, this.#dash); }
    getLineDash() { return [...this.#dash]; }

    // Sayısal ve sözcük değerli özellikler
    #number(k, op, v, ok) { v = +v; if (Number.isFinite(v) && ok(v)) { this.#now[k] = v; N.cv(this.#c, op, v); } }
    #word(k, op, v, list) { const i = list.indexOf(str(v)); if (i >= 0) { this.#now[k] = list[i]; if (op) N.cv(this.#c, op, i); } }
    get globalAlpha() { return this.#now.globalAlpha; } set globalAlpha(v) { this.#number("globalAlpha", 50, v, (v) => v >= 0 && v <= 1); }
    get lineWidth() { return this.#now.lineWidth; } set lineWidth(v) { this.#number("lineWidth", 51, v, (v) => v > 0); }
    get miterLimit() { return this.#now.miterLimit; } set miterLimit(v) { this.#number("miterLimit", 54, v, (v) => v > 0); }
    get lineDashOffset() { return this.#now.lineDashOffset; } set lineDashOffset(v) { this.#number("lineDashOffset", 55, v, () => true); }
    get shadowBlur() { return this.#now.shadowBlur; } set shadowBlur(v) { this.#number("shadowBlur", 56, v, (v) => v >= 0); }
    #offset(k, v) { v = +v; if (Number.isFinite(v)) { this.#now[k] = v; N.cv(this.#c, 57, this.#now.shadowOffsetX, this.#now.shadowOffsetY); } }
    get shadowOffsetX() { return this.#now.shadowOffsetX; } set shadowOffsetX(v) { this.#offset("shadowOffsetX", v); }
    get shadowOffsetY() { return this.#now.shadowOffsetY; } set shadowOffsetY(v) { this.#offset("shadowOffsetY", v); }
    get lineCap() { return this.#now.lineCap; } set lineCap(v) { this.#word("lineCap", 52, v, ["butt", "round", "square"]); }
    get lineJoin() { return this.#now.lineJoin; } set lineJoin(v) { this.#word("lineJoin", 53, v, ["miter", "round", "bevel"]); }
    get imageSmoothingEnabled() { return this.#now.imageSmoothingEnabled; } set imageSmoothingEnabled(v) { this.#now.imageSmoothingEnabled = !!v; N.cv(this.#c, 58, v ? 1 : 0); }
    get imageSmoothingQuality() { return this.#now.imageSmoothingQuality; } set imageSmoothingQuality(v) { this.#word("imageSmoothingQuality", 0, v, ["low", "medium", "high"]); }
    get globalCompositeOperation() { return this.#now.globalCompositeOperation; } set globalCompositeOperation(v) { if (N.cvMode(this.#c, str(v))) this.#now.globalCompositeOperation = str(v); }

    // Yazı
    get font() { return this.#now.font; } set font(v) { const f = N.cvFont(this.#c, str(v)); if (f) this.#now.font = f.replace(/[\w-]+$/, () => /^.*?(?:px|pt|em|rem|%|vw|vh|cm|mm|in|pc|ex|ch|small|medium|large|larger|smaller)(?:\s*\/\s*\S+)?\s+(.+)$/i.exec(str(v).trim())?.[1] ?? "sans-serif"); }
    get textAlign() { return this.#now.textAlign; }
    set textAlign(v) { v = str(v); const i = { start: 0, left: 0, center: 1, end: 2, right: 2 }[v]; if (i !== undefined) { this.#now.textAlign = v; N.cv(this.#c, 59, i); } }
    get textBaseline() { return this.#now.textBaseline; }
    set textBaseline(v) { v = str(v); const i = { alphabetic: 0, top: 1, hanging: 2, middle: 3, bottom: 4, ideographic: 4 }[v]; if (i !== undefined) { this.#now.textBaseline = v; N.cv(this.#c, 60, i); } }
    fillText(t, x, y, m) { if (fine(x, y) && !(m <= 0)) { this.#ink("fillStyle", 0); N.cvText(this.#c, str(t), x, y, 0, m); } }
    strokeText(t, x, y, m) { if (fine(x, y) && !(m <= 0)) { this.#ink("strokeStyle", 1); N.cvText(this.#c, str(t), x, y, 1, m); } }
    measureText(t) { return new TextMetrics(N.cvMeasure(this.#c, str(t))); }

    // Resimler
    drawImage(v, ...a) {
      if (![2, 4, 8].includes(a.length)) throw new TypeError(`Failed to execute 'drawImage' on 'CanvasRenderingContext2D': Valid arities are: [3, 5, 9], but ${a.length + 1} arguments provided.`);
      const [p, size] = sizeOf(v, "drawImage");
      if (!size || !fine(...a)) return;
      if (a.length === 2) a.push(...size);
      if (a.length === 4) a.unshift(0, 0, ...size);
      N.cvDraw(this.#c, p, ...a);
    }
    createImageData(w, h) { return w instanceof ImageData ? new ImageData(w.width, w.height) : new ImageData(Math.abs(w | 0), Math.abs(h | 0)); }
    getImageData(x, y, w, h) {
      [x, y, w, h] = [x, y, w, h].map((v) => v | 0);
      if (!w || !h) throw fault("IndexSizeError", `The source ${w ? "height" : "width"} is 0.`);
      if (w < 0) [x, w] = [x + w, -w];
      if (h < 0) [y, h] = [y + h, -h];
      const b = N.cvGet(this.#c, x, y, w, h);
      if (b === null) throw fault("SecurityError", "The canvas has been tainted by cross-origin data.");
      return new ImageData(new Uint8ClampedArray(b), w, h);
    }
    putImageData(d, x, y, sx = 0, sy = 0, sw = d.width, sh = d.height) {
      [x, y, sx, sy, sw, sh] = [x, y, sx, sy, sw, sh].map((v) => v | 0);
      if (sw < 0) [sx, sw] = [sx + sw, -sw];
      if (sh < 0) [sy, sh] = [sy + sh, -sh];
      N.cvPut(this.#c, d.data, d.width, d.height, x, y, sx, sy, sw, sh);
    }
  }
  for (const k of ["direction", "filter", "letterSpacing", "wordSpacing", "fontKerning", "fontStretch", "fontVariantCaps", "textRendering"]) CanvasRenderingContext2D.prototype[k] = START[k];
  const Drawing = class extends CanvasRenderingContext2D { };
  defineProperty(Drawing.prototype, "constructor", { value: CanvasRenderingContext2D });

  // Belge dışı tuvaller gizli bir öğeye çizer
  class OffscreenCanvas extends EventTarget {
    constructor(w, h) { super(); const c = N.create(0, "canvas"); hide(c, S, { offscreen: this }); hide(this, S, c); c.width = w; c.height = h; }
    get width() { return this[S].width; } set width(v) { this[S].width = v; } get height() { return this[S].height; } set height(v) { this[S].height = v; }
    getContext(k, o) { return this[S].getContext(k, o); }
    convertToBlob() { return new Promise((ok) => this[S].toBlob(ok)); }
    transferToImageBitmap() { const b = copyOf(this, 0, 0, this.width, this.height); this[S][CX]?.clearRect(0, 0, this.width, this.height); return b; }
  }
  class ImageBitmap {
    constructor(c) { if (!c) illegal(); hide(this, S, c); }
    get width() { return this[S].width; } get height() { return this[S].height; } close() { this[S].width = 0; }
  }
  const copyOf = (v, x, y, w, h, tw = w, th = h) => {
    const c = N.create(0, "canvas");
    c.width = tw; c.height = th;
    if (v instanceof ImageData) { const d = new OffscreenCanvas(v.width, v.height); d.getContext("2d").putImageData(v, 0, 0); v = d; }
    c.getContext("2d").drawImage(v, x, y, w, h, 0, 0, tw, th);
    return new ImageBitmap(c);
  };
  const createImageBitmap = async (v, ...a) => {
    if (v instanceof Blob) {
      const i = N.create(0, "img");
      i.src = `data:${v.type || "image/png"};base64,${base64(await v.arrayBuffer())}`;
      try { await i.decode(); } catch { throw fault("InvalidStateError", "The source image could not be decoded."); }
      v = i;
    }
    const opt = typeof a.at(-1) === "object" ? a.pop() : {}, size = v instanceof ImageData ? [v.width, v.height] : sizeOf(v, "createImageBitmap")[1];
    if (!size) throw fault("InvalidStateError", "The provided image is not available.");
    const [x = 0, y = 0, w = size[0], h = size[1]] = a;
    return copyOf(v, x, y, w, h, opt?.resizeWidth, opt?.resizeHeight);
  };

  // Sayfada da Worker'da da Rust'ın çağırdıkları
  const shared = {
    wire(id, ...rest) { wires.get(id)?.(...rest); },
    worker(id, type, a, file, line) {
      const w = workers.get(id);
      if (!w) return;
      if (type === "message") hand(w, a, w[S].link);
      else if (type === "error") { if (fire(w, "error", { cancelable: true, message: a, filename: file, lineno: line }, ErrorEvent)) N.log("!", `Worker: ${a}`); }
      else workers.delete(id);
    },
    broadcast(name, bytes) { heardOn(name, bytes); },
    fetched(id, ...rest) { const f = requests.get(id); requests.delete(id); f?.(...rest); },
    failed: report,
    rejected(reason, promise) { if (fire(G, "unhandledrejection", { cancelable: true, reason, promise }, PromiseRejectionEvent)) N.log("!", `Uncaught (in promise) ${reason instanceof Error ? N.describe(reason) : show(reason)}`); },
    show: (v) => show(v, 1),
  };
  const timer = (id) => { const t = timers.get(id); if (!t) return; if (!t.again) timers.delete(id); run(t.f, t.args); };

  // ───────────────────────────── Worker'ın içi ─────────────────────────────

  if (N.info("worker")) {
    class WorkerGlobalScope extends EventTarget { constructor() { illegal(); } }
    class DedicatedWorkerGlobalScope extends WorkerGlobalScope { }
    class WorkerLocation { constructor() { illegal(); } }
    class WorkerNavigator { constructor() { illegal(); } }
    const place = create(WorkerLocation.prototype), nav = create(WorkerNavigator.prototype), d = getOwnPropertyDescriptors(Navigator.prototype);
    PARTS.forEach((k, i) => defineProperty(place, k, { enumerable: true, get: () => parts()[i] }));
    defineProperties(place, { origin: { enumerable: true, get: () => N.info("origin") }, toString: { value() { return this.href; } } });
    for (const k of ["userAgent", "appVersion", "appName", "appCodeName", "product", "platform", "language", "languages", "onLine", "hardwareConcurrency", "deviceMemory", "storage"]) defineProperty(nav, k, d[k]);
    setPrototypeOf(G, DedicatedWorkerGlobalScope.prototype);
    const home = { send: (b) => N.reply(b) };
    const list = {
      addEventListener: EventTarget.prototype.addEventListener, removeEventListener: EventTarget.prototype.removeEventListener, dispatchEvent: EventTarget.prototype.dispatchEvent,
      WorkerGlobalScope, DedicatedWorkerGlobalScope, WorkerLocation, WorkerNavigator,
      DOMException, Event, CustomEvent, MessageEvent, ProgressEvent, ErrorEvent, PromiseRejectionEvent, CloseEvent, EventTarget, URL, URLSearchParams, Blob, File, FileReader, ImageData, DOMMatrix, DOMMatrixReadOnly, DOMPoint, DOMPointReadOnly, DOMRect, DOMRectReadOnly, TextEncoder, TextDecoder, ReadableStream, WritableStream, TransformStream, TextDecoderStream, AbortSignal, AbortController, Headers, FormData, Request, Response, XMLHttpRequest, XMLHttpRequestEventTarget, XMLHttpRequestUpload, MessagePort, MessageChannel, BroadcastChannel, WebSocket, EventSource, Worker, Performance,
      fetch, structuredClone, btoa, atob, console, crypto, performance: new Performance(), navigator: nav, location: place, self: G, name: N.info("name"), isSecureContext: true, crossOriginIsolated: false,
      setTimeout: setTimer(false), setInterval: setTimer(true), clearTimeout: clearTimer, clearInterval: clearTimer, reportError: report,
      postMessage(m, opt) { const t = transfers(opt); home.send(pack([m, portsIn(t)], t, home)); },
      close() { N.quit(); },
      importScripts(...list) { for (const u of list) { const e = N.importScript(new URL(u, N.info("base")).href); if (e) throw fault("NetworkError", `Failed to execute 'importScripts': ${e}`); } },
    };
    for (const k of keys(list)) hide(G, k, list[k]);
    defineProperty(G, "origin", { configurable: true, get: () => N.info("origin") });
    handlers(G, "message messageerror error rejectionhandled unhandledrejection languagechange offline online");
    return {
      ...shared, timer, read() { }, ready() { }, loaded() { }, mail(bytes) { hand(G, bytes, home); },
    };
  }

  // Örneği olmayan ama `instanceof` ile sorulan sınıflar
  for (const [n, C] of Object.entries({ ShadowRoot: DocumentFragment, XMLDocument: Document, DocumentType: Node, ProcessingInstruction: CharacterData, CDATASection: Text, SVGGraphicsElement: SVGElement, SVGGeometryElement: SVGElement, SVGPathElement: SVGElement, SVGTextElement: SVGElement, SVGUseElement: SVGElement, SVGImageElement: SVGElement, SVGAnimatedString: Object, HTMLFrameSetElement: HTMLElement, HTMLFrameElement: HTMLElement, HTMLFormControlsCollection: HTMLCollection, HTMLOptionsCollection: HTMLCollection, RadioNodeList: NodeList, FileList: Object, DataTransfer: Object, DataTransferItemList: Object, StaticRange: Object, CSSFontFaceRule: CSSRule, CSSKeyframesRule: CSSRule, CSSImportRule: CSSRule, CSSSupportsRule: CSSRule, StyleSheetList: Object, DOMStringMap: Object, Screen: EventTarget, VisualViewport: EventTarget, ElementInternals: Object, Clipboard: EventTarget, XPathResult: Object, Animation: EventTarget }))
    hide(G, n, { [n]: class extends C { constructor() { super(); illegal(); } } }[n]);

  class Window extends EventTarget { constructor() { illegal(); } }
  // `window.kimlik`: kimliği olan öğeler genel ad gibi okunur
  const named = N.named();
  setPrototypeOf(named, EventTarget.prototype);
  setPrototypeOf(Window.prototype, named);
  setPrototypeOf(G, Window.prototype);
  const expose = (o) => { for (const k of Reflect.ownKeys(o)) hide(G, k, o[k]); };
  // Yöntemler genel nesnede `this` olmadan da çağrılır
  for (const k of ["addEventListener", "removeEventListener", "dispatchEvent"]) hide(G, k, EventTarget.prototype[k]);
  expose({
    Animation, KeyframeEffect, AnimationEffect: KeyframeEffect, AnimationPlaybackEvent,
    DOMException, Event, CustomEvent, UIEvent, MouseEvent, PointerEvent, DragEvent, WheelEvent, KeyboardEvent, FocusEvent, InputEvent, CompositionEvent, TouchEvent, SubmitEvent, MessageEvent, ProgressEvent, PopStateEvent, HashChangeEvent, ErrorEvent, PromiseRejectionEvent, StorageEvent, PageTransitionEvent, TransitionEvent, AnimationEvent, ClipboardEvent, ToggleEvent, MediaQueryListEvent, FormDataEvent, CloseEvent,
    FontFace, FontFaceSet, EventTarget, Node, CharacterData, Text, Comment, Element, HTMLElement, SVGElement, SVGSVGElement, Document, HTMLDocument, DocumentFragment, Attr, NamedNodeMap, NodeList, HTMLCollection, DOMTokenList, MutationObserver, MutationRecord, CustomElementRegistry, CSSStyleDeclaration, StyleSheet, CSSStyleSheet, CSSRule, CSSStyleRule, CSSMediaRule, ValidityState, ...classes,
    DOMParser, XMLSerializer, NodeFilter, TreeWalker, NodeIterator, Range, Selection, DOMRect, DOMRectReadOnly, Location, History, Storage, URL, URLSearchParams, Blob, File, FileReader, CanvasRenderingContext2D, OffscreenCanvas, OffscreenCanvasRenderingContext2D: CanvasRenderingContext2D, CanvasGradient, CanvasPattern, TextMetrics, Path2D, ImageData, ImageBitmap, createImageBitmap, DOMMatrix, DOMMatrixReadOnly, WebKitCSSMatrix: DOMMatrix, DOMPoint, DOMPointReadOnly, TextEncoder, TextDecoder, ReadableStream, WritableStream, TransformStream, TextDecoderStream, AbortSignal, AbortController, Headers, FormData, Request, Response, XMLHttpRequest, XMLHttpRequestEventTarget, XMLHttpRequestUpload, MessagePort, MessageChannel, BroadcastChannel, WebSocket, EventSource, Worker, ResizeObserver, IntersectionObserver, MediaQueryList, Navigator, Performance, PerformanceObserver, Window, Image, Option, Audio,
    webkitURL: URL, WebKitMutationObserver: MutationObserver,
    fetch, structuredClone, btoa, atob, matchMedia, getComputedStyle, console, crypto, customElements: new CustomElementRegistry(), performance: new Performance(), navigator: create(Navigator.prototype), clientInformation: null, history: create(History.prototype), localStorage: storage(true), sessionStorage: storage(false),
    setTimeout: setTimer(false), setInterval: setTimer(true), clearTimeout: clearTimer, clearInterval: clearTimer, setImmediate: undefined,
    requestAnimationFrame(f) { frames.set(++frameId, f); N.wantFrame(); return frameId; }, cancelAnimationFrame(id) { frames.delete(id); }, requestIdleCallback(f) { return setTimer(false)(() => f(idle), 1); }, cancelIdleCallback: clearTimer,
    alert(t = "") { N.dialog(0, str(t), ""); }, confirm(t = "") { return N.dialog(1, str(t), "") !== null; }, prompt(t = "", d = "") { return N.dialog(2, str(t), str(d)); }, print() { },
    getSelection() { return selection; }, open(u = "") { if (u && N.gesture()) N.ask("open", str(u)); return null; }, close() { }, stop() { }, focus() { }, blur() { }, moveTo() { }, moveBy() { }, resizeTo() { }, resizeBy() { }, find: () => false, reportError: report,
    postMessage(m, o, t) {
      const opt = typeof o === "object" && o ? o : { targetOrigin: o, transfer: t }, to = targetOrigin(str(opt.targetOrigin ?? "/")), origin = N.info("origin");
      const [data, ports] = copy(m, transfers(opt));
      if (to === "*" || to === "/" || to === origin) later(() => fire(G, "message", { data, ports, origin, source: G }, MessageEvent));
    },
    scrollTo(x, y) { if (typeof x === "object" && x) { y = x.top ?? G.scrollY; x = x.left ?? G.scrollX; } N.scrollPage(+x || 0, +y || 0); }, scroll(x, y) { G.scrollTo(x, y); }, scrollBy(x, y) { if (typeof x === "object" && x) { y = x.top ?? 0; x = x.left ?? 0; } G.scrollTo(G.scrollX + x, G.scrollY + y); },
    CSS: { supports: (a, b) => N.supports(str(a), b === undefined ? undefined : str(b)), escape: (s) => str(s).replace(/[\0-\x1f\x7f]|^-?\d|^-$|[^\x80-\uffff\w-]/g, (c, i) => c === "\0" ? "\ufffd" : /[\x01-\x1f\x7f]/.test(c) || /\d$/.test(c) ? `${c.length > 1 ? "-" : ""}\\${c.charCodeAt(c.length - 1).toString(16)} ` : `\\${c}`) },
    closed: false, name: N.info("name"), status: "", opener: null, frameElement: null, isSecureContext: true, crossOriginIsolated: false, event: undefined, external: {}, chrome: undefined, trustedTypes: undefined,
  });
  delete G.chrome;
  delete G.setImmediate;
  delete G.trustedTypes;
  G.clientInformation = G.navigator;
  const live = (o) => { for (const k of keys(o)) defineProperty(G, k, { configurable: true, enumerable: true, ...getOwnPropertyDescriptors(o)[k] }); };
  live({
    get innerWidth() { return Math.round(N.view()[0]); }, get innerHeight() { return Math.round(N.view()[1]); }, get outerWidth() { return this.innerWidth; }, get outerHeight() { return this.innerHeight + 80; }, get devicePixelRatio() { return N.view()[2]; },
    get scrollX() { return N.view()[3]; }, get scrollY() { return N.view()[4]; }, get pageXOffset() { return N.view()[3]; }, get pageYOffset() { return N.view()[4]; }, get screenX() { return 0; }, get screenY() { return 0; }, get screenLeft() { return 0; }, get screenTop() { return 0; },
    get visualViewport() { return viewport; }, get screen() { return screen; }, get origin() { return N.info("origin"); },
  });
  // Atanınca düz değişkene dönenler (sayfa `var screen` diyebilir)
  for (const k of ["innerWidth", "innerHeight", "outerWidth", "outerHeight", "devicePixelRatio", "scrollX", "scrollY", "screen", "origin", "screenX", "screenY"]) { const d = Object.getOwnPropertyDescriptor(G, k); defineProperty(G, k, { ...d, set(v) { defineProperty(G, k, { value: v, writable: true, enumerable: true, configurable: true }); } }); }
  const screen = { get width() { return G.outerWidth; }, get height() { return G.outerHeight; }, get availWidth() { return G.outerWidth; }, get availHeight() { return G.outerHeight; }, colorDepth: 24, pixelDepth: 24, availLeft: 0, availTop: 0, orientation: assign(new EventTarget(), { type: "landscape-primary", angle: 0 }) };
  const viewport = mix(new EventTarget(), { get width() { return N.view()[0]; }, get height() { return N.view()[1]; }, get scale() { return 1; }, get offsetLeft() { return 0; }, get offsetTop() { return 0; }, get pageLeft() { return G.scrollX; }, get pageTop() { return G.scrollY; } });
  for (const k of ["window", "document"]) defineProperty(G, k, { value: k === "window" ? G : document, enumerable: true });
  for (const k of ["self", "frames"]) defineProperty(G, k, { value: G, enumerable: true, writable: true, configurable: true });
  for (const k of ["top", "parent"]) defineProperty(G, k, { value: windowOf(N.above(ME, k === "top")) ?? G, enumerable: true, writable: k === "parent", configurable: k === "parent" });
  // Çerçeveler: window.length, window[0]…
  const inner = () => [...document.getElementsByTagName("iframe")];
  defineProperty(G, "length", { configurable: true, enumerable: true, get: () => inner().length, set(v) { defineProperty(G, "length", { value: v, writable: true }); } });
  for (let i = 0; i < 16; i++) defineProperty(Window.prototype, i, { configurable: true, get: () => inner()[i]?.contentWindow });
  defineProperty(G, "location", { enumerable: true, get: () => location, set(v) { location.href = v; } });
  handlers(G, GLOBAL_EVENTS + " " + WINDOW_EVENTS);
  for (const [C, name] of [[CanvasRenderingContext2D, "CanvasRenderingContext2D"], [OffscreenCanvas, "OffscreenCanvas"], [ImageData, "ImageData"], [ImageBitmap, "ImageBitmap"], [CanvasGradient, "CanvasGradient"], [CanvasPattern, "CanvasPattern"], [Path2D, "Path2D"], [TextMetrics, "TextMetrics"], [DOMMatrix, "DOMMatrix"], [DOMPoint, "DOMPoint"], [Window, "Window"], [HTMLDocument, "HTMLDocument"], [Navigator, "Navigator"], [Location, "Location"], [History, "History"], [Storage, "Storage"], [Text, "Text"], [Comment, "Comment"], [DocumentFragment, "DocumentFragment"], [HTMLElement, "HTMLElement"], [SVGElement, "SVGElement"], [Event, "Event"], [URL, "URL"], [URLSearchParams, "URLSearchParams"], [FormData, "FormData"], [Blob, "Blob"], [File, "File"], [Headers, "Headers"], [Request, "Request"], [Response, "Response"], [CSSStyleDeclaration, "CSSStyleDeclaration"], [ReadableStream, "ReadableStream"], [AbortSignal, "AbortSignal"], [XMLHttpRequest, "XMLHttpRequest"], ...Object.entries(classes).map(([k, c]) => [c, k])]) defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });

  // ───────────────────────────── Rust'tan çağrılanlar ─────────────────────────────

  const POINTER = { mousedown: "pointerdown", mouseup: "pointerup", mousemove: "pointermove", mouseover: "pointerover", mouseout: "pointerout", mouseenter: "pointerenter", mouseleave: "pointerleave" };
  const mouse = (type, x, y, button, buttons, m, detail, extra) => ({ bubbles: true, cancelable: true, composed: true, view: G, detail, screenX: x, screenY: y, clientX: x, clientY: y, button, buttons, which: button + 1, shiftKey: !!(m & 1), ctrlKey: !!(m & 2), altKey: !!(m & 4), metaKey: !!(m & 8), ...extra });
  const pointerInit = { pointerId: 1, pointerType: "mouse", isPrimary: true };
  let typing = null;
  return {
    ...shared, timer,
    event(type, target, x, y, button, buttons, m, detail, key, code, keyCode, repeat, dx, dy, data, inputType, related) {
      target ??= document.body;
      const mk = { shiftKey: !!(m & 1), ctrlKey: !!(m & 2), altKey: !!(m & 4), metaKey: !!(m & 8) };
      switch (type) {
        case "mousedown": case "mouseup": case "mousemove": {
          const init = mouse(type, x, y, button, buttons, m, detail);
          const a = fire(target, POINTER[type], { ...init, ...pointerInit, pressure: buttons ? 0.5 : 0 }, PointerEvent);
          return fire(target, type, init, MouseEvent) && a;
        }
        case "click": return clicked(target, trusted(new PointerEvent("click", { ...mouse(type, x, y, button, buttons, m, detail), ...pointerInit })), false);
        case "dblclick": case "contextmenu": case "auxclick": return fire(target, type, mouse(type, x, y, button, buttons, m, detail), type === "dblclick" ? MouseEvent : PointerEvent);
        case "wheel": return fire(target, type, mouse(type, x, y, 0, buttons, m, 0, { deltaX: dx, deltaY: dy }), WheelEvent);
        case "keydown": case "keyup": case "keypress": return fire(target, type, { bubbles: true, cancelable: true, composed: true, view: G, key, code, keyCode, which: keyCode, charCode: type === "keypress" ? keyCode : 0, repeat, ...mk }, KeyboardEvent);
        case "beforeinput": return fire(target, type, { bubbles: true, cancelable: true, composed: true, data, inputType }, InputEvent);
        case "input": typing = target; return fire(target, type, { bubbles: true, composed: true, data, inputType }, InputEvent);
        case "change": before = isText(target) ? target.value : null; return fire(target, type, { bubbles: true });
        case "enter": changedField(target); return true;
        case "submit": return sendForm(target, related, true);
        case "reset": target.reset(); return false;
        case "paste": case "copy": case "cut": return fire(target, type, { bubbles: true, cancelable: true, composed: true, clipboardData: { getData: () => data ?? "", types: ["text/plain"], items: [], files: [], setData(_, t) { N.ask("copy", str(t)); } } }, ClipboardEvent);
        default: return fire(target, type, { bubbles: true, cancelable: true });
      }
    },
    over(from, to, x, y, buttons, m) {
      const init = mouse("", x, y, 0, buttons, m, 0), chain = (n) => { const v = []; for (; n && n.nodeType === 1; n = n.parentNode) v.push(n); return v; };
      const both = (t, type, extra) => { fire(t, POINTER[type], { ...init, ...pointerInit, ...extra }, PointerEvent); fire(t, type, { ...init, ...extra }, MouseEvent); };
      const a = chain(from), b = chain(to);
      if (from?.isConnected) both(from, "mouseout", { relatedTarget: to });
      for (const n of a) if (!b.includes(n)) both(n, "mouseleave", { relatedTarget: to, bubbles: false, cancelable: false });
      if (to) both(to, "mouseover", { relatedTarget: from });
      for (const n of b.reverse()) if (!a.includes(n)) both(n, "mouseenter", { relatedTarget: from, bubbles: false, cancelable: false });
    },
    focused: focusEvents,
    frame() {
      const list = [...frames], now = nowMs();
      for (const [id, f] of list) if (frames.delete(id)) run(f, [now]);
      if (observers.size) observed();
      for (const q of queries) if (q[S] !== q.matches) { q[S] = q.matches; fire(q, "change", { media: q.media, matches: q.matches }, MediaQueryListEvent); }
    },
    observed() { if (observers.size) observed(); },
    moved(type, el, name, elapsedTime, pseudoElement, id) {
      if (id) { if (type === "animationend") moving.get(id)?.[SECRET](); return; }
      const init = { bubbles: true, cancelable: true, elapsedTime, pseudoElement };
      if (type.startsWith("t")) fire(el, type, { ...init, propertyName: name }, TransitionEvent); else fire(el, type, { ...init, animationName: name }, AnimationEvent);
    },
    scrolled(n) { if (n) fire(n, "scroll"); else { fire(document, "scroll", { bubbles: true }); } if (observers.size) observed(); },
    resized() { fire(G, "resize"); fire(viewport, "resize"); for (const q of queries) if (q[S] !== q.matches) { q[S] = q.matches; fire(q, "change", { media: q.media, matches: q.matches }, MediaQueryListEvent); } if (observers.size) observed(); },
    popped(old, hashOnly) { state = readState(); fire(G, "popstate", { state }, PopStateEvent); if (hashOnly) fire(G, "hashchange", { oldURL: old, newURL: location.href }, HashChangeEvent); },
    arrived(url, ok, sheet) {
      const list = new Set(N.usersOf(url, sheet));
      if (!sheet) { for (const i of awaited.get(url) ?? []) list.add(i); awaited.delete(url); }
      for (const n of list) fire(n, ok ? "load" : "error");
    },
    posted(from, origin, bytes) { hand(G, bytes, windowLink(from), { origin, source: windowOf(from) }); },
    tell(n, type) { fire(n, type); },
    read() { fire(document, "readystatechange"); },
    ready() { fire(document, "DOMContentLoaded", { bubbles: true }); },
    loaded() { fire(document, "readystatechange"); fire(G, "load"); fire(G, "pageshow", {}, PageTransitionEvent); },
    unload() { fire(document, "visibilitychange", { bubbles: true }); fire(G, "pagehide", {}, PageTransitionEvent); fire(G, "unload"); },
  };
})
