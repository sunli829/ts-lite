// A closure with a rest parameter called by reflection gets the arguments
// from its position on as its array (as JavaScript calls it).
import { call1, call3 } from "reflect";
const all: unknown = (...args: unknown[]): void => {
  console.log(args.length, args);
};
call1(all, "a");
call3(all, 1, "b", true);
const tail: unknown = (first: string, ...rest: number[]): void => {
  console.log(first, rest);
};
call3(tail, "x", 1, 2);
