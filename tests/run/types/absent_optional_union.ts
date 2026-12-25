class AnimatedNode { v = 1; }
type EnvValue = { env: string };
type DimensionValue = number | `${number}%` | "auto";
type RecursiveArray<T> = readonly (T | RecursiveArray<T>)[];
type StyleProp<T> = T | RecursiveArray<T | false | null | undefined> | false | null | undefined;
interface LayoutStyle { marginBottom?: DimensionValue | EnvValue; width?: DimensionValue }
interface ViewStyle extends LayoutStyle { borderWidth?: number; backgroundImage?: string; backgroundColor?: string | AnimatedNode; opacity?: number | AnimatedNode }
interface Props { style?: StyleProp<ViewStyle>; activeStyle?: StyleProp<ViewStyle> }
function show(s: StyleProp<ViewStyle>): string {
  if (!s) return "none";
  if (Array.isArray(s)) return "arr " + s.length;
  const v = s as ViewStyle;
  return `${v.opacity} ${v.marginBottom} ${v.backgroundColor} ${v.borderWidth}`;
}
function View(p: Props): void { console.log(show(p.style), show(p.activeStyle)); }
const pressed = { opacity: 0.7 };
const mb = { marginBottom: 4 };
const clearRun = { backgroundColor: "transparent", backgroundImage: "none", borderWidth: 0 } as const;
View({ style: { width: 3 }, activeStyle: pressed });
View({ style: mb, activeStyle: clearRun });
View({ style: [mb, false, pressed] });
