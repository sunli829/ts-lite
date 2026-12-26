type Entry =
  | { type: "separator" }
  | { label?: string; checked?: boolean; onSelect?: () => void; submenu?: Entry[] };
const separator = { type: "separator" } as const;
const groups = [{ title: "A", demos: ["x", "y"] }, { title: "B", demos: ["z"] }];
function items(): { label: string; submenu: Entry[] }[] {
  return [
    {
      label: "Go",
      submenu: [
        { label: "Prev", onSelect: () => console.log("p") },
        separator,
        ...groups.map((g) => ({
          label: g.title,
          submenu: g.demos.map((d) => ({ label: d, checked: d === "y", onSelect: () => console.log(d) })),
        })),
      ],
    },
  ];
}
const show = (es: Entry[], ind: string): void => {
  for (const e of es) {
    if ("type" in e) console.log(ind + "---");
    else { console.log(ind + e.label + (e.checked ? " *" : "")); if (e.submenu) show(e.submenu, ind + "  "); }
  }
};
for (const m of items()) { console.log(m.label); show(m.submenu, "  "); }
