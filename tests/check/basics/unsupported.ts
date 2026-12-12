eval("1 + 1");

function f(a: number) {
  return arguments;
}

Object.setPrototypeOf(f, null);
