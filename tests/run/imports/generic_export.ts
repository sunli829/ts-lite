import { wrapAndGet, pairOf } from "./modules/generic_lib";

print(wrapAndGet("hello"));
print("" + wrapAndGet(42));
const p = pairOf("k", 9);
print(p[0] + "=" + p[1]);
