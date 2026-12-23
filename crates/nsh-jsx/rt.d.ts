// Typed declarations of nsh's renderer functions (`nsh:rt`) that the
// compiled JSX calls: a draft, for checking compiled code with ts-lite.
import type { JSX, ViewRef } from "nsh/types";

type Element = JSX.Element;

export declare function element(tag: string): ViewRef;
export declare function text(value: string): ViewRef;
export declare function append(parent: ViewRef, child: ViewRef): void;
export declare function insert(parent: ViewRef, value: Element, marker?: ViewRef): void;
export declare function prop(node: ViewRef, name: string, value: unknown): void;
export declare function bindProp(node: ViewRef, name: string, value: () => unknown): void;
export declare function spread(node: ViewRef, source: unknown, skip?: Record<string, number>): void;
export declare function component<P, R>(c: (props: P) => R, props: P): R;
export declare function cond(when: () => unknown, then: () => Element, otherwise?: () => Element): Element;
export declare function each<T>(
  of: () => readonly T[],
  render: (item: T, index: () => number) => Element,
  key?: (item: T) => unknown,
): Element;
export declare function merge(...parts: unknown[]): any;
export declare function ref(target: unknown, node: unknown, name?: string): boolean;
export { List as list } from "nsh";
export declare function template(desc: unknown): unknown;
export declare function clone(template: unknown): ViewRef;
