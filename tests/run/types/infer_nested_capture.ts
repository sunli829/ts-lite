// A callback whose parameter is typed by the call's inferred type argument,
// capturing it in a nested closure holding an accessor object literal.
interface L<T> {
  each: readonly T[];
  children: (item: () => T) => string;
}
function list<T>(props: L<T>): string {
  return props.each.map((x) => props.children(() => x)).join(",");
}
function component<R>(render: () => R): R {
  return render();
}
function button(p: { get label(): string }): string {
  return p.label;
}
console.log(
  list({
    each: [7, 8],
    children: (task) => component(() => button({ get label() { return "v" + task(); } })),
  }),
);
