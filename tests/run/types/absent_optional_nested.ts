type Easing = "linear" | "easeOut";
interface Motion { duration?: number; easing?: Easing }
interface PlotMotion { appear?: Motion; enter?: Motion; exit?: Motion }
type FontVariant = "tabular-nums" | "small-caps";
interface TextStyle { color?: string; fontVariant?: readonly FontVariant[]; fontSize?: number }
interface AnimConfig { type?: "easeInEaseOut" | "linear"; property?: "opacity" | "scaleXY" }
interface LayoutAnimationConfig { duration: number; create?: AnimConfig; update?: AnimConfig; delete?: AnimConfig }
function plot(m?: PlotMotion | null): string {
  return `${m?.appear?.duration} ${m?.appear?.easing} ${m?.enter?.duration} ${m?.exit?.easing}`;
}
function text(s: TextStyle | false | null | undefined): string {
  return s ? `${s.color} ${s.fontVariant?.join(",")} ${s.fontSize}` : "none";
}
function anim(c: LayoutAnimationConfig): string {
  return `${c.duration} ${c.create?.type} ${c.create?.property} ${c.update?.type} ${c.delete?.property}`;
}
const motion = { appear: { duration: 800, easing: "easeOut" as const }, enter: { duration: 120 }, exit: { duration: 160 } };
const num = { color: "red", fontSize: 12, fontVariant: ["tabular-nums" as const] };
const cfg = { duration: 450, create: { type: "easeInEaseOut" as const, property: "opacity" as const }, update: { type: "easeInEaseOut" as const }, delete: { type: "easeInEaseOut" as const, property: "opacity" as const } };
console.log(plot(motion), plot(null));
console.log(text(num), text(false));
console.log(anim(cfg));
const m2: PlotMotion = motion;
