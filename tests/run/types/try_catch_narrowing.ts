// After `try { x = f(); } catch { return; }` the assignment holds.
function run(fail: boolean): string {
  let child: { name: string } | undefined;
  try {
    if (fail) throw new Error("no");
    child = { name: "sh" };
  } catch (e) {
    return "failed";
  }
  return child.name;
}
console.log(run(false), run(true));
