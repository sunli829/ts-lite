// A generic alias instantiated in another module resolves its body where it
// is declared (`RecursiveArray` is not imported here).
import type { TextProps, TextStyle, StyleProp } from "./modules/style_types";
const s: StyleProp<TextStyle> = [{ size: 1 }, [null, { color: "red" }]];
const t: TextProps = { style: s, id: "t" };
console.log(JSON.stringify(t));
