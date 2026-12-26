// `C & { p?: T }` and `"p" in c`: properties a class does not declare,
// read by name from the object and checked (design doc 11.17).
class FsError extends Error {
  code = "ENOENT";
}
class Other extends Error {}

function fail(): never {
  throw new FsError("nope");
}

try {
  fail();
} catch (e) {
  const { code } = e as Error & { code?: string };
  console.log(code);
  const error = e as Error & { code?: string };
  console.log(error.message, error.code, error instanceof Error);
  const plain: Error = error;
  console.log(plain.message);
  try {
    throw error;
  } catch (again) {
    console.log("rethrown", (again as Error).message);
  }
}
console.log((new Other("o") as Error & { code?: string }).code);

// A callback taking the wider type where `(e: Error) => void` is expected.
function onFail(cb: (e: Error) => void): void {
  cb(new FsError("cb"));
}
onFail((e: Error & { code?: string }) => console.log(`failed ${e.code}`));

// `"code" in error` narrows to `Error & { code: unknown }`.
function check(error: unknown): string {
  if (!(error instanceof Error) || !("code" in error) || error.code !== "ENOENT") {
    return "rethrow";
  }
  return "handled " + error.message;
}
console.log(check(new FsError("a")), check(new Other("b")), check("str"));
const e: Error = new FsError("c");
console.log("code" in e, "message" in e, "nope" in e);
