interface Opts { storage?: Record<string, string> | null; width?: number | null; height?: number | null; network?: "live" | Record<string, () => number> | null }
function open(o?: Opts | null): string { return `${o?.width}x${o?.height} ${JSON.stringify(o?.storage)} ${o?.network === "live" ? "live" : typeof o?.network}`; }
const desktop = { platform: "macos", width: 1200, height: 2400, storage: { lastDemo: "Editor" } } as const;
console.log(open(desktop));
console.log(desktop.platform, desktop.width);
