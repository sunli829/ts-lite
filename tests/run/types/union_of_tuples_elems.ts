function each<T>(of: readonly T[] | null | undefined, f: (item: () => T) => void): void {
  if (of) for (const x of of) f(() => x);
}
const rows = [["cover", "contain"], ["fill", "none"]] as const;
each(rows, (row) => each(row(), (mode) => console.log(mode())));
const r2 = rows[0] as (typeof rows)[number];
each(r2, (m) => console.log(m()));
