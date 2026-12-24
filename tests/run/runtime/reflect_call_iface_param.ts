// A function read from an `any` and called (by reflection) converts its
// arguments to its parameters' types, also an interface the program uses
// nowhere else (a handler given fewer parameters than its type has).
interface Point {
  x: number;
  y: number;
}
interface PressEvent {
  position: Point;
  clickCount: number;
}
interface Props {
  onPress?: (e: PressEvent) => void;
}
function view(p: Props): any {
  return p.onPress;
}
const h: any = view({ onPress: () => console.log("pressed") });
h(JSON.parse('{"position":{"x":1,"y":2},"clickCount":1}'));
