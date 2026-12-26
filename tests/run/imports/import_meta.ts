// `import.meta.url`: the module's file URL.
const u: string = import.meta.url;
console.log(u.startsWith("file:///"), u.endsWith("im.ts"));
