// A function called through `any` with a dynamic object (`JSON.parse`'s)
// for a parameter of interface type: the object converts, its properties
// read by name.
interface Modifiers {
  shift: boolean;
}
interface KeyEvent {
  key: string;
  modifiers: Modifiers;
}
const handlers: Map<string, any> = new Map<string, any>();
handlers.set("down", (e: KeyEvent): void => {
  console.log(e.key, e.modifiers.shift);
});
const event: any = JSON.parse('{"key":"a","modifiers":{"shift":true},"extra":1}');
handlers.get("down")(event);
const f = (e: KeyEvent): string => e.key + "!";
const g: any = f;
console.log(g(event));
