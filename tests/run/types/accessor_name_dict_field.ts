const p = {
  get code(): boolean {
    return true;
  },
};
interface Classes {
  marks?: Record<string, string> | null;
}
const c = { marks: { bold: "b", code: "c" } };
function use(x: Classes | undefined): void {
  const m = x?.marks;
  console.log(p.code, m ? m["code"] : "none", m ? m["bold"] : "none");
}
use(c);
