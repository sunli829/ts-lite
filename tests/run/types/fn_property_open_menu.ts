// A recursive menu type converted to another, with function-typed properties.
type Role = "about" | "quit" | "zoom" | "toggleFullScreen";
type MenuItem =
  | { type: "separator" }
  | {
      label?: string;
      role?: Role;
      onSelect?: () => void;
      submenu?: readonly (MenuItem | null | undefined | false)[];
    };
function setMenu(items: readonly (MenuItem | null | undefined | false)[] | null): void {
  const walk = (xs: readonly (MenuItem | null | undefined | false)[], d: number): void => {
    for (const x of xs) {
      if (!x || "type" in x) continue;
      console.log(" ".repeat(d) + x.label);
      x.onSelect?.();
      if (x.submenu) walk(x.submenu, d + 1);
    }
  };
  walk(items ?? [], 0);
}
type Entry =
  | { type: "separator" }
  | { label?: string; role?: "quit" | "about"; onSelect?: () => void; submenu?: Entry[] };
function items(): { label: string; submenu: Entry[] }[] {
  return [{ label: "File", submenu: [{ label: "New", onSelect: () => console.log("new!") }, { type: "separator" }, { role: "quit" }] }];
}
setMenu(items());
