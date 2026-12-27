// Draws the page of a tab of another device from what `mirror.js` there tells.
// It is somebody's page, so nothing of it runs: it is built node by node, without
// scripts, handlers and addresses, in a sandboxed frame under the shell's policy.

interface Packed {
  i: number;
  x?: string;
  t?: string;
  a?: Record<string, string>;
  /** SVG. */
  s?: 1;
  v?: string | number | boolean;
  c?: (Packed | number)[];
}

export interface Answer {
  epoch: string;
  seq: number;
  title: string;
  css?: string;
  root?: Packed;
  changes?: Packed[];
  /** Pictures as `data:` addresses; null for one that cannot be had. */
  resources?: Record<string, string | null>;
  waiting?: boolean;
}

export interface Act {
  k: "click" | "value" | "enter" | "scroll";
  i: number;
  x?: number;
  y?: number;
  v?: string | number;
}

const SVG = "http://www.w3.org/2000/svg";
const NEVER = new Set([
  "script", "iframe", "frame", "frameset", "object", "embed", "link", "meta", "base", "style", "template", "noscript",
  "video", "audio", "canvas", "source", "track", "portal", "animate", "set", "animatetransform", "animatemotion",
]);
const ADDRESSES = new Set([
  "src", "srcset", "xlink:href", "action", "formaction", "ping", "poster", "data", "background", "srcdoc", "autofocus",
  "target", "http-equiv", "is",
]);
const EMPTY = "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==";

export class MirrorPage {
  epoch = "";
  seq = 0;
  readonly want = new Set<number>();
  private nodes = new Map<number, Node>();
  private ids = new WeakMap<Node, number>();
  private pictures = new Map<number, string>();
  private css = "";
  private style: HTMLStyleElement | null = null;
  /** Elements whose own `style` names pictures, with the text as it came. */
  private styled = new Map<Element, string>();

  constructor(private readonly document: Document) {}

  apply(answer: Answer): void {
    this.epoch = answer.epoch;
    this.seq = answer.seq;
    let restyle = false;
    for (const [number, data] of Object.entries(answer.resources ?? {})) {
      this.want.delete(Number(number));
      this.pictures.set(Number(number), data?.startsWith("data:image/") ? data : EMPTY);
      restyle = true;
    }
    if (answer.css !== undefined) {
      this.css = answer.css;
      restyle = true;
    }
    if (answer.root) this.rebuild(answer.root);
    for (const change of answer.changes ?? []) this.change(change);
    if (restyle || answer.root) this.restyle(answer.resources);
    if (answer.changes) this.prune();
  }

  /** What is at a point of the frame, as the other side knows it. */
  at(x: number, y: number): { id: number; element: Element; x: number; y: number } | null {
    let element = this.document.elementFromPoint(x, y);
    while (element && !this.ids.has(element)) element = element.parentElement;
    if (!element) return null;
    const box = element.getBoundingClientRect();
    const part = (value: number, size: number) => (size > 0 ? Math.min(1, Math.max(0, value / size)) : 0.5);
    return {
      id: this.ids.get(element) as number,
      element,
      x: part(x - box.left, box.width),
      y: part(y - box.top, box.height),
    };
  }

  idOf(node: Node): number {
    return this.ids.get(node) ?? 0;
  }

  private rebuild(root: Packed): void {
    this.nodes.clear();
    this.ids = new WeakMap();
    this.styled.clear();
    const html = this.document.documentElement;
    for (const name of html.getAttributeNames()) html.removeAttribute(name);
    this.keep(root.i, html);
    this.setAttributes(html, root.a ?? {});
    const head = this.document.createElement("head");
    this.style = this.document.createElement("style");
    head.append(this.style);
    html.replaceChildren(head, ...this.build(root.c ?? []));
  }

  private keep(id: number, node: Node): void {
    this.nodes.set(id, node);
    this.ids.set(node, id);
  }

  private build(list: (Packed | number)[]): Node[] {
    const out: Node[] = [];
    for (const item of list) {
      const node = typeof item === "number" ? this.nodes.get(item) : this.create(item);
      if (node) out.push(node);
    }
    return out;
  }

  private create(packed: Packed): Node {
    if (packed.t === undefined) {
      const text = this.document.createTextNode(packed.x ?? "");
      this.keep(packed.i, text);
      return text;
    }
    const tag = /^[a-z][a-z0-9-]*$/i.test(packed.t) && !NEVER.has(packed.t.toLowerCase()) ? packed.t : packed.s ? "g" : "div";
    const element = packed.s ? this.document.createElementNS(SVG, tag) : this.document.createElement(tag);
    this.keep(packed.i, element);
    this.setAttributes(element, packed.a ?? {});
    element.append(...this.build(packed.c ?? []));
    // After the options of a list.
    if (packed.v !== undefined) this.setValue(element, packed.v);
    return element;
  }

  private setAttributes(element: Element, attributes: Record<string, string>): void {
    for (const name of element.getAttributeNames()) if (!(name in attributes)) element.removeAttribute(name);
    this.styled.delete(element);
    for (const [name, value] of Object.entries(attributes)) {
      const lower = name.toLowerCase();
      if (lower.startsWith("on") || ADDRESSES.has(lower) || (lower === "href" && !value.startsWith("#"))) continue;
      try {
        if (lower === "style") {
          if (value.includes("nsres:")) this.styled.set(element, value);
          (element as HTMLElement).style.cssText = this.resolve(value);
        } else element.setAttribute(name, value);
      } catch {
        // A name the parser took and this call does not.
      }
    }
    const box = /^(\d{1,5})x(\d{1,5})$/.exec(attributes["data-nsbox"] ?? "");
    if (box) {
      const style = (element as HTMLElement).style;
      if (!style.width) style.width = "100%";
      style.maxWidth = `${box[1]}px`;
      style.aspectRatio = `${box[1]} / ${Math.max(1, Number(box[2]))}`;
    }
    this.setPicture(element);
  }

  private setPicture(element: Element): void {
    const number = element.getAttribute("data-nsres");
    if (number === null) return;
    const picture = this.picture(Number(number));
    if (element.localName === "img") element.setAttribute("src", picture ?? EMPTY);
    else if (element.localName === "image") element.setAttribute("href", picture ?? EMPTY);
    else if (picture) (element as HTMLElement).style.background = `center / cover no-repeat url("${picture}")`;
  }

  private picture(number: number): string | undefined {
    const known = this.pictures.get(number);
    if (known === undefined && Number.isInteger(number)) this.want.add(number);
    return known;
  }

  private setValue(element: Element, value: string | number | boolean): void {
    if (element.localName === "input") {
      const input = element as HTMLInputElement;
      if (typeof value === "boolean") input.checked = value;
      else if (input.type !== "file") input.value = String(value);
    } else if (element.localName === "textarea") (element as HTMLTextAreaElement).value = String(value);
    else if (element.localName === "select") (element as HTMLSelectElement).selectedIndex = Number(value);
  }

  private change(change: Packed): void {
    const node = this.nodes.get(change.i);
    if (!node) return;
    if (change.x !== undefined && node.nodeType === 3) (node as Text).data = change.x;
    if (node.nodeType !== 1) return;
    const element = node as Element;
    if (change.a) this.setAttributes(element, change.a);
    if (change.c) {
      const kept = element === this.document.documentElement && this.style?.parentNode ? [this.style.parentNode] : [];
      element.replaceChildren(...kept, ...this.build(change.c));
    }
    if (change.v !== undefined) this.setValue(element, change.v);
  }

  /** As the other side does after each answer: gone from the page, gone from the list. */
  private prune(): void {
    for (const [id, node] of this.nodes) {
      if (!node.isConnected) {
        this.nodes.delete(id);
        this.styled.delete(node as Element);
      }
    }
  }

  private resolve(text: string): string {
    return text.replace(/url\("nsres:(\d+)"\)/g, (_, number: string) => `url("${this.picture(Number(number)) ?? EMPTY}")`);
  }

  private restyle(arrived?: Record<string, unknown>): void {
    if (this.style) this.style.textContent = this.resolve(this.css);
    if (!arrived) return;
    for (const [element, text] of this.styled) (element as HTMLElement).style.cssText = this.resolve(text);
    for (const number of Object.keys(arrived)) {
      for (const element of this.document.querySelectorAll(`[data-nsres="${Number(number)}"]`)) this.setPicture(element);
    }
  }
}
