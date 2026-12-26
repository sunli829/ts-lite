// Writes the expected output of every compatibility case from the official
// TypeScript compiler and Node.js: `tests/compat/**/*.ts` is type checked
// with `tsc --strict` (a case must have no errors), compiled to JavaScript
// and run with node; its standard output (and an `uncaught Name: message`
// line for an uncaught error) becomes `*.out`. ts-lite must print the same
// (`crates/ts-lite/tests/lang.rs`, `compat_programs`).
//
//   node tests/compat/bless.mjs [substring]
//
// Set `TYPESCRIPT` to the path of the `typescript` package (6.0.3) if it is
// not the global one.

import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);
const tsPath =
  process.env.TYPESCRIPT ??
  path.join(
    process.env.APPDATA ?? "",
    "npm/node_modules/typedoc/node_modules/typescript",
  );
const ts = require(tsPath);

const options = {
  strict: true,
  target: ts.ScriptTarget.ES2022,
  module: ts.ModuleKind.CommonJS,
  lib: ["lib.es2023.d.ts", "lib.dom.d.ts"],
  types: [],
  noEmitOnError: true,
};

// Reports an uncaught error the way the ts-lite test harness does.
const prologue = `"use strict";
const __report = (e) => {
  const name = e && typeof e === "object" && "name" in e ? e.name : "Error";
  const message = e && typeof e === "object" && "message" in e ? e.message : String(e);
  console.log("uncaught " + name + ": " + message);
  process.exit(0);
};
process.on("uncaughtException", __report);
process.on("unhandledRejection", __report);
`;

function cases(dir, out) {
  for (const name of fs.readdirSync(dir).sort()) {
    const p = path.join(dir, name);
    if (fs.statSync(p).isDirectory()) cases(p, out);
    else if (name.endsWith(".ts")) out.push(p);
  }
  return out;
}

const filter = process.argv[2];
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "tsl-compat-"));
let failed = 0;
for (const file of cases(here, [])) {
  if (filter && !file.includes(filter)) continue;
  const program = ts.createProgram([file], options);
  const diags = ts.getPreEmitDiagnostics(program);
  if (diags.length > 0) {
    failed++;
    console.error(`${path.relative(here, file)}: tsc reports errors:`);
    console.error(
      ts.formatDiagnostics(diags, {
        getCanonicalFileName: (f) => f,
        getCurrentDirectory: () => here,
        getNewLine: () => "\n",
      }),
    );
    continue;
  }
  let js = "";
  program.emit(program.getSourceFile(file), (_, text) => (js = text));
  const jsFile = path.join(tmp, path.basename(file, ".ts") + ".cjs");
  fs.writeFileSync(jsFile, prologue + js);
  const out = execFileSync(process.execPath, [jsFile], {
    encoding: "utf8",
    env: { ...process.env, TZ: "UTC" },
  });
  fs.writeFileSync(file.replace(/\.ts$/, ".out"), out.replace(/\r\n/g, "\n"));
}
fs.rmSync(tmp, { recursive: true, force: true });
if (failed > 0) {
  console.error(`${failed} case(s) failed`);
  process.exit(1);
}
