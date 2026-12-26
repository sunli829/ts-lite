// JSON.parse<T> into string literal types: the string must be one of them.
type Idiom = "phone" | "pad" | "desktop";
interface Facts {
  os: "ios" | "macos";
  idiom: Idiom;
  version: string;
}
const facts = JSON.parse<Facts>('{"os":"macos","idiom":"desktop","version":"15.1"}');
const idiom: Idiom = facts.idiom;
console.log(facts.os, idiom, facts.version);
console.log(JSON.parse<"on" | "off">('"off"'));
try {
  JSON.parse<Facts>('{"os":"linux","idiom":"desktop","version":"1"}');
} catch (e) {
  console.log((e as Error).message);
}
const mixed = JSON.parse<Array<"a" | number>>('["a", 2]');
console.log(mixed.length, mixed[0], mixed[1]);
