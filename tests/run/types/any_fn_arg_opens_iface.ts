// `any` as a function type in an argument: the function's result, an
// object read from JSON, converts to the interface it returns.
interface Copies {
  count: number;
}
function mk(): any {
  const x: any = JSON.parse('{"count":3}');
  return (): any => x;
}
function use(f: () => Copies): void {
  console.log("arg", f().count);
}
const g: any = mk();
use(g);
