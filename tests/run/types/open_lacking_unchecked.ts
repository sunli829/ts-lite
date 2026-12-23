// An object converted to an object type it lacks optional properties of,
// whose types cannot be checked at run time (unions with functions): they
// read as `undefined`.
type Node = string | number | (() => Node) | Node[] | undefined;
interface Props {
  title?: string;
  children?: Node;
  style?: { color?: string };
}
const header = { style: { color: "red" } } as const;
const p: Partial<Props> = header;
console.log(p.style?.color, p.children === undefined, p.title);
