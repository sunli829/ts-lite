export function createMenu(n: () => number) {
  const open = (): void => {};
  return { open, count: () => n() + 1 };
}
export type Menu = ReturnType<typeof createMenu>;
