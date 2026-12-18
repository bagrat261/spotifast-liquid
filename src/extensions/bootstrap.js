// Spotifast Phase 0.1 — Sealed Spicetify Compatibility Bootstrap
// Executed once per isolated QuickJS Context before loading an extension script.
// Captures internal Rust host bindings (`__sf_*`) inside a lexical closure and
// deletes them from `globalThis` so extension scripts cannot tamper with host hooks.

(function __spotifast_bootstrap__(global) {
  "use strict";

  // Capture and immediately seal internal host primitives
  const host = {
    log: global.__sf_log,
    diag: global.__sf_diag,
    nowMs: global.__sf_now_ms,
    scheduleTimer: global.__sf_schedule_timer,
    cancelTimer: global.__sf_cancel_timer,
    storageGet: global.__sf_storage_get,
    storageSet: global.__sf_storage_set,
    storageRemove: global.__sf_storage_remove,
    storageClear: global.__sf_storage_clear,
    storageKeys: global.__sf_storage_keys,
    playerCommand: global.__sf_player_command,
    clipboardCopy: global.__sf_clipboard_copy,
    showNotification: global.__sf_show_notification,
    syncUi: global.__sf_sync_ui,
    modalDisplay: global.__sf_modal_display,
    modalHide: global.__sf_modal_hide,
    checkNetwork: global.__sf_check_network,
    historyNavigate: global.__sf_history_navigate,
    countMicrotask: global.__sf_count_microtask,
    cosmosRequest: global.__sf_cosmos_request,
    cosmosCancel: global.__sf_cosmos_cancel,
    extId: String(global.__sf_ext_id || "unknown"),
    locale: String(global.__sf_locale || "en"),
  };

  for (const key of Object.keys(global)) {
    if (key.startsWith("__sf_")) {
      delete global[key];
    }
  }

  // Standard global aliases expected by browser-targeted Spicetify extensions
  global.window = global;
  global.self = global;

  // Performance clock
  const bootNow = host.nowMs();
  global.performance = {
    now: () => host.nowMs() - bootNow,
    timeOrigin: bootNow,
  };

  // Structured console routed to Rust tracing + extension diagnostic ring buffer
  function formatArg(arg) {
    if (typeof arg === "string") return arg;
    if (arg === null) return "null";
    if (arg === undefined) return "undefined";
    if (arg instanceof Error) return `${arg.name}: ${arg.message}`;
    try {
      return JSON.stringify(arg);
    } catch (_) {
      return String(arg);
    }
  }
  function logLevel(level, args) {
    const msg = Array.prototype.map.call(args, formatArg).join(" ");
    host.log(level, msg);
  }
  global.console = {
    log: function () { logLevel("info", arguments); },
    info: function () { logLevel("info", arguments); },
    warn: function () { logLevel("warn", arguments); },
    error: function () { logLevel("error", arguments); },
    debug: function () { logLevel("debug", arguments); },
  };

  // Timers backed by Rust worker-thread scheduler (with timer cap & min interval)
  const timerCallbacks = new Map();
  let nextTimerId = 1;

  function setTimer(fn, delay, repeat, args) {
    if (typeof fn !== "function") {
      host.diag("invalid_timer_callback", "Non-function timer argument ignored");
      return 0;
    }
    const id = nextTimerId++;
    const ms = Math.max(0, Number(delay) || 0);
    const ok = host.scheduleTimer(id, ms, repeat);
    if (!ok) {
      host.diag("timer_limit", "Maximum active timers reached for extension");
      return 0;
    }
    timerCallbacks.set(id, { fn, args, repeat });
    return id;
  }

  global.setTimeout = function (fn, delay, ...args) {
    return setTimer(fn, delay, false, args);
  };
  global.setInterval = function (fn, delay, ...args) {
    return setTimer(fn, delay, true, args);
  };
  global.clearTimeout = function (id) {
    const n = Number(id);
    if (timerCallbacks.delete(n)) host.cancelTimer(n);
  };
  global.clearInterval = global.clearTimeout;
  global.requestAnimationFrame = function (fn) {
    return setTimer(() => fn(global.performance.now()), 16, false, []);
  };
  global.cancelAnimationFrame = global.clearTimeout;
  // Bounded microtask/Promise protection against infinite Promise.resolve().then(spin) chains
  const nativeThen = Promise.prototype.then;
  Promise.prototype.then = function (onFulfilled, onRejected) {
    if (!host.countMicrotask()) {
      throw new Error("[security:microtask-limit-exceeded] Microtask/Promise budget exceeded for this turn");
    }
    return nativeThen.call(this, onFulfilled, onRejected);
  };
  global.queueMicrotask = function (fn) {
    if (typeof fn !== "function") return;
    if (!host.countMicrotask()) {
      throw new Error("[security:microtask-limit-exceeded] Microtask/Promise budget exceeded for this turn");
    }
    nativeThen.call(Promise.resolve(), fn);
  };

  // Base64 & TextEncoder/TextDecoder helpers
  const B64_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  global.btoa = function (input) {
    const str = String(input);
    let out = "";
    for (let i = 0; i < str.length; i += 3) {
      const a = str.charCodeAt(i) & 0xff;
      const b = i + 1 < str.length ? str.charCodeAt(i + 1) & 0xff : NaN;
      const c = i + 2 < str.length ? str.charCodeAt(i + 2) & 0xff : NaN;
      const enc1 = a >> 2;
      const enc2 = ((a & 3) << 4) | (isNaN(b) ? 0 : b >> 4);
      const enc3 = isNaN(b) ? 64 : ((b & 15) << 2) | (isNaN(c) ? 0 : c >> 6);
      const enc4 = isNaN(c) ? 64 : c & 63;
      out += B64_CHARS[enc1] + B64_CHARS[enc2] + (enc3 === 64 ? "=" : B64_CHARS[enc3]) + (enc4 === 64 ? "=" : B64_CHARS[enc4]);
    }
    return out;
  };
  global.atob = function (input) {
    const clean = String(input).replace(/[\t\n\f\r ]+/g, "");
    let out = "";
    for (let i = 0; i < clean.length; i += 4) {
      const e1 = B64_CHARS.indexOf(clean[i]);
      const e2 = B64_CHARS.indexOf(clean[i + 1]);
      const e3 = clean[i + 2] === "=" ? -1 : B64_CHARS.indexOf(clean[i + 2]);
      const e4 = clean[i + 3] === "=" ? -1 : B64_CHARS.indexOf(clean[i + 3]);
      out += String.fromCharCode((e1 << 2) | (e2 >> 4));
      if (e3 !== -1) out += String.fromCharCode(((e2 & 15) << 4) | (e3 >> 2));
      if (e4 !== -1) out += String.fromCharCode(((e3 & 3) << 6) | e4);
    }
    return out;
  };
  global.TextEncoder = class TextEncoder {
    encode(str = "") {
      const utf8 = unescape(encodeURIComponent(String(str)));
      const arr = new Uint8Array(utf8.length);
      for (let i = 0; i < utf8.length; i++) arr[i] = utf8.charCodeAt(i);
      return arr;
    }
  };
  global.TextDecoder = class TextDecoder {
    decode(bytes) {
      if (!bytes) return "";
      const arr = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
      let raw = "";
      for (let i = 0; i < arr.length; i++) raw += String.fromCharCode(arr[i]);
      try {
        return decodeURIComponent(escape(raw));
      } catch (_) {
        return raw;
      }
    }
  };

  // Minimal URL & URLSearchParams
  class URLSearchParams {
    constructor(init = "") {
      this._pairs = [];
      if (typeof init === "string") {
        const s = init.startsWith("?") ? init.slice(1) : init;
        if (s) {
          for (const part of s.split("&")) {
            if (!part) continue;
            const eq = part.indexOf("=");
            const k = decodeURIComponent((eq >= 0 ? part.slice(0, eq) : part).replace(/\+/g, " "));
            const v = eq >= 0 ? decodeURIComponent(part.slice(eq + 1).replace(/\+/g, " ")) : "";
            this._pairs.push([k, v]);
          }
        }
      } else if (init && typeof init === "object") {
        for (const [k, v] of Object.entries(init)) {
          this._pairs.push([String(k), String(v)]);
        }
      }
    }
    get(key) {
      const found = this._pairs.find(([k]) => k === String(key));
      return found ? found[1] : null;
    }
    set(key, value) {
      this.delete(key);
      this._pairs.push([String(key), String(value)]);
    }
    append(key, value) {
      this._pairs.push([String(key), String(value)]);
    }
    delete(key) {
      this._pairs = this._pairs.filter(([k]) => k !== String(key));
    }
    has(key) {
      return this._pairs.some(([k]) => k === String(key));
    }
    toString() {
      return this._pairs
        .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)
        .join("&");
    }
  }
  class URL {
    constructor(url, base) {
      let full = String(url);
      if (base && !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(full)) {
        const b = String(base).replace(/\/[^/]*$/, "/");
        full = b + full.replace(/^\//, "");
      }
      const m = /^([a-zA-Z][a-zA-Z0-9+.-]*:)\/\/([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/.exec(full);
      if (!m) throw new TypeError(`Invalid URL: ${full}`);
      this.protocol = m[1].toLowerCase();
      this.host = m[2];
      const colon = m[2].lastIndexOf(":");
      this.hostname = colon >= 0 && !m[2].endsWith("]") ? m[2].slice(0, colon) : m[2];
      this.port = colon >= 0 && !m[2].endsWith("]") ? m[2].slice(colon + 1) : "";
      this.pathname = m[3] || "/";
      this.search = m[4] || "";
      this.hash = m[5] || "";
      this.origin = `${this.protocol}//${this.host}`;
      this.searchParams = new URLSearchParams(this.search);
      this.href = full;
    }
    toString() { return this.href; }
  }
  global.URLSearchParams = URLSearchParams;
  global.URL = URL;

  // Standard Event / CustomEvent / EventTarget
  class Event {
    constructor(type, options = {}) {
      this.type = String(type);
      this.bubbles = Boolean(options.bubbles);
      this.cancelable = Boolean(options.cancelable);
      this.defaultPrevented = false;
      this.timeStamp = global.performance.now();
    }
    preventDefault() { this.defaultPrevented = true; }
    stopPropagation() {}
    stopImmediatePropagation() {}
  }
  class CustomEvent extends Event {
    constructor(type, options = {}) {
      super(type, options);
      this.detail = options.detail;
    }
  }
  class EventTarget {
    constructor() { this._listeners = new Map(); }
    addEventListener(type, cb) {
      if (typeof cb !== "function") return;
      let list = this._listeners.get(type);
      if (!list) { list = []; this._listeners.set(type, list); }
      if (!list.includes(cb)) list.push(cb);
    }
    removeEventListener(type, cb) {
      const list = this._listeners.get(type);
      if (!list) return;
      const idx = list.indexOf(cb);
      if (idx >= 0) list.splice(idx, 1);
    }
    dispatchEvent(event) {
      const list = this._listeners.get(event.type);
      if (!list) return true;
      for (const cb of list.slice()) {
        try { cb.call(this, event); } catch (e) { console.error("Event listener error:", e); }
      }
      return !event.defaultPrevented;
    }
  }
  global.Event = Event;
  global.CustomEvent = CustomEvent;
  global.EventTarget = EventTarget;

  // Window event listeners (used by e.g. seekSong.js for keydown preventDefault)
  const windowEvents = new EventTarget();
  global.addEventListener = (type, cb) => windowEvents.addEventListener(type, cb);
  global.removeEventListener = (type, cb) => windowEvents.removeEventListener(type, cb);
  global.dispatchEvent = (ev) => windowEvents.dispatchEvent(ev);

  // Isolated LocalStorage backed by Rust LocalStorageService
  global.localStorage = {
    getItem(key) {
      const val = host.storageGet(String(key));
      return val === undefined ? null : val;
    },
    setItem(key, value) {
      const err = host.storageSet(String(key), String(value));
      if (err) throw new Error(err);
    },
    removeItem(key) { host.storageRemove(String(key)); },
    clear() { host.storageClear(); },
    key(index) {
      const keys = JSON.parse(host.storageKeys());
      return index >= 0 && index < keys.length ? keys[index] : null;
    },
    get length() {
      return JSON.parse(host.storageKeys()).length;
    },
  };

  // Safe clipboard bridge
  global.navigator = {
    userAgent: "Spotifast/0.18 (Native QuickJS)",
    language: host.locale,
    clipboard: {
      writeText(text) {
        host.clipboardCopy(String(text));
        return Promise.resolve();
      },
      readText() {
        return Promise.reject(new Error("Clipboard read is disabled in Spotifast extension sandbox"));
      },
    },
  };

  // Network sandbox traps (deny-by-default + SSRF check)
  global.fetch = function (input) {
    const url = typeof input === "string" ? input : (input && input.url ? String(input.url) : String(input));
    const reason = host.checkNetwork(url);
    host.diag("network_blocked", `${url} (${reason})`);
    return Promise.reject(new TypeError(`Spotifast sandbox blocked fetch(${url}): ${reason}`));
  };
  global.WebSocket = class WebSocket {
    constructor(url) {
      const reason = host.checkNetwork(String(url));
      host.diag("network_blocked", `WebSocket ${url} (${reason})`);
      throw new Error(`Spotifast sandbox blocked WebSocket(${url}): ${reason}`);
    }
  };

  // ---------------------------------------------------------------------------
  // Semantic Virtual DOM Bridge (Phase 0.2 — zero WebView / zero Chromium)
  // Provides safe HTML fragment parsing, CSS selector matching, bounded
  // MutationObserver, PopupModal form/table projection, and semantic native
  // UI anchors (transport buttons, volume status, queue badge, theme palette).
  // ---------------------------------------------------------------------------
  let nextVirtualNodeId = 1;
  const virtualNodesById = new Map();
  const activeObservers = new Set();
  let semanticUiSyncQueued = false;
  let lastUiPayloadJson = "";

  function pruneDetachedVirtualSubtree(node) {
    if (!node || typeof node !== "object") return;
    if (node._vid !== undefined) virtualNodesById.delete(node._vid);
    if (Array.isArray(node.children)) {
      for (const c of node.children) pruneDetachedVirtualSubtree(c);
    }
  }

  function scheduleSemanticUiSync() {
    if (semanticUiSyncQueued) return;
    semanticUiSyncQueued = true;
    global.queueMicrotask(() => {
      semanticUiSyncQueued = false;
      try {
        pushUiSnapshot();
      } catch (_) {}
    });
  }

  function notifyObservers(target, type, detail = {}) {
    if (activeObservers.size === 0) return;
    for (const obs of activeObservers) {
      obs._enqueue(target, type, detail);
    }
  }

  class ClassList {
    constructor(el) { this._el = el; this._set = new Set(); }
    _syncFromString(str) {
      this._set = new Set(String(str || "").split(/\s+/).filter(Boolean));
    }
    add(...names) {
      let changed = false;
      for (const n of names) {
        if (n && !this._set.has(String(n))) {
          this._set.add(String(n));
          changed = true;
        }
      }
      if (changed) notifyObservers(this._el, "attributes", { attributeName: "class" });
    }
    remove(...names) {
      let changed = false;
      for (const n of names) {
        if (this._set.delete(String(n))) changed = true;
      }
      if (changed) notifyObservers(this._el, "attributes", { attributeName: "class" });
    }
    contains(name) { return this._set.has(String(name)); }
    toggle(name, force) {
      const k = String(name);
      const shouldAdd = force !== undefined ? Boolean(force) : !this._set.has(k);
      if (shouldAdd) this._set.add(k); else this._set.delete(k);
      notifyObservers(this._el, "attributes", { attributeName: "class" });
      return shouldAdd;
    }
    replace(oldToken, newToken) {
      if (!this._set.has(String(oldToken))) return false;
      this._set.delete(String(oldToken));
      this._set.add(String(newToken));
      notifyObservers(this._el, "attributes", { attributeName: "class" });
      return true;
    }
    toString() { return Array.from(this._set).join(" "); }
    [Symbol.iterator]() { return this._set[Symbol.iterator](); }
  }

  function decodeEntities(str) {
    return String(str || "")
      .replace(/&nbsp;/g, " ")
      .replace(/&amp;/g, "&")
      .replace(/&lt;/g, "<")
      .replace(/&gt;/g, ">")
      .replace(/&quot;/g, '"')
      .replace(/&#39;/g, "'")
      .replace(/&#(\d+);/g, (_, n) => String.fromCharCode(Number(n)))
      .replace(/&#x([0-9a-fA-F]+);/g, (_, h) => String.fromCharCode(parseInt(h, 16)));
  }

  function stripHtml(html) {
    return decodeEntities(
      String(html || "")
        .replace(/<style[\s\S]*?<\/style>/gi, "")
        .replace(/<script[\s\S]*?<\/script>/gi, "")
        .replace(/<br\s*\/?>/gi, "\n")
        .replace(/<\/(p|div|li|h[1-6]|tr)>/gi, "\n")
        .replace(/<[^>]+>/g, "")
    )
      .replace(/\n{3,}/g, "\n\n")
      .trim();
  }

  function createStyleObject(ownerEl) {
    const vars = new Map();
    const props = {};
    const api = {
      setProperty(name, value) {
        const k = String(name || "").trim();
        const v = String(value ?? "").trim();
        if (k.startsWith("--")) {
          vars.set(k, v);
          if (ownerEl === virtualDocEl || (ownerEl && ownerEl.tagName === "HTML")) {
            scheduleSemanticUiSync();
          }
        } else {
          props[k] = v;
        }
        if (ownerEl) notifyObservers(ownerEl, "attributes", { attributeName: "style" });
      },
      getPropertyValue(name) {
        const k = String(name || "").trim();
        if (k.startsWith("--")) return vars.get(k) || "";
        return props[k] || "";
      },
      removeProperty(name) {
        const k = String(name || "").trim();
        const old = k.startsWith("--") ? (vars.get(k) || "") : (props[k] || "");
        if (k.startsWith("--")) {
          vars.delete(k);
          if (ownerEl === virtualDocEl || (ownerEl && ownerEl.tagName === "HTML")) {
            scheduleSemanticUiSync();
          }
        } else {
          delete props[k];
        }
        return old;
      },
      _vars: vars,
      get cssText() {
        const parts = [];
        for (const [k, v] of vars.entries()) parts.push(`${k}: ${v};`);
        for (const [k, v] of Object.entries(props)) parts.push(`${k}: ${v};`);
        return parts.join(" ");
      },
      set cssText(text) {
        vars.clear();
        for (const k of Object.keys(props)) delete props[k];
        for (const decl of String(text || "").split(";")) {
          const idx = decl.indexOf(":");
          if (idx > 0) api.setProperty(decl.slice(0, idx), decl.slice(idx + 1));
        }
      },
    };
    return new Proxy(api, {
      get(target, prop) {
        if (prop in target) return target[prop];
        if (typeof prop === "string") return props[prop] || "";
        return undefined;
      },
      set(target, prop, value) {
        if (prop === "cssText") {
          target.cssText = value;
          return true;
        }
        if (typeof prop === "string") {
          props[prop] = String(value ?? "");
          if (ownerEl) notifyObservers(ownerEl, "attributes", { attributeName: "style" });
        }
        return true;
      },
    });
  }

  function matchCompoundSelector(el, compound) {
    if (!el || !el.tagName || el.tagName.startsWith("#")) return false;
    let s = compound.trim();
    if (!s) return false;
    if (s === "*") return true;

    // Handle :not(...) pseudo-classes
    const notRe = /:not\(([^)]+)\)/g;
    let nm;
    while ((nm = notRe.exec(s)) !== null) {
      if (matchCompoundSelector(el, nm[1])) return false;
    }
    s = s.replace(/:not\([^)]+\)/g, "").replace(/:[a-zA-Z-]+(\([^)]*\))?/g, "");

    // Handle attribute selectors [attr], [attr="val"], [attr^="val"], [attr*="val"], [attr$="val"]
    const attrRe = /\[\s*([a-zA-Z0-9_:-]+)\s*(?:([*^$|~]?=)\s*(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\s*\]/g;
    let am;
    while ((am = attrRe.exec(s)) !== null) {
      const attrName = am[1].toLowerCase();
      const op = am[2];
      const expected = am[3] ?? am[4] ?? (am[5] ? am[5].trim() : undefined);
      const actual = el.getAttribute ? el.getAttribute(attrName) : null;
      if (!op) {
        if (actual === null) return false;
      } else {
        if (actual === null) return false;
        if (op === "=" && actual !== expected) return false;
        if (op === "^=" && !actual.startsWith(expected)) return false;
        if (op === "*=" && !actual.includes(expected)) return false;
        if (op === "$=" && !actual.endsWith(expected)) return false;
        if (op === "~=" && !actual.split(/\s+/).includes(expected)) return false;
        if (op === "|=" && actual !== expected && !actual.startsWith(expected + "-")) return false;
      }
    }
    s = s.replace(attrRe, "");

    // Remaining tokens: optional tag, #id, .class1.class2
    const tokenRe = /([#.]?)([a-zA-Z0-9_-]+)/g;
    let tm;
    let matchedAny = false;
    while ((tm = tokenRe.exec(s)) !== null) {
      matchedAny = true;
      const prefix = tm[1];
      const ident = tm[2];
      if (prefix === "#") {
        if (el.id !== ident) return false;
      } else if (prefix === ".") {
        if (!el.classList || !el.classList.contains(ident)) return false;
      } else {
        if (el.tagName.toLowerCase() !== ident.toLowerCase()) return false;
      }
    }
    return matchedAny || compound.includes("[") || compound.includes(":not");
  }

  function tokenizeSelector(sel) {
    // Split selector chain into tokens preserving ">" vs descendant " " outside [...] and (...)
    const tokens = [];
    let cur = "";
    let bracketDepth = 0;
    let parenDepth = 0;
    let quote = null;
    for (let i = 0; i < sel.length; i++) {
      const ch = sel[i];
      if (quote) {
        cur += ch;
        if (ch === quote) quote = null;
        continue;
      }
      if (ch === '"' || ch === "'") {
        quote = ch;
        cur += ch;
      } else if (ch === "[") {
        bracketDepth++;
        cur += ch;
      } else if (ch === "]") {
        bracketDepth = Math.max(0, bracketDepth - 1);
        cur += ch;
      } else if (ch === "(") {
        parenDepth++;
        cur += ch;
      } else if (ch === ")") {
        parenDepth = Math.max(0, parenDepth - 1);
        cur += ch;
      } else if (bracketDepth === 0 && parenDepth === 0 && ch === ">") {
        if (cur.trim()) tokens.push(cur.trim());
        tokens.push(">");
        cur = "";
      } else if (bracketDepth === 0 && parenDepth === 0 && /\s/.test(ch)) {
        if (cur.trim()) {
          tokens.push(cur.trim());
          cur = "";
        }
      } else {
        cur += ch;
      }
    }
    if (cur.trim()) tokens.push(cur.trim());
    return tokens;
  }

  function matchSingleSelector(el, sel) {
    const tokens = tokenizeSelector(sel);
    if (tokens.length === 0) return false;
    // Walk right-to-left
    let idx = tokens.length - 1;
    if (!matchCompoundSelector(el, tokens[idx])) return false;
    idx--;
    let curEl = el;
    while (idx >= 0) {
      let directChild = false;
      if (tokens[idx] === ">") {
        directChild = true;
        idx--;
      }
      if (idx < 0) return false;
      const targetToken = tokens[idx];
      idx--;
      if (directChild) {
        curEl = curEl.parentNode;
        if (!curEl || !matchCompoundSelector(curEl, targetToken)) return false;
      } else {
        let p = curEl.parentNode;
        let found = null;
        while (p) {
          if (matchCompoundSelector(p, targetToken)) {
            found = p;
            break;
          }
          p = p.parentNode;
        }
        if (!found) return false;
        curEl = found;
      }
    }
    return true;
  }

  function splitSelectorList(sel) {
    const parts = [];
    let cur = "";
    let depth = 0;
    let quote = null;
    for (let i = 0; i < sel.length; i++) {
      const ch = sel[i];
      if (quote) {
        cur += ch;
        if (ch === quote) quote = null;
      } else if (ch === '"' || ch === "'") {
        quote = ch;
        cur += ch;
      } else if (ch === "[" || ch === "(") {
        depth++;
        cur += ch;
      } else if (ch === "]" || ch === ")") {
        depth = Math.max(0, depth - 1);
        cur += ch;
      } else if (ch === "," && depth === 0) {
        if (cur.trim()) parts.push(cur.trim());
        cur = "";
      } else {
        cur += ch;
      }
    }
    if (cur.trim()) parts.push(cur.trim());
    return parts;
  }

  function matchSelector(el, sel) {
    const list = splitSelectorList(String(sel || ""));
    for (const s of list) {
      if (matchSingleSelector(el, s)) return true;
    }
    return false;
  }

  const VOID_TAGS = new Set(["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]);

  function parseHtmlInto(parent, html) {
    const src = String(html || "");
    const stack = [parent];
    const tokenRe = /<!--[\s\S]*?-->|<\/([a-zA-Z0-9-]+)\s*>|<([a-zA-Z0-9-]+)((?:\s+[^>"']*(?:"[^"]*"|'[^']*')?)*)\s*(\/?)>|([^<]+)/g;
    let m;
    let nodeCount = 0;
    while ((m = tokenRe.exec(src)) !== null && nodeCount < 256) {
      const cur = stack[stack.length - 1];
      if (m[1]) {
        // Closing tag
        const closeTag = m[1].toUpperCase();
        for (let i = stack.length - 1; i >= 1; i--) {
          if (stack[i].tagName === closeTag) {
            stack.length = i;
            break;
          }
        }
      } else if (m[2]) {
        // Opening tag
        const tagLower = m[2].toLowerCase();
        const attrsStr = m[3] || "";
        const selfClosing = m[4] === "/" || VOID_TAGS.has(tagLower);
        const el = new VirtualElement(tagLower);
        applyAttrs(el, attrsStr);
        cur._appendRaw(el);
        nodeCount++;
        if (!selfClosing) {
          stack.push(el);
        }
      } else if (m[5]) {
        const text = decodeEntities(m[5]);
        if (text.trim().length > 0) {
          if (cur.tagName === "TEXTAREA") {
            cur.value += text;
          } else if (cur.children.length === 0) {
            cur._text = (cur._text ? cur._text + " " : "") + text.trim();
          } else {
            const tn = new VirtualElement("#text");
            tn._text = text.trim();
            cur._appendRaw(tn);
          }
        }
      }
    }
  }

  function isUnderAnchor(node, anchor) {
    let cur = node;
    while (cur) {
      if (cur === anchor) return true;
      cur = cur.parentNode;
    }
    return false;
  }

  class VirtualElement extends EventTarget {
    constructor(tagName) {
      super();
      this._vid = nextVirtualNodeId++;
      virtualNodesById.set(this._vid, this);
      this.tagName = String(tagName || "DIV").toUpperCase();
      this.nodeName = this.tagName;
      this.nodeType = this.tagName === "#TEXT" ? 3 : 1;
      this.id = "";
      this.classList = new ClassList(this);
      this.style = createStyleObject(this);
      this.dataset = {};
      this.attributes = new Map();
      this.children = [];
      this.parentNode = null;
      this._text = "";
      this.value = "";
      this.checked = false;
      this.type = "";
      this.disabled = false;
      this.hidden = false;
      this.placeholder = "";
      this.min = "";
      this.max = "";
      this.step = "";
      this.href = "";
      this.src = "";
      this.title = "";
      this.onclick = null;
      this.onchange = null;
      this.oninput = null;
      this.onkeydown = null;
    }
    get parentElement() { return this.parentNode; }
    get childNodes() { return this.children; }
    get firstChild() { return this.children[0] || null; }
    get lastChild() { return this.children[this.children.length - 1] || null; }
    get firstElementChild() { return this.children.find((c) => c.nodeType === 1) || null; }
    get nextSibling() {
      if (!this.parentNode) return null;
      const idx = this.parentNode.children.indexOf(this);
      return idx >= 0 && idx + 1 < this.parentNode.children.length ? this.parentNode.children[idx + 1] : null;
    }
    get className() { return this.classList.toString(); }
    set className(val) {
      this.classList._syncFromString(val);
      this.attributes.set("class", this.classList.toString());
      notifyObservers(this, "attributes", { attributeName: "class" });
    }
    get textContent() {
      if (this.tagName === "TEXTAREA") return this.value;
      if (this.children.length === 0) return this._text;
      const parts = [];
      if (this._text) parts.push(this._text);
      for (const c of this.children) {
        const ct = c.textContent;
        if (ct) parts.push(ct);
      }
      return parts.join(" ").trim();
    }
    set textContent(v) {
      const str = String(v ?? "");
      if (this.tagName === "TEXTAREA") {
        this.value = str;
      } else {
        for (const c of this.children) pruneDetachedVirtualSubtree(c);
        this._text = str;
        this.children = [];
      }
      notifyObservers(this, "characterData");
      this._maybeSyncSemanticAnchor();
    }
    get innerText() { return this.textContent; }
    set innerText(v) { this.textContent = v; }
    get innerHTML() { return this._rawHtml || this.textContent; }
    set innerHTML(html) {
      this._rawHtml = String(html ?? "");
      for (const c of this.children) pruneDetachedVirtualSubtree(c);
      this.children = [];
      this._text = "";
      if (this.tagName === "STYLE") {
        this._text = this._rawHtml;
      } else if (this._rawHtml.includes("<")) {
        parseHtmlInto(this, this._rawHtml);
      } else {
        this._text = decodeEntities(this._rawHtml);
      }
      notifyObservers(this, "childList");
      this._maybeSyncSemanticAnchor();
    }
    _appendRaw(child) {
      child.parentNode = this;
      this.children.push(child);
    }
    _maybeSyncSemanticAnchor() {
      if (
        (typeof semanticVolumeBar !== "undefined" && isUnderAnchor(this, semanticVolumeBar)) ||
        (typeof semanticExtraControls !== "undefined" && isUnderAnchor(this, semanticExtraControls)) ||
        (typeof semanticQueuePanel !== "undefined" && isUnderAnchor(this, semanticQueuePanel))
      ) {
        scheduleSemanticUiSync();
      }
    }
    setAttribute(name, value) {
      const k = String(name).toLowerCase();
      const v = String(value);
      this.attributes.set(k, v);
      if (k === "id") this.id = v;
      else if (k === "class") this.classList._syncFromString(v);
      else if (k === "type") this.type = v;
      else if (k === "value") this.value = v;
      else if (k === "placeholder") this.placeholder = v;
      else if (k === "min") this.min = v;
      else if (k === "max") this.max = v;
      else if (k === "step") this.step = v;
      else if (k === "href") this.href = v;
      else if (k === "src") this.src = v;
      else if (k === "title") this.title = v;
      else if (k === "style") this.style.cssText = v;
      else if (k === "checked") this.checked = v !== "false";
      else if (k === "disabled") this.disabled = v !== "false";
      else if (k === "hidden") this.hidden = v !== "false";
      else if (k.startsWith("data-")) {
        const camel = k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
        this.dataset[camel] = v;
      }
      notifyObservers(this, "attributes", { attributeName: k });
    }
    getAttribute(name) {
      const k = String(name).toLowerCase();
      if (k === "id") return this.id || null;
      if (k === "class") return this.classList.toString() || null;
      const v = this.attributes.get(k);
      return v === undefined ? null : v;
    }
    hasAttribute(name) { return this.getAttribute(name) !== null; }
    removeAttribute(name) {
      const k = String(name).toLowerCase();
      this.attributes.delete(k);
      if (k === "disabled") this.disabled = false;
      if (k === "hidden") this.hidden = false;
      if (k === "checked") this.checked = false;
      notifyObservers(this, "attributes", { attributeName: k });
    }
    appendChild(child) {
      if (child && typeof child === "object") {
        if (child.tagName === "#FRAGMENT") {
          for (const fc of child.children.slice()) this.appendChild(fc);
          return child;
        }
        if (child.parentNode && child.parentNode.removeChild) child.parentNode.removeChild(child);
        child.parentNode = this;
        this.children.push(child);
        notifyObservers(this, "childList", { addedNodes: [child] });
        this._maybeSyncSemanticAnchor();
      } else if (child !== undefined && child !== null) {
        const span = new VirtualElement("span");
        span._text = String(child);
        span.parentNode = this;
        this.children.push(span);
        notifyObservers(this, "childList", { addedNodes: [span] });
        this._maybeSyncSemanticAnchor();
      }
      return child;
    }
    insertBefore(newNode, refNode) {
      if (!newNode || typeof newNode !== "object") return newNode;
      if (newNode.parentNode && newNode.parentNode.removeChild) newNode.parentNode.removeChild(newNode);
      const idx = refNode ? this.children.indexOf(refNode) : -1;
      newNode.parentNode = this;
      if (idx >= 0) this.children.splice(idx, 0, newNode);
      else this.children.push(newNode);
      notifyObservers(this, "childList", { addedNodes: [newNode] });
      this._maybeSyncSemanticAnchor();
      return newNode;
    }
    insertAdjacentElement(pos, el) {
      if (pos === "beforeend") return this.appendChild(el);
      if (pos === "afterbegin") { this.prepend(el); return el; }
      if (pos === "beforebegin" && this.parentNode) return this.parentNode.insertBefore(el, this);
      if (pos === "afterend" && this.parentNode) return this.parentNode.insertBefore(el, this.nextSibling);
      return el;
    }
    insertAdjacentHTML(pos, html) {
      const frag = new VirtualElement("#fragment");
      parseHtmlInto(frag, html);
      for (const c of frag.children.slice()) this.insertAdjacentElement(pos, c);
    }
    append(...nodes) { for (const n of nodes) this.appendChild(n); }
    prepend(...nodes) {
      for (let i = nodes.length - 1; i >= 0; i--) {
        const n = nodes[i];
        if (n && typeof n === "object") {
          if (n.parentNode && n.parentNode.removeChild) n.parentNode.removeChild(n);
          n.parentNode = this;
          this.children.unshift(n);
        }
      }
      notifyObservers(this, "childList");
      this._maybeSyncSemanticAnchor();
    }
    removeChild(child) {
      const idx = this.children.indexOf(child);
      if (idx >= 0) {
        this.children.splice(idx, 1);
        child.parentNode = null;
        pruneDetachedVirtualSubtree(child);
        notifyObservers(this, "childList", { removedNodes: [child] });
        this._maybeSyncSemanticAnchor();
      }
      return child;
    }
    remove() { if (this.parentNode) this.parentNode.removeChild(this); }
    contains(other) {
      if (other === this) return true;
      return this.children.some((c) => c.contains && c.contains(other));
    }
    matches(sel) { return matchSelector(this, sel); }
    closest(sel) {
      let cur = this;
      while (cur) {
        if (matchSelector(cur, sel)) return cur;
        cur = cur.parentNode;
      }
      return null;
    }
    querySelector(sel) {
      const all = this.querySelectorAll(sel);
      return all.length ? all[0] : null;
    }
    querySelectorAll(sel) {
      const out = [];
      const walk = (node) => {
        for (const c of node.children) {
          if (matchSelector(c, sel)) out.push(c);
          walk(c);
        }
      };
      walk(this);
      return out;
    }
    getElementById(id) { return this.querySelector(`#${id}`); }
    getElementsByClassName(cls) { return this.querySelectorAll(`.${cls}`); }
    getElementsByTagName(tag) { return this.querySelectorAll(String(tag)); }
    getBoundingClientRect() { return { top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, x: 0, y: 0 }; }
    focus() {}
    blur() {}
    click() {
      if (this.disabled) return;
      const ev = new Event("click", { bubbles: true, cancelable: true });
      ev.target = this;
      if (typeof this.onclick === "function") this.onclick(ev);
      this.dispatchEvent(ev);
    }
  }

  function applyAttrs(el, attrsStr) {
    const attrRe = /([a-zA-Z0-9_:-]+)\s*(?:=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
    let m;
    while ((m = attrRe.exec(attrsStr)) !== null) {
      const key = m[1];
      const val = m[2] ?? m[3] ?? m[4] ?? "true";
      el.setAttribute(key, decodeEntities(val));
    }
  }

  function serializeVirtualTree(root) {
    const widgets = [];
    const visit = (node) => {
      if (!node || node.hidden || node.style.display === "none") return;
      const tag = node.tagName;
      if (tag === "STYLE" || tag === "SCRIPT" || tag === "SVG") return;

      // Pair `.setting-row` (<label> + <button class="switch|reset">) used by trashbin.js etc.
      if (node.classList && node.classList.contains("setting-row")) {
        const labelEl = node.querySelector("label");
        const labelText = labelEl ? labelEl.textContent.trim() : "";
        const sw = node.querySelector("button.switch");
        if (sw) {
          widgets.push({
            kind: "checkbox",
            node_id: sw._vid,
            label: labelText || sw.textContent.trim() || "Toggle",
            checked: !sw.classList.contains("disabled"),
            disabled: Boolean(sw.disabled),
          });
          return;
        }
        const btn = node.querySelector("button");
        if (btn) {
          if (labelText) widgets.push({ kind: "paragraph", node_id: labelEl._vid, text: labelText });
          widgets.push({
            kind: "button",
            node_id: btn._vid,
            label: btn.textContent.trim() || "Action",
            disabled: Boolean(btn.disabled),
          });
          return;
        }
      }

      // Tabular grids: <table> or `.stats-table` (e.g. songstats.js)
      if (tag === "TABLE" || (node.classList && node.classList.contains("stats-table"))) {
        const rows = [];
        const rowEls = tag === "TABLE" ? node.querySelectorAll("tr") : node.querySelectorAll(".stats-row");
        for (const r of rowEls) {
          const cellEls = tag === "TABLE"
            ? r.children.filter((c) => c.tagName === "TD" || c.tagName === "TH")
            : r.querySelectorAll(".stats-cell");
          const cells = cellEls.length > 0
            ? cellEls.map((c) => c.textContent.trim())
            : r.children.map((c) => c.textContent.trim()).filter(Boolean);
          if (cells.length > 0) rows.push(cells);
        }
        if (rows.length > 0) {
          widgets.push({ kind: "table", node_id: node._vid, rows });
          return;
        }
      }

      if (tag === "H1" || tag === "H2" || tag === "H3" || tag === "H4") {
        const t = node.textContent.trim();
        if (t) widgets.push({ kind: "heading", node_id: node._vid, text: t });
        return;
      }
      if (tag === "P" || tag === "LABEL") {
        const hasInteractive = node.children.some((c) =>
          ["BUTTON", "INPUT", "SELECT", "TEXTAREA"].includes(c.tagName)
        );
        const t = node._text ? node._text.trim() : (!hasInteractive ? node.textContent.trim() : "");
        if (t) widgets.push({ kind: "paragraph", node_id: node._vid, text: t });
        for (const c of node.children) visit(c);
        return;
      }
      if (tag === "TEXTAREA") {
        widgets.push({
          kind: "text_input",
          node_id: node._vid,
          label: node.placeholder || node.id || "",
          value: String(node.value ?? ""),
          placeholder: String(node.placeholder ?? ""),
          multiline: true,
        });
        return;
      }
      if (tag === "BUTTON") {
        const isSwitch = node.classList.contains("switch");
        if (isSwitch) {
          widgets.push({
            kind: "checkbox",
            node_id: node._vid,
            label: node.textContent.trim() || "Toggle",
            checked: !node.classList.contains("disabled"),
            disabled: Boolean(node.disabled),
          });
        } else {
          widgets.push({
            kind: "button",
            node_id: node._vid,
            label: node.textContent.trim() || "Action",
            disabled: Boolean(node.disabled),
          });
        }
        return;
      }
      if (tag === "INPUT") {
        const typ = (node.type || "text").toLowerCase();
        if (typ === "checkbox") {
          widgets.push({
            kind: "checkbox",
            node_id: node._vid,
            label: node.placeholder || node.id || "Option",
            checked: Boolean(node.checked),
            disabled: Boolean(node.disabled),
          });
        } else if (typ === "range" || typ === "number") {
          widgets.push({
            kind: "slider",
            node_id: node._vid,
            label: node.placeholder || node.id || "Value",
            value: Number(node.value) || 0,
            min: node.min !== "" ? Number(node.min) : 0,
            max: node.max !== "" ? Number(node.max) : 100,
            step: node.step !== "" ? Number(node.step) : 1,
          });
        } else {
          widgets.push({
            kind: "text_input",
            node_id: node._vid,
            label: node.placeholder || node.id || "",
            value: String(node.value ?? ""),
            placeholder: String(node.placeholder ?? ""),
            multiline: false,
          });
        }
        return;
      }
      if (tag === "SELECT") {
        const options = node.children
          .filter((c) => c.tagName === "OPTION")
          .map((c) => ({ value: String(c.value || c.textContent), label: c.textContent.trim() }));
        widgets.push({
          kind: "select",
          node_id: node._vid,
          label: node.id || "Select",
          value: String(node.value || (options[0] ? options[0].value : "")),
          options,
        });
        return;
      }
      if (node.children.length > 0) {
        if (node._text && node._text.trim()) {
          widgets.push({ kind: "paragraph", node_id: node._vid, text: node._text.trim() });
        }
        for (const c of node.children) visit(c);
      } else {
        const t = node.textContent.trim();
        if (t) widgets.push({ kind: "paragraph", node_id: node._vid, text: t });
      }
    };
    visit(root);
    return widgets;
  }

  // Root virtual tree + semantic native UI anchors
  const virtualHead = new VirtualElement("head");
  const virtualBody = new VirtualElement("body");
  const virtualDocEl = new VirtualElement("html");
  virtualDocEl._appendRaw(virtualHead);
  virtualDocEl._appendRaw(virtualBody);

  // Semantic transport anchors (click events dispatched from native App actions)
  const semanticTransport = new VirtualElement("div");
  semanticTransport.classList._syncFromString("player-controls__buttons");
  const semanticSkipBack = new VirtualElement("button");
  semanticSkipBack.setAttribute("data-testid", "control-button-skip-back");
  semanticSkipBack.classList._syncFromString("main-skipBackButton-button");
  const semanticPlayPause = new VirtualElement("button");
  semanticPlayPause.setAttribute("data-testid", "control-button-playpause");
  semanticPlayPause.classList._syncFromString("main-playPauseButton-button");
  const semanticSkipForward = new VirtualElement("button");
  semanticSkipForward.setAttribute("data-testid", "control-button-skip-forward");
  semanticSkipForward.classList._syncFromString("main-skipForwardButton-button");
  semanticTransport._appendRaw(semanticSkipBack);
  semanticTransport._appendRaw(semanticPlayPause);
  semanticTransport._appendRaw(semanticSkipForward);
  virtualBody._appendRaw(semanticTransport);

  // Semantic volume bar & extra controls anchors (volumePercentage.js -> native playbar status)
  const semanticExtraControls = new VirtualElement("div");
  semanticExtraControls.classList._syncFromString("main-nowPlayingBar-extraControls");
  const semanticVolumeBar = new VirtualElement("div");
  semanticVolumeBar.classList._syncFromString("main-nowPlayingBar-volumeBar volume-bar");
  semanticExtraControls._appendRaw(semanticVolumeBar);
  virtualBody._appendRaw(semanticExtraControls);

  // Semantic queue panel anchor (QueueTime.js -> native queue header badge)
  const semanticQueuePanel = new VirtualElement("div");
  semanticQueuePanel.id = "queue-panel";
  semanticQueuePanel.classList._syncFromString("main-queue-queue");
  const semanticQueueHeading = new VirtualElement("h1");
  semanticQueuePanel._appendRaw(semanticQueueHeading);
  virtualBody._appendRaw(semanticQueuePanel);

  // Active PopupModal mount slot so `document.getElementById` inside modal callbacks resolves
  const activeModalSlot = new VirtualElement("div");
  activeModalSlot.id = "spotifast-active-modal";
  virtualBody._appendRaw(activeModalSlot);

  // Reflected theme CSS variables for `document.styleSheets` (formatColors.js)
  const themeStyleVars = new Map([
    ["--spice-text", "#f2f4f6"],
    ["--spice-subtext", "#a9b1bc"],
    ["--spice-main", "#0f1114"],
    ["--spice-sidebar", "#15181c"],
    ["--spice-player", "#15181c"],
    ["--spice-card", "#1d2127"],
    ["--spice-shadow", "#000000"],
    ["--spice-selected-row", "#262b33"],
    ["--spice-button", "#1ed760"],
    ["--spice-button-active", "#3ce87a"],
    ["--spice-button-disabled", "#6e7784"],
    ["--spice-tab-active", "#2f353f"],
    ["--spice-notification", "#1d2127"],
    ["--spice-notification-error", "#f5717f"],
    ["--spice-misc", "#2a3038"],
  ]);

  const themeRootStyle = {
    getPropertyValue: (name) => themeStyleVars.get(String(name || "").trim()) || "",
    get cssText() {
      return Array.from(themeStyleVars.entries()).map(([k, v]) => `${k}: ${v};`).join(" ");
    },
    get length() { return themeStyleVars.size; },
    item(i) { return Array.from(themeStyleVars.keys())[i] || ""; },
    [Symbol.iterator]() { return themeStyleVars.keys(); },
  };
  const themeRootRule = {
    selectorText: ":root",
    style: themeRootStyle,
    get cssText() {
      return `:root { ${themeRootStyle.cssText} }`;
    },
  };
  const themeStyleSheet = {
    href: "https://xpui.app.spotify.com/colors.css",
    cssRules: [themeRootRule],
    rules: [themeRootRule],
  };

  function computePlaybarStatusText() {
    const collect = (anchor) => {
      const parts = [];
      for (const c of anchor.children) {
        if (c === semanticVolumeBar) continue;
        const t = c.textContent.trim();
        if (t) parts.push(t);
      }
      return parts.join(" ").trim();
    };
    const volText = collect(semanticVolumeBar);
    if (volText) return volText.slice(0, 40);
    const extraText = collect(semanticExtraControls);
    return extraText ? extraText.slice(0, 40) : null;
  }

  function computeQueueHeaderBadge() {
    const cssVar = virtualDocEl.style.getPropertyValue("--queue-remaining")
      .replace(/^["']|["']$/g, "")
      .trim();
    if (cssVar) return cssVar.slice(0, 48);
    const parts = [];
    for (const c of semanticQueuePanel.children) {
      if (c === semanticQueueHeading) {
        const ht = c.textContent.trim();
        if (ht) parts.push(ht);
      } else {
        const t = c.textContent.trim();
        if (t) parts.push(t);
      }
    }
    const joined = parts.join(" ").trim();
    return joined ? joined.slice(0, 48) : null;
  }

  global.HTMLElement = VirtualElement;
  global.Element = VirtualElement;
  global.Node = VirtualElement;

  // Bounded MutationObserver operating on the semantic virtual DOM
  global.MutationObserver = class MutationObserver {
    constructor(cb) {
      this._cb = typeof cb === "function" ? cb : () => {};
      this._targets = [];
      this._records = [];
      this._scheduled = false;
    }
    observe(target, options = {}) {
      if (!target || typeof target !== "object") return;
      if (activeObservers.size >= 64 && !activeObservers.has(this)) {
        host.diag("observer_limit", "Maximum MutationObserver limit (64) reached");
        return;
      }
      this._targets.push({ target, options });
      activeObservers.add(this);
    }
    disconnect() {
      this._targets = [];
      this._records = [];
      activeObservers.delete(this);
    }
    takeRecords() {
      const out = this._records.slice();
      this._records.length = 0;
      return out;
    }
    _enqueue(node, type, detail) {
      let matched = false;
      for (const { target, options } of this._targets) {
        if (type === "childList" && !options.childList) continue;
        if (type === "attributes" && !options.attributes) continue;
        if (type === "characterData" && !options.characterData) continue;
        if (node === target || (options.subtree && target.contains && target.contains(node))) {
          matched = true;
          break;
        }
      }
      if (!matched) return;
      if (this._records.length < 32) {
        this._records.push({
          type,
          target: node,
          addedNodes: detail.addedNodes || [],
          removedNodes: detail.removedNodes || [],
          attributeName: detail.attributeName || null,
        });
      }
      if (!this._scheduled) {
        this._scheduled = true;
        global.queueMicrotask(() => {
          this._scheduled = false;
          const recs = this.takeRecords();
          if (recs.length > 0) {
            try { this._cb(recs, this); } catch (e) { console.error("MutationObserver error:", e); }
          }
        });
      }
    }
  };

  global.getComputedStyle = function (el) {
    if (el === virtualDocEl || el === virtualBody) return themeRootStyle;
    return el && el.style ? el.style : createStyleObject(null);
  };

  global.document = {
    head: virtualHead,
    body: virtualBody,
    documentElement: virtualDocEl,
    readyState: "complete",
    styleSheets: [themeStyleSheet],
    createElement(tag) {
      const el = new VirtualElement(tag);
      if (String(tag).toLowerCase() === "style") {
        host.diag("dom_css_ignored", "Extension created <style> element (arbitrary CSS not applied to native egui UI)");
      }
      return el;
    },
    createTextNode(text) {
      const el = new VirtualElement("#text");
      el._text = String(text ?? "");
      return el;
    },
    createDocumentFragment() { return new VirtualElement("#fragment"); },
    querySelector(sel) {
      const s = String(sel || "");
      if (s === ":root" || s === "html") return virtualDocEl;
      if (s === "body") return virtualBody;
      if (s === "head") return virtualHead;
      const found = virtualBody.querySelector(s) || virtualHead.querySelector(s);
      if (found) return found;
      host.diag("missing_dom_selector", s);
      return null;
    },
    querySelectorAll(sel) {
      const s = String(sel || "");
      const found = [...virtualBody.querySelectorAll(s), ...virtualHead.querySelectorAll(s)];
      if (found.length) return found;
      host.diag("missing_dom_selector", s);
      return [];
    },
    getElementById(id) {
      return this.querySelector(`#${id}`);
    },
    getElementsByClassName(cls) {
      return this.querySelectorAll(`.${cls}`);
    },
    getElementsByTagName(tag) {
      return this.querySelectorAll(String(tag));
    },
    addEventListener: global.addEventListener,
    removeEventListener: global.removeEventListener,
  };

  // ---------------------------------------------------------------------------
  // Spicetify Compatibility Namespace
  // ---------------------------------------------------------------------------
  const Spicetify = {};
  global.Spicetify = Spicetify;

  // 1. Spicetify.Events (webpackLoaded / platformLoaded)
  class ReadinessEvent {
    constructor() { this._fired = true; }
    on(cb) {
      if (typeof cb === "function") {
        Promise.resolve().then(() => {
          try { cb(); } catch (e) { console.error("Spicetify.Events callback error:", e); }
        });
      }
    }
  }
  Spicetify.Events = {
    webpackLoaded: new ReadinessEvent(),
    platformLoaded: new ReadinessEvent(),
  };

  // 2. Spicetify.Locale
  Spicetify.Locale = {
    _locale: host.locale,
    getLocale: () => host.locale,
    get: (key) => String(key),
    formatDate: (d) => new Date(d).toLocaleDateString(),
    formatNumber: (n) => String(n),
  };

  // 3. Spicetify.SVGIcons (standard icon identifiers mapped by native egui renderer)
  const SVG_ICON_NAMES = [
    "addToPlaylist", "addToQueue", "album", "artist", "block", "brightness", "check",
    "chevron-left", "chevron-right", "clock", "copy", "create", "credits", "download",
    "edit", "enhance", "exclamation-circle", "external-link", "follow", "fullscreen",
    "goToAlbum", "goToArtist", "heart", "heart-active", "library", "lyrics", "menu",
    "minimize", "miniplayer", "minus", "more", "pause", "play", "playlist", "plus-alt",
    "plus2px", "podcasts", "queue", "radio", "repeat", "repeat-once", "search", "share",
    "shuffle", "skip-back", "skip-forward", "skipBack", "skipForward", "speaker",
    "spotify", "visualizer", "volume", "volume-off", "volumeHigh", "x",
  ];
  Spicetify.SVGIcons = {};
  for (const name of SVG_ICON_NAMES) {
    Spicetify.SVGIcons[name] = `<path data-icon="${name}"/>`;
  }

  // 4. Spicetify.Tippy / TippyProps safe tooltip shim
  Spicetify.Tippy = function (_el, props = {}) {
    let current = props.content || "";
    return {
      props,
      setContent(text) { current = String(text ?? ""); },
      getContent() { return current; },
      destroy() {},
      show() {},
      hide() {},
    };
  };
  Spicetify.TippyProps = { delay: [200, 0], animation: true };

  // 5. Spicetify.LocalStorage
  Spicetify.LocalStorage = {
    get: (key) => global.localStorage.getItem(key),
    set: (key, value) => global.localStorage.setItem(key, value),
    remove: (key) => global.localStorage.removeItem(key),
    clear: () => global.localStorage.clear(),
  };

  // 6. Spicetify.URI (complete parser, builder, predicates, base62 <-> hex)
  const URI_TYPE = {
    AD: "ad",
    ALBUM: "album",
    APPLICATION: "application",
    ARTIST: "artist",
    ARTIST_TOPLIST: "artist-toplist",
    AUDIO_FILE: "audiofile",
    COLLECTION: "collection",
    COLLECTION_ALBUM: "collection-album",
    COLLECTION_ARTIST: "collection-artist",
    COLLECTION_MISSING_ALBUM: "collection-missing-album",
    COLLECTION_TRACK_LIST: "collectiontracklist",
    CONCERT: "concert",
    CONTEXT_GROUP: "context-group",
    DAILY_MIX: "dailymix",
    EMPTY: "empty",
    EPISODE: "episode",
    FACEBOOK: "facebook",
    FOLDER: "folder",
    FOLLOWERS: "followers",
    FOLLOWING: "following",
    IMAGE: "image",
    INBOX: "inbox",
    INTERRUPTION: "interruption",
    LIBRARY: "library",
    LIVE: "live",
    LOCAL: "local",
    LOCAL_ALBUM: "local-album",
    LOCAL_ARTIST: "local-artist",
    MERCH: "merch",
    MERCHHUB: "merchhub",
    MOSAIC: "mosaic",
    PLAYLIST: "playlist",
    PLAYLIST_V2: "playlist-v2",
    PRERELEASE: "prerelease",
    PROFILE: "profile",
    PUBLISHED_ROOTLIST: "published-rootlist",
    RADIO: "radio",
    ROOTLIST: "rootlist",
    SEARCH: "search",
    SHOW: "show",
    SOCIAL_SESSION: "socialsession",
    SPECIAL: "special",
    STARRED: "starred",
    STATION: "station",
    TEMP_PLAYLIST: "temp-playlist",
    TOPLIST: "toplist",
    TRACK: "track",
    TRACKSET: "trackset",
    USER_TOPLIST: "user-toplist",
    USER_TOP_TRACKS: "user-top-tracks",
    UNKNOWN: "unknown",
    VIDEO: "video",
  };

  const BASE62 = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

  class URI {
    constructor(type, props = {}) {
      this.type = type || URI_TYPE.UNKNOWN;
      this.id = props.id || "";
      this.username = props.username;
      this.category = props.category;
      this.artist = props.artist;
      this.album = props.album;
      this.track = props.track;
      this.duration = props.duration;
      this.args = Array.isArray(props.args) ? props.args.slice() : [];
      this.query = props.query;
      this.anchor = props.anchor;
    }
    getType() { return this.type; }
    getID() { return this.id; }
    getBase62Id() { return this.id; }
    toURI() {
      if (this.type === URI_TYPE.LOCAL) {
        return `spotify:local:${encodeURIComponent(this.artist || "")}:${encodeURIComponent(this.album || "")}:${encodeURIComponent(this.track || "")}:${this.duration || 0}`;
      }
      if (this.type === URI_TYPE.PLAYLIST && this.username) {
        return `spotify:user:${this.username}:playlist:${this.id}`;
      }
      if (this.type === URI_TYPE.PLAYLIST_V2) {
        return `spotify:playlist:${this.id}`;
      }
      if (this.type === URI_TYPE.PROFILE) {
        return `spotify:user:${this.username || this.id}`;
      }
      if (this.type === URI_TYPE.COLLECTION) {
        return `spotify:user:${this.username || ""}:collection`;
      }
      return this.id ? `spotify:${this.type}:${this.id}` : `spotify:${this.type}`;
    }
    toString() { return this.toURI(); }
    toURLPath(leadingSlash = false) {
      let p = "";
      if (this.type === URI_TYPE.PLAYLIST_V2 || this.type === URI_TYPE.PLAYLIST) {
        p = `playlist/${this.id}`;
      } else if (this.type === URI_TYPE.PROFILE) {
        p = `user/${this.username || this.id}`;
      } else if (this.id) {
        p = `${this.type}/${this.id}`;
      } else {
        p = `${this.type}`;
      }
      return leadingSlash ? `/${p}` : p;
    }
    toURL() { return `https://open.spotify.com/${this.toURLPath(false)}`; }
    getPath() { return this.toURLPath(true); }
    clone() {
      return new URI(this.type, {
        id: this.id,
        username: this.username,
        category: this.category,
        artist: this.artist,
        album: this.album,
        track: this.track,
        duration: this.duration,
        args: this.args,
        query: this.query,
        anchor: this.anchor,
      });
    }

    static fromString(str) {
      if (!str || typeof str !== "string") return new URI(URI_TYPE.UNKNOWN);
      const trimmed = str.trim();
      if (trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
        try {
          const u = new URL(trimmed);
          const segs = u.pathname.split("/").filter(Boolean);
          // Strip locale/intl prefix like /intl-en/track/...
          if (segs[0] && segs[0].startsWith("intl-")) segs.shift();
          if (segs[0] === "user" && segs[2] === "playlist" && segs[3]) {
            return new URI(URI_TYPE.PLAYLIST, { username: segs[1], id: segs[3] });
          }
          if (segs[0] === "playlist" && segs[1]) {
            return new URI(URI_TYPE.PLAYLIST_V2, { id: segs[1] });
          }
          if (segs[0] === "user" && segs[1]) {
            return new URI(URI_TYPE.PROFILE, { username: segs[1], id: segs[1] });
          }
          if (segs.length >= 2) {
            return new URI(segs[0], { id: segs[1] });
          }
        } catch (_) {
          return new URI(URI_TYPE.UNKNOWN);
        }
      }
      if (!trimmed.startsWith("spotify:")) {
        return new URI(URI_TYPE.UNKNOWN, { id: trimmed });
      }
      const parts = trimmed.split(":");
      const kind = parts[1];
      if (kind === "local") {
        return new URI(URI_TYPE.LOCAL, {
          artist: decodeURIComponent(parts[2] || ""),
          album: decodeURIComponent(parts[3] || ""),
          track: decodeURIComponent(parts[4] || ""),
          duration: Number(parts[5] || 0),
          id: parts.slice(2).join(":"),
        });
      }
      if (kind === "user") {
        if (parts[3] === "playlist" && parts[4]) {
          return new URI(URI_TYPE.PLAYLIST, { username: parts[2], id: parts[4] });
        }
        if (parts[3] === "collection") {
          return new URI(URI_TYPE.COLLECTION, { username: parts[2], id: parts[4] || "" });
        }
        return new URI(URI_TYPE.PROFILE, { username: parts[2], id: parts[2] || "" });
      }
      if (kind === "playlist") {
        return new URI(URI_TYPE.PLAYLIST_V2, { id: parts[2] || "" });
      }
      return new URI(kind || URI_TYPE.UNKNOWN, { id: parts[2] || "", args: parts.slice(3) });
    }

    static from(input) {
      if (input instanceof URI) return input.clone();
      if (typeof input === "string") return URI.fromString(input);
      if (input && typeof input === "object" && typeof input.uri === "string") {
        return URI.fromString(input.uri);
      }
      return null;
    }

    static isType(input, expected) {
      const u = URI.from(input);
      return Boolean(u && u.type === expected);
    }
    static isTrack(i) { return URI.isType(i, URI_TYPE.TRACK); }
    static isAlbum(i) { return URI.isType(i, URI_TYPE.ALBUM); }
    static isArtist(i) { return URI.isType(i, URI_TYPE.ARTIST); }
    static isPlaylistV1(i) { return URI.isType(i, URI_TYPE.PLAYLIST); }
    static isPlaylistV2(i) { return URI.isType(i, URI_TYPE.PLAYLIST_V2); }
    static isPlaylistV1OrV2(i) { return URI.isPlaylistV1(i) || URI.isPlaylistV2(i); }
    static isEpisode(i) { return URI.isType(i, URI_TYPE.EPISODE); }
    static isShow(i) { return URI.isType(i, URI_TYPE.SHOW); }
    static isLocalTrack(i) { return URI.isType(i, URI_TYPE.LOCAL); }
    static isProfile(i) { return URI.isType(i, URI_TYPE.PROFILE); }
    static isCollection(i) { return URI.isType(i, URI_TYPE.COLLECTION); }
    static isURL(i) { return typeof i === "string" && /^https?:\/\//i.test(i.trim()); }

    static idToHex(id) {
      let acc = 0n;
      for (const ch of String(id)) {
        const idx = BASE62.indexOf(ch);
        if (idx < 0) throw new Error(`Invalid base62 character '${ch}'`);
        acc = acc * 62n + BigInt(idx);
      }
      return acc.toString(16).padStart(32, "0");
    }
    static hexToId(hex) {
      let acc = BigInt("0x" + String(hex).replace(/^0x/i, ""));
      if (acc === 0n) return "0".repeat(22);
      let out = "";
      while (acc > 0n) {
        out = BASE62[Number(acc % 62n)] + out;
        acc /= 62n;
      }
      return out.padStart(22, "0");
    }
  }
  URI.Type = URI_TYPE;
  Spicetify.URI = URI;

  // 7. Spicetify.Player & Spicetify.Queue
  let playerState = {
    timestamp: Date.now(),
    context: { uri: "", url: "", metadata: { "player.arch": "spotifast-native" } },
    index: { pageURI: null, pageIndex: 0, itemIndex: 0 },
    item: null,
    track: null, // Legacy alias kept in sync with `.item`
    shuffle: false,
    smartShuffle: false,
    repeat: 0,
    speed: 1.0,
    positionAsOfTimestamp: 0,
    duration: 0,
    hasContext: false,
    isPaused: true,
    isBuffering: false,
    restrictions: {
      canPause: true,
      canResume: true,
      canSeek: true,
      canSkipPrevious: true,
      canSkipNext: true,
      canToggleRepeatContext: true,
      canToggleRepeatTrack: true,
      canToggleShuffle: true,
    },
    previousItems: [],
    nextItems: [],
    playbackQuality: { bitrateLevel: 3, strategy: 0, targetBitrateLevel: 3, targetBitrateAvailable: true, hifiStatus: 0 },
    playbackId: "spotifast",
    sessionId: "spotifast",
  };
  let currentVolume = 0.7;
  let currentMuted = false;

  const originEvents = new EventTarget();
  const origAddEv = originEvents.addEventListener.bind(originEvents);
  originEvents.addEventListener = (t, cb) => {
    origAddEv(t, cb);
    if (t === "update") scheduleSemanticUiSync();
  };
  originEvents.addListener = (t, cb) => originEvents.addEventListener(t, cb);
  originEvents.removeListener = (t, cb) => originEvents.removeEventListener(t, cb);

  const playerEventListeners = {};

  function sendPlayer(action, payload = {}) {
    host.playerCommand(JSON.stringify({ action, ...payload }));
  }

  const playerOrigin = {
    get _state() { return playerState; },
    _events: originEvents,
    seekTo(ms) {
      const target = Math.max(0, Math.round(Number(ms) || 0));
      playerState.positionAsOfTimestamp = target;
      playerState.timestamp = Date.now();
      sendPlayer("seek", { position_ms: target });
    },
    seekForward(ms = 15000) {
      const target = Math.min(playerState.duration || Number.MAX_SAFE_INTEGER, Spicetify.Player.getProgress() + Number(ms));
      playerOrigin.seekTo(target);
    },
    seekBackward(ms = 15000) {
      const target = Math.max(0, Spicetify.Player.getProgress() - Number(ms));
      playerOrigin.seekTo(target);
    },
    skipToNext() { sendPlayer("next"); },
    skipToPrevious() { sendPlayer("previous"); },
    pause() {
      playerState.isPaused = true;
      sendPlayer("pause");
    },
    resume() {
      playerState.isPaused = false;
      playerState.timestamp = Date.now();
      sendPlayer("play");
    },
    play(target) {
      const uri = typeof target === "string" ? target : (target && target.uri ? String(target.uri) : "");
      if (uri) sendPlayer("play_uri", { uri });
      return Promise.resolve();
    },
    setShuffle(enabled) {
      playerState.shuffle = Boolean(enabled);
      sendPlayer("set_shuffle", { enabled: Boolean(enabled) });
    },
    setRepeat(mode) {
      const m = Number(mode) % 3;
      playerState.repeat = m;
      sendPlayer("set_repeat", { mode: m });
    },
    _queue: {
      addToQueue(tracks) {
        const uris = (Array.isArray(tracks) ? tracks : [tracks])
          .map((t) => (typeof t === "string" ? t : t && t.uri))
          .filter(Boolean);
        sendPlayer("add_to_queue", { uris });
        return Promise.resolve();
      },
      removeFromQueue(tracks) {
        const uris = (Array.isArray(tracks) ? tracks : [tracks])
          .map((t) => (typeof t === "string" ? t : t && t.uri))
          .filter(Boolean);
        if (uris.length > 0) sendPlayer("remove_from_queue", { uris });
        return Promise.resolve();
      },
    },
  };

  Spicetify.Player = {
    origin: playerOrigin,
    eventListeners: playerEventListeners,
    get data() {
      return playerState.item ? playerState : null;
    },
    set data(val) {
      if (val && typeof val === "object") {
        playerState = val;
        if (playerState.item && !playerState.track) playerState.track = playerState.item;
      }
    },
    addEventListener(type, callback) {
      if (typeof callback !== "function") return;
      if (!(type in playerEventListeners)) playerEventListeners[type] = [];
      playerEventListeners[type].push(callback);
      if (type === "onprogress") scheduleSemanticUiSync();
    },
    removeEventListener(type, callback) {
      const stack = playerEventListeners[type];
      if (!stack) return;
      const idx = stack.indexOf(callback);
      if (idx >= 0) stack.splice(idx, 1);
    },
    dispatchEvent(event) {
      const stack = playerEventListeners[event.type];
      if (!stack) return true;
      for (const cb of stack.slice()) {
        if (typeof cb === "function") {
          try { cb(event); } catch (e) { console.error(`Player event '${event.type}' error:`, e); }
        }
      }
      return !event.defaultPrevented;
    },
    seek(p) {
      const num = Number(p);
      if (Number.isNaN(num)) return;
      const ms = !Number.isInteger(num) && num >= 0 && num <= 1
        ? Math.round(num * (playerState.duration || 0))
        : Math.round(num);
      playerOrigin.seekTo(ms);
    },
    getProgress() {
      const elapsed = playerState.isPaused ? 0 : Math.max(0, Date.now() - playerState.timestamp);
      const pos = playerState.positionAsOfTimestamp + elapsed;
      return playerState.duration > 0 ? Math.min(pos, playerState.duration) : pos;
    },
    getProgressPercent() {
      return playerState.duration > 0 ? Spicetify.Player.getProgress() / playerState.duration : 0;
    },
    getDuration() { return playerState.duration || 0; },
    getVolume() { return currentMuted ? 0 : currentVolume; },
    setVolume(v) {
      const clamped = Math.max(0, Math.min(1, Number(v) || 0));
      currentVolume = clamped;
      currentMuted = clamped === 0;
      sendPlayer("set_volume", { volume: clamped });
    },
    increaseVolume() { Spicetify.Player.setVolume(Math.min(1, currentVolume + 0.05)); },
    decreaseVolume() { Spicetify.Player.setVolume(Math.max(0, currentVolume - 0.05)); },
    getMute() { return currentMuted || currentVolume === 0; },
    setMute(state) {
      currentMuted = Boolean(state);
      sendPlayer("set_mute", { muted: currentMuted });
    },
    toggleMute() { Spicetify.Player.setMute(!Spicetify.Player.getMute()); },
    play() { playerOrigin.resume(); },
    pause() { playerOrigin.pause(); },
    togglePlay() {
      if (Spicetify.Player.isPlaying()) Spicetify.Player.pause();
      else Spicetify.Player.play();
    },
    isPlaying() { return !playerState.isPaused; },
    next() { playerOrigin.skipToNext(); },
    back() { playerOrigin.skipToPrevious(); },
    playUri(uri, context = {}, options = {}) {
      return playerOrigin.play({ uri }, context, options);
    },
    skipForward(amount = 15000) { playerOrigin.seekForward(amount); },
    skipBack(amount = 15000) { playerOrigin.seekBackward(amount); },
    getShuffle() { return Boolean(playerState.shuffle); },
    setShuffle(b) { playerOrigin.setShuffle(b); },
    toggleShuffle() { playerOrigin.setShuffle(!playerState.shuffle); },
    getRepeat() { return Number(playerState.repeat) || 0; },
    setRepeat(r) { playerOrigin.setRepeat(r); },
    toggleRepeat() { playerOrigin.setRepeat((Number(playerState.repeat) + 1) % 3); },
    getHeart() {
      return Boolean(
        playerState.item &&
        playerState.item.metadata &&
        playerState.item.metadata["collection.in_collection"] === "true"
      );
    },
    setHeart(b) {
      const liked = Boolean(b);
      if (playerState.item && playerState.item.metadata) {
        playerState.item.metadata["collection.in_collection"] = liked ? "true" : "false";
      }
      sendPlayer("set_heart", { saved: liked, uri: playerState.item ? playerState.item.uri : "" });
    },
    toggleHeart() { Spicetify.Player.setHeart(!Spicetify.Player.getHeart()); },
    formatTime(ms) {
      let seconds = Math.max(0, Math.floor((Number(ms) || 0) / 1000));
      const minutes = Math.floor(seconds / 60);
      seconds -= minutes * 60;
      return `${minutes}:${seconds > 9 ? "" : "0"}${String(seconds)}`;
    },
  };

  Spicetify.Queue = {
    track: null,
    nextTracks: [],
    prevTracks: [],
    queueRevision: "0",
  };
  Spicetify.addToQueue = (tracks) => playerOrigin._queue.addToQueue(tracks);
  Spicetify.removeFromQueue = (tracks) => playerOrigin._queue.removeFromQueue(tracks);

  // 8. UI Registration Registries (Topbar, Playbar, Menu, ContextMenu, SettingsSection, Shortcuts)
  let nextItemId = 1;
  const topbarButtons = new Map();
  const playbarButtons = new Map();
  const menuItems = new Map();
  const menuSubMenus = new Map();
  const contextItems = new Map();
  const contextSubMenus = new Map();
  const settingsSections = new Map();
  const shortcuts = new Map();

  const CANONICAL_URIS = [
    ["track", "spotify:track:0000000000000000000000"],
    ["album", "spotify:album:0000000000000000000000"],
    ["artist", "spotify:artist:0000000000000000000000"],
    ["playlist", "spotify:playlist:0000000000000000000000"],
    ["episode", "spotify:episode:0000000000000000000000"],
    ["show", "spotify:show:0000000000000000000000"],
  ];

  function probeUriTypes(shouldAdd) {
    if (typeof shouldAdd !== "function") {
      return CANONICAL_URIS.map(([k]) => k);
    }
    const matched = [];
    for (const [kind, sample] of CANONICAL_URIS) {
      try {
        if (shouldAdd([sample], undefined, undefined)) matched.push(kind);
      } catch (_) {}
    }
    return matched;
  }

  function pushUiSnapshot() {
    const payload = {
      topbar_buttons: Array.from(topbarButtons.values()).map((b) => ({
        id: b._id,
        label: b._label,
        icon: b._iconKey || "",
        disabled: Boolean(b._disabled),
        is_right: Boolean(b._isRight),
        hidden: Boolean(b.element && (b.element.hidden || b.element.style.display === "none")),
      })),
      playbar_buttons: Array.from(playbarButtons.values())
        .filter((b) => b._registered)
        .map((b) => ({
          id: b._id,
          label: b._label,
          icon: b._iconKey || "",
          disabled: Boolean(b._disabled),
          active: Boolean(b._active),
          is_widget: Boolean(b._isWidget),
        })),
      menu_items: Array.from(menuItems.values())
        .filter((m) => m._registered && !m._inSubmenu)
        .map((m) => ({
          id: m._id,
          name: m._name,
          is_enabled: Boolean(m._isEnabled),
          icon: m._iconKey || "",
        })),
      menu_submenus: Array.from(menuSubMenus.values())
        .filter((s) => s._registered)
        .map((s) => ({
          id: s._id,
          name: s._name,
          icon: s._iconKey || "",
          items: s._subItems.map((m) => ({
            id: m._id,
            name: m._name,
            is_enabled: Boolean(m._isEnabled),
            icon: m._iconKey || "",
          })),
        })),
      context_items: Array.from(contextItems.values())
        .filter((c) => c._registered && !c._inSubmenu)
        .map((c) => ({
          id: c._id,
          name: c._name,
          icon: c._iconKey || "",
          disabled: Boolean(c._disabled),
          uri_types: c._uriTypes,
        })),
      context_submenus: Array.from(contextSubMenus.values())
        .filter((s) => s._registered)
        .map((s) => ({
          id: s._id,
          name: s._name,
          icon: s._iconKey || "",
          disabled: Boolean(s._disabled),
          uri_types: s._uriTypes,
          items: s._subItems.map((c) => ({
            id: c._id,
            name: c._name,
            icon: c._iconKey || "",
            disabled: Boolean(c._disabled),
            uri_types: c._uriTypes,
          })),
        })),
      settings_sections: Array.from(settingsSections.values())
        .filter((s) => s._pushed)
        .map((s) => ({
          settings_id: s.settingsId,
          name: s.name,
          fields: s._serializeFields(),
        })),
      shortcuts: Array.from(shortcuts.keys()),
      playbar_status_text: computePlaybarStatusText(),
      queue_header_badge: computeQueueHeaderBadge(),
      wants_progress_ticks: Boolean(
        (playerEventListeners.onprogress && playerEventListeners.onprogress.length > 0) ||
        (originEvents._listeners.get("update") && originEvents._listeners.get("update").length > 0)
      ),
    };
    const serialized = JSON.stringify(payload);
    if (serialized === lastUiPayloadJson) return;
    lastUiPayloadJson = serialized;
    host.syncUi(serialized);
  }

  function extractIconKey(icon) {
    if (!icon) return "";
    const s = String(icon);
    if (SVG_ICON_NAMES.includes(s)) return s;
    const m = /data-icon="([^"]+)"/.exec(s);
    return m ? m[1] : "";
  }

  // Spicetify.Topbar.Button
  class TopbarButton {
    constructor(label, icon, onClick, disabled = false, isRight = false) {
      this._id = nextItemId++;
      this._label = String(label ?? "");
      this._icon = icon || "";
      this._iconKey = extractIconKey(icon);
      this._onClick = onClick;
      this._disabled = Boolean(disabled);
      this._isRight = Boolean(isRight);
      this.element = new VirtualElement("div");
      this.button = new VirtualElement("button");
      this.element.appendChild(this.button);
      this.tippy = Spicetify.Tippy(this.element, { content: this._label });
      topbarButtons.set(this._id, this);
      pushUiSnapshot();
    }
    get label() { return this._label; }
    set label(v) { this._label = String(v ?? ""); this.tippy.setContent(this._label); pushUiSnapshot(); }
    get icon() { return this._icon; }
    set icon(v) { this._icon = v; this._iconKey = extractIconKey(v); pushUiSnapshot(); }
    get onClick() { return this._onClick; }
    set onClick(fn) { this._onClick = fn; }
    get disabled() { return this._disabled; }
    set disabled(b) { this._disabled = Boolean(b); pushUiSnapshot(); }
    deregister() { topbarButtons.delete(this._id); pushUiSnapshot(); }
  }
  Spicetify.Topbar = { Button: TopbarButton };

  // Spicetify.Playbar.Button & Widget
  class PlaybarControl {
    constructor(label, icon, onClick = () => {}, disabled = false, active = false, registerOnCreate = true, isWidget = false) {
      this._id = nextItemId++;
      this._label = String(label ?? "");
      this._icon = icon || "";
      this._iconKey = extractIconKey(icon);
      this._onClick = onClick;
      this._disabled = Boolean(disabled);
      this._active = Boolean(active);
      this._isWidget = isWidget;
      this._registered = false;
      this.element = new VirtualElement("button");
      this.iconElement = new VirtualElement("span");
      this.element.appendChild(this.iconElement);
      this.tippy = Spicetify.Tippy(this.element, { content: this._label });
      playbarButtons.set(this._id, this);
      if (registerOnCreate) this.register();
    }
    get label() { return this._label; }
    set label(v) { this._label = String(v ?? ""); this.tippy.setContent(this._label); pushUiSnapshot(); }
    get icon() { return this._icon; }
    set icon(v) { this._icon = v; this._iconKey = extractIconKey(v); pushUiSnapshot(); }
    get onClick() { return this._onClick; }
    set onClick(fn) { this._onClick = fn; }
    get disabled() { return this._disabled; }
    set disabled(b) { this._disabled = Boolean(b); pushUiSnapshot(); }
    get active() { return this._active; }
    set active(b) { this._active = Boolean(b); pushUiSnapshot(); }
    register() { this._registered = true; pushUiSnapshot(); }
    deregister() { this._registered = false; pushUiSnapshot(); }
  }
  Spicetify.Playbar = {
    Button: class PlaybarButton extends PlaybarControl {
      constructor(label, icon, onClick, disabled, active, registerOnCreate = true) {
        super(label, icon, onClick, disabled, active, registerOnCreate, false);
      }
    },
    Widget: class PlaybarWidget extends PlaybarControl {
      constructor(label, icon, onClick, disabled, active, registerOnCreate = true) {
        super(label, icon, onClick, disabled, active, registerOnCreate, true);
      }
    },
  };

  // Spicetify.Menu.Item & SubMenu
  class MenuItem {
    constructor(name, isEnabled, onClick, icon) {
      this._id = nextItemId++;
      this._name = String(name ?? "");
      this._isEnabled = Boolean(isEnabled);
      this._onClick = onClick;
      this._icon = icon || "";
      this._iconKey = extractIconKey(icon);
      this._registered = false;
      this._inSubmenu = false;
      menuItems.set(this._id, this);
    }
    get name() { return this._name; }
    set name(v) { this._name = String(v ?? ""); pushUiSnapshot(); }
    get isEnabled() { return this._isEnabled; }
    set isEnabled(b) { this._isEnabled = Boolean(b); pushUiSnapshot(); }
    get icon() { return this._icon; }
    set icon(v) { this._icon = v; this._iconKey = extractIconKey(v); pushUiSnapshot(); }
    setName(v) { this.name = v; }
    setState(b) { this.isEnabled = b; }
    setIcon(v) { this.icon = v; }
    register() { this._registered = true; pushUiSnapshot(); }
    deregister() { this._registered = false; pushUiSnapshot(); }
  }
  class MenuSubMenu {
    constructor(name, subItems = [], icon) {
      this._id = nextItemId++;
      this._name = String(name ?? "");
      this._icon = icon || "";
      this._iconKey = extractIconKey(icon);
      this._subItems = Array.isArray(subItems) ? subItems.slice() : [];
      for (const it of this._subItems) it._inSubmenu = true;
      this._registered = false;
      menuSubMenus.set(this._id, this);
    }
    get name() { return this._name; }
    set name(v) { this._name = String(v ?? ""); pushUiSnapshot(); }
    setName(v) { this.name = v; }
    addItem(it) { if (it) { it._inSubmenu = true; this._subItems.push(it); pushUiSnapshot(); } }
    removeItem(it) {
      const idx = this._subItems.indexOf(it);
      if (idx >= 0) { this._subItems.splice(idx, 1); pushUiSnapshot(); }
    }
    register() { this._registered = true; pushUiSnapshot(); }
    deregister() { this._registered = false; pushUiSnapshot(); }
  }
  Spicetify.Menu = { Item: MenuItem, SubMenu: MenuSubMenu };

  // Spicetify.ContextMenu & ContextMenuV2
  class ContextMenuItem {
    constructor(name, onClick, shouldAdd, icon, trailingIconOrDisabled, disabled) {
      this._id = nextItemId++;
      this._name = String(name ?? "");
      this._onClick = onClick;
      this._shouldAdd = typeof shouldAdd === "function" ? shouldAdd : () => true;
      this._icon = icon || "";
      this._iconKey = extractIconKey(icon);
      this._disabled = typeof trailingIconOrDisabled === "boolean" ? trailingIconOrDisabled : Boolean(disabled);
      this._registered = false;
      this._inSubmenu = false;
      this._uriTypes = [];
      contextItems.set(this._id, this);
    }
    get name() { return this._name; }
    set name(v) { this._name = String(v ?? ""); pushUiSnapshot(); }
    get icon() { return this._icon; }
    set icon(v) { this._icon = v; this._iconKey = extractIconKey(v); pushUiSnapshot(); }
    get disabled() { return this._disabled; }
    set disabled(b) { this._disabled = Boolean(b); pushUiSnapshot(); }
    get shouldAdd() { return this._shouldAdd; }
    set shouldAdd(fn) {
      this._shouldAdd = typeof fn === "function" ? fn : () => true;
      if (this._registered) {
        this._uriTypes = probeUriTypes(this._shouldAdd);
        pushUiSnapshot();
      }
    }
    register() {
      this._registered = true;
      this._uriTypes = probeUriTypes(this._shouldAdd);
      pushUiSnapshot();
    }
    deregister() { this._registered = false; pushUiSnapshot(); }
  }
  class ContextMenuSubMenu {
    constructor(name, subItems = [], shouldAdd, disabled = false, icon) {
      this._id = nextItemId++;
      this._name = String(name ?? "");
      this._subItems = Array.isArray(subItems) ? subItems.slice() : [];
      for (const it of this._subItems) {
        it._inSubmenu = true;
        it._uriTypes = probeUriTypes(it._shouldAdd);
      }
      this._shouldAdd = typeof shouldAdd === "function" ? shouldAdd : () => true;
      this._disabled = Boolean(disabled);
      this._icon = icon || "";
      this._iconKey = extractIconKey(icon);
      this._registered = false;
      this._uriTypes = [];
      contextSubMenus.set(this._id, this);
    }
    get name() { return this._name; }
    set name(v) { this._name = String(v ?? ""); pushUiSnapshot(); }
    addItem(it) {
      if (it) {
        it._inSubmenu = true;
        it._uriTypes = probeUriTypes(it._shouldAdd);
        this._subItems.push(it);
        pushUiSnapshot();
      }
    }
    removeItem(it) {
      const idx = this._subItems.indexOf(it);
      if (idx >= 0) { this._subItems.splice(idx, 1); pushUiSnapshot(); }
    }
    register() {
      this._registered = true;
      this._uriTypes = probeUriTypes(this._shouldAdd);
      pushUiSnapshot();
    }
    deregister() { this._registered = false; pushUiSnapshot(); }
  }
  ContextMenuItem.iconList = SVG_ICON_NAMES;
  ContextMenuSubMenu.iconList = SVG_ICON_NAMES;
  Spicetify.ContextMenu = { Item: ContextMenuItem, SubMenu: ContextMenuSubMenu };
  Spicetify.ContextMenuV2 = {
    Item: class ContextMenuV2Item extends ContextMenuItem {
      constructor(opts = {}) {
        super(opts.children, opts.onClick, opts.shouldAdd, opts.leadingIcon, opts.trailingIcon, opts.disabled);
      }
    },
    ItemSubMenu: class ContextMenuV2SubMenu extends ContextMenuSubMenu {
      constructor(opts = {}) {
        super(opts.text, opts.items, opts.shouldAdd, opts.disabled, opts.leadingIcon);
      }
    },
    parseProps(props) {
      if (!props) return undefined;
      const uri = props.uri ?? props.item?.uri;
      const uris = props.uris ?? (uri ? [uri] : undefined);
      if (!uris) return undefined;
      return [uris, props.uids, props.contextUri];
    },
  };

  // 9. Notifications, PopupModal & SettingsSection (`spcr-settings` compatible)
  Spicetify.showNotification = function (message, isError = false, msTimeout = 3000) {
    const clean = stripHtml(String(message ?? ""));
    host.showNotification(clean, Boolean(isError), Number(msTimeout) || 3000);
  };

  function unmountActiveModal() {
    while (activeModalSlot.children.length > 0) {
      activeModalSlot.removeChild(activeModalSlot.children[0]);
    }
  }

  Spicetify.PopupModal = {
    display({ title = "", content = "", isLarge = false } = {}) {
      unmountActiveModal();
      let bodyText = "";
      let widgets = [];
      if (typeof content === "string") {
        if (content.includes("<")) {
          const wrapper = new VirtualElement("div");
          wrapper.innerHTML = content;
          activeModalSlot._appendRaw(wrapper);
          widgets = serializeVirtualTree(wrapper);
          if (widgets.length === 0) bodyText = stripHtml(content);
        } else {
          bodyText = stripHtml(content);
        }
      } else if (content instanceof VirtualElement) {
        activeModalSlot._appendRaw(content);
        widgets = serializeVirtualTree(content);
        if (widgets.length === 0) bodyText = content.textContent.trim();
      } else if (content && typeof content === "object") {
        bodyText = String(content.textContent || content.innerText || "[Unsupported React/DOM content]");
        host.diag("unsupported_modal_content", "PopupModal received non-virtual React/opaque object");
      }
      host.modalDisplay(JSON.stringify({
        title: String(title),
        body_text: bodyText,
        is_large: Boolean(isLarge),
        widgets,
      }));
    },
    hide() {
      unmountActiveModal();
      host.modalHide();
    },
  };

  class SettingsSection {
    constructor(name, settingsId, initialFields = {}) {
      this.name = String(name || "Settings");
      this.settingsId = String(settingsId || `settings-${nextItemId++}`);
      this.settingsFields = { ...initialFields };
      this._fieldOrder = Object.keys(this.settingsFields);
      this._pushed = false;
      settingsSections.set(this.settingsId, this);
    }
    _storageKey(nameId) {
      return `${this.settingsId}.${nameId}`;
    }
    _registerField(nameId, def) {
      this.settingsFields[nameId] = def;
      if (!this._fieldOrder.includes(nameId)) this._fieldOrder.push(nameId);
      if (this._pushed) pushUiSnapshot();
    }
    addButton(nameId, description, value, onClick, events) {
      this._registerField(nameId, {
        type: "button",
        description: String(description || nameId),
        value: String(value || "Run"),
        onClick,
        events,
      });
    }
    addInput(nameId, description, defaultValue, onChange, events) {
      const stored = this.getFieldValue(nameId);
      if (stored === undefined) this.setFieldValue(nameId, String(defaultValue ?? ""));
      this._registerField(nameId, {
        type: "input",
        description: String(description || nameId),
        defaultValue: String(defaultValue ?? ""),
        placeholder: (events && events.placeholder) ? String(events.placeholder) : "",
        onChange,
        events,
      });
    }
    addToggle(nameId, description, defaultValue, onChange, events) {
      const stored = this.getFieldValue(nameId);
      if (stored === undefined) this.setFieldValue(nameId, Boolean(defaultValue));
      this._registerField(nameId, {
        type: "toggle",
        description: String(description || nameId),
        defaultValue: Boolean(defaultValue),
        onChange,
        events,
      });
    }
    addDropDown(nameId, description, options, defaultIndex = 0, onSelect, events) {
      const opts = Array.isArray(options) ? options.map(String) : [];
      const fallback = opts[Number(defaultIndex) || 0] ?? opts[0] ?? "";
      const stored = this.getFieldValue(nameId);
      if (stored === undefined) this.setFieldValue(nameId, fallback);
      this._registerField(nameId, {
        type: "dropdown",
        description: String(description || nameId),
        options: opts,
        defaultValue: fallback,
        onSelect,
        events,
      });
    }
    addHidden(nameId, defaultValue) {
      if (this.getFieldValue(nameId) === undefined) this.setFieldValue(nameId, defaultValue);
      this._registerField(nameId, { type: "hidden", defaultValue });
    }
    getFieldValue(nameId) {
      const raw = Spicetify.LocalStorage.get(this._storageKey(nameId));
      if (raw === null || raw === undefined) return undefined;
      try {
        return JSON.parse(raw);
      } catch (_) {
        return raw;
      }
    }
    setFieldValue(nameId, newValue) {
      Spicetify.LocalStorage.set(this._storageKey(nameId), JSON.stringify(newValue));
      if (this._pushed) pushUiSnapshot();
    }
    pushSettings() {
      this._pushed = true;
      pushUiSnapshot();
      return Promise.resolve();
    }
    rerender() {
      if (this._pushed) pushUiSnapshot();
    }
    _serializeFields() {
      const out = [];
      for (const id of this._fieldOrder) {
        const f = this.settingsFields[id];
        if (!f || f.type === "hidden") continue;
        if (f.type === "button") {
          out.push({ id, description: f.description, kind: "button", button_text: f.value });
        } else if (f.type === "toggle") {
          const val = this.getFieldValue(id);
          out.push({ id, description: f.description, kind: "toggle", value: Boolean(val !== undefined ? val : f.defaultValue) });
        } else if (f.type === "input") {
          const val = this.getFieldValue(id);
          out.push({
            id,
            description: f.description,
            kind: "input",
            value: String(val !== undefined ? val : f.defaultValue),
            placeholder: f.placeholder || "",
          });
        } else if (f.type === "dropdown") {
          const val = this.getFieldValue(id);
          out.push({
            id,
            description: f.description,
            kind: "dropdown",
            value: String(val !== undefined ? val : f.defaultValue),
            options: f.options || [],
          });
        }
      }
      return out;
    }
    _applyUpdate(fieldId, valueJson) {
      const f = this.settingsFields[fieldId];
      if (!f) return;
      let val;
      try { val = JSON.parse(valueJson); } catch (_) { val = valueJson; }
      if (f.type === "button") {
        if (typeof f.onClick === "function") f.onClick();
        else if (f.events && typeof f.events.onClick === "function") f.events.onClick();
      } else if (f.type === "toggle") {
        const b = Boolean(val);
        this.setFieldValue(fieldId, b);
        if (typeof f.onChange === "function") f.onChange(b);
      } else if (f.type === "input") {
        const s = String(val ?? "");
        this.setFieldValue(fieldId, s);
        if (typeof f.onChange === "function") f.onChange(s);
      } else if (f.type === "dropdown") {
        const s = String(val ?? "");
        this.setFieldValue(fieldId, s);
        if (typeof f.onSelect === "function") f.onSelect(s);
      }
    }
  }
  Spicetify.SettingsSection = SettingsSection;

  // 10. Keyboard & Mousetrap shortcuts
  const KEYS = {
    BACKSPACE: "backspace", TAB: "tab", ENTER: "enter", SHIFT: "shift", CTRL: "ctrl",
    ALT: "alt", CAPS: "capslock", ESCAPE: "esc", SPACE: "space", PAGE_UP: "pageup",
    PAGE_DOWN: "pagedown", END: "end", HOME: "home", ARROW_LEFT: "left", ARROW_UP: "up",
    ARROW_RIGHT: "right", ARROW_DOWN: "down", INSERT: "ins", DELETE: "del",
    A: "a", B: "b", C: "c", D: "d", E: "e", F: "f", G: "g", H: "h", I: "i", J: "j",
    K: "k", L: "l", M: "m", N: "n", O: "o", P: "p", Q: "q", R: "r", S: "s", T: "t",
    U: "u", V: "v", W: "w", X: "x", Y: "y", Z: "z",
    F1: "f1", F2: "f2", F3: "f3", F4: "f4", F5: "f5", F6: "f6",
    F7: "f7", F8: "f8", F9: "f9", F10: "f10", F11: "f11", F12: "f12",
    "0": "0", "1": "1", "2": "2", "3": "3", "4": "4", "5": "5", "6": "6", "7": "7", "8": "8", "9": "9",
    ";": ";", "=": "=", ",": ",", "-": "-", ".": ".", "/": "/", "`": "`", "[": "[", "\\": "\\", "]": "]",
  };
  function normalizeCombo(keys) {
    if (typeof keys === "string") return keys.trim().toLowerCase();
    if (keys && typeof keys === "object" && keys.key) {
      let s = "";
      if (keys.ctrl) s += "mod+";
      if (keys.meta) s += "meta+";
      if (keys.alt) s += "alt+";
      if (keys.shift) s += "shift+";
      return (s + String(keys.key)).toLowerCase();
    }
    throw new Error(`Invalid shortcut keys: ${keys}`);
  }
  function bindShortcuts(keys, callback, targetMap) {
    const list = Array.isArray(keys) ? keys : [keys];
    for (const k of list) {
      const combo = normalizeCombo(k);
      if (typeof callback === "function") targetMap.set(combo, callback);
    }
    if (targetMap === shortcuts) pushUiSnapshot();
  }
  function unbindShortcuts(keys, targetMap) {
    const list = Array.isArray(keys) ? keys : [keys];
    for (const k of list) targetMap.delete(normalizeCombo(k));
    if (targetMap === shortcuts) pushUiSnapshot();
  }
  function Mousetrap(_el) {
    if (!(this instanceof Mousetrap)) return Mousetrap;
    this._local = new Map();
    this.stopCallback = () => false;
  }
  Mousetrap.prototype.bind = function (keys, callback) {
    bindShortcuts(keys, callback, this._local);
    return this;
  };
  Mousetrap.prototype.unbind = function (keys) {
    unbindShortcuts(keys, this._local);
    return this;
  };
  Mousetrap.prototype.reset = function () {
    this._local.clear();
    return this;
  };
  Mousetrap.bind = function (keys, callback) {
    bindShortcuts(keys, callback, shortcuts);
    return Mousetrap;
  };
  Mousetrap.unbind = function (keys) {
    unbindShortcuts(keys, shortcuts);
    return Mousetrap;
  };
  Mousetrap.reset = function () {
    shortcuts.clear();
    pushUiSnapshot();
    return Mousetrap;
  };
  Spicetify.Mousetrap = Mousetrap;
  Spicetify.Keyboard = {
    KEYS,
    registerShortcut(keys, callback) { Spicetify.Mousetrap.bind(keys, callback); },
    _deregisterShortcut(keys) { Spicetify.Mousetrap.unbind(keys); },
    changeShortcut(keys, newKeys) {
      const oldCombo = normalizeCombo(keys);
      const cb = shortcuts.get(oldCombo);
      if (cb) {
        shortcuts.delete(oldCombo);
        shortcuts.set(normalizeCombo(newKeys), cb);
        pushUiSnapshot();
      }
    },
  };

  // 11. Spicetify.Platform (safe subset + hard credential security traps)
  const historyListeners = new Set();
  const currentLocation = { pathname: "/", search: "", hash: "", state: null };
  const playbackEvents = new EventTarget();
  playbackEvents.addListener = (t, cb) => playbackEvents.addEventListener(t, cb);
  playbackEvents.removeListener = (t, cb) => playbackEvents.removeEventListener(t, cb);
  const libraryEvents = new EventTarget();
  libraryEvents.addListener = (t, cb) => libraryEvents.addEventListener(t, cb);
  libraryEvents.removeListener = (t, cb) => libraryEvents.removeEventListener(t, cb);
  const likedUrisSet = new Set();

  function denyCredential(apiName) {
    host.diag("security:credential-access-denied", `Blocked access to ${apiName}`);
    console.warn(`[security:credential-access-denied] Extension '${host.extId}' attempted to access ${apiName}`);
    return undefined;
  }

  const blockedTokenProvider = new Proxy({}, {
    get(_t, prop) {
      if (prop === "_token") {
        return new Proxy({}, {
          get(_t2, p2) { return denyCredential(`AuthorizationAPI._tokenProvider._token.${String(p2)}`); },
        });
      }
      return denyCredential(`AuthorizationAPI._tokenProvider.${String(prop)}`);
    },
  });

  const platformTarget = {
    PlatformData: {
      os_name: "windows",
      client_version_triple: "0.18.0-spotifast",
    },
    ClipboardAPI: {
      copy(text) {
        host.clipboardCopy(String(text));
        return Promise.resolve();
      },
    },
    History: {
      get location() { return currentLocation; },
      listen(cb) {
        if (typeof cb === "function") historyListeners.add(cb);
        return () => historyListeners.delete(cb);
      },
      push(path) {
        const p = typeof path === "string" ? path : (path && path.pathname ? path.pathname : "/");
        currentLocation.pathname = p;
        host.historyNavigate(p);
        for (const cb of historyListeners) {
          try { cb(currentLocation); } catch (_) {}
        }
        const appEv = new Event("appchange");
        appEv.data = { path: p, isDefault: p === "/", container: virtualBody };
        Spicetify.Player.dispatchEvent(appEv);
      },
      replace(path) {
        this.push(path);
      },
      goBack() { host.historyNavigate("__back__"); },
      goForward() { host.historyNavigate("__forward__"); },
    },
    PlayerAPI: {
      get _state() { return playerState; },
      _events: originEvents,
      getState: () => playerState,
      getEvents: () => originEvents,
      pause: () => Spicetify.Player.pause(),
      resume: () => Spicetify.Player.play(),
      skipToNext: () => Spicetify.Player.next(),
      skipToPrevious: () => Spicetify.Player.back(),
      seekTo: (ms) => Spicetify.Player.seek(ms),
      play: (uri, ctx, opts) => Spicetify.Player.playUri(uri && uri.uri ? uri.uri : uri, ctx, opts),
      addToQueue: (tracks) => Spicetify.addToQueue(tracks),
      insertIntoQueue(tracks, _opts) {
        const uris = (Array.isArray(tracks) ? tracks : [tracks])
          .map((t) => (typeof t === "string" ? t : t && t.uri))
          .filter(Boolean);
        if (uris.length > 0) sendPlayer("play_next", { uris });
        return Promise.resolve();
      },
      removeFromQueue: (tracks) => Spicetify.removeFromQueue(tracks),
      clearQueue() {
        sendPlayer("clear_queue");
        return Promise.resolve();
      },
      getQueue: () => {
        const mapped = Spicetify.Queue.nextTracks.map((x) => ({
          uri: x.contextTrack ? x.contextTrack.uri : "",
          uid: x.contextTrack ? x.contextTrack.uid : "",
          metadata: x.contextTrack ? x.contextTrack.metadata : {},
        }));
        return Promise.resolve({ queued: mapped, nextUp: mapped });
      },
    },
    PlaybackAPI: {
      _events: playbackEvents,
      getEvents: () => playbackEvents,
      get _volume() { return currentVolume; },
      getMuteHelper: () => ({
        getMuted: () => currentMuted,
        setMuted: (m) => { Spicetify.Player.setMute(Boolean(m)); return Promise.resolve(); },
      }),
      setVolume: (v) => { Spicetify.Player.setVolume(v); return Promise.resolve(); },
      raiseVolume: () => { Spicetify.Player.increaseVolume(); return Promise.resolve(); },
      lowerVolume: () => { Spicetify.Player.decreaseVolume(); return Promise.resolve(); },
    },
    LibraryAPI: {
      getEvents: () => libraryEvents,
      add({ uris = [] } = {}) {
        for (const u of uris) {
          likedUrisSet.add(String(u));
          sendPlayer("set_heart", { saved: true, uri: String(u) });
        }
        libraryEvents.dispatchEvent(new CustomEvent("update", { detail: { uris } }));
        return Promise.resolve();
      },
      remove({ uris = [] } = {}) {
        for (const u of uris) {
          likedUrisSet.delete(String(u));
          sendPlayer("set_heart", { saved: false, uri: String(u) });
        }
        libraryEvents.dispatchEvent(new CustomEvent("update", { detail: { uris } }));
        return Promise.resolve();
      },
      containsSync(uri) {
        const s = String(uri || "");
        const currentUri = playerState.item ? playerState.item.uri : "";
        if (s === currentUri) return Spicetify.Player.getHeart() || likedUrisSet.has(s);
        return likedUrisSet.has(s);
      },
      contains(...uris) {
        const currentUri = playerState.item ? playerState.item.uri : "";
        const currentLiked = Spicetify.Player.getHeart();
        return Promise.resolve(uris.map((u) => {
          const s = String(u);
          if (s === currentUri) return currentLiked || likedUrisSet.has(s);
          return likedUrisSet.has(s);
        }));
      },
    },
    PlaylistAPI: {
      async getMetadata(uri) {
        const id = extractSpotifyId(uri);
        return Spicetify.CosmosAsync.get(`https://api.spotify.com/v1/playlists/${id}`);
      },
      async getContents(uri, opts = {}) {
        const id = extractSpotifyId(uri);
        const offset = Number(opts.offset) || 0;
        const limit = Math.min(100, Math.max(1, Number(opts.limit) || 100));
        return Spicetify.CosmosAsync.get(`https://api.spotify.com/v1/playlists/${id}/tracks?offset=${offset}&limit=${limit}`);
      },
      async add(uri, tracks, opts = {}) {
        const id = extractSpotifyId(uri);
        const uris = (Array.isArray(tracks) ? tracks : [tracks])
          .map((t) => (typeof t === "string" ? t : t && t.uri))
          .filter(Boolean);
        return Spicetify.CosmosAsync.post(`https://api.spotify.com/v1/playlists/${id}/tracks`, { uris, ...opts });
      },
      async remove(uri, tracks) {
        const id = extractSpotifyId(uri);
        const items = (Array.isArray(tracks) ? tracks : [tracks])
          .map((t) => ({ uri: typeof t === "string" ? t : (t && t.uri) }))
          .filter((x) => x.uri);
        return Spicetify.CosmosAsync.del(`https://api.spotify.com/v1/playlists/${id}/tracks`, { tracks: items });
      },
      async createPlaylist(name, opts = {}) {
        return Spicetify.CosmosAsync.post("https://api.spotify.com/v1/me/playlists", {
          name: String(name || "New Playlist"),
          public: Boolean(opts.public),
          description: String(opts.description || ""),
        });
      },
    },
    AuthorizationAPI: Object.freeze({
      get _tokenProvider() { return blockedTokenProvider; },
      getState() { return denyCredential("AuthorizationAPI.getState"); },
      getAccessToken() {
        denyCredential("AuthorizationAPI.getAccessToken");
        return Promise.reject(new Error("Credential access denied by Spotifast sandbox"));
      },
    }),
    Session: new Proxy({}, {
      get(_target, prop) {
        if (String(prop).toLowerCase().includes("token") || String(prop).toLowerCase().includes("secret")) {
          return denyCredential(`Platform.Session.${String(prop)}`);
        }
        return undefined;
      },
    }),
  };

  const IGNORED_PROXY_PROPS = new Set([
    "then", "toJSON", "valueOf", "toString", "constructor", "prototype", "__proto__",
    "__esModule", "default", "inspect", "length",
  ]);
  Spicetify.Platform = new Proxy(platformTarget, {
    get(target, prop, receiver) {
      if (prop in target || typeof prop === "symbol" || IGNORED_PROXY_PROPS.has(String(prop))) {
        return Reflect.get(target, prop, receiver);
      }
      host.diag("missing_api", `Spicetify.Platform.${String(prop)}`);
      return undefined;
    },
  });

  // 12. Capability-scoped, rate-limited CosmosAsync & mediated GraphQL
  const pendingCosmos = new Map();
  let nextCosmosReqId = 1;

  function makeCosmosError(errObj) {
    const msg = (errObj && errObj.message) ? errObj.message : "CosmosAsync request failed";
    const err = new Error(msg);
    err.status = (errObj && errObj.status) || 500;
    err.code = (errObj && errObj.code) || "cosmos:error";
    if (errObj && errObj.required_permission) err.requiredPermission = errObj.required_permission;
    return err;
  }

  function cosmosDispatch(method, url, body, _headers) {
    const reqId = nextCosmosReqId++;
    const bodyStr = body === undefined || body === null
      ? ""
      : (typeof body === "string" ? body : JSON.stringify(body));

    return new Promise((resolve, reject) => {
      const immediate = host.cosmosRequest(reqId, String(method || "GET").toUpperCase(), String(url || ""), bodyStr);
      if (immediate === "__LOCAL_QUEUE__") {
        resolve({
          track: Spicetify.Queue.track,
          next_tracks: Spicetify.Queue.nextTracks,
          prev_tracks: Spicetify.Queue.prevTracks || [],
        });
        return;
      }
      if (immediate && immediate.length > 0) {
        try {
          reject(makeCosmosError(JSON.parse(immediate)));
        } catch (_) {
          reject(new Error(immediate));
        }
        return;
      }
      const timeoutId = setTimeout(() => {
        if (pendingCosmos.delete(reqId)) {
          host.cosmosCancel(reqId);
          reject(makeCosmosError({ status: 408, code: "cosmos:timeout", message: `CosmosAsync timeout for ${url}` }));
        }
      }, 10500);
      pendingCosmos.set(reqId, { resolve, reject, timeoutId });
    });
  }

  Spicetify.CosmosAsync = {
    get: (url, headers, body) => cosmosDispatch("GET", url, body, headers),
    post: (url, body, headers) => cosmosDispatch("POST", url, body, headers),
    put: (url, body, headers) => cosmosDispatch("PUT", url, body, headers),
    del: (url, body, headers) => cosmosDispatch("DELETE", url, body, headers),
    patch: (url) => Promise.reject(makeCosmosError({ status: 405, code: "cosmos:method-not-allowed", message: `PATCH not allowed (${url})` })),
    head: (url) => Promise.reject(makeCosmosError({ status: 405, code: "cosmos:method-not-allowed", message: `HEAD not allowed (${url})` })),
    request: (method, url, body, headers) => cosmosDispatch(method, url, body, headers),
    resolve: (method, url, body, headers) => cosmosDispatch(method, url, body, headers),
    sub: (url) => {
      host.diag("compat:unsupported-api", `CosmosAsync.sub(${url})`);
      return Promise.reject(makeCosmosError({ status: 501, code: "compat:unsupported-api", message: "CosmosAsync.sub is not supported" }));
    },
    postSub: (url) => {
      host.diag("compat:unsupported-api", `CosmosAsync.postSub(${url})`);
      return Promise.reject(makeCosmosError({ status: 501, code: "compat:unsupported-api", message: "CosmosAsync.postSub is not supported" }));
    },
  };

  function extractSpotifyId(uri) {
    const parts = String(uri || "").split(":");
    return parts.length >= 3 ? parts[parts.length - 1] : String(uri || "");
  }

  Spicetify.GraphQL = {
    Definitions: Object.freeze({
      getAlbumNameAndTracks: Object.freeze({ name: "getAlbumNameAndTracks" }),
      fetchPlaylistContents: Object.freeze({ name: "fetchPlaylistContents" }),
      getTrack: Object.freeze({ name: "getTrack" }),
      queryArtistOverview: Object.freeze({ name: "queryArtistOverview" }),
    }),
    async Request(def, variables = {}) {
      const opName = (def && typeof def === "object" && def.name) ? String(def.name) : String(def || "");
      const uri = variables && variables.uri ? String(variables.uri) : "";
      const id = extractSpotifyId(uri);
      const offset = Number(variables.offset) || 0;
      const limit = Math.min(50, Math.max(1, Number(variables.limit) || 50));

      if (opName === "getAlbumNameAndTracks" && id) {
        const res = await Spicetify.CosmosAsync.get(`https://api.spotify.com/v1/albums/${id}/tracks?offset=${offset}&limit=${limit}`);
        const items = Array.isArray(res && res.items) ? res.items : [];
        return {
          data: {
            albumUnion: {
              tracksV2: {
                items: items.map((t) => ({ track: { uri: t.uri, name: t.name, duration: { totalMilliseconds: t.duration_ms || 0 } } })),
              },
            },
          },
        };
      }
      if (opName === "fetchPlaylistContents" && id) {
        const res = await Spicetify.CosmosAsync.get(`https://api.spotify.com/v1/playlists/${id}/tracks?offset=${offset}&limit=${limit}`);
        const items = Array.isArray(res && res.items) ? res.items : [];
        return {
          data: {
            playlistV2: {
              content: {
                items: items
                  .filter((it) => it && it.track && it.track.uri)
                  .map((it) => ({ itemV3: { data: { uri: it.track.uri, name: it.track.name } } })),
              },
            },
          },
        };
      }
      if (opName === "getTrack" && id) {
        const track = await Spicetify.CosmosAsync.get(`https://api.spotify.com/v1/tracks/${id}`);
        return { data: { trackUnion: track } };
      }
      if (opName === "queryArtistOverview" && id) {
        const artist = await Spicetify.CosmosAsync.get(`https://api.spotify.com/v1/artists/${id}`);
        return { data: { artistUnion: artist } };
      }

      host.diag("compat:graphql-unsupported-definition", `GraphQL operation '${opName}' is not mapped`);
      return Promise.reject(makeCosmosError({
        status: 501,
        code: "compat:graphql-unsupported-definition",
        message: `Unsupported GraphQL definition '${opName}' in Spotifast Phase 0.2`,
      }));
    },
  };

  // 13. Sanitized Spicetify.Config, colorExtractor & Diagnostic Missing-API Proxy
  Spicetify.colorExtractor = async function (_uri) {
    const accent = themeStyleVars.get("--spice-accent") || themeStyleVars.get("--spice-button") || "#1ed760";
    const bg = themeStyleVars.get("--spice-main") || "#121212";
    const card = themeStyleVars.get("--spice-card") || "#282828";
    const text = themeStyleVars.get("--spice-text") || "#ffffff";
    return {
      VIBRANT: accent,
      VIBRANT_NON_ALARMING: accent,
      LIGHT_VIBRANT: text,
      DARK_VIBRANT: bg,
      DESATURATED: card,
      PROMINENT: accent,
    };
  };

  Spicetify.Config = {
    version: "0.18.0-spotifast",
    current_theme: "Spotifast Native",
    color_scheme: "native",
    extensions: [host.extId],
    custom_apps: [],
  };

  // Expose Spicetify through a diagnostic proxy so unknown API accesses
  // (e.g. Spicetify.React, Spicetify.ReactDOM, Spicetify.Snackbar) are surfaced
  // cleanly in Extensions Manager without breaking feature-detection checks.
  global.Spicetify = new Proxy(Spicetify, {
    get(target, prop, receiver) {
      if (prop in target || typeof prop === "symbol" || IGNORED_PROXY_PROPS.has(String(prop))) {
        return Reflect.get(target, prop, receiver);
      }
      host.diag("missing_api", `Spicetify.${String(prop)}`);
      return undefined;
    },
  });

  // ---------------------------------------------------------------------------
  // Internal Dispatch Hooks (invoked exclusively by Rust host via private symbol)
  // ---------------------------------------------------------------------------
  Object.defineProperty(global, "__spotifast_dispatch__", {
    enumerable: false,
    configurable: false,
    writable: false,
    value: Object.freeze({
      fireTimer(id) {
        const entry = timerCallbacks.get(id);
        if (!entry) return;
        if (!entry.repeat) timerCallbacks.delete(id);
        entry.fn.apply(global, entry.args);
      },
      syncPlayerState(jsonStr) {
        const snap = JSON.parse(jsonStr);
        const prevUri = playerState.item ? playerState.item.uri : null;
        const prevPaused = playerState.isPaused;
        const prevProgress = playerState.positionAsOfTimestamp;
        const prevVolume = currentVolume;
        const prevMuted = currentMuted;
        const prevPage = currentLocation.pathname;

        currentVolume = typeof snap.volume === "number" ? snap.volume : currentVolume;
        currentMuted = Boolean(snap.muted);

        if (snap.theme_colors && typeof snap.theme_colors === "object") {
          for (const [k, v] of Object.entries(snap.theme_colors)) {
            if (typeof v === "string" && v) themeStyleVars.set(k, v);
          }
        }

        if (Array.isArray(snap.liked_uris)) {
          let changed = snap.liked_uris.length !== likedUrisSet.size;
          if (!changed) {
            for (const u of snap.liked_uris) {
              if (!likedUrisSet.has(u)) { changed = true; break; }
            }
          }
          if (changed) {
            likedUrisSet.clear();
            for (const u of snap.liked_uris) likedUrisSet.add(u);
            libraryEvents.dispatchEvent(new CustomEvent("update", { detail: { uris: snap.liked_uris } }));
          }
        }

        let item = null;
        if (snap.track) {
          const t = snap.track;
          const artists = Array.isArray(t.artists) ? t.artists : [];
          const primaryArtist = artists[0] || { name: "", uri: "" };
          const metadata = {
            title: t.name || "",
            artist_name: artists.map((a) => a.name).join(", "),
            artist_uri: primaryArtist.uri || "",
            album_title: t.album_name || "",
            album_uri: t.album_uri || "",
            duration: String(t.duration_ms || 0),
            image_url: t.image_url || "",
            is_explicit: t.is_explicit ? "true" : "false",
            "collection.in_collection": t.is_liked ? "true" : "false",
            context_uri: snap.context_uri || "",
            media_type: t.is_video ? "video" : "audio",
            "media.type": t.is_video ? "video" : "audio",
          };
          for (let i = 1; i < artists.length; i++) {
            metadata[`artist_uri:${i}`] = artists[i].uri || "";
            metadata[`artist_name:${i}`] = artists[i].name || "";
          }
          item = {
            type: t.kind || "track",
            uri: t.uri || "",
            uid: t.uid || t.uri || "",
            name: t.name || "",
            mediaType: t.is_video ? "video" : "audio",
            duration: { milliseconds: t.duration_ms || 0 },
            album: {
              type: "album",
              uri: t.album_uri || "",
              name: t.album_name || "",
              images: t.image_url ? [{ url: t.image_url, label: "standard" }] : [],
            },
            artists: artists.map((a) => ({ type: "artist", uri: a.uri || "", name: a.name || "" })),
            isLocal: Boolean(t.is_local),
            isExplicit: Boolean(t.is_explicit),
            is19PlusOnly: false,
            provider: "spotifast",
            images: t.image_url ? [{ url: t.image_url, label: "standard" }] : [],
            metadata,
          };
        }

        const mapQueueEntry = (nt) => ({
          contextTrack: {
            uri: nt.uri || "",
            uid: nt.uid || nt.uri || "",
            metadata: {
              title: nt.name || "",
              artist_name: (nt.artists || []).map((a) => a.name).join(", "),
              duration: String(nt.duration_ms || 0),
            },
          },
        });

        playerState = {
          ...playerState,
          timestamp: Date.now(),
          context: {
            uri: snap.context_uri || "",
            url: snap.context_uri ? Spicetify.URI.fromString(snap.context_uri).toURL() : "",
            metadata: { "player.arch": "spotifast-native" },
          },
          item,
          track: item,
          shuffle: Boolean(snap.shuffle),
          repeat: Number(snap.repeat) || 0,
          positionAsOfTimestamp: Number(snap.position_ms) || 0,
          duration: item ? item.duration.milliseconds : 0,
          hasContext: Boolean(snap.context_uri),
          isPaused: Boolean(snap.is_paused),
        };

        // Sync Spicetify.Queue snapshot
        Spicetify.Queue.track = item ? { contextTrack: item } : null;
        Spicetify.Queue.nextTracks = Array.isArray(snap.next_tracks)
          ? snap.next_tracks.map(mapQueueEntry)
          : [];
        Spicetify.Queue.prevTracks = Array.isArray(snap.prev_tracks)
          ? snap.prev_tracks.map(mapQueueEntry)
          : [];
        Spicetify.Queue.queueRevision = String((Number(Spicetify.Queue.queueRevision) || 0) + 1);

        const updateEv = new Event("update");
        updateEv.data = playerState;
        originEvents.dispatchEvent(updateEv);

        if (Math.abs(currentVolume - prevVolume) > 0.001 || currentMuted !== prevMuted) {
          const volEv = new Event("volume");
          volEv.data = { volume: currentMuted ? 0 : currentVolume, muted: currentMuted };
          playbackEvents.dispatchEvent(volEv);
        }

        if (typeof snap.current_page_path === "string" && snap.current_page_path && snap.current_page_path !== prevPage) {
          currentLocation.pathname = snap.current_page_path;
          for (const cb of historyListeners) {
            try { cb(currentLocation); } catch (_) {}
          }
          const appEv = new Event("appchange");
          appEv.data = { path: snap.current_page_path, isDefault: snap.current_page_path === "/", container: virtualBody };
          Spicetify.Player.dispatchEvent(appEv);
        }

        const nextUri = item ? item.uri : null;
        if (nextUri !== prevUri && nextUri) {
          const ev = new Event("songchange");
          ev.data = playerState;
          Spicetify.Player.dispatchEvent(ev);
        }
        if (playerState.isPaused !== prevPaused) {
          const ev = new Event("onplaypause");
          ev.data = playerState;
          Spicetify.Player.dispatchEvent(ev);
        }
        if (!playerState.isPaused && playerState.positionAsOfTimestamp !== prevProgress) {
          const ev = new Event("onprogress");
          ev.data = playerState.positionAsOfTimestamp;
          Spicetify.Player.dispatchEvent(ev);
        }
      },
      triggerTopbar(id) {
        const b = topbarButtons.get(id);
        if (b && !b._disabled && typeof b._onClick === "function") b._onClick(b);
      },
      triggerPlaybar(id) {
        const b = playbarButtons.get(id);
        if (b && !b._disabled && typeof b._onClick === "function") b._onClick(b);
      },
      triggerMenu(id) {
        const m = menuItems.get(id);
        if (m && typeof m._onClick === "function") m._onClick(m);
      },
      evaluateContextMenu(urisJson, contextUri) {
        const uris = JSON.parse(urisJson);
        const ctx = contextUri || undefined;
        const visibleIds = [];
        let uiMutated = false;
        for (const item of contextItems.values()) {
          if (!item._registered && !item._inSubmenu) continue;
          const beforeName = item._name;
          const beforeDisabled = item._disabled;
          try {
            if (item._shouldAdd(uris, undefined, ctx)) visibleIds.push(item._id);
          } catch (e) {
            console.error(`ContextMenu shouldAdd error on '${item._name}':`, e);
          }
          if (item._name !== beforeName || item._disabled !== beforeDisabled) uiMutated = true;
        }
        for (const sub of contextSubMenus.values()) {
          if (!sub._registered) continue;
          const beforeName = sub._name;
          try {
            if (sub._shouldAdd(uris, undefined, ctx)) visibleIds.push(sub._id);
          } catch (_) {}
          if (sub._name !== beforeName) uiMutated = true;
        }
        if (uiMutated) pushUiSnapshot();
        return JSON.stringify(visibleIds);
      },
      triggerContextMenu(id, urisJson, contextUri) {
        const item = contextItems.get(id);
        if (!item || item._disabled || typeof item._onClick !== "function") return;
        const uris = JSON.parse(urisJson);
        item._onClick(uris, undefined, contextUri || undefined);
      },
      triggerShortcut(combo) {
        const cb = shortcuts.get(String(combo).toLowerCase());
        if (typeof cb === "function") cb(new Event("keydown"));
      },
      triggerModalWidget(nodeId, kind, payloadJson) {
        const node = virtualNodesById.get(nodeId);
        if (!node) return;
        const payload = JSON.parse(payloadJson || "{}");
        if (kind === "click") {
          node.click();
        } else if (kind === "checkbox") {
          if (node.tagName === "BUTTON" && node.classList.contains("switch")) {
            node.click();
          } else {
            node.checked = Boolean(payload.checked);
            const ev = new Event("change");
            ev.target = node;
            if (typeof node.onchange === "function") node.onchange(ev);
            node.dispatchEvent(ev);
          }
        } else if (kind === "value") {
          node.value = String(payload.value ?? "");
          const ev = new Event("input");
          ev.target = node;
          if (typeof node.oninput === "function") node.oninput(ev);
          node.dispatchEvent(ev);
          const cev = new Event("change");
          cev.target = node;
          if (typeof node.onchange === "function") node.onchange(cev);
          node.dispatchEvent(cev);
        }
      },
      closeModal() {
        unmountActiveModal();
      },
      semanticDomClick(targetKey) {
        let el = null;
        if (targetKey === "control-button-skip-back") el = semanticSkipBack;
        else if (targetKey === "control-button-playpause") el = semanticPlayPause;
        else if (targetKey === "control-button-skip-forward") el = semanticSkipForward;
        else el = virtualBody.querySelector(String(targetKey || ""));
        if (el && typeof el.click === "function") el.click();
      },
      updateSettingField(settingsId, fieldId, valueJson) {
        const sec = settingsSections.get(String(settingsId || ""));
        if (sec) sec._applyUpdate(String(fieldId || ""), valueJson);
      },
      resolveCosmosRequest(reqId, ok, payloadJson) {
        const pending = pendingCosmos.get(reqId);
        if (!pending) return;
        pendingCosmos.delete(reqId);
        clearTimeout(pending.timeoutId);
        if (ok) {
          try {
            const env = JSON.parse(payloadJson);
            const rawBody = env && typeof env.body === "string" ? env.body : payloadJson;
            try {
              pending.resolve(JSON.parse(rawBody));
            } catch (_) {
              pending.resolve(rawBody);
            }
          } catch (_) {
            pending.resolve(payloadJson);
          }
        } else {
          try {
            pending.reject(makeCosmosError(JSON.parse(payloadJson)));
          } catch (_) {
            pending.reject(new Error(String(payloadJson)));
          }
        }
      },
    }),
  });
})(globalThis);
