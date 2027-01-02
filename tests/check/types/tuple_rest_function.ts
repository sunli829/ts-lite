// A function among the fixed elements of an array is read as of the common
// type, as what is there cannot be checked to be one.
const h: [(() => string) | undefined, ...string[]] = [() => "f", "b"];
h.reverse();
if (h[0]) console.log(h[0]());
