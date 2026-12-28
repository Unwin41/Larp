// `Intl` ve `toLocaleString` ailesi. İlk kullanımda derlenir (bkz. builtins/mod.rs).
// Sayı ve tarih biçimleri birkaç dil için; ay ve gün adları Türkçe ve İngilizce.
// `sys`: sistemin dili, `offset(utc)`: yerel saatin UTC'den farkı (dakika).
(function (sys, offset) {
  "use strict";
  const NBSP = "\u00a0", NNBSP = "\u202f";
  // [binlik, ondalık, yüzde önde mi, para önde mi]
  const NUM = {
    en: [",", ".", false, true], tr: [".", ",", true, true], de: [".", ",", false, false], fr: [NNBSP, ",", false, false],
    es: [".", ",", false, false], it: [".", ",", false, false], pt: [".", ",", false, true], nl: [".", ",", false, true],
    ru: [NBSP, ",", false, false], pl: [NBSP, ",", false, false], sv: [NBSP, ",", false, false], ja: [",", ".", false, true],
    zh: [",", ".", false, true], ko: [",", ".", false, true],
  };
  const NAMES = {
    en: {
      months: "January February March April May June July August September October November December".split(" "),
      short: "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split(" "),
      days: "Sunday Monday Tuesday Wednesday Thursday Friday Saturday".split(" "),
      sdays: "Sun Mon Tue Wed Thu Fri Sat".split(" "),
    },
    tr: {
      months: "Ocak Şubat Mart Nisan Mayıs Haziran Temmuz Ağustos Eylül Ekim Kasım Aralık".split(" "),
      short: "Oca Şub Mar Nis May Haz Tem Ağu Eyl Eki Kas Ara".split(" "),
      days: "Pazar Pazartesi Salı Çarşamba Perşembe Cuma Cumartesi".split(" "),
      sdays: "Paz Pzt Sal Çar Per Cum Cmt".split(" "),
    },
  };
  // Sayısal tarih sırası ve ayracı
  const ORDER = { en: ["mdy", "/"], tr: ["dmy", "."], de: ["dmy", "."], fr: ["dmy", "/"], es: ["dmy", "/"], it: ["dmy", "/"], pt: ["dmy", "/"], nl: ["dmy", "-"], ru: ["dmy", "."], pl: ["dmy", "."], sv: ["ymd", "-"], ja: ["ymd", "/"], zh: ["ymd", "/"], ko: ["ymd", ". "] };
  const CURRENCY = { USD: "$", EUR: "€", GBP: "£", TRY: "₺", JPY: "¥", CNY: "CN¥", INR: "₹", KRW: "₩", BRL: "R$", CAD: "CA$", AUD: "A$", RUB: "RUB", CHF: "CHF" };
  const UNITS = { kilometer: "km", meter: "m", centimeter: "cm", kilogram: "kg", gram: "g", liter: "L", celsius: "°C", percent: "%", second: "sec", minute: "min", hour: "hr", day: "days", byte: "byte", kilobyte: "kB", megabyte: "MB", gigabyte: "GB", "kilometer-per-hour": "km/h", mile: "mi" };

  const canonical = (tag) => {
    tag = String(tag);
    if (!/^[A-Za-z]{2,8}([-_][A-Za-z0-9]{1,8})*$/.test(tag)) throw new RangeError("incorrect locale information provided: " + tag);
    return tag.split(/[-_]/).map((p, i) => i === 0 ? p.toLowerCase() : p.length === 2 ? p.toUpperCase() : p.length === 4 ? p[0].toUpperCase() + p.slice(1).toLowerCase() : p).join("-");
  };
  const list = (l) => {
    if (l === undefined) return [];
    if (l === null) throw new TypeError("incorrect locale information provided");
    if (typeof l === "string" || l instanceof Locale) l = [l];
    return Array.from(l, (x) => {
      if (typeof x !== "string" && (typeof x !== "object" || x === null)) throw new TypeError("incorrect locale information provided");
      return canonical(x);
    }).filter((x, i, a) => a.indexOf(x) === i);
  };
  const resolve = (l) => {
    for (const x of list(l)) if (NUM[x.split("-")[0]]) return x;
    return sys;
  };
  const lang = (l) => l.split("-")[0];
  const pick = (o, name, allowed, d) => {
    let v = o[name];
    if (v === undefined) return d;
    v = String(v);
    if (allowed && !allowed.includes(v)) throw new RangeError("value " + v + " out of range for Intl options property " + name);
    return v;
  };
  const digits = (o, name, lo, hi, d) => {
    const v = o[name];
    if (v === undefined) return d;
    const n = Number(v);
    if (!(n >= lo && n <= hi)) throw new RangeError(name + " value is out of range");
    return Math.floor(n);
  };
  const options = (o) => o === undefined ? {} : Object(o);
  const supported = (C) => Object.defineProperty(C, "supportedLocalesOf", { value: { supportedLocalesOf(l) { return list(l).filter((x) => NUM[lang(x)]); } }.supportedLocalesOf, writable: true, configurable: true });
  const tag = (C, n) => Object.defineProperty(C.prototype, Symbol.toStringTag, { value: n, configurable: true });
  const join = (parts) => { let s = ""; for (const p of parts) s += p.value; return s; };

  // ───────────────────────────── Sayılar ─────────────────────────────

  const group = (s, sep, out) => {
    const head = s.length % 3 || 3;
    out.push({ type: "integer", value: s.slice(0, head) });
    for (let i = head; i < s.length; i += 3) out.push({ type: "group", value: sep }, { type: "integer", value: s.slice(i, i + 3) });
  };

  class NumberFormat {
    #l; #o; #bound;
    constructor(l, o) {
      if (o === null) throw new TypeError("cannot convert null to object");
      o = options(o);
      this.#l = resolve(l);
      const style = pick(o, "style", ["decimal", "percent", "currency", "unit"], "decimal");
      let currency = o.currency;
      if (currency !== undefined) {
        currency = String(currency).toUpperCase();
        if (!/^[A-Z]{3}$/.test(currency)) throw new RangeError("invalid currency code: " + currency);
      } else if (style === "currency") throw new TypeError("currency code is required with currency style");
      if (style === "unit" && o.unit === undefined) throw new TypeError("unit is required with unit style");
      const notation = pick(o, "notation", ["standard", "scientific", "engineering", "compact"], "standard");
      const zero = currency === "JPY" || currency === "KRW";
      const money = style === "currency" && notation === "standard" ? zero ? 0 : 2 : undefined;
      const intMin = digits(o, "minimumIntegerDigits", 1, 21, 1);
      let lo = digits(o, "minimumFractionDigits", 0, 100, undefined), hi = digits(o, "maximumFractionDigits", 0, 100, undefined);
      const dlo = money ?? 0, dhi = money ?? (style === "percent" || notation === "compact" ? 0 : 3);
      if (lo === undefined) lo = hi === undefined ? dlo : Math.min(dlo, hi);
      if (hi === undefined) hi = Math.max(dhi, lo);
      if (lo > hi) throw new RangeError("maximumFractionDigits value is out of range");
      const sigLo = digits(o, "minimumSignificantDigits", 1, 21, undefined), sigHi = digits(o, "maximumSignificantDigits", 1, 21, undefined);
      if ((sigLo ?? 1) > (sigHi ?? 21)) throw new RangeError("maximumSignificantDigits value is out of range");
      const g = o.useGrouping;
      this.#o = {
        style, currency: style === "currency" ? currency : undefined,
        currencyDisplay: style === "currency" ? pick(o, "currencyDisplay", ["code", "symbol", "narrowSymbol", "name"], "symbol") : undefined,
        unit: style === "unit" ? String(o.unit) : undefined,
        minimumIntegerDigits: intMin, minimumFractionDigits: lo, maximumFractionDigits: hi,
        minimumSignificantDigits: sigLo ?? (sigHi && 1), maximumSignificantDigits: sigHi ?? (sigLo && 21),
        useGrouping: g === undefined ? (notation === "compact" ? "min2" : "auto") : g === false || g === "false" ? false : g === true || g === "true" ? "always" : g,
        notation, signDisplay: pick(o, "signDisplay", ["auto", "never", "always", "exceptZero", "negative"], "auto"),
        compactDisplay: notation === "compact" ? pick(o, "compactDisplay", ["short", "long"], "short") : undefined,
      };
    }
    #round(x) {
      const o = this.#o;
      if (o.maximumSignificantDigits) {
        if (x === 0) return "0" + (o.minimumSignificantDigits > 1 ? "." + "0".repeat(o.minimumSignificantDigits - 1) : "");
        const e = Math.floor(Math.log10(Number(x.toPrecision(o.maximumSignificantDigits))));
        let s = x.toPrecision(o.maximumSignificantDigits);
        if (s.includes("e")) s = Number(s).toFixed(Math.min(100, Math.max(0, o.maximumSignificantDigits - 1 - e)));
        if (s.includes(".")) {
          const keep = Math.max(0, o.minimumSignificantDigits - 1 - e);
          let [i, f] = s.split(".");
          while (f.length > keep && f.endsWith("0")) f = f.slice(0, -1);
          s = f ? i + "." + f : i;
        }
        return s;
      }
      // Bir ondalık fazlasıyla yuvarlama hatası (1.005 gibi) azaltılır
      let s = x >= 1e21 ? BIG(x) : fixed(x, o.maximumFractionDigits);
      if (s.includes(".")) {
        let [i, f] = s.split(".");
        while (f.length > o.minimumFractionDigits && f.endsWith("0")) f = f.slice(0, -1);
        s = f ? i + "." + f : i;
      } else if (o.minimumFractionDigits) s += "." + "0".repeat(o.minimumFractionDigits);
      return s;
    }
    formatToParts(v) {
      const o = this.#o, l = lang(this.#l), [sep, dot, before, first] = NUM[l];
      let x = Number(v);
      const neg = x < 0 || Object.is(x, -0);
      x = Math.abs(x);
      const out = [];
      let suffix = "", num = [];
      if (x !== x) num.push({ type: "nan", value: "NaN" });
      else if (x === Infinity) num.push({ type: "infinity", value: "∞" });
      else {
        if (o.style === "percent") x *= 100;
        let s;
        if (o.notation === "compact") {
          let k = x >= 999.5e9 ? 4 : x >= 999.5e6 ? 3 : x >= 999.5e3 ? 2 : x >= 999.5 ? 1 : 0;
          x /= 1000 ** k;
          suffix = (o.compactDisplay === "long"
            ? l === "tr" ? ["", " bin", " milyon", " milyar", " trilyon"] : ["", " thousand", " million", " billion", " trillion"]
            : l === "tr" ? ["", " B", " Mn", " Mr", " Tn"] : ["", "K", "M", "B", "T"])[k];
          s = o.maximumSignificantDigits || o.maximumFractionDigits ? this.#round(x) : x < 100 ? String(Number(x.toPrecision(2))) : String(Math.round(x));
        } else if (o.notation !== "standard") {
          let e = x === 0 ? 0 : Math.floor(Math.log10(x));
          if (o.notation === "engineering") e = Math.floor(e / 3) * 3;
          s = this.#round(x / 10 ** e);
          suffix = "E" + e;
        } else s = this.#round(x);
        let [i, f] = s.split(".");
        i = i.padStart(o.minimumIntegerDigits, "0");
        const sparse = l === "es" || l === "pt" || l === "pl" || o.useGrouping === "min2";
        if (o.useGrouping && i.length > (sparse && o.useGrouping !== "always" ? 4 : 3)) group(i, sep, num); else num.push({ type: "integer", value: i });
        if (f) num.push({ type: "decimal", value: dot }, { type: "fraction", value: f });
        if (suffix) num.push({ type: o.notation === "compact" ? "compact" : "exponentSeparator", value: suffix });
      }
      const zero = num.every((p) => p.type !== "integer" && p.type !== "fraction" || /^0*$/.test(p.value)) && x === x;
      const d = o.signDisplay;
      const sign = d === "never" ? "" : neg && !(zero && (d === "exceptZero" || d === "negative")) ? "-" : !neg && (d === "always" || d === "exceptZero" && !zero && x === x) ? "+" : "";
      if (sign) out.push({ type: sign === "-" ? "minusSign" : "plusSign", value: sign });
      if (o.style === "percent" && before) out.push({ type: "percentSign", value: "%" });
      if (o.style === "currency") {
        const c = o.currencyDisplay === "symbol" || o.currencyDisplay === "narrowSymbol" ? CURRENCY[o.currency] ?? o.currency : o.currency;
        if (first && o.currencyDisplay !== "name") {
          out.push({ type: "currency", value: c });
          if (/[A-Z]$/.test(c) || l === "pt" || l === "nl") out.push({ type: "literal", value: NBSP });
          out.push(...num);
        } else out.push(...num, { type: "literal", value: NBSP }, { type: "currency", value: c });
      } else out.push(...num);
      if (o.style === "percent" && !before) {
        if (l !== "en" && NUM[l][3] === false) out.push({ type: "literal", value: NBSP });
        out.push({ type: "percentSign", value: "%" });
      }
      if (o.style === "unit") out.push({ type: "literal", value: o.unit === "percent" ? "" : " " }, { type: "unit", value: UNITS[o.unit] ?? o.unit });
      return out;
    }
    get format() { return this.#bound ??= (v) => join(this.formatToParts(v)); }
    resolvedOptions() {
      const r = { locale: this.#l, numberingSystem: "latn" };
      for (const k in this.#o) if (this.#o[k] !== undefined) r[k] = this.#o[k];
      return r;
    }
  }
  const BIG = (x) => {
    let [m, e] = String(x).split("e+");
    if (e === undefined) return m;
    const [i, f = ""] = m.split(".");
    return i + f.padEnd(Number(e), "0");
  };
  const fixed = (x, n) => {
    const s = String(x);
    if (!s.includes("e") && (s.split(".")[1] ?? "").length === n + 1 && s.endsWith("5")) {
      // Yarımlar yukarı: toFixed ikili gösterimin altına yuvarlayabilir
      return Number(s.slice(0, -1) + "6").toFixed(n);
    }
    return x.toFixed(n);
  };
  supported(NumberFormat);
  tag(NumberFormat, "Intl.NumberFormat");

  // ───────────────────────────── Tarihler ─────────────────────────────

  const TEXT = ["narrow", "short", "long"], DIGIT = ["2-digit", "numeric"];
  const two = (n) => n < 10 ? "0" + n : String(n);
  const DATE_STYLE = {
    full: { weekday: "long", year: "numeric", month: "long", day: "numeric" }, long: { year: "numeric", month: "long", day: "numeric" },
    medium: { year: "numeric", month: "short", day: "numeric" }, short: { year: "2-digit", month: "numeric", day: "numeric" },
  };
  const TIME_STYLE = { full: [1, 1], long: [1, 1], medium: [1, 0], short: [0, 0] };
  const zoneName = (min) => min === 0 ? "GMT" : "GMT" + (min < 0 ? "-" : "+") + Math.floor(Math.abs(min) / 60) + (min % 60 ? ":" + two(Math.abs(min) % 60) : "");
  const zoneOffset = (z) => {
    if (z === undefined) return undefined;
    z = String(z);
    if (/^(utc|gmt|etc\/(utc|gmt)|z)$/i.test(z)) return ["UTC", 0];
    const m = /^([+-])(\d\d):?(\d\d)?$/.exec(z);
    if (m) return [z, (m[1] === "-" ? -1 : 1) * (Number(m[2]) * 60 + Number(m[3] ?? 0))];
    const fixedZones = { "europe/istanbul": 180, turkey: 180, "asia/istanbul": 180, "europe/moscow": 180, "asia/dubai": 240, "asia/tokyo": 540, "asia/shanghai": 480, "asia/kolkata": 330, "asia/singapore": 480, "asia/seoul": 540, "america/sao_paulo": -180 };
    if (z.toLowerCase() in fixedZones) return [z, fixedZones[z.toLowerCase()]];
    const eu = { "europe/london": 0, "europe/lisbon": 0, "europe/dublin": 0, "europe/berlin": 60, "europe/paris": 60, "europe/madrid": 60, "europe/rome": 60, "europe/amsterdam": 60, "europe/vienna": 60, "europe/stockholm": 60, "europe/athens": 120, "europe/kiev": 120, "europe/kyiv": 120, "europe/helsinki": 120 };
    if (z.toLowerCase() in eu) return [z, (t) => eu[z.toLowerCase()] + (summerEu(t) ? 60 : 0)];
    const us = { "america/new_york": -300, "america/toronto": -300, "america/chicago": -360, "america/denver": -420, "america/los_angeles": -480, "america/vancouver": -480 };
    if (z.toLowerCase() in us) return [z, (t) => us[z.toLowerCase()] + (summerUs(t, us[z.toLowerCase()]) ? 60 : 0)];
    throw new RangeError("invalid time zone specified: " + z);
  };
  // `ay`ın n. pazarı (n < 0: sonuncusu), UTC gün
  const sunday = (y, m, n) => {
    if (n < 0) { const d = new Date(Date.UTC(y, m + 1, 0)); return d.getTime() - d.getUTCDay() * 864e5; }
    const d = new Date(Date.UTC(y, m, 1));
    return d.getTime() + ((7 - d.getUTCDay()) % 7 + (n - 1) * 7) * 864e5;
  };
  const summerEu = (t) => { const y = new Date(t).getUTCFullYear(); return t >= sunday(y, 2, -1) + 36e5 && t < sunday(y, 9, -1) + 36e5; };
  const summerUs = (t, o) => { const y = new Date(t).getUTCFullYear(); return t >= sunday(y, 2, 2) + (120 - o) * 6e4 && t < sunday(y, 10, 1) + (60 - o) * 6e4; };

  class DateTimeFormat {
    #l; #o; #zone; #bound;
    constructor(l, o, need = "date", dflt = "date") {
      if (o === null) throw new TypeError("cannot convert null to object");
      o = options(o);
      this.#l = resolve(l);
      const r = {};
      for (const [k, allowed] of [["weekday", TEXT], ["era", TEXT], ["year", DIGIT], ["month", [...DIGIT, ...TEXT]], ["day", DIGIT], ["dayPeriod", TEXT], ["hour", DIGIT], ["minute", DIGIT], ["second", DIGIT]]) r[k] = pick(o, k, allowed);
      r.fractionalSecondDigits = digits(o, "fractionalSecondDigits", 1, 3, undefined);
      r.timeZoneName = pick(o, "timeZoneName", ["short", "long", "shortOffset", "longOffset", "shortGeneric", "longGeneric"]);
      const ds = pick(o, "dateStyle", ["full", "long", "medium", "short"]), ts = pick(o, "timeStyle", ["full", "long", "medium", "short"]);
      const anyDate = r.weekday ?? r.year ?? r.month ?? r.day, anyTime = r.dayPeriod ?? r.hour ?? r.minute ?? r.second ?? r.fractionalSecondDigits;
      if (ds || ts) {
        if (anyDate ?? anyTime) throw new TypeError("can't set option when dateStyle or timeStyle is used");
        if (ds) Object.assign(r, DATE_STYLE[ds]);
        if (ds === "short" && lang(this.#l) !== "en") { r.month = r.day = "2-digit"; if (lang(this.#l) === "tr") { r.year = "numeric"; r.day = "numeric"; } }
        if (ts) { r.hour = "numeric"; r.minute = "2-digit"; if (TIME_STYLE[ts][0]) r.second = "2-digit"; if (TIME_STYLE[ts][1]) r.timeZoneName = "short"; }
        r.dateStyle = ds;
        r.timeStyle = ts;
      } else if ((need !== "time" ? anyDate : undefined) === undefined && (need !== "date" || dflt === "date" ? anyTime : undefined) === undefined) {
        if (dflt !== "time") { r.year = r.month = r.day = "numeric"; if (lang(this.#l) === "tr" || lang(this.#l) === "fr") r.month = "2-digit"; if (lang(this.#l) === "tr") r.day = "2-digit"; }
        if (dflt !== "date") { r.hour = "numeric"; r.minute = r.second = "2-digit"; }
      }
      const cycle = pick(o, "hourCycle", ["h11", "h12", "h23", "h24"]);
      if (r.hour) {
        const h12 = o.hour12 !== undefined ? !!o.hour12 : cycle ? cycle === "h12" || cycle === "h11" : lang(this.#l) === "en" && !/-(GB|IE)$/.test(this.#l);
        r.hourCycle = h12 ? "h12" : "h23";
        r.hour12 = h12;
      }
      this.#zone = zoneOffset(o.timeZone);
      this.#o = r;
    }
    #value(v) {
      const t = v === undefined ? Date.now() : Number(v);
      if (!(Math.abs(t) <= 8.64e15)) throw new RangeError("invalid time value");
      return t;
    }
    formatToParts(v) {
      const t = this.#value(v), o = this.#o, l = lang(this.#l), z = this.#zone;
      const off = z ? typeof z[1] === "function" ? z[1](t) : z[1] : offset(t);
      const d = new Date(t + off * 6e4), n = NAMES[l] ?? NAMES.en;
      const out = [], lit = (s) => out.push({ type: "literal", value: s });
      const y = d.getUTCFullYear(), m = d.getUTCMonth(), day = d.getUTCDate();
      const field = {
        y: () => out.push({ type: "year", value: o.year === "2-digit" ? two(((y % 100) + 100) % 100) : String(y) }),
        m: () => out.push({ type: "month", value: o.month === "numeric" ? String(m + 1) : o.month === "2-digit" ? two(m + 1) : o.month === "long" ? n.months[m] : o.month === "short" ? n.short[m] : n.months[m][0] }),
        d: () => out.push({ type: "day", value: o.day === "2-digit" ? two(day) : String(day) }),
        w: () => out.push({ type: "weekday", value: (o.weekday === "long" ? n.days : n.sdays)[d.getUTCDay()].slice(0, o.weekday === "narrow" ? 1 : undefined) }),
      };
      const textual = TEXT.includes(o.month), gb = /-(GB|IE|AU|NZ|IN|ZA)$/.test(this.#l);
      const has = { y: o.year, m: o.month, d: o.day };
      if (textual) {
        if (l === "en" && !gb) {
          if (o.weekday) { field.w(); lit(", "); }
          field.m();
          if (o.day) { lit(" "); field.d(); }
          if (o.year) { lit(o.day ? ", " : " "); field.y(); }
        } else {
          if (o.weekday && l !== "tr") { field.w(); lit(gb && o.weekday === "long" ? " " : ", "); }
          let first = true;
          for (const k of "dmy") if (has[k]) { if (!first) lit(k === "m" && l === "de" ? ". " : " "); field[k](); first = false; }
          if (o.weekday && l === "tr") { lit(" "); field.w(); }
        }
      } else {
        const [order, sep] = l === "en" && gb ? ["dmy", "/"] : l === "en" && /-CA$/.test(this.#l) ? ["ymd", "-"] : ORDER[l];
        if (gb && o.day === "numeric" && o.month === "numeric" && o.year) { o.day = o.month = "2-digit"; }
        const f = [...order].filter((k) => has[k]);
        if (o.weekday && l !== "tr") { field.w(); if (f.length) lit(", "); }
        f.forEach((k, i) => { if (i) lit(sep); field[k](); });
        if (o.weekday && l === "tr") { if (f.length) lit(" "); field.w(); }
      }
      if (o.hour || o.minute || o.second || o.fractionalSecondDigits) {
        if (out.length) lit(l === "en" ? (o.dateStyle === "full" || o.dateStyle === "long" || textual && !o.dateStyle && o.month === "long" ? " at " : ", ") : " ");
        const h = d.getUTCHours();
        let first = true;
        const next = (s) => { if (!first) lit(s); first = false; };
        if (o.hour) {
          next(":");
          const x = o.hour12 ? h % 12 || 12 : h;
          out.push({ type: "hour", value: o.hour === "2-digit" || !o.hour12 && l !== "es" ? two(x) : String(x) });
        }
        if (o.minute) { next(":"); out.push({ type: "minute", value: o.hour || o.minute === "2-digit" ? two(d.getUTCMinutes()) : String(d.getUTCMinutes()) }); }
        if (o.second) { next(":"); out.push({ type: "second", value: o.minute || o.second === "2-digit" ? two(d.getUTCSeconds()) : String(d.getUTCSeconds()) }); }
        if (o.fractionalSecondDigits) { next(l === "en" ? "." : ","); out.push({ type: "fractionalSecond", value: String(d.getUTCMilliseconds()).padStart(3, "0").slice(0, o.fractionalSecondDigits) }); }
        if (o.hour && o.hour12) { lit(l === "en" ? NNBSP : " "); out.push({ type: "dayPeriod", value: l === "tr" ? h < 12 ? "ÖÖ" : "ÖS" : gb ? h < 12 ? "am" : "pm" : h < 12 ? "AM" : "PM" }); }
      }
      if (o.timeZoneName) { if (out.length) lit(" "); out.push({ type: "timeZoneName", value: z && z[0] === "UTC" ? "UTC" : zoneName(off) }); }
      return out;
    }
    get format() { return this.#bound ??= (v) => join(this.formatToParts(v)); }
    formatRange(a, b) {
      const x = this.format(a), y = this.format(b);
      return x === y ? x : x + " – " + y;
    }
    resolvedOptions() {
      const r = { locale: this.#l, calendar: "gregory", numberingSystem: "latn", timeZone: this.#zone ? this.#zone[0] : localZone() };
      for (const k in this.#o) if (this.#o[k] !== undefined) r[k] = this.#o[k];
      return r;
    }
  }
  const localZone = () => {
    const o = offset(Date.now());
    if (o === 180) return "Europe/Istanbul";
    return o === 0 ? "UTC" : (o < 0 ? "-" : "+") + two(Math.floor(Math.abs(o) / 60)) + ":" + two(Math.abs(o) % 60);
  };
  supported(DateTimeFormat);
  tag(DateTimeFormat, "Intl.DateTimeFormat");

  // ───────────────────────────── Ötekiler ─────────────────────────────

  class Collator {
    #l; #o; #bound;
    constructor(l, o) { o = options(o); this.#l = resolve(l); this.#o = { usage: pick(o, "usage", ["sort", "search"], "sort"), sensitivity: pick(o, "sensitivity", ["base", "accent", "case", "variant"], "variant"), numeric: !!o.numeric }; }
    get compare() {
      return this.#bound ??= (a, b) => {
        a = String(a);
        b = String(b);
        const s = this.#o.sensitivity;
        if (s === "base" || s === "accent") { a = a.toLocaleLowerCase(this.#l); b = b.toLocaleLowerCase(this.#l); }
        if (s === "base" || s === "case") { a = a.normalize("NFD").replace(/\p{M}/gu, ""); b = b.normalize("NFD").replace(/\p{M}/gu, ""); }
        if (!this.#o.numeric) return a.localeCompare(b);
        const x = a.match(/\d+|\D+/g) ?? [], y = b.match(/\d+|\D+/g) ?? [];
        for (let i = 0; i < x.length && i < y.length; i++) {
          const c = /^\d/.test(x[i]) && /^\d/.test(y[i]) ? Math.sign(x[i] - y[i]) : x[i].localeCompare(y[i]);
          if (c) return c;
        }
        return Math.sign(x.length - y.length);
      };
    }
    resolvedOptions() { return { locale: this.#l, ...this.#o, ignorePunctuation: false, collation: "default", caseFirst: "false" }; }
  }
  supported(Collator);
  tag(Collator, "Intl.Collator");

  class PluralRules {
    #l; #o;
    constructor(l, o) { o = options(o); this.#l = resolve(l); this.#o = { type: pick(o, "type", ["cardinal", "ordinal"], "cardinal") }; }
    select(n) {
      n = Number(n);
      const l = lang(this.#l);
      if (this.#o.type === "ordinal") {
        if (l !== "en") return "other";
        const t = n % 10, h = n % 100;
        return t === 1 && h !== 11 ? "one" : t === 2 && h !== 12 ? "two" : t === 3 && h !== 13 ? "few" : "other";
      }
      if (l === "ja" || l === "zh" || l === "ko") return "other";
      if (l === "ru" || l === "pl") {
        const t = n % 10, h = n % 100;
        if (l === "ru" ? t === 1 && h !== 11 : n === 1) return "one";
        return t >= 2 && t <= 4 && !(h >= 12 && h <= 14) ? "few" : "many";
      }
      return n === 1 || (l === "fr" || l === "pt") && n >= 0 && n < 2 ? "one" : "other";
    }
    resolvedOptions() { return { locale: this.#l, ...this.#o, pluralCategories: ["one", "other"] }; }
  }
  supported(PluralRules);
  tag(PluralRules, "Intl.PluralRules");

  const UNIT_TR = { second: "saniye", minute: "dakika", hour: "saat", day: "gün", week: "hafta", month: "ay", quarter: "çeyrek", year: "yıl" };
  class RelativeTimeFormat {
    #l; #o;
    constructor(l, o) { o = options(o); this.#l = resolve(l); this.#o = { style: pick(o, "style", ["long", "short", "narrow"], "long"), numeric: pick(o, "numeric", ["always", "auto"], "always") }; }
    format(v, unit) {
      v = Number(v);
      unit = String(unit).replace(/s$/, "");
      if (!(unit in UNIT_TR)) throw new RangeError("invalid unit argument for format() '" + unit + "'");
      if (v !== v || Math.abs(v) === Infinity) throw new RangeError("invalid number value");
      const tr = lang(this.#l) === "tr", past = v < 0 || Object.is(v, -0), n = Math.abs(v);
      if (this.#o.numeric === "auto" && n <= 1 && Number.isInteger(v)) {
        const special = tr ? { day: ["dün", "bugün", "yarın"], second: [, "şimdi"], year: ["geçen yıl", "bu yıl", "gelecek yıl"], month: ["geçen ay", "bu ay", "gelecek ay"], week: ["geçen hafta", "bu hafta", "gelecek hafta"], hour: [, "bu saat"], minute: [, "bu dakika"] }
          : { day: ["yesterday", "today", "tomorrow"], second: [, "now"], year: ["last year", "this year", "next year"], month: ["last month", "this month", "next month"], week: ["last week", "this week", "next week"], quarter: ["last quarter", "this quarter", "next quarter"], hour: [, "this hour"], minute: [, "this minute"] };
        const s = special[unit]?.[v + 1];
        if (s) return s;
      }
      const num = new NumberFormat(this.#l).format(n);
      if (tr) return num + " " + UNIT_TR[unit] + (past ? " önce" : " sonra");
      const u = this.#o.style === "long" ? unit + (n === 1 ? "" : "s") : { second: "sec.", minute: "min.", hour: "hr.", day: n === 1 ? "day" : "days", week: "wk.", month: "mo.", quarter: n === 1 ? "qtr." : "qtrs.", year: "yr." }[unit];
      return past ? num + " " + u + " ago" : "in " + num + " " + u;
    }
    formatToParts(v, unit) { return [{ type: "literal", value: this.format(v, unit) }]; }
    resolvedOptions() { return { locale: this.#l, ...this.#o, numberingSystem: "latn" }; }
  }
  supported(RelativeTimeFormat);
  tag(RelativeTimeFormat, "Intl.RelativeTimeFormat");

  class ListFormat {
    #l; #o;
    constructor(l, o) { o = options(o); this.#l = resolve(l); this.#o = { type: pick(o, "type", ["conjunction", "disjunction", "unit"], "conjunction"), style: pick(o, "style", ["long", "short", "narrow"], "long") }; }
    formatToParts(items) {
      const a = [...items], out = [], tr = lang(this.#l) === "tr", or = this.#o.type === "disjunction";
      const w = tr ? or ? "veya" : "ve" : or ? "or" : "and";
      a.forEach((v, i) => {
        if (typeof v !== "string") throw new TypeError("list items must be strings");
        if (i) out.push({ type: "literal", value: i < a.length - 1 || this.#o.type === "unit" ? ", " : (tr || a.length === 2 ? " " : ", ") + w + " " });
        out.push({ type: "element", value: v });
      });
      return out;
    }
    format(items) { return join(this.formatToParts(items)); }
    resolvedOptions() { return { locale: this.#l, ...this.#o }; }
  }
  supported(ListFormat);
  tag(ListFormat, "Intl.ListFormat");

  class Segmenter {
    #l; #g;
    constructor(l, o) { this.#l = resolve(l); this.#g = pick(options(o), "granularity", ["grapheme", "word", "sentence"], "grapheme"); }
    segment(input) {
      input = String(input);
      const re = this.#g === "word" ? /[\p{L}\p{N}\p{M}_'’]+|\s+|[^]/gu : this.#g === "sentence" ? /[^.!?]+[.!?]*\s*|[.!?]+\s*/g : /\r\n|\p{RI}\p{RI}|[^](?:[\p{M}\u200d\ufe0f\u{1f3fb}-\u{1f3ff}]|(?<=\u200d)\p{ExtPict})*/gu;
      const word = this.#g === "word";
      return {
        *[Symbol.iterator]() { for (const m of input.matchAll(re)) yield word ? { segment: m[0], index: m.index, input, isWordLike: /[\p{L}\p{N}]/u.test(m[0]) } : { segment: m[0], index: m.index, input }; },
        containing(i = 0) { for (const s of this) if (i >= s.index && i < s.index + s.segment.length) return s; },
      };
    }
    resolvedOptions() { return { locale: this.#l, granularity: this.#g }; }
  }
  supported(Segmenter);
  tag(Segmenter, "Intl.Segmenter");

  class Locale {
    #t;
    constructor(t) { if (typeof t !== "string" && typeof t !== "object") throw new TypeError("first argument to Intl.Locale must be a string or object"); this.#t = canonical(t); }
    get language() { return lang(this.#t); }
    get region() { return this.#t.split("-").slice(1).find((x) => /^([A-Z]{2}|\d{3})$/.test(x)); }
    get script() { return this.#t.split("-").slice(1).find((x) => /^[A-Z][a-z]{3}$/.test(x)); }
    get baseName() { return this.#t; }
    maximize() { return this; }
    minimize() { return this; }
    toString() { return this.#t; }
  }
  tag(Locale, "Intl.Locale");

  class DisplayNames {
    #l; #o;
    constructor(l, o) { this.#l = resolve(l); this.#o = options(o); if (this.#o.type === undefined) throw new TypeError("type is required"); }
    of(code) { return this.#o.type === "currency" ? CURRENCY[code] ?? code : this.#o.fallback === "none" ? undefined : String(code); }
    resolvedOptions() { return { locale: this.#l, ...this.#o }; }
  }
  supported(DisplayNames);
  tag(DisplayNames, "Intl.DisplayNames");

  const Intl = {};
  const put = (o, k, value) => Object.defineProperty(o, k, { value, writable: true, configurable: true });
  // Kurucular `new` olmadan da çağrılabilir
  const loose = (C) => new Proxy(C, { apply: (t, _, a) => Reflect.construct(t, a) });
  for (const C of [Collator, ListFormat, Locale, PluralRules, RelativeTimeFormat, Segmenter, DisplayNames]) put(Intl, C.name, C);
  for (const C of [DateTimeFormat, NumberFormat]) {
    const L = loose(C);
    put(Intl, C.name, L);
    put(C.prototype, "constructor", L);
  }
  put(Intl, "getCanonicalLocales", { getCanonicalLocales(l) { return list(l); } }.getCanonicalLocales);
  put(Intl, "supportedValuesOf", { supportedValuesOf(k) { return k === "currency" ? Object.keys(CURRENCY).sort() : k === "unit" ? Object.keys(UNITS).sort() : []; } }.supportedValuesOf);
  Object.defineProperty(Intl, Symbol.toStringTag, { value: "Intl", configurable: true });
  return {
    Intl,
    number: (n, l, o) => new NumberFormat(l, o).format(n),
    // kind: "any" | "date" | "time"
    date: (t, l, o, kind) => t !== t ? "Invalid Date" : new DateTimeFormat(l, o, kind, kind === "any" ? "all" : kind).format(t),
  };
})
