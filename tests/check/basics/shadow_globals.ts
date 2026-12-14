// Shadowing a library global is allowed once; declaring a name twice is not.
export {};

class Map {}
class Map {}
function isNaN(): void {}
const isNaN = 1;
