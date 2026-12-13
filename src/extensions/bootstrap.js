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
  // Generic Virtual DOM & Diagnostic Shim (supports PopupModal form trees +
  // graceful feature-detection without pretending to be Spotify's Chromium DOM)
  // ---------------------------------------------------------------------------
  let nextVirtualNodeId = 1;
  const virtualNodesById = new Map();

  class ClassList {
    constructor(el) { this._el = el; this._set = new Set(); }
    _syncFromString(str) {
      this._set = new Set(String(str || "").split(/\s+/).filter(Boolean));
    }
    add(...names) { for (const n of names) if (n) this._set.add(String(n)); }
    remove(...names) { for (const n of names) this._set.delete(String(n)); }
    contains(name) { return this._set.has(String(name)); }
    toggle(name, force) {
      const k = String(name);
      const shouldAdd = force !== undefined ? Boolean(force) : !this._set.has(k);
      if (shouldAdd) this._set.add(k); else this._set.delete(k);
      return shouldAdd;
    }
    toString() { return Array.from(this._set).join(" "); }
    [Symbol.iterator]() { return this._set[Symbol.iterator](); }
  }

  function stripHtml(html) {
    return String(html || "")
      .replace(/<style[\s\S]*?<\/style>/gi, "")
      .replace(/<script[\s\S]*?<\/script>/gi, "")
      .replace(/<br\s*\/?>/gi, "\n")
      .replace(/<\/(p|div|li|h[1-6]|tr)>/gi, "\n")
      .replace(/<[^>]+>/g, "")
      .replace(/&nbsp;/g, " ")
      .replace(/&amp;/g, "&")
      .replace(/&lt;/g, "<")
      .replace(/&gt;/g, ">")
      .replace(/&quot;/g, '"')
      .replace(/\n{3,}/g, "\n\n")
      .trim();
  }

  function matchSimpleSelector(el, sel) {
    const s = sel.trim();
    if (!s) return false;
    if (s.startsWith("#")) return el.id === s.slice(1);
    const parts = s.split(".");
    const tagPart = parts[0];
    if (tagPart && el.tagName.toLowerCase() !== tagPart.toLowerCase()) return false;
    for (let i = 1; i < parts.length; i++) {
      if (!el.classList.contains(parts[i])) return false;
    }
    return true;
  }

  class VirtualElement extends EventTarget {
    constructor(tagName) {
      super();
      this._vid = nextVirtualNodeId++;
      virtualNodesById.set(this._vid, this);
      this.tagName = String(tagName || "DIV").toUpperCase();
      this.nodeName = this.tagName;
      this.id = "";
      this.classList = new ClassList(this);
      this.style = {};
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
      this.onclick = null;
      this.onchange = null;
      this.oninput = null;
    }
    get parentElement() { return this.parentNode; }
    get className() { return this.classList.toString(); }
    set className(val) { this.classList._syncFromString(val); }
    get textContent() {
      if (this._text) return this._text;
      return this.children.map((c) => c.textContent).join(" ").trim();
    }
    set textContent(v) { this._text = String(v ?? ""); this.children = []; }
    get innerText() { return this.textContent; }
    set innerText(v) { this.textContent = v; }
    get innerHTML() { return this._rawHtml || this.textContent; }
    set innerHTML(html) {
      this._rawHtml = String(html ?? "");
      this.children = [];
      this._text = "";
      // Parse lightweight interactive HTML fragments (<label>, <button>, <input>, <select>, <option>, <p>, <h2>)
      const tagRe = /<(label|button|input|select|option|p|h[1-6]|div|span)\b([^>]*)>([\s\S]*?)<\/\1>|<(input)\b([^>]*)\/?>/gi;
      let match;
      let foundChild = false;
      while ((match = tagRe.exec(this._rawHtml)) !== null) {
        const tag = (match[1] || match[4] || "").toLowerCase();
        const attrsStr = match[2] || match[5] || "";
        const inner = match[3] || "";
        if (!tag || tag === "div" && !attrsStr && !inner.trim()) continue;
        // For outer wrapper <div> containing <button>/<input>/<label>, recurse into inner
        if (tag === "div" && /<(label|button|input|select|p|h[1-6])\b/i.test(inner)) {
          const childDiv = new VirtualElement("div");
          applyAttrs(childDiv, attrsStr);
          childDiv.innerHTML = inner;
          this.appendChild(childDiv);
          foundChild = true;
          continue;
        }
        const child = new VirtualElement(tag);
        applyAttrs(child, attrsStr);
        if (tag === "select") {
          child.innerHTML = inner;
        } else if (inner) {
          child._text = stripHtml(inner);
        }
        this.appendChild(child);
        foundChild = true;
      }
      if (!foundChild) {
        this._text = stripHtml(this._rawHtml);
      }
    }
    setAttribute(name, value) {
      const k = String(name).toLowerCase();
      const v = String(value);
      this.attributes.set(k, v);
      if (k === "id") this.id = v;
      else if (k === "class") this.className = v;
      else if (k === "type") this.type = v;
      else if (k === "value") this.value = v;
      else if (k === "placeholder") this.placeholder = v;
      else if (k === "min") this.min = v;
      else if (k === "max") this.max = v;
      else if (k === "step") this.step = v;
      else if (k === "checked") this.checked = v !== "false";
      else if (k === "disabled") this.disabled = v !== "false";
    }
    getAttribute(name) {
      const v = this.attributes.get(String(name).toLowerCase());
      return v === undefined ? null : v;
    }
    removeAttribute(name) { this.attributes.delete(String(name).toLowerCase()); }
    appendChild(child) {
      if (child && typeof child === "object") {
        if (child.parentNode && child.parentNode.removeChild) child.parentNode.removeChild(child);
        child.parentNode = this;
        this.children.push(child);
      } else if (child !== undefined && child !== null) {
        const span = new VirtualElement("span");
        span.textContent = String(child);
        span.parentNode = this;
        this.children.push(span);
      }
      return child;
    }
    append(...nodes) { for (const n of nodes) this.appendChild(n); }
    prepend(...nodes) {
      for (let i = nodes.length - 1; i >= 0; i--) {
        const n = nodes[i];
        if (n && typeof n === "object") {
          n.parentNode = this;
          this.children.unshift(n);
        }
      }
    }
    removeChild(child) {
      const idx = this.children.indexOf(child);
      if (idx >= 0) {
        this.children.splice(idx, 1);
        child.parentNode = null;
      }
      return child;
    }
    remove() { if (this.parentNode) this.parentNode.removeChild(this); }
    contains(other) {
      if (other === this) return true;
      return this.children.some((c) => c.contains && c.contains(other));
    }
    querySelector(sel) {
      const all = this.querySelectorAll(sel);
      return all.length ? all[0] : null;
    }
    querySelectorAll(sel) {
      const out = [];
      const walk = (node) => {
        for (const c of node.children) {
          if (matchSimpleSelector(c, sel)) out.push(c);
          walk(c);
        }
      };
      walk(this);
      return out;
    }
    click() {
      if (this.disabled) return;
      const ev = new Event("click");
      ev.target = this;
      if (typeof this.onclick === "function") this.onclick(ev);
      this.dispatchEvent(ev);
    }
  }

  function applyAttrs(el, attrsStr) {
    const attrRe = /([a-zA-Z0-9_-]+)\s*(?:=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
    let m;
    while ((m = attrRe.exec(attrsStr)) !== null) {
      const key = m[1];
      const val = m[2] ?? m[3] ?? m[4] ?? "true";
      el.setAttribute(key, val);
    }
  }

  function serializeVirtualTree(root) {
    const widgets = [];
    const visit = (node) => {
      if (!node || node.hidden) return;
      const tag = node.tagName;
      if (tag === "STYLE" || tag === "SCRIPT") return;
      if (tag === "H1" || tag === "H2" || tag === "H3" || tag === "H4") {
        const t = node.textContent.trim();
        if (t) widgets.push({ kind: "heading", node_id: node._vid, text: t });
        return;
      }
      if (tag === "P" || tag === "LABEL") {
        const t = node.textContent.trim();
        if (t) widgets.push({ kind: "paragraph", node_id: node._vid, text: t });
        for (const c of node.children) visit(c);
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
        for (const c of node.children) visit(c);
      } else {
        const t = node.textContent.trim();
        if (t) widgets.push({ kind: "paragraph", node_id: node._vid, text: t });
      }
    };
    visit(root);
    return widgets;
  }

  const virtualHead = new VirtualElement("head");
  const virtualBody = new VirtualElement("body");
  const virtualDocEl = new VirtualElement("html");
  virtualDocEl.appendChild(virtualHead);
  virtualDocEl.appendChild(virtualBody);

  global.HTMLElement = VirtualElement;
  global.Element = VirtualElement;
  global.Node = VirtualElement;
  global.MutationObserver = class MutationObserver {
    constructor(_cb) {
      host.diag("unsupported_api", "MutationObserver (no-op in native egui host)");
    }
    observe() {}
    disconnect() {}
    takeRecords() { return []; }
  };
  global.document = {
    head: virtualHead,
    body: virtualBody,
    documentElement: virtualDocEl,
    readyState: "complete",
    createElement(tag) {
      const el = new VirtualElement(tag);
      if (String(tag).toLowerCase() === "style") {
        host.diag("dom_css_ignored", "Extension created <style> element (CSS not applied to native egui UI)");
      }
      return el;
    },
    createTextNode(text) {
      const el = new VirtualElement("#text");
      el.textContent = String(text ?? "");
      return el;
    },
    createDocumentFragment() { return new VirtualElement("#fragment"); },
    querySelector(sel) {
      const found = virtualBody.querySelector(sel) || virtualHead.querySelector(sel);
      if (found) return found;
      host.diag("missing_dom_selector", String(sel));
      return null;
    },
    querySelectorAll(sel) {
      const found = [...virtualBody.querySelectorAll(sel), ...virtualHead.querySelectorAll(sel)];
      if (found.length) return found;
      host.diag("missing_dom_selector", String(sel));
      return [];
    },
    getElementById(id) {
      return this.querySelector(`#${id}`);
    },
    getElementsByClassName(cls) {
      return this.querySelectorAll(`.${cls}`);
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
      removeFromQueue(_tracks) {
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
  };
  Spicetify.addToQueue = (tracks) => playerOrigin._queue.addToQueue(tracks);
  Spicetify.removeFromQueue = (tracks) => playerOrigin._queue.removeFromQueue(tracks);

  // 8. UI Registration Registries (Topbar, Playbar, Menu, ContextMenu, Shortcuts)
  let nextItemId = 1;
  const topbarButtons = new Map();
  const playbarButtons = new Map();
  const menuItems = new Map();
  const menuSubMenus = new Map();
  const contextItems = new Map();
  const contextSubMenus = new Map();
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
      shortcuts: Array.from(shortcuts.keys()),
    };
    host.syncUi(JSON.stringify(payload));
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

  // 9. Notifications & PopupModal
  Spicetify.showNotification = function (message, isError = false, msTimeout = 3000) {
    const clean = stripHtml(String(message ?? ""));
    host.showNotification(clean, Boolean(isError), Number(msTimeout) || 3000);
  };

  Spicetify.PopupModal = {
    display({ title = "", content = "", isLarge = false } = {}) {
      let bodyText = "";
      let widgets = [];
      if (typeof content === "string") {
        bodyText = stripHtml(content);
      } else if (content instanceof VirtualElement) {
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
    hide() { host.modalHide(); },
  };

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
  Spicetify.Mousetrap = {
    bind(keys, callback) {
      const list = Array.isArray(keys) ? keys : [keys];
      for (const k of list) {
        const combo = normalizeCombo(k);
        if (typeof callback === "function") shortcuts.set(combo, callback);
      }
      pushUiSnapshot();
    },
    unbind(keys) {
      const list = Array.isArray(keys) ? keys : [keys];
      for (const k of list) shortcuts.delete(normalizeCombo(k));
      pushUiSnapshot();
    },
  };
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

  Spicetify.Platform = {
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
      },
      goBack() { host.historyNavigate("__back__"); },
      goForward() { host.historyNavigate("__forward__"); },
    },
    PlayerAPI: {
      getState: () => playerState,
      getEvents: () => originEvents,
      pause: () => Spicetify.Player.pause(),
      resume: () => Spicetify.Player.play(),
      skipToNext: () => Spicetify.Player.next(),
      skipToPrevious: () => Spicetify.Player.back(),
      seekTo: (ms) => Spicetify.Player.seek(ms),
      play: (uri, ctx, opts) => Spicetify.Player.playUri(uri && uri.uri ? uri.uri : uri, ctx, opts),
      addToQueue: (tracks) => Spicetify.addToQueue(tracks),
      insertIntoQueue: (tracks, _opts) => Spicetify.addToQueue(tracks),
      getQueue: () => Promise.resolve({ queued: Spicetify.Queue.nextTracks, nextUp: Spicetify.Queue.nextTracks }),
    },
    PlaybackAPI: {
      get _volume() { return currentVolume; },
      setVolume: (v) => { Spicetify.Player.setVolume(v); return Promise.resolve(); },
      raiseVolume: () => { Spicetify.Player.increaseVolume(); return Promise.resolve(); },
      lowerVolume: () => { Spicetify.Player.decreaseVolume(); return Promise.resolve(); },
    },
    LibraryAPI: {
      add({ uris = [] } = {}) {
        for (const u of uris) sendPlayer("set_heart", { saved: true, uri: String(u) });
        return Promise.resolve();
      },
      remove({ uris = [] } = {}) {
        for (const u of uris) sendPlayer("set_heart", { saved: false, uri: String(u) });
        return Promise.resolve();
      },
      contains(...uris) {
        const currentUri = playerState.item ? playerState.item.uri : "";
        const liked = Spicetify.Player.getHeart();
        return Promise.resolve(uris.map((u) => (u === currentUri ? liked : false)));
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

  // 13. Sanitized Spicetify.Config
  Spicetify.Config = {
    version: "0.18.0-spotifast",
    current_theme: "Spotifast Native",
    color_scheme: "native",
    extensions: [host.extId],
    custom_apps: [],
  };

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

        currentVolume = typeof snap.volume === "number" ? snap.volume : currentVolume;
        currentMuted = Boolean(snap.muted);

        let item = null;
        if (snap.track) {
          const t = snap.track;
          const artists = Array.isArray(t.artists) ? t.artists : [];
          const primaryArtist = artists[0] || { name: "", uri: "" };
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
            metadata: {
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
            },
          };
        }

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
          ? snap.next_tracks.map((nt) => ({
              contextTrack: {
                uri: nt.uri || "",
                uid: nt.uid || nt.uri || "",
                metadata: {
                  title: nt.name || "",
                  artist_name: (nt.artists || []).map((a) => a.name).join(", "),
                  duration: String(nt.duration_ms || 0),
                },
              },
            }))
          : [];

        const updateEv = new Event("update");
        updateEv.data = playerState;
        originEvents.dispatchEvent(updateEv);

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
        for (const item of contextItems.values()) {
          if (!item._registered && !item._inSubmenu) continue;
          try {
            if (item._shouldAdd(uris, undefined, ctx)) visibleIds.push(item._id);
          } catch (e) {
            console.error(`ContextMenu shouldAdd error on '${item._name}':`, e);
          }
        }
        for (const sub of contextSubMenus.values()) {
          if (!sub._registered) continue;
          try {
            if (sub._shouldAdd(uris, undefined, ctx)) visibleIds.push(sub._id);
          } catch (_) {}
        }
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
