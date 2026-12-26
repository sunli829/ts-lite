const FACTORS = [
  { name: "Value", ours: 72, index: 46, peers: 64 },
];
const BENCHMARKS = [
  { value: "index", label: "vs Index" },
  { value: "peers", label: "vs Peers" },
] as const;
type Benchmark = (typeof BENCHMARKS)[number]["value"];
function g(k: Benchmark) { const f = FACTORS[0]; const v: number = f[k]; return v; }
function h(k: "index" | "peers") { const f = FACTORS[0]; const v: number = f[k]; return v; }
let b: Benchmark = "peers";
const bench = () => b;
const z: Benchmark = bench();
console.log(g("index"), h("peers"), z);
