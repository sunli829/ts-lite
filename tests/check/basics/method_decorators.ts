function operator(op: string): (t: unknown) => void {
  return (t: unknown): void => {};
}
class V {
  @operator("+")
  add(o: V): V {
    return o;
  }
}
const v = new V().add(new V());
