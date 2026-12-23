# nsh integration: known shortcuts and debt

Running list of implementations taken to get nsh running on ts-lite that are
not the final design. Each entry says what was done, why it is not good, and
what a better fix looks like. Remove an entry when it is fixed.

## JSX transform (`crates/nsh-jsx`)

- **JSX values vs expression containers.** `a=<E/>` and `a={<E/>}`, and a
  child `<E/>` vs `{<E/>}`, lower to the same ts-lite AST, so the port cannot
  tell them apart the way the oxc-based compiler does. Output is equivalent
  for nsh's own components, but the generated code may differ for edge cases.
  Fix: keep a flag on `JsxAttr::Named` / `JsxChild::Expr` saying whether the
  source had braces.
- **`import.meta.url` is not rewritten.** The original compiler rewrites it
  for asset resolution. Fix: add `ImportMeta` to the AST, or let the host
  define `import.meta` per module.
- **Scope tracking is our own.** The transform re-derives local bindings
  (`Vec<HashMap<String, bool>>`) instead of using the binder. It can disagree
  with the checker on shadowing corner cases. Fix: run the transform on a
  bound AST, or expose binder results to transforms.

## Runtime typing (`nsh:rt`)

- **Draft `rt.d.ts`.** `merge` returns `any`; `template` / `clone` take
  `unknown`. Fix: give the helpers precise generic signatures once the
  renderer is in Rust.
- **Generated closures lose narrowing.** Getters the transform wraps around
  props (`get x() { return cond ? a : b }`) are checked out of the narrowed
  context of the original JSX. Today this shows up as checker errors in the
  gallery. Fix: the transform should keep narrowed expressions in the same
  function where possible, or the checker should accept the transform's
  output with an "already checked" mark.

## Dynamic features

- **`any` → Record / `number[]` / `any[]` copies.** Converting a dynamic
  object to a typed record or primitive array builds a new value; writes
  through the typed view are not visible through the `any` view (the object
  case writes the converted value back to the property, arrays do not).
- **Method calls through `any` on arrays and strings are unsupported**
  (`(v as any).map(...)` throws). Needs dynamic method lookup plus generic
  instantiation at runtime.
