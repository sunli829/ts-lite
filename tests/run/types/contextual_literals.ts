// Contextual types: `as const` arrays iterate their literals, an array
// literal assigned to a pattern of variables takes their types, and a
// function by name may take fewer parameters than an inferred type.
type Outcome = "nominal" | "abort" | "hard";
let outcome: Outcome = "nominal";
let note = "x";
[outcome, note] = ["abort", "low"];
function focusInput(id: "composer" | "notes"): string { return id; }
for (const id of ["composer", "notes"] as const) console.log(focusInput(id));
type Component<P = {}> = (props: P) => string;
function mount<P extends object>(app: Component<P>): string { return app({} as P); }
function App(): string { return "app"; }
console.log(outcome, note, mount(App));
let a = 1, b = 2;
[a, b] = [b, a];
console.log(a, b);
