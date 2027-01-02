// nsh-core/nshs#64: other references change the elements of the same array.
const key: [string, ...(string | number)[]] = ["a", 1, "c"];
const all: (string | number)[] = key;
all[0] = "z";
console.log(key[0].toUpperCase(), key.length);
all.reverse();
console.log(key[0], all === key, key.join());
all.unshift("first");
console.log(key[0].length, key[3].toString());
const objects: [{ id: number }, ...unknown[]] = [{ id: 1 }, "x"];
const plain: unknown[] = objects;
plain[0] = { id: 5 };
console.log(objects[0].id, plain.length);
const [first, ...others] = objects;
first.id++;
console.log(objects[0].id, others.length);
export {};
