type MenuItem =
  | { type: "separator" }
  | { label?: string; disabled?: boolean; onSelect?: () => void; icon?: string; submenu?: readonly (MenuItem | null | undefined | false)[] };
function popup(items: readonly (MenuItem | null | undefined | false)[]): number { return items.length; }
let chosen = "";
console.log(popup([
  { label: "Copy", icon: "c", onSelect: () => { chosen = "Copy"; } },
  { label: "Paste", icon: "p", disabled: true },
  { label: "Share", icon: "s", submenu: [{ label: "Mail", icon: "m", onSelect: () => { chosen = "Mail"; } }] },
]));
