// A stand-in for nsh's renderer (`nsh:rt`) that builds a tree of plain
// nodes, to test what compiled JSX does.
export class Node {
  tag: string;
  props: string[] = [];
  kids: Node[] = [];
  constructor(tag: string) {
    this.tag = tag;
  }
}
function show(v: any): string {
  if (v instanceof Node) return dump(v);
  if (Array.isArray(v)) {
    const xs: any[] = v;
    const parts: string[] = [];
    for (const x of xs) parts.push(show(x));
    return "[" + parts.join(", ") + "]";
  }
  if (typeof v === "function") return "fn:" + show(v());
  return JSON.stringify(v);
}
export function dump(n: Node): string {
  if (n.tag === "#text") return n.props[0];
  const props = n.props.length > 0 ? " " + n.props.join(" ") : "";
  return "<" + n.tag + props + ">" + n.kids.map((k) => dump(k)).join("") + "</" + n.tag + ">";
}
export function element(tag: string): Node {
  return new Node(tag);
}
export function text(s: string): Node {
  const n = new Node("#text");
  n.props.push(JSON.stringify(s));
  return n;
}
export function append(p: Node, c: Node): void {
  p.kids.push(c);
}
function value(v: any): Node {
  if (v instanceof Node) return v;
  const n = new Node("#text");
  n.props.push("{" + show(v) + "}");
  return n;
}
export function insert(p: Node, v: any, marker?: Node): void {
  const n = value(v);
  if (marker === undefined) {
    p.kids.push(n);
  } else {
    p.kids.splice(p.kids.indexOf(marker), 0, n);
  }
}
export function prop(n: Node, name: string, v: any): void {
  n.props.push(name + "=" + show(v));
}
export function bindProp(n: Node, name: string, f: () => any): void {
  n.props.push(name + "=bound:" + show(f()));
}
export function spread(n: Node, source: any, skip?: any): void {
  n.props.push("spread:" + show(source));
}
export function component<R>(render: () => R): R {
  return render();
}
export function bare<R>(c: (props: {}) => R): R {
  return c({});
}
// (Only the parts' count and the first: enough for the tests.)
export function merge<P extends object, R>(c: (props: P) => R, ...parts: (Partial<P> | (() => unknown))[]): R {
  const p: any = parts[0];
  const first = typeof p === "function" ? p() : p;
  const props: any = { first, count: parts.length };
  return c(props);
}
export function cond(when: () => any, then: () => any, otherwise?: () => any): any {
  return when() ? then() : otherwise === undefined ? undefined : otherwise();
}
export function condWith<T>(when: () => T, render: (value: () => NonNullable<T>) => any, otherwise?: () => any): any {
  let last: NonNullable<T> | undefined = undefined;
  return cond(when, (): any => render((): NonNullable<T> => {
    const x = when();
    if (x) last = x as NonNullable<T>;
    return last as NonNullable<T>;
  }), otherwise);
}
export function each(of: () => any, render: any, key?: any): any {
  const xs: any[] = of();
  const out: any[] = [];
  for (let i = 0; i < xs.length; i++) out.push(render(xs[i]));
  return out;
}
export function ref(target: any, node: Node, name?: string): boolean {
  return false;
}
export function list(props: any): any {
  return "list";
}
export function template(desc: any): any {
  return desc;
}
export function clone(desc: any): Node {
  const n = new Node("#text");
  n.props.push("template:" + JSON.stringify(desc));
  return n;
}
