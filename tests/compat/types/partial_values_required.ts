// The values of properties that may be undefined stay so, beside a type with the same ones optional.
type Maybe = { x: number | undefined };
type Opt = { x?: number };
const opt: Opt = { x: 1 };
console.log(Object.values(opt)[0].toFixed(1));
const maybe: Maybe = opt as Maybe;
const list: (number | undefined)[] = Object.values(maybe);
list.push(undefined);
console.log(list.length);
{
  type Opt = { x: number | undefined };
  const opt: Opt = { x: undefined };
  const got = Object.values(opt);
  got.push(undefined);
  console.log(got.length);
}
