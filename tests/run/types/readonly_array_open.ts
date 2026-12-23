type WM = "normal" | "maximized";
const MODES: readonly { value: WM; label: string }[] = [{ value: "normal", label: "W" }, { value: "maximized", label: "M" }];
function Seg<T extends string>(props: { options: readonly { value: T; label: string; count?: number }[]; value: T }) {
  return props.options.map((o) => `${o.label}:${o.count}`).join(",") + props.value;
}
function Seg2(props: { options: readonly { value: WM; label: string; count?: number }[] }) { return props.options.length; }
const st: { mode: WM } | null = { mode: "normal" };
console.log(Seg({ options: MODES, value: st?.mode ?? "normal" }), Seg2({ options: MODES }));
