// An array of tuples written through an array of a wider type.
const pairs: [number, string][] = [[1, "a"]];
const wide: (string | [number, string])[] = pairs as (string | [number, string])[];
wide.push([2, "b"]);
console.log(pairs.length, pairs[1][0] + pairs[1][1]);
