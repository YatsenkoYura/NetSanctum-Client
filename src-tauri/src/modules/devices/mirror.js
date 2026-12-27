// Runs in a page of a tab that a trusted device looks at. The core calls
// `__NETSANCTUM_MIRROR__(question)` and gets JSON: the whole page the first time,
// then what changed. Nothing happens between the questions but noting changes,
// and that ends too when they stop. The other side: `src/modules/devices/mirror.ts`.
//
// A node is `{i, t, a, c}` (id, tag, attributes, children), a text `{i, x}`, and
// a node sent before is its id alone. Addresses never leave: a picture is a
// number, asked for by `want`. What is in password fields is never sent.
(() => {
  if (window.__NETSANCTUM_MIRROR__) return;
  const IDLE = 15000;
  const MAX_RESOURCE = 4 * 1024 * 1024;
  const ANSWER_BUDGET = 1536 * 1024;
  const SKIPPED = new Set(["SCRIPT", "NOSCRIPT", "TEMPLATE", "STYLE", "LINK", "META", "BASE", "TITLE", "HEAD"]);
  const FRAMES = new Set(["IFRAME", "OBJECT", "EMBED", "FRAME"]);
  const ADDRESSES = new Set([
    "src", "srcset", "sizes", "href", "xlink:href", "action", "formaction", "ping", "poster", "data",
    "background", "srcdoc", "nonce", "integrity", "value", "checked", "style", "autofocus",
  ]);
  const mirrors = new Map();

  // One for the page: a picture has the same number for everyone who looks.
  const resources = new Map();
  const byNumber = [];
  function resource(address, base) {
    let url;
    try { url = new URL(address, base || document.baseURI).href; } catch (_) { return null; }
    if (!/^(https?|blob|data):/.test(url)) return null;
    let known = resources.get(url);
    if (!known) {
      known = { number: byNumber.length, url, state: "new", data: null };
      resources.set(url, known);
      byNumber.push(known);
    }
    return known.number;
  }

  const css = (text, base) =>
    text.replace(/url\(\s*(?:"([^"]*)"|'([^']*)'|([^)"']*))\s*\)/g, (whole, a, b, c) => {
      const address = (a ?? b ?? c ?? "").trim();
      if (address.startsWith("#")) return whole;
      const number = resource(address, base);
      return number === null ? "none" : `url("nsres:${number}")`;
    });

  function sheetText(sheet, depth = 0) {
    if (sheet.disabled || depth > 4) return "";
    let rules;
    // A sheet of another site does not show its rules.
    try { rules = sheet.cssRules; } catch (_) { return ""; }
    const base = sheet.href || document.baseURI;
    let text = "";
    for (const rule of rules) {
      if (rule.type === CSSRule.IMPORT_RULE) {
        if (rule.styleSheet) text += sheetText(rule.styleSheet, depth + 1);
      } else if (rule.type !== CSSRule.FONT_FACE_RULE) text += css(rule.cssText, base) + "\n";
    }
    const media = sheet.media?.mediaText;
    return media ? `@media ${media} {\n${text}}\n` : text;
  }

  const sheets = () => [...document.styleSheets, ...(document.adoptedStyleSheets || [])];
  function sheetsMark() {
    return sheets().map((sheet) => {
      try { return `${sheet.href || ""}:${sheet.disabled}:${sheet.media?.mediaText}:${sheet.cssRules.length}`; } catch (_) { return "x"; }
    }).join("|");
  }

  async function load(entry) {
    entry.state = "loading";
    try {
      let blob = await (await fetch(entry.url, { credentials: "same-origin" })).blob();
      if (!/^image\//.test(blob.type)) throw new Error("not a picture");
      if (blob.size > 300 * 1024 && !/svg|gif/.test(blob.type)) {
        const bitmap = await createImageBitmap(blob);
        const scale = Math.min(1, 1280 / Math.max(bitmap.width, bitmap.height));
        const canvas = document.createElement("canvas");
        canvas.width = Math.max(1, Math.round(bitmap.width * scale));
        canvas.height = Math.max(1, Math.round(bitmap.height * scale));
        canvas.getContext("2d").drawImage(bitmap, 0, 0, canvas.width, canvas.height);
        bitmap.close();
        blob = await new Promise((done) => canvas.toBlob(done, "image/webp", 0.8)) || blob;
      }
      if (blob.size > MAX_RESOURCE) throw new Error("too large");
      entry.data = await new Promise((done, failed) => {
        const reader = new FileReader();
        reader.onload = () => done(reader.result);
        reader.onerror = failed;
        reader.readAsDataURL(blob);
      });
      entry.state = "ready";
    } catch (_) {
      entry.state = "failed";
    }
  }

  function valueOf(element) {
    switch (element.tagName) {
      case "INPUT":
        if (element.type === "password" || element.type === "file" || element.type === "hidden") return undefined;
        if (element.type === "checkbox" || element.type === "radio") return element.checked;
        return element.value;
      case "TEXTAREA": return element.value;
      case "SELECT": return element.selectedIndex;
      default: return undefined;
    }
  }

  class Mirror {
    constructor() {
      this.epoch = Math.random().toString(36).slice(2);
      this.seq = 0;
      this.observer = new MutationObserver((records) => this.note(records));
      this.start();
    }

    start() {
      this.ids = new WeakMap();
      this.nodes = new Map();
      this.next = 1;
      this.values = new WeakMap();
      this.mark = null;
      this.clear();
      this.observer.disconnect();
      this.observer.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
    }

    clear() {
      this.children = new Set();
      this.attributes = new Set();
      this.texts = new Set();
      this.removed = new Set();
      this.fresh = new Set();
    }

    note(records) {
      for (const record of records) {
        if (record.type === "childList") {
          this.children.add(record.target);
          for (const node of record.removedNodes) this.removed.add(node);
        } else if (record.type === "attributes") this.attributes.add(record.target);
        else this.texts.add(record.target);
      }
    }

    watchShadow(root) {
      this.observer.observe(root, { subtree: true, childList: true, attributes: true, characterData: true });
    }

    attributesOf(element) {
      const out = {};
      for (const { name, value } of element.attributes) {
        const lower = name.toLowerCase();
        if (lower.startsWith("on") || ADDRESSES.has(lower) || value.length > 20000) continue;
        out[name] = value;
      }
      const style = element.getAttribute("style");
      if (style) out.style = css(style);
      const link = element.getAttribute("href") ?? element.getAttribute("xlink:href");
      if (link !== null) out.href = link.startsWith("#") && element.namespaceURI !== document.documentElement.namespaceURI ? link : "#";
      const picture = element.tagName === "IMG" ? element.currentSrc || element.src
        : element.tagName === "VIDEO" ? element.poster
        : element.tagName === "image" ? link : "";
      if (picture) {
        const number = resource(picture);
        if (number !== null) out["data-nsres"] = String(number);
      }
      if (/^(VIDEO|CANVAS)$/.test(element.tagName) || FRAMES.has(element.tagName)) {
        const box = element.getBoundingClientRect();
        out["data-nsbox"] = `${Math.round(box.width)}x${Math.round(box.height)}`;
      }
      return out;
    }

    childrenOf(node) {
      const out = [];
      const list = node.shadowRoot ? node.shadowRoot.childNodes
        : node.tagName === "SLOT" && node.assignedNodes().length ? node.assignedNodes() : node.childNodes;
      for (const child of list) {
        const packed = this.pack(child);
        if (packed !== null) out.push(packed);
      }
      return out;
    }

    pack(node) {
      const known = this.ids.get(node);
      if (known !== undefined && !this.fresh.has(node)) return known;
      if (node.nodeType === Node.TEXT_NODE) {
        const id = this.remember(node);
        return { i: id, x: node.data };
      }
      if (node.nodeType !== Node.ELEMENT_NODE || SKIPPED.has(node.tagName.toUpperCase())) return null;
      const id = this.remember(node);
      const packed = { i: id, t: node.localName, a: this.attributesOf(node) };
      if (node instanceof SVGElement) packed.s = 1;
      const value = valueOf(node);
      if (value !== undefined) {
        packed.v = value;
        this.values.set(node, value);
      }
      if (node.shadowRoot) this.watchShadow(node.shadowRoot);
      if (!FRAMES.has(node.tagName) && node.tagName !== "VIDEO" && node.tagName !== "CANVAS") packed.c = this.childrenOf(node);
      return packed;
    }

    remember(node) {
      let id = this.ids.get(node);
      if (id === undefined) {
        id = this.next++;
        this.ids.set(node, id);
      }
      this.nodes.set(id, node);
      this.fresh.add(node);
      return id;
    }

    forget(node) {
      const id = this.ids.get(node);
      if (id !== undefined) {
        this.ids.delete(node);
        this.nodes.delete(id);
      }
      for (const child of node.shadowRoot ? node.shadowRoot.childNodes : node.childNodes) this.forget(child);
    }

    changes() {
      const out = [];
      const sent = (node) => this.ids.has(node) && !this.fresh.has(node) && node.isConnected;
      for (let node of this.children) {
        if (node instanceof ShadowRoot) node = node.host;
        if (sent(node)) out.push({ i: this.ids.get(node), c: this.childrenOf(node) });
      }
      for (const node of this.attributes) {
        if (sent(node)) out.push({ i: this.ids.get(node), a: this.attributesOf(node) });
      }
      for (const node of this.texts) {
        if (sent(node)) out.push({ i: this.ids.get(node), x: node.data });
      }
      for (const node of document.querySelectorAll("input,textarea,select")) {
        const value = valueOf(node);
        if (value !== undefined && sent(node) && this.values.get(node) !== value) {
          this.values.set(node, value);
          out.push({ i: this.ids.get(node), v: value });
        }
      }
      for (const node of this.removed) if (!node.isConnected) this.forget(node);
      this.clear();
      return out;
    }

    act({ k, i, x, y, v }) {
      const element = this.nodes.get(i);
      if (k === "scroll") {
        const target = element && element !== document.documentElement && element !== document.body ? element : document.scrollingElement;
        if (target) target.scrollTop = v * (target.scrollHeight - target.clientHeight);
        return;
      }
      if (!element?.isConnected || element.nodeType !== Node.ELEMENT_NODE) return;
      if (k === "click") {
        if (element.tagName === "INPUT" && element.type === "file") return;
        const box = element.getBoundingClientRect();
        const at = {
          bubbles: true, cancelable: true, composed: true, view: window, button: 0, detail: 1,
          clientX: box.left + box.width * x, clientY: box.top + box.height * y,
        };
        const pointer = { ...at, pointerId: 1, pointerType: "mouse", isPrimary: true };
        element.dispatchEvent(new PointerEvent("pointerdown", { ...pointer, buttons: 1 }));
        element.dispatchEvent(new MouseEvent("mousedown", { ...at, buttons: 1 }));
        element.closest("a,button,input,select,textarea,[tabindex]")?.focus?.({ preventScroll: true });
        element.dispatchEvent(new PointerEvent("pointerup", pointer));
        element.dispatchEvent(new MouseEvent("mouseup", at));
        element.dispatchEvent(new MouseEvent("click", at));
        return;
      }
      if (k === "value") {
        if (element.tagName === "SELECT") element.selectedIndex = v;
        else if (/^(INPUT|TEXTAREA)$/.test(element.tagName) && element.type !== "file") {
          // Past what a framework put over the property, so that it notices.
          const own = element.tagName === "INPUT" ? HTMLInputElement : HTMLTextAreaElement;
          Object.getOwnPropertyDescriptor(own.prototype, "value").set.call(element, String(v));
        } else return;
        element.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
        element.dispatchEvent(new Event("change", { bubbles: true }));
        return;
      }
      if (k === "enter") {
        const key = { key: "Enter", code: "Enter", keyCode: 13, which: 13, bubbles: true, cancelable: true, composed: true };
        const go = element.dispatchEvent(new KeyboardEvent("keydown", key));
        element.dispatchEvent(new KeyboardEvent("keyup", key));
        if (go && element.tagName === "INPUT") element.form?.requestSubmit();
      }
    }

    answer(question) {
      this.note(this.observer.takeRecords());
      for (const act of question.acts || []) {
        try { this.act(act); } catch (_) { /* the page's own trouble */ }
      }
      this.note(this.observer.takeRecords());
      const whole = question.epoch !== this.epoch || question.seq !== this.seq;
      if (whole) this.start();
      const answer = { epoch: this.epoch, seq: ++this.seq, title: document.title };
      const mark = sheetsMark();
      if (mark !== this.mark) {
        this.mark = mark;
        answer.css = sheets().map((sheet) => sheetText(sheet)).join("\n");
      }
      if (whole) {
        answer.root = this.pack(document.documentElement);
        this.fresh.clear();
      } else {
        const changes = this.changes();
        if (changes.length) answer.changes = changes;
      }
      const ready = {};
      let size = 0;
      let waiting = false;
      for (const number of question.want || []) {
        const entry = byNumber[number];
        if (!entry || entry.state === "failed") ready[number] = null;
        else if (entry.state === "new") { void load(entry); waiting = true; }
        else if (entry.state === "loading" || size > ANSWER_BUDGET) waiting = true;
        else {
          ready[number] = entry.data;
          size += entry.data.length;
        }
      }
      if (Object.keys(ready).length) answer.resources = ready;
      if (waiting) answer.waiting = true;
      return answer;
    }
  }

  window.__NETSANCTUM_MIRROR__ = (question) => {
    let mirror = mirrors.get(question.viewer);
    if (!mirror) {
      if (mirrors.size >= 4) return JSON.stringify({ error: "busy" });
      mirror = new Mirror();
      mirrors.set(question.viewer, mirror);
    }
    clearTimeout(mirror.timer);
    mirror.timer = setTimeout(() => {
      mirror.observer.disconnect();
      mirrors.delete(question.viewer);
      if (!mirrors.size) for (const entry of byNumber) if (entry.state === "ready") { entry.state = "new"; entry.data = null; }
    }, IDLE);
    return JSON.stringify(mirror.answer(question));
  };
})();
