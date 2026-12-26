// `declare module "m" { interface I { ... } }` in a module merges its
// members into module `m`'s `I`.
import "./modules/tokens_aug";
import { type Tokens, tokenNames } from "./modules/tokens_lib";

const t: Tokens = { accent: "red", radius: 4 };
console.log(t.accent, t.radius + 1);
console.log(tokenNames(t).join(","));
type Name = keyof Tokens;
const n: Name = "radius";
console.log(n);
