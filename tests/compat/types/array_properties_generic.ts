// nsh-core/nshs#59
function answer<T>(json: string): T {
  const value = JSON.parse(json) as T & { error?: string };
  if (value.error) throw new Error(value.error);
  return value;
}
console.log(answer<{ a: number }>('{"a":1}').a);
console.log(answer<string[]>('["x"]').length);
