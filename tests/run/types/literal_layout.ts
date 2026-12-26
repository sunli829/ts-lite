// An object literal constant used as an interface with optional properties
// (`width?: number | null`) is created in that interface's layout.
interface Options {
  width?: number | null;
  height?: number | null;
  platform?: "macos" | "linux";
  storage?: Record<string, string> | null;
}
function openApp(name: string, options?: Options | null): string {
  const o = options ?? {};
  return `${name} ${o.width} ${o.height} ${o.platform} ${JSON.stringify(o.storage)}`;
}
const desktop = { platform: "macos", width: 600, height: 500 } as const;
console.log(openApp("a", desktop));
console.log(openApp("b", desktop));
function run(): void {
  const wide = { width: 1200, height: 800 };
  console.log(openApp("c", wide));
  console.log(openApp("d", { ...wide, storage: { k: "v" } }));
}
run();
function nested(): void {
  const box = { width: 120, height: 32 } as const;
  const show = (name: string) => openApp(name, box);
  const twice = () => [1, 2].map((i) => openApp(`n${i}`, box));
  console.log(show("e"), twice().join(" | "));
}
nested();
