// An optional callback as one of a function type taking more parameters.
interface PressEvent { x: number }
interface Props { onPress?: (e: PressEvent) => void }
function press(p: Props): void { if (p.onPress) p.onPress({ x: 3 }); else console.log("none"); }
function make(cb: (() => void) | undefined): Props { return { onPress: cb }; }
press(make(() => console.log("pressed")));
press(make(undefined));
const anyCb: ((n: number) => void) | null = (n: unknown) => console.log("n", n);
if (anyCb) anyCb(5);
