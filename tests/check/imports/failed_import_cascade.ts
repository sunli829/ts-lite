// A failed import is reported once: its names are errors, silently.
import { Foo, type Bar, baz } from "nope-mod";
let x: Bar = new Foo(1);
baz({ cb: ({ a, b }) => a + b });
const { p, q } = baz();
console.log(x, p, q);
