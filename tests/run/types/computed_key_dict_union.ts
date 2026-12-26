interface Resp { status?: number; body?: unknown; error?: string }
interface Opts { network?: "live" | Record<string, Resp | ((req: string) => Resp | Promise<Resp>)> | null }
const U0 = "x";
const URL = `https://${U0}/posts`;
function show(o: Opts): void {
  const n = o.network;
  if (n === "live" || n == null) { console.log("live"); return; }
  for (const k of Object.keys(n)) { const v = n[k]; console.log(k, typeof v === "function" ? JSON.stringify(v("r")) : JSON.stringify(v)); }
}
show({ network: { [URL]: { body: [{ id: 1 }] } } });
show({ network: { [URL]: { error: "offline" } } });
let asked = 0;
show({ network: { [URL]: () => ({ body: [{ id: ++asked }] }) } });
show({ network: "live" });
