// An ambient constant of a generic function type is called as the generic
// function: its type parameters inferred from the arguments.
interface PlotProps<T = any> {
  data: T[];
  label?: ((d: T, i: number) => string) | null;
}
declare const Plot: <T = any>(props: PlotProps<T>) => string;
type Step = { name: string; end: number };
const steps: Step[] = [{ name: "a", end: 1 }];
export function draw(): string {
  return Plot({ data: steps, label: (d) => d.name }) + Plot({ data: steps, label: (d: Step) => d.name });
}
// (`T` is `Step`: a label of numbers does not fit.)
export function wrong(): string {
  return Plot({ data: steps, label: (d: number) => String(d) });
}
