class AN { v = 1; }
class AV extends AN { set(x: number) { this.v = x; } }
type TS = { translateX: number | AN } | { rotate: string | AN } | { scaleX: number | AN };
type VS = { opacity?: number | AN; transform?: string | TS[] };
type SP = VS | false | null | undefined | readonly SP[];
function render(s: SP): string {
  if (!s || Array.isArray(s)) return "?";
  const v = s as VS;
  const t = v.transform;
  if (t === undefined || typeof t === "string") return "s";
  return t.map((x) => ("translateX" in x ? "tx" : "rotate" in x ? "r" : "sx")).join(",") + (v.opacity instanceof AN);
}
const shake = { opacity: new AV(), transform: [{ translateX: new AV() }, { rotate: new AV() }, { scaleX: new AN() }] as [{ translateX: AV }, { rotate: AV }, { scaleX: AN }] };
console.log(render(shake));
