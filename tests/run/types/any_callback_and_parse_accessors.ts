// A callback whose parameter type the program never reads, called through
// `any` with a JSON object; JSON.parse<T> of an interface a class
// implements with a getter.
interface PressEvent { x: number; y: number }
interface Props { onPress?: (e: PressEvent) => void }
function View(p: Props): void {
  const handlers = new Map<string, any>();
  handlers.set("onPress", p.onPress);
  const h: any = handlers.get("onPress");
  h(JSON.parse('{"x":1,"y":2}'));
}
View({ onPress: () => console.log("pressed") });
View({ onPress: (e) => console.log("at", e.x) });
interface Size2 { width: number; height: number }
interface Bounds2 { origin: number; size: Size2 }
class Rect implements Bounds2 {
  origin = 1;
  get size(): Size2 { return { width: 2, height: 3 }; }
}
const r: Bounds2 = new Rect();
console.log(r.size.width);
const b = JSON.parse<Bounds2>('{"origin":5,"size":{"width":1,"height":2}}');
console.log(b.origin, b.size.height);
const n = JSON.parse<Bounds2 | null>("null");
console.log(n);
