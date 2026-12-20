type Component<P = {}> = (props: P) => string;
interface Options<T> {
  initial?: T;
}
export function mount<P extends object>(app: Component<P>, props?: P): number {
  return app(props ?? ({} as P)).length;
}
export function start<T>(value: T, options: Options<T>): T {
  return options.initial ?? value;
}
