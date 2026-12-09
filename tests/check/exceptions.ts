throw "not an error";
try {
} catch (e: string) {
}
function f(): number {
  try {
    return 1;
  } finally {
  }
}
function g(): number {
  throw new Error("always");
}
