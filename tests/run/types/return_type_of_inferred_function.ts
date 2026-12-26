// `ReturnType<typeof f>` where `f` has an inferred return type, used
// before and after `f` is declared.
type Later = ReturnType<typeof makeLater>;
function useLater(props: { menu: Later }): number {
  return props.menu.count();
}
function makeLater(n: () => number) {
  return { count: () => n() + 1 };
}

function makeEarlier(n: () => number) {
  const open = (): void => {};
  return { open, count: () => n() + 2 };
}
type Earlier = ReturnType<typeof makeEarlier>;
function useEarlier(props: { menu: Earlier }): number {
  props.menu.open();
  return props.menu.count();
}

const m = makeLater(() => 1);
console.log(typeof m.count, useLater({ menu: m }));
console.log(useEarlier({ menu: makeEarlier(() => 1) }));
