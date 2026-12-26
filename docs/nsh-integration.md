# nsh integration: known shortcuts and debt

Running list of implementations taken to get nsh running on ts-lite that are
not the final design. Each entry says what was done, why it is not good, and
what a better fix looks like. Remove an entry when it is fixed.

## Where things are

- ts-lite side: `main` (`nsh-support`, worktree `conformance-gaps`, is merged)
  (`crates/nsh-jsx`: nsh's JSX compiler as a ts-lite syntax transform).
- nsh side: worktree `.worktree/tsl-integration` of the nsh checkout
  (`E:/work/nsh`, `~/work/nsh`), branch `tsl-integration`
  (on nsh main `92c6396d6`, 2026-12-24):
  - `crates/nsh-tsl`: the runtime. TypeScript sources in `runtime/`
    (`reactive.ts` the graph, `rt.ts` the renderer `nsh:rt`, `nsh.ts`,
    `desktop.ts`, `components.ts` the UI sets' components); `src/lib.rs`
    compiles the app with ts-lite + `NshJsx` and turns the host module
    `native:nsh` into `nsh_core::Op`s; `src/payload.rs` encodes event
    payloads; `src/ui_sets.rs` + `src/json_host.rs` serve UI sets;
    `src/stubs.rs` makes the public modules from nsh's declarations;
    `src/assets.rs` the modules of imported assets.
  - Tests: `tests/counter.rs`, `tests/examples.rs` (keyboard-capture, a
    fixture with `nsh/base`'s `Button` and `Input`).
  - `nsh-engine` feature `tsl`: `BundleCode::TsLite { path, source }`,
    `Bundle::ts_lite`, `src/script_tsl.rs` (a `Script` over `nsh_tsl::App`),
    test `tests/tsl.rs` (the counter example end to end).
  - Run: `cargo test -p nsh-tsl` and
    `cargo test -p nsh-engine --no-default-features --features tsl --test tsl`.
  - Survey of `examples/*/App.tsx`: `cargo test -p nsh-tsl --test examples
    survey -- --ignored --nocapture`; one example's errors in full:
    `NSH_EXAMPLE=tasks/App.tsx cargo test -p nsh-tsl --test examples one --
    --ignored --nocapture`.

## Status (2026-12-25)

Examples that start: counter, desktop, embedded, extra, gallery, hopper,
host-echo, keyboard-capture, post-editor, rust-exports, tasks, tray (12
of 12). post-editor runs on the engine (`nsh-engine` `tests/tsl.rs`): its
app crate's rich editor extensions (`richExtension("securityTag")`, which
the set's setup registers when the core takes the registry; nsh-tsl's
`one` tool has no core, so they are missing there) and module, the post it
starts from going out as the HTML it came in as.
rust-exports runs end to end on the engine (`nsh-engine` `tests/tsl.rs`:
its module, class, callbacks and Rust signal). hopper renders its tabs,
canvases and animations. The whole gallery (`examples/gallery/App.tsx`,
every demo's module) compiles and starts (3787 ops), in a window on
Windows and macOS. Gallery demos that
start on their own: Updater,
Animations, ReactivityDemo (`computed(async)`, `resource`,
`linkedSignal`, `Loading`), TextViewDemo (`keymap`), System and Chat
(web globals), RichEditorDemo, Images, Media, StandardActions (`fs`,
`process`, `crypto`, `path`, `zlib`, the global `WebSocket`); Styles,
MediaSessionDemo, DragAndDropDemo check cleanly.

Website demos (`website/demos/*.tsx`, the `survey_website` tool in
`tests/examples.rs`): 86 of 87 start on the ts-lite VM. `el-split-view.tsx`
does not: line 36 puts `hoverFill()` (a style, `{ backgroundColor }`)
where a color goes, which tsc rejects too (nsh's demo is wrong; left as
is). The survey mounts each, then answers its views' layout listeners
(three rounds, a 900×700 frame) and counts the ops and the views laid
out; it does not compare what they draw with QuickJS's.

**On the web** (2026-12-25): `nsh run | build | package --vm tsl --target
web` (the CLI's feature `tsl`) type-checks the app with ts-lite and has the
browser's engine run it: no VM there. What only ts-lite's language has is
rewritten to TypeScript (`tsl-js`, `Vm::compile_js` with `keep_types`),
through `nsh_tsl::check` and nsh-bundler's `Checker`; nsh's bundler does the
rest, hot reload too (`docs/platforms.md` section 6, nsh's `docs/dev/web.md`
"ts-lite"). Checked in Chromium: the gallery's 91 pages show the same text
as a plain build's but for live numbers and times, with the same two errors
(an image offline, `Tray` without a window); counter's buttons work; the dev
server reloads a change and shows a type error until it is fixed. All 14
examples bundle, and 86 of 87 website demos (not `el-split-view`, above).
Not checked: other browsers, `nsh test --vm tsl --target web`.

**In a native window** (2026-12-25): `nsh-platform-windows`'s example
`tsl_run` (feature `tsl`, built without `js`) runs an app's `App.tsx` on
ts-lite in a real window, compiled from its sources on disk:

```sh
cargo run -p nsh-platform-windows --no-default-features \
    --features tsl,shader,editor,rich-editor,plot,term,highlight,math,emoji-picker,svg,net,webview,media,webp \
    --example tsl_run -- examples/counter/App.tsx
```

**`nsh run --vm tsl`** (2026-12-25): the CLI runs an app on ts-lite.
`nsh-windows-host` has features `js` (default: QuickJS, `--dev-server` /
`--bundle`) and `tsl` (`--ts-lite <App.tsx>`, built with
`--no-default-features --features tsl`); `nsh_platform_windows::ts_lite_app`
makes the app from the entry and its `nsh.json` (window, id, capabilities,
assets in place), which `tsl_run` uses too. `nsh-macos-host` and
`nsh_platform_macos` have the same features and functions
(`--target macos`); what both read of the entry and its `nsh.json` is
`nsh_engine::TsLiteApp` (an `nsh.json` that does not parse is an error).
`nsh run --vm tsl` builds the target's host from the checkout
(`runtime::ts_lite_host`, or `NSH_TSL_HOST`), copies it beside the QuickJS
one as `nsh-windows-host-tsl.exe` / `nsh-macos-host-tsl` and starts it with
the entry's path and the dev server (`--dev-server … --ts-lite <entry>`,
through `run_local`). The platform's `dev` feature no longer implies `js`
(the host's `js` / `tsl` features pick the VM and the parts); the dev
client of a ts-lite host (`dev::set_ts_lite_entry`) takes each bundle the
server sends as the signal to compile the entry again from disk, with the
bundle's `nsh.json` options, and drops hot patches (the bundle follows).
So the update prompt / Ctrl+R / F5, the log forwarded to the terminal and
the error overlay work as on QuickJS (checked on a copy of the counter: an
edit reloads, a type error shows `error[TSL2001]` in the overlay). ts-lite's
`Error::Compile` now renders the errors before the warnings (the overlay
showed 200 lines of cost notes first). On macOS the gallery was checked: its
first page (Stocks) draws and updates, and an edit with `--auto-reload`
compiles and shows it again; its other pages were not gone through. Debt:
- The server still bundles the app's JS with oxc for every change, only to
  say when: wasted work, and a syntax oxc rejects (none known) would show
  as a build failure. Fix: a server mode that only watches and signals.
- No hot update: every change reloads the app (its state lost). The
  extension packages (`--extension`) are refused (QuickJS only).
- `--target windows` and `macos` only, without `--headless`. An app with
  crates of its own (`"rust"`, `"dependencies"`) runs in its generated
  workspace's `windows-host-tsl` or `macos-host-tsl` (the host with only
  `tsl`, the platform without its defaults, no `hack` crate: the feature
  unification would bring `js-core` back; `RustApp::ts_lite_host`); checked
  on Windows with the extra example (nsh-extra's speech and share), not
  tried on macOS. Its first build is long (9 minutes here, another
  feature set of nsh's crates). An app whose root is Rust (`"root"`) is
  refused.
- No distribution ships a ts-lite host; only a checkout builds one. Each
  build of either host relinks `target/<profile>/nsh-windows-host.exe` (or
  `nsh-macos-host`), which is why the copy.
- After the macOS work the Windows host was only type checked (from macOS),
  not run.
- The gallery's process holds about 1.6 GB on macOS once started (2.1 GB
  at its peak); what keeps it is not analyzed.
- Seen while checking: the visible main window's title is empty, the
  hidden host window's is the app's name — the same on QuickJS (nsh's own,
  not ts-lite's).

The counter renders as on QuickJS and answers clicks (its value, its
history's `Each`). It needed the implicit first window: on a desktop
`mount` makes a modal node in the root, renders the app into it and sends
`OpenWindow { implicit, id: "main" }` for it (nsh-js's `begin_implicit` /
`finish_implicit`); what the app sets and asks of the main window while it
renders (`win.set({ title })`) goes with the opening, later commands to
that node. Before, the content went into the root surface, which a
desktop host never shows. A debug build compiles the app at start (the
whole gallery in 7 s, see "Compile time"). The desktop example
draws its own title bar with its menus and search field; its
`desktop={{ windowDrag: true }}` needed platform props (`ios={{…}}` …
`desktop={{…}}`, set only on that platform; a key a later object drops is
not cleared, unlike nsh-js). tasks pushes its task page on a click (the
stack, the header's Back, a Switch); hopper draws its charts, list, canvas
and tab bar, and runs with no warning: its state styles (`activeStyle`,
`headerStyle`, …) are props now, and a drag across its apogee chart picks
a hop (the responder system, `PanResponder` and `ref.measure()`, below).

**Touches and the responder** (2026-12-25, `runtime/rt.ts`): nsh-js's
`touch.rs` (and the web platform's `gesture.js`) in TypeScript. A view
with a touch or responder handler listens to `onTouch`; the core's touch
event (JSON: its fingers with their paths of listening views, `activated`,
`modifiers`) goes to `dispatchTouch`: touch handlers capture then bubble,
the responder is negotiated (`…ShouldSetResponder`, the gesture since the
first finger as `gestureState`, `panActivation` views waiting for the
platform), granted (`setJsResponder`, blocking native scrolls on `true`),
moved, released, terminated (a refusal through
`onResponderTerminationRequest`, a responder whose subtree goes).
`PanResponder` (`runtime/nsh.ts`) follows its pan's gesture state as
nsh-js's does. `isAncestorOf` answers from the parents the renderer's
`insertNode` / `removeNode` recorded in Rust (`Shared::parents`); an
insertion made outside them (none today) would not be known. Debt against
nsh-js: a handler's throw does not go to an error boundary (nsh-js's
`catch_listener_failure`); the event object is made per dispatch in TS
(nsh-js shares its prototype), and the core's event crosses as JSON.
`ref.measure()` sends `Command::Measure` and is answered as module
functions' calls are (the reply map moved from `components.ts` to
`nsh:rt`).

**Timers in the engine's loop** (2026-12-25): ts-lite's timers are host
futures sleeping with `tokio`, which nothing polled in the engine, so
`setTimeout` / `setInterval` never fired in a window (the tray example's
countdown stood still). ts-lite's `Vm` now has `next_timer()` (the first
deadline) and `run_timers(now)` (the due timers, by deadline, each with its
microtasks, their futures never polled, so no `tokio` runtime); nsh-tsl's
`App` and nsh-engine's `script_tsl.rs` hand them to the engine's
`next_timer` / `run_timers`. `LayoutAnimation`'s end is a `setTimeout` now
(it counted display frames). The tray example counts down, opens at
`nsh.json`'s size and loads its icon: `tsl_run` reads `nsh.json`'s
`window.title` / `defaultSize` / `id`, and its asset base is the entry's
directory (the `asset:/` URLs are paths from there; it was `assets/`).
keyboard-capture renders. extra renders with no warning: `tsl_run`
registers `nsh-extra` (share, speech, location) beside `nsh-base`.

**The manifest and the app's lifecycle** (2026-12-25): `tsl_run` hands the
rest of `nsh.json` to the bundle as `nsh dev` does: `window` (the
gallery's hidden title bar was a black band without it), `application`,
`schemes`, `capabilities`. The whole gallery now runs in a window with
one warning left (a `tooltip` given as text). `Application.on("quit" | "quitRequest" |
"reopen")` (`runtime/desktop.ts`) keeps its listeners in TS, not in the
core's lists, so two paths changed in nsh: the core hands the root's
`WindowEvent::QuitRequest` on to the app when none of its own listeners
hears it (`platform_event`), and the engine asks the script whether it
listens to quitting and runs its listeners as it stops
(`Script::has_quit_listeners` / `quit` / `quit_pending`, ts-lite only).
Listening to quit requests sends `SetQuitOnRequest(false)`. Debt: the
engine's `quit` path and the core's listeners are two mechanisms (nsh-js's
JS listeners live in the core); the web's `LocalEngine::start_quit` does
not ask the script; a quit listener's promise is followed by a
`quitPending` flag the runtime sets.

**A spread made by a call on a component** (`<Canvas {...track(…)} />`)
went through `merge`, which called the source again on every property read
(Solid's `mergeProps`, nsh-js's `merge_live`): the `ref` and the handlers
then came from different calls, with separate state, so hopper's `track()`
never had its node. nsh-js's `Canvas` is a host element, whose `spread`
reads one value of the source for all props. `merge` now holds a function
source in a memo: made again only when the signals it reads change.

The example tests (`crates/nsh-tsl` dev-dependency) take `nsh-base` with
the engine's features (`rich-editor`, `term`, `emoji-picker`, ...): the
workspace dependency has none, which hid the rich editor's exports.

## Compile time (the gallery)

The gallery (`examples/gallery`, ~240 files with the runtime) once took
780 s from start to its first frame on a debug build. Now, on an Apple M4:

| | Debug build of nsh | Release |
| --- | --- | --- |
| First start: compile | 4.0 s | 3.7 s |
| Later starts: read the compiled module | 0.09 s | 0.07 s |
| Top level | 0.09 s | 0.09 s |

(ts-lite is optimized in both.) `da0d8ce` took 163.6 s and `76303d1` 7.0 s
on a debug build. (3.3 s and 3.0 s before the value-flow analysis, see
"Performance against QuickJS", which takes 0.5 s.) A change to a source
compiles everything again.

**The compiled module is kept** (`Vm::load_cached`, `ts-lite/src/cache.rs`)
in the app's cache directory, one file an app: taken as long as the sources,
the files a changed import would now find, the registered modules and host
functions and the program itself are the same. A file that does not read is
compiled again.

What made 7 s into 3.3 s:

- **A class is matched with an interface from its rarest member**: of what
  the interface requires, the member the fewest classes have gives the
  candidates (3.3 million trials for 13,000 matches before;
  `TSL_VERIFY_ITABLES` checks that no other class matches).
- **Statement lists of the AST are shared**, not copied, and module names
  are linked again only after one was declared.
- **Cast targets by type** and the classes that extend one: indexes.
- **Passes over a function without loops** make one round, and the loop
  passes skip it; liveness keeps what a block reads and writes instead of
  going through its instructions each round; the register allocator's
  interference is one block of bits.
- **Bytecode is decoded on several threads**, and unreachable functions,
  constants and names are dropped or packed before it is written.

What made 163.6 s into 7 s:

- **ts-lite and Cranelift are optimized in nsh's debug builds**
  (`[profile.dev.package.*]` in nsh's `Cargo.toml`, as QuickJS is): most of
  it, 163.6 s to 28 s alone. A new ts-lite crate needs its entry there.
- **One check instead of two**: a program of more than 2,000 items
  (`LARGE_MODULE`; the gallery has 5,723) is checked again for literal
  layouts only when constants do not convert without them, and the
  gallery's all do since properties of a value or a function (`Live<T>`)
  are read through adapters (`value_or_fn`).
- **Matching classes with interfaces** looks only at the members a class
  has, compares each pair of field types once (`field_fits`) and formats no
  messages: 0.8 s.
- **Itables are packed rows** (an offset by class and interface, then the
  methods), not classes × interfaces × the most methods, which took
  gigabytes.
- **Passes on several threads** (`tsl_mir::par`): the MIR passes that change
  one function, inlining and register allocation. What they compile does
  not depend on the threads (`threads_do_not_change_the_program`).
- **Types are looked at without copying them** (`Ty::kind_ref`), and the
  compiler's maps hash with rustc-hash (`tsl_diagnostics::map`).

The earlier fixes, to algorithms:

- **Only the chosen check is finished**: `check` ran up to three passes
  (literal layouts, below) and finished each one (interfaces, itables).
- **Indexes instead of scans**: an interface by its type, the classes with
  a field of a name, cast targets, constants, the members of interfaces
  shared (`Rc`) and not copied.
- **Lambdas checked once more in a context** keep a clean speculative
  result (warnings carried over), and trial results are reused when the
  retry has the same signature. Speculation nested through JSX's component
  thunks had multiplied the copies.
- **Interfaces opened by one another**: pairs whose required properties
  are missing are not tried (`TSL_VERIFY_OPEN` tries them all).
- **Itables of interfaces of optional members** (the props of a
  component): a class is matched on the methods it must have and those
  it has a member for, by a set of its member names
  (`TSL_VERIFY_ITABLES` checks against the full match); the getter of an
  omitted optional method is one shared thunk returning `undefined`, not
  one per class (it was 118,000 one-instruction functions).
- **Inlining** keeps the known values of a function across rounds
  (`TSL_VERIFY_KNOWN` recomputes them).
- **Register allocation** no longer adds every pair live at each block's
  entry (implied by the definitions' edges, except at the function's).
- **Functions nothing calls are stripped** after lowering
  (`strip_unreachable_functions`: from the start, the exports, the
  adapters, the methods of classes with objects).
- **Spreading a `Record` that may be `null` / `undefined`** is supported:
  its lack made the check with literal layouts fail and a third pass run.

Tools: `TSL_TIMINGS=1` prints each phase's time with its parts, the
slowest functions, the functions by name and by place, and the errors
that make `check` run again; `TSL_TRACE_SPAN=<file>:<start>` prints how a
closure came to be checked; `TSL_WHO_REFS=<file>:<line>` what refers to
the functions declared there. One example's start, without a window:
`TSL_TIMINGS=1 RUST_LOG=nsh_tsl=info NSH_EXAMPLE=gallery/App.tsx cargo test
-p nsh-tsl --test examples one -- --ignored --nocapture` (`RUST_LOG=info`
has Cranelift log hundreds of thousands of lines). On macOS samply profiles
it.

Debt:

- **A changed source compiles everything**: 3 s for the gallery at each
  save. What is left has no single slow part (check 2 s of 3.3); the next
  step is to keep the check of unchanged modules.
- **A later start still takes 0.23 s in the engine** (QuickJS: 0.04):
  besides reading and top level, hashing the sources and making the UI
  sets' modules. The published app could carry the compiled module.
- **Generics are monomorphized**, each instance checked and compiled again
  (`Segmented<T>` 61 times for 61 unions of string literals; `Promise`'s
  methods 2,637 functions). Sharing instances of the same representation
  (Go's GC shapes, a dictionary for what depends on `T`) would need the
  checker to check a body with its type parameters, as tsc does; not
  done for now.
- **Literal layouts check a program twice**: an object literal constant
  used as an interface it lacks optional fields of is created in that
  interface's layout, decided by a second whole check (a third when the
  second adds errors, a fourth without layouts). A large program skips it
  when it can: its constants then have such properties read by name, which
  is slower at run time, and one constant that does not convert brings the
  second check back (3 s for the gallery).
- **A lambda checked in context keeps warnings**: before, warnings made it
  fall back to the plain context.
- The JSX transform gives the lambdas it makes the span of their
  element, so per-span statistics count different lambdas together.
- The backend has 1.6 million MIR instructions to go through, most of them
  in lambdas of the JSX output (27,600). Lowering and code generation are
  on one thread, sharing their strings and constants.
- `itable_index` and the rows' offsets are classes × interfaces (~37 MB
  each for the gallery).

### Absent optional properties (ts-lite `da0d8ce`, `76303d1`)

Objects lacking an interface's optional properties (or holding them in a narrower representation:
`number` for `number | null | undefined`, literals, nested objects that
convert, literal arrays) convert to it directly. Their itables mark such
fields `ABSENT_FIELD` (size 0 in bytecode), so reads and writes go by name
through the dynamic area. Absent optional accessor properties get shared
by-name getter / setter thunks. Interfaces of optional properties only
match classes sharing a member name, or empty classes (TS weak types).
Tests: `tests/run/types/absent_optional_*.ts`; probes in
`E:/tmp-build/probe/`.

A property of one function type or values (`boolean | (() => boolean)`,
`Live<T>`) that an object holds in another type (`() => boolean`) is read
by name and adapted, like the function properties of open interfaces
(`read_by_adapter`, `hir::Iface::field_adapters`;
`tests/run/types/value_or_function_by_name.ts`).

- The whole test suite passes on `76303d1` (macOS), fmt and clippy are
  clean, and `TSL_VERIFY_ITABLES` finds no difference on the gallery.
- Debt: props interfaces share common names (`style`, `accessibility*`, …),
  so nearly every class still matches each of them: 68,782 itables with 2.6
  million entries. Matching only the classes whose objects are converted to
  the interface (recorded at the conversion) would be precise.
- Debt: a function read through an adapter is a new closure at each read, so
  `o.selected === o.selected` is `false` (node: `true`) for an `o` read by
  name.
- Debt: writing through an interface a value the class field cannot hold
  throws a `TypeError` (node writes it). Examples: `"big"` into a
  `"small"` field, a `Motion` into a field of type `{ duration: number }`.
- Debt: a by-name getter whose type has object types that were not
  registered before itables are built returns `undefined`
  (`cast_ifaces_known`).
- The literal-layout machinery (`note_literal_layout`, passes 2–4) stays
  for small programs, where the layouts make reads faster, and for
  constants that do not convert otherwise.

## Performance against QuickJS (macOS)

Measured 2026-12-25 on an Apple M4: release `nsh-macos-host`, once with `js`
and once with `tsl`, in turns, in a background window. QuickJS (interpreter)
loads bytecode made beforehand (`nsh build --release`); ts-lite compiles the
sources at the first start and keeps the result. Medians; "before" is nsh
`710de2065` with ts-lite `76303d1`.

| | QuickJS | ts-lite before | ts-lite |
| --- | --- | --- | --- |
| Counter, launch to first frame | 54 ms | 395 ms | 92 ms (first start 269 ms) |
| Gallery, launch to first frame | 108 ms | 5,470 ms | 290 ms (first start 3,850 ms) |
| Counter, memory | 17 MB | 75 MB | 33 MB |
| Gallery (Stocks), memory | 108 MB | 1,668 MB | 381 MB |
| Gallery (Stocks), engine thread | 8% | | 8% |
| Gallery (Stocks), JS per commit, p50 / p95 | 2.7 / 5.1 ms | 7.3 / 13.7 ms | 2.7 / 7.7 ms |
| Host binary | 61 MB | 70 MB | 70 MB |

(Memory of QuickJS's gallery was 186 MB in the first measurement, which ran
longer. JS per commit is over the whole run, whose first ten seconds still
compile functions: ts-lite's p95 is of those, one commit up to 32 ms.
QuickJS's p95 was 3.5 ms in the last run.)

Engine time of one update of a list (`<Each>`, a row is a view with two
texts):

| | QuickJS | ts-lite before | ts-lite |
| --- | --- | --- | --- |
| Create 1,000 rows | 36.1 ms | 120.7 ms | 32.8 ms |
| Change a text in every row | 6.1 ms | 15.1 ms | 8.7 ms |
| Select a row (every row reads the signal) | 6.9 ms | 48.0 ms | 7.6 ms |
| Swap two rows | 2.2 ms | 7.8 ms | 2.6 ms |
| Append 100 rows | 9.7 ms | 24.6 ms | 7.7 ms |
| Remove all rows | 17.4 ms | 25.3 ms | 2.9 ms |

Script alone (median of 9 calls):

| | QuickJS | ts-lite before | ts-lite |
| --- | --- | --- | --- |
| `fib(30)` | 55.5 ms | 4.1 ms | 4.1 ms |
| Methods and fields of objects | 29.1 ms | 0.40 ms | 0.40 ms |
| Array `map` / `filter` / `reduce` / `sort` | 25.5 ms | 5.3 ms | 5.3 ms |
| Allocating trees | 14.0 ms | 2.5 ms | 0.76 ms |
| `Map` with string keys | 11.1 ms | 3.0 ms | 2.9 ms |
| String concatenation | 11.1 ms | 2.9 ms | 2.4 ms |
| `JSON.stringify` and `parse` | 3.9 ms | 3.9 ms | 3.0 ms |
| `RegExp.exec` | 4.2 ms | 2.0 ms | 1.9 ms |
| 1,000 computeds of one signal, 200 writes | 16.7 ms | 1,470 ms | 18.9 ms |
| A chain of 200 computeds, 1,000 writes | 10.4 ms | 63.8 ms | 16.7 ms |

What changed besides the compile time:

- **The signal graph** (`reactive.ts`): links that know their place in both
  lists, so an update takes time in proportion to what it runs.
- **Props, styles and canvas recordings are read from the runtime's own
  objects** (`HostCx::value`, `src/value.rs`), not from JSON.
- **The environment is several signals** (`runtime/nsh.ts`): the performance
  monitor's numbers, the window's size or the input modality no longer run
  everything that reads `colorScheme()` or `token()` (12 ms a second on the
  gallery with `--fps`).
- **Loops go on in native code** while they run (OSR, `tsl-mir/src/osr.rs`),
  so a long loop of a function called once is not interpreted to its end.

- **What can be decided at compile time is** (ts-lite, `docs/design.md` 3.4,
  M4.2): a whole-program analysis of which values reach where
  (`tsl-mir/src/flow.rs`) turns 50,169 operations of the gallery into field
  accesses, direct calls, constants and copies. Calls of interface methods
  left: 3,587 (8,425 before it); fields read through open interfaces: 2,907
  (23,755). The others are inline table reads and caches, and a function that
  went through `any` comes back as itself, without an adapter. `computed` is
  generic (`computedOrResource<T>`), so a memo's accessor has its readers'
  type. Code no value gets to is cut (about 2,200 of the operations that were
  left): functions nothing calls, what follows a check only `null` can reach,
  the side of a type test nothing passes. Where the place is known but the
  value's type is not, the place is read directly and the value checked.

What stays dynamic in the gallery, by the reason `TSL_DYNAMIC=1` gives
(`dynamic: flow:`, before unreachable code and copies made by inlining are
counted):

| | Interface methods | Interface fields | Function values |
| --- | --- | --- | --- |
| Objects made by adding properties by name (`tokens()`: `defineProperty` in a loop) | 1,563 | 1,409 | |
| Values from the host or through `any` (event data, `props[name]` in `rustComponent`, merged props) | 1,669 | 2,007 | 630 |
| Several kinds of values (objects of different layouts, different functions) | 866 | 153 | 1,630 |
| Never runs (no value gets there) | 0 | 0 | 0 |
| One kind of value, looked up all the same | 0 | 0 | 0 |

Of the operations on `any`, 8 have one kind of value and depend on the value
itself: whether a string is one of a literal type's (4), `null` or
`undefined` (1), and a property by a key computed at run time (3).

The second row is not for want of precision: following calls of `any` too,
with no limit on the size of the sets, resolved 8 more operations and took
6.1 s. The analysis changed little of what is measured
above: its first gains (accesses laid out alike) are in the numbers already,
and what the hot paths did dynamically was cached.

Debt: QuickJS's signals are its core's, in Rust, and stay 1.1 to 1.6 times as
fast; a component's props (`setRustProp`) and calls' arguments still cross as
JSON; memory is what the compiled program and its tables take.

Not measured: debug builds of the QuickJS host, other gallery pages,
scrolling and input, Windows, mobile.

## Build and packaging

- **Git dependency.** `crates/nsh-tsl/Cargo.toml` names ts-lite, nsh-jsx and
  three `tsl-std-*` crates by one commit of `main`. For a newer
  ts-lite: push it, then change the five `rev`s and run `cargo metadata` for
  `Cargo.lock`. To try unpushed changes, build nsh with a patch file, which
  is not committed (`cargo --config <file> …`; it changes `Cargo.lock`:
  restore it afterwards):

  ```toml
  [patch."https://github.com/sunli829/ts-lite"]
  ts-lite = { path = "/path/to/ts-lite/crates/ts-lite" }
  nsh-jsx = { path = "/path/to/ts-lite/crates/nsh-jsx" }
  tsl-std-path = { path = "/path/to/ts-lite/crates/tsl-std-path" }
  tsl-std-crypto = { path = "/path/to/ts-lite/crates/tsl-std-crypto" }
  tsl-std-zlib = { path = "/path/to/ts-lite/crates/tsl-std-zlib" }
  ```

  Fix: publish ts-lite's crates; move nsh-jsx into nsh.
- **`tsl` and `js-core` exclude each other.** With both, the QuickJS
  `Script` is used and a ts-lite bundle reports a load error. Fix: make
  `Script` an enum over both VMs.
- **`tsl_run` links only nsh-base and nsh-extra**: an app with its own
  crate (`"rust": "native"`: rust-exports, post-editor) runs in a window
  only from a host built with that crate, as nsh-js's CLI builds one.
  `nsh run --vm tsl` builds that host.
- **The app is compiled on the engine thread at its first start**, from the
  entry's path (imports read from disk). Fix: compile in the bundler / CLI
  and ship ts-lite's compiled module (`CompiledModule` bytes) as the bundle.
  Until then `nsh package --vm tsl` packages for the web only.

## Runtime (`crates/nsh-tsl`)

- **Reactive graph in TypeScript**, not `nsh_core::reactive`. Simple Solid
  style: no ownership of effects created in event handlers, no error
  boundaries, `effect` runs after the current flush rather than after
  rendering. Fix: either keep it in TS and complete it, or bind
  `nsh_core::reactive::Graph` through a `Host` impl for ts-lite values.
- **Structured style values** (`transform` lists, shadow layers, animated
  values) are decoded by `src/style.rs`, for host elements and for a UI set
  component's `style` prop (`json_host.rs`).
- **Event payloads cross as JSON** (`src/payload.rs`, a port of nsh-js's
  `payload_object`): files are `{ name, type, size, lastModified, bytes }`
  instead of `File`s, a drag's Rust value is dropped, non-finite numbers
  become `null`, key order is serde_json's. Fix: typed host objects.
- **`Release` ops come from the collector**: a `ViewNode` holds a host
  object (`Held`) whose drop tells the core to free the node, so a removed
  view stays in the core until ts-lite's next collection.
- **No templates**: `template` / `clone` build nodes one by one instead of
  `Op::CreateTemplate`.
- **`merge` reads keys once**: a function source's keys are those of its
  first value. Fix: a proxy-like dynamic object.
- **`merge` takes the last part's value that is not `undefined`**, not the
  last part's value: ts-lite gives an object literal's omitted optional
  properties as `undefined` fields (they are listed by `for...in`), which
  would hide an earlier part's prop. So `<C {...a} x={undefined} />` keeps
  `a.x`. Fix: absent properties in ts-lite (a hole value skipped by
  `for...in` / `Object.keys` / `in`).
- **`<List>` is a scroll view of every row** (`rt.ts` `list`): no
  virtualization, separators, sticky headers, viewability or
  `onLoadMore`; `keyExtractor` gets index 0. Fix: the core's list element
  (`Op` list protocol) as nsh-js drives it.
- **One desktop window** (`runtime/desktop.ts`, `src/desktop.rs`, module
  `native:nsh-desktop`): the root surface is the main window and every
  window command goes to `ROOT_ID` (nsh-js's old main-window model, not
  its window model v2). `<Window>` returns its children and ignores its
  props; `Window.open` throws, `Window.get` finds only `"main"`,
  `windows()` is `[main]`. `state()` / `titleBar()` come from the
  environment (`state().display` is `null`: displays are not passed);
  focus / mode / bounds changes are derived in TS by comparing states;
  `displayChange` never fires; of `Application.on`, only `quit`,
  `quitRequest` and `reopen` are heard (below). `setMenuBar` warns;
  popup menus always target the root and are not closed when their owner
  goes; menu size limits are local constants; `blob:` icons unresolved.
  `launchAtLogin()` is `false` and `setLaunchAtLogin()` rejects (the core's
  login-item action is not reachable). `displays`, `GlobalShortcut` stay
  declarations. Arguments cross as JSON (rectangles flat).
- **Navigation is a TS port** (`runtime/navigation.ts`, `nsh:navigation`,
  re-exported by `nsh/base:impl`): `NavStack` is not generic (ts-lite does
  not infer `R` through `component(c, props)`): it takes `state: object`,
  checked with `instanceof`, and gives routes as `any`; entries are a
  non-generic `Entry { route: any }`. No pop animation update, no popup
  slide-in or `reduceMotion`, insets (`insetsKey`) not read by anything
  (`safeAreaInsets` missing), `setRoutes` is O(n²), `onChange` gets a fresh
  array. Its own spread sends a key only once it had a value (ts-lite fills
  absent optional fields with `undefined`, so `rt.spread` would reset every
  declared prop; `hostComponent` has the same problem).
- **Events without a handler name** (`Dismiss`, `RequestClose`, `Show`,
  `Window`) are listened to and dispatched by their protocol name
  (`onDismiss`, ...).
- **Public modules are the runtime plus nsh's declarations.** `nsh` and
  `nsh/desktop` are each `export *` of the implementation (`nsh:impl`,
  `nsh/desktop:impl`: `runtime/nsh.ts`, `desktop.ts`) and of a declarations
  module (`nsh:decl.d.ts`, ...): nsh's generated `index.d.ts` /
  `desktop.d.ts` minus the names the implementation exports (which it
  imports back from it). Named `.d.ts`, the declarations are ambient: a
  `declare const` is `undefined` and a `declare function` throws "declared
  but not provided by the host", so apps type-check against the whole API
  and fail only where they reach what is missing. Statements are split by
  the generated files' layout (column 0). The `.d.ts` files are copies in
  `runtime/decl/` (2026-12-01, from `examples/gallery/.nsh`). Fix: generate
  them with nsh-js's `type_definitions` moved into nsh-core.
- **Web globals are `any`** in the declarations (`AbortSignal`, `Blob`,
  `File`): ts-lite has none of nsh's `globals.d.ts` (fetch, streams, ...).
- **`platform.select` reads its spec by name** (`any`): its keys are any
  platform names; tsc types it with an index signature, which ts-lite
  supports only in ambient declarations.
- **`colorScheme()` follows the environment** (`App::set_environment`,
  a signal bumped on change); the rest of the environment (size classes,
  safe area, insets, keyboard, ...) is not exposed yet.
- **Canvas is missing**: `Canvas`, `Path2D`, `CanvasRenderingContext2D`
  are declarations (hopper stops at `new Path2D`). Fix: port nsh-js's
  canvas recorder (draw commands serialized to the core).
- **Missing APIs**: timers, `fetch`, `resource`, `Loading`,
  `ErrorBoundary`, `linkedSignal`, `split`, animations, i18n, chunks, hot
  updates, extensions, `nsh/mobile`, `nsh/web`, `token`, desktop APIs (`currentWindow`,
  `Menu`, `titleBar`, `Tray`, `Application`).

## Assets

- **Asset modules are made at compile time** through ts-lite's
  `Project::file_modules` hook (`src/assets.rs`): an image is an
  `ImageAsset` `{ url: "asset:/<path from the entry's directory>", size }`
  (size read with `imagesize`, SVG from its attributes), audio and video a
  URL string. No `@2x` scales, no `?url` imports, and the URL is the source
  path, not the bundle's. Fix: share the bundler's asset table.

## UI sets (`nsh/base`, `src/ui_sets.rs`, `runtime/components.ts`)

- **The set's modules are made from its declarations** (nsh-core's
  `declarations` feature, which links their text into the binary), as for
  `nsh`: `{set}:impl` has the components (typed with their declared types,
  rendered by their specs) and `Input`; `{set}:decl.d.ts` the rest, with
  imports of the names it mentions of `nsh:types` / `nsh` / `nsh/desktop`
  (by words in the text, as nsh-js does); `{set}` both.
- **Functions of modules and classes are generated** (see below); other
  declared values are `undefined` or throw when called.
- **State styles, part classes and platform props are decoded**
  (`activeStyle`, `headerStyle` by nsh-core's `style_patch_prop`;
  `headerClass` by `part_class_prop`; `ios={{…}}` … `desktop={{…}}` set
  their keys on that platform only). A key a later platform object drops
  is not cleared (nsh-js clears it).
- **`rustComponent` reads `children` and slot getters twice**, building the
  children twice (the first copy is orphaned).
- **Props are decoded from JSON** through a `JsHost` over JSON
  (`json_host.rs`): render-function props and animated values do not
  cross, and functions inside props are dropped by `JSON.stringify`; a
  node is an object with `id` and `tag`.
- **Not implemented**: ref methods (the ref gets `{ node }`), `Items`
  lists, lazy children (`$children`), render functions (`$render`),
  promise-returning methods.
- **Host props of a component** go through the host element path (`prop`)
  as nsh-js does, but every prop is re-read on any change (one effect).
- **`signal` has one signature** (`signal<T>(value: T, options?)`); the
  `signal<T = undefined>()` overload is missing.

## Host bridge, native components, module functions

- **`host`** (`nsh.ts` `HostChannel`, natives `hostCall` / `hostPost` /
  `setHostListener`, `App::start_with_host`): no call timeout, no check of
  `capabilities.host`, data crosses as JSON text both ways, the inbox before
  the first listener keeps 256 messages.
- **`nativeComponent`** renders a `native` element with the component's
  name and its props; `onNativeEvent` is dispatched to `on<Event>` props.
  The ref's `command()` is a stub that does nothing.
- **Module functions** (`moduleCall`, `setReplyListener`; generated by
  `ui_sets.rs` from the set's module specs): arguments and results cross as
  JSON through `JsonHost::for_call`, so functions, class instances, nodes
  and animated values do not cross. Overloaded functions are typed
  `(...args: any[]) => any`. Task replies come back through
  `App::deliver(JsEvent::Reply)`; a dropped call never settles its promise.
- **Component + module** values (`TextView.parse`) are an IIFE function
  with properties typed from the declaration text (`declared_type`, which
  cuts the declaration out of the `.d.ts` by matching braces).
- **`NSH_TSL_DUMP=dir`** writes each set's generated impl and decl there;
  debugging only.

## Runtime modules from nsh-core's registries

- **`fs/promises`, `process`, `os`, `net`, `websocket`** are made from
  `nsh_core::runtime::registries()` as UI sets are (`RUNTIME_MODULES` in
  `nsh-tsl`): their functions run in the core, which checks the app's
  capabilities. The default object (`import fs from "fs/promises"`) has
  the declared type (copied from the declarations into the
  implementation, overloads and all). `process` is not a global.
- **Overloaded functions' implementations take `...args: any[]` and
  return `any` / `Promise<any>`**: each overload's result is converted
  from it (a promise by `Promise.retype`, a new promise settled with the
  value checked: one more promise and two microtask ticks per call). An
  overloaded member of the default object passes its optional parameters
  as `undefined` (`readdir(path)` reaches Rust as `[path, null]`), since
  ts-lite calls the member's dispatch signature.
- **`path`, `crypto`, `zlib` are ts-lite's** (`tsl-std-*` extensions
  registered on the VM), not nsh's.
- **Functions in arguments are found at run time** (`typeof a ===
  "function"`, top-level arguments only) and called back by arity (no
  spread through `any`, at most five arguments).
- `nsh`, `nsh/desktop` and `nsh/mobile`'s Rust modules (`Clipboard`,
  `Storage`, `Image`, `Application`, ...) are not served yet.

## Class instances, callbacks and Rust signals (`json_host.rs` handles)

- **Instances cross as handles** `{ $instance, $class }` of the app's
  `HandleTable`; the generated TS class's object holds the id and its
  members call `classCall` with JSON arguments. An instance is kept until
  `dispose()` (ts-lite has no finalizers), and the runtime keeps each
  instance's object in a map for identity: **both leak** without
  `dispose()`. Fix: weak references / finalizers in ts-lite.
- **Classes are found by name** across the UI sets (two sets' classes of
  one name clash). An `interface` class's objects are of a generated class
  `X$Impl`, converted to the declared interface.
- **Functions cross as handles** `{ $callback }` when they are arguments
  themselves; functions inside objects and arrays do not. One function passed twice is two callbacks (Rust's "same
  function" checks fail). `call_now` (inside a synchronous call) is posted
  instead and runs after the call returns; a callback returning a promise
  is not awaited (`settles`). The runtime forgets a function when Rust
  drops its handle.
- **Rust signals** (`Accessor<T>`) cross as `{ $signal, value }`; the
  runtime makes a `Cell` that Rust's posted writes update. The writer
  always answers that the signal is alive, so Rust's mirroring effect never
  stops. Fix: weak references in ts-lite.
- **`$name` props of native components / GPU views** are sent as JSON;
  animated values are not bound.
- **Core events delivered**: `JsEvent::Event` and `JsEvent::Component` (a
  Rust component's event, to `onNativeEvent`); `LayoutListener`,
  `Children`, `Render`, `Unrender` and `Rows` are not.

## Web globals (`runtime/globals.ts`, `nsh:globals`)

A project global file (ts-lite's `Project::global_files` may name a
registered TS module): `requestAnimationFrame` / `cancelAnimationFrame`
keep the callbacks; `nsh:rt` registers `setFrames` so `App::wants_frame` /
`App::run_frame(ago)` (the engine's `script_tsl`) run them in a batch with
the frame's time. Debt:

- **Its helpers are global names** (`__nshRunFrames`, `__nshWantsFrame`,
  `__nshFrames`): a global file cannot import, so nothing hides them.
- **The frame time is `performance.now() - ago`, clamped at 0**:
  ts-lite's `performance.now()` counts from the VM's start, not the
  process's.
- **`types.ts` and `decl/index.d.ts` are copies of nsh-js's generated
  declarations with hand edits**, refreshed 2026-12-24 by a three-way
  merge (`git merge-file`: base the first committed copy, theirs a fresh
  dump from a throwaway nsh-js example, ours the edited copy) and stubs for
  what the regenerated API added (`ViewNode.commitComposition`,
  `MenuImpl.setDockMenu`, `ApplicationImpl.launch`, ...). Fix: generate them
  from `nsh_js::declarations::type_definitions` and keep the edits as a
  patch.
- **`fetch`, `Request`, `Response`, `Headers`, `Event` / `CustomEvent` /
  `EventTarget`, `AbortSignal` / `AbortController`, `DOMException`,
  `Blob` / `File`, `URL`, `crypto.randomUUID`** are in `globals.ts`;
  `runtime/web.ts` (`nsh:web`, installed by `nsh:rt` at start, as the frame
  helpers are) hands them `native:web` and the `url` module. Requests are
  the core's `FetchOp::Start` / `Cancel` (`App::take_network`), run by the
  engine's `Net::pump` (capability checks, redirects, `asset:/`); events and
  refusals come back through `App::fetch_event` / `fetch_refused` (a refusal
  is a `TypeError` with `code: "ERR_ACCESS_DENIED"`, as in nsh-js). `data:`
  and `blob:` URLs answer locally; Rust's files and blobs stay in Rust as
  `{ $blob }` handles. Debt:
  - no `ReadableStream`: no `body`, bodies are read whole, no `Pause`
    (back-pressure), request bodies do not stream;
  - no `FormData`, `URLSearchParams` constructor, `TextEncoder` /
    `TextDecoder`, `formData()`, `Blob.stream()`, `process`;
  - `WebSocket` (`MessageEvent`, `CloseEvent`) runs over the `websocket`
    module's connection (`web.ts`'s `SocketLink`: `connect`, then a `read`
    loop): no subprotocols or extensions (`protocol` stays `""`),
    `bufferedAmount` stays 0, a failed `write` only fires `error`, and the
    `onX` handlers run before the listeners instead of in registration
    order; tested with a stand-in connection only (`tests/web.rs`), as
    nsh-tsl builds nsh-core without its native WebSocket client;
  - `BodyInit` is `Blob | BufferSource | string`; `HeadersInit`, `Blob`
    parts and `AbortSignal.any` take arrays, not any iterable (ts-lite: an
    array literal is not an `Iterable<[string, string]>`, an object literal
    does not go to `Record | Iterable`);
  - `crypto` has only `randomUUID` (a namespace, not a `var`);
  - bytes cross as number arrays; Rust's blobs are kept until the app ends
    (no finalizers);
  - an abort reason that is not an `Error` becomes an `AbortError`
    `DOMException` (ts-lite throws and rejects only `Error`s);
  - `Request.signal` is the signal given, not one following it; relative
    URLs are refused (no base URL); `EventTarget` has no tree;
  - `AbortSignal.timeout` needs timers, which `script_tsl` does not run yet
    (`next_timer` is `None`);
  - **the global file's state lives in `__NshGlobals`** and
    `var __nshState = __nshKept()`: ts-lite runs a global file's code after
    the modules it imports, so its `let` / `var` initializers would reset
    what module code stored through its functions.

## `nsh`'s and `nsh/desktop`'s Rust modules, the environment

- **`Storage`, `Clipboard`, `Image`, `Device`, `Sound`, `MediaSession`,
  `Application`, `FileDialog`, ...** are generated from nsh-core's `nsh` /
  `nsh/desktop` registries as `nsh:rust` / `nsh/desktop:rust`; the runtime's
  `nsh:impl` / `nsh/desktop:impl` re-export the names they do not declare
  or mention themselves (`with_rust_modules`, one-line `export { … } from`
  appended to the source), so the copied declarations' stubs drop them.
  Debt: the rule "a name the runtime mentions stays its own" is a word
  match over the source text; types the runtime imports from the copied
  declarations (`ApplicationModule`) stay the stale copy's.
- **Overloaded members of a module object** (`UrlScheme.on`) are
  `((...args: any[]) => …) as any`, converted to the declared type by an
  adapter (checked calls, run-time cost).
- **`windowSize`, `safeArea`, `keyboardFrame`, `fontScale`, `pixelRatio`,
  `locale`** read `environmentJson()` (one memo, parsed again on each
  environment change, so every reader reruns on any change);
  `safeAreaInsets()` reads the page's / dialog's insets
  (`nsh:navigation`'s `insetsKey`), else `safeArea`. `reservedRegions`,
  `fpsEnabled`, `perfStats` are still stubs.

## Async state (`runtime/resource.ts`, `nsh:resource`)

`computed(async fn)`, `resource(source?, fetcher, options?)`,
`linkedSignal(fn)` and `<Loading fallback>`: a loader with `value` /
`error` / `state` cells, each load aborted when a newer one supersedes it
(its `signal`), `Loading` showing its fallback while loads made under it
are pending. Debt:

- **`computed` decides memo or resource by `fn`'s first result**: ts-lite
  cannot tell an `async` function at run time (async functions are
  desugared; no `util.types.isAsyncFunction`), so the first run is given
  the load's info, which a sync `fn` gets as its `previous` value instead
  of `undefined`. Fix: async metadata on functions and
  `util/types.isAsyncFunction`.
- **The load's `signal` is an `AbortController`'s**; the app's async
  function gets it through `any` (the overloads' implementation), so its
  listener reaches `addEventListener` by a reflective call.
- **`Loading` keeps its children once shown**: a later refetch does not
  bring the fallback back (Solid's `Suspense` with a transition behaves
  alike; nsh-js's may differ).
- **The overload implementations are `any`-typed** (`resource(a, b?, c?)`,
  `computedOrResource`): the overloads type the calls, the bodies are
  unchecked.
- **`list` reads a `ReadonlyListSource` eagerly into an array** (`rowsOf`
  in `rt.ts`), not lazily by index.

## `keymap` (`runtime/keymap.ts`, `src/keymap.rs`)

`native:nsh-keymap` parses keys with the core's `Keystroke` (reserved
keys, `label`), keeps an `ActionKeymap` (the platform's defaults, made on
first use) for `bind(key, action)`, `load`, `keystrokesFor` and actions,
and pushes the whole table as `Op::SetProp { id: ROOT_ID, prop:
Prop::Keymap(..) }` on each change, as nsh-js does (root actions with
handlers get ids from `1 << 30`). Handlers stay in TS by the host's ids;
the root listens to `onKeyCommand` only while there are bindings or action
handlers. Debt:

- **One window**: bindings carry no window; `scope` is only checked
  (`scope: "window"` at the app's root does not fail as in nsh-js).
- **No HMR**: top-level bindings are not undone on a module's rerun.
- **`bind(key, action)` returns an empty function** (nsh-js: `undefined`;
  ts-lite's overloads, below).
- **Checks run in another order** (the handler in TS first, then the key
  in Rust): with several errors the one reported may differ.
- **Only root-context actions resolve** (as nsh-js); the platform defaults
  are fixed at first use.
- **Each change crosses as JSON and rebuilds the whole table**; `onAction`
  events too; handlers' `any` arguments take the dynamic path.

## `nsh/mobile`'s hand-written exports (`runtime/mobile.ts`)

`InputAccessoryView` (the `inputaccessory` host element on iOS, nothing
elsewhere) and `isAvailable`, re-exported by the generated `nsh/mobile`
(`ui_sets::HAND_WRITTEN`). Debt: `isAvailable` is true on iOS and Android
(ts-lite's platform facts do not say whether a platform built outside NSH
has a tab bar); `Icon` is missing. Module functions' calls now pass the
handle table, so `defineExtension`'s `RichExtension` crosses as a handle.

## Animations (`runtime/animated.ts`, `src/animation.rs`, `src/style.rs`)

`nsh:animated` (re-exported by `nsh`): `AnimatedNode` / `AnimatedValue`,
`Animated`, `Easing`, `createMotion`, `LayoutAnimation`; ops go to the host
module `native:nsh-animated` as JSON in nsh-js's `ANIMATION_*` encoding and
are decoded by `nsh_core::js::animation` into `Op::Animation` /
`Command::LayoutAnimation`; `App::animations_finished` settles promises and
`start` callbacks. `src/style.rs` ports nsh-js's style decoding (arrays,
`transform`, animated values in styles). Debt against nsh-js:

- **Nodes and composites are never released** (no `WeakRef` /
  `FinalizationRegistry` in ts-lite): no `Release` op; an endless loop
  keeps running after its component unmounts.
- **Derived nodes are deduplicated forever** (keyed by the op's `Debug`
  text); nsh-js only among live nodes.
- **`createMotion` makes all 9 channels and 2 scale products at once**;
  `stop` / `reset` send ops to all of them.
- **`LayoutAnimation`'s `onEnd` polls `performance.now()` with
  `requestAnimationFrame`** (no timers in the engine's nsh-tsl path yet),
  asking for frames while it waits.
- **Every op crosses as JSON** (`JSON.stringify` and serde).
- **No `MAX_ARRAY_ITEMS` budget** (only a nesting depth of 64); error
  messages may differ from nsh-js's.
- **`null` in a style is skipped** (nsh-js resets the property);
  `bound_props` is not cleared when an element goes; no dispose path
  settles pending promises when the app goes.
- **`AnimatedNode`'s id is a public field `__av`**, not `#private`;
  `Easing.in` / `out` on a `steps` object return it unchanged.

## Design tokens, fonts, `BackHandler.on`

- **The app's tokens** (`src/tokens.rs`): the nearest `nsh.json` above the
  entry, its `"theme"` over `nsh_base::Theme`'s default, written into the
  `Tokens` interface of `nsh`'s declarations (nsh's bundler writes an
  augmentation instead). nsh-tsl now depends on `nsh-base` for it.
- **Font imports** are `font(url, family)` (family from
  `nsh_core::font_family`); `App::take_fonts` hands the URLs to the
  engine. The URL is the file's `asset:/` path, as for images.
- **`BackHandler.on`** (`runtime/back.ts`): listeners on the root's
  `onBackPress` / `onBackProgress`, `Command::Back` when none handles a
  press. It is joined to the generated `nsh/mobile` module by a text
  replacement of the module object's declaration (`ui_sets.rs`
  `EXTENSIONS`); a listener that throws stops the others (nsh-js calls
  them all and rethrows the first error).

## Environment, tokens, the performance monitor (`runtime/nsh.ts`)

- **`token()`** reads the app's theme's tokens (`nsh.json` `"theme"` over
  the default) until the core reports its own (`App::set_tokens`, the
  embedding app's over them); the theme reaches the core as the root's
  `uiTheme` at start. The Tailwind theme (`tailwindTheme`) is not sent:
  nsh's bundler makes it, ts-lite has none.
- **`appInfo()`** is `nsh.json`'s `id` / `name` / `version` / `build`,
  always a development build; a verified package's header is not read.
- **`nsh.json` `"appearance"`** applies at start; `setColorScheme` sets the
  root's `appearance` and `colorScheme()` resolves by it.
- **A change of the environment** parses its whole JSON once; each accessor
  is a computed of its part, so only what reads a part that changed runs.
- **`split`** defines getters over the props (enumerable), not a proxy.
- **Component refs with methods** (`TerminalRef`): the set's module
  makes an object literal of typed closures per component (`ui_sets.rs`
  `ref_factory`), each method a `componentCall` (`RustCall::Method`);
  when the declarations name no `{Export}Ref` the ref is `{ node }`.
- **Rust functions returned to TypeScript** (`Storage.on`'s unsubscribe)
  cross as `{ $function }` handles kept until the app ends.
- **Functions and UI set classes inside arguments' arrays and objects**
  now cross (`extensions: [StarterKit]` as `{ $class, name }`); a value
  holding none is sent as it is, but one holding one is rebuilt from
  `Object.keys` (a `Date` inside it would become `{}`).
- **Primitives called as functions** (`View(props)` in nsh's gallery
  helpers, `demo.ts`) make their host element (`element` + `spread` +
  `insert`); before, only JSX made them and such calls rendered nothing.
  Each such element has an `insert` effect for its children even when
  it has none.
- **Props are tested by key, not read** (`hasProp`: `Object.keys`), for
  slots and children: reading a getter prop makes its elements, so a
  test-then-insert made every nested subtree twice (exponential in the
  depth; el-accordion made 3788 nodes, now 64).
- **`context()`'s `Provider`** is a memo setting the value and reading
  the children once (nsh-js uses two memos so a changing function child
  does not re-read the children).
- **`PanResponder.create`** follows the responder's events in TS (see
  "Touches and the responder" under Status); the Shader components compile
  to their host elements as nsh-js's do.

## Canvas (`runtime/canvas.ts`, `src/canvas.rs`)

`Canvas`, `Path2D`, `CanvasRenderingContext2D`, `CanvasGradient` in TS
(`nsh:canvas`, re-exported by `nsh`); the recording's op codes and
recording-only methods are generated from nsh-core's `CanvasOp` / `PathOp`
specs (`nsh:canvas-ops`), and the class `implements` nsh's declared
interfaces so a mismatch fails to compile. Host module `native:nsh-canvas`
(`drawCanvas`, `canvasHit`, `measureText`, `textExtent`) decodes with
`nsh_core::js::canvas::decode` into `Op::Draw`. Debt against nsh-js:

- **Animated values are not recorded**: an `AnimatedNode` number reads as
  0 and a paint is dropped; hit tests have no slots.
- **Hit tests re-decode the recording on each call**; SVG paths are parsed
  on each draw (nsh-js caches both).
- **No `max_canvas_ops` / `MAX_ARRAY_ITEMS` budgets**; the context and
  gradient classes can be constructed directly; `recorded` / `closed` /
  `state` are visible to the app.
- **When `draw` and the send both throw, the send's error wins**
  (`try/finally`: ts-lite cannot rethrow an `unknown`).
- **`OffscreenCanvas` is still a declaration stub.**

## ts-lite gaps found (worked around)

- **Fixed in ts-lite**: `for...in` / `Object.keys` gave an accessor
  defined with `Object.defineProperty` as `#get:name` (the runtime's
  `propKey` workaround is gone); a function read from `any` whose
  parameter is an interface used nowhere else could not be called by
  reflection (zero-parameter `onPress` handlers).
- **`JSON.stringify` leaves out getters** (object literals' and
  `defineProperty`'s), unlike JS.
- **Reading a prop of type `JSX.Element` or a function by name throws**
  ("cannot be read by name (its type)"), and `any` no longer converts to
  `JSX.Element`: `NavPage`'s `screen` and `Canvas` read `header`,
  `children`, `draw`, `onLayout` through `any`; `headerItem` /
  `withInsets` take `() => any`.

- **`any` to a union with a function member and a non-castable rest**
  (`JSX.Element`: its `Element[]` member's elements include the function
  type) still fails; `any` to a function type, or to a union of one
  function type and castable members, converts through an adapter. The
  renderer's `cond` / `each` / `list` return `JSX.Element` so their results
  need no such conversion.
- **Generic components are not inferred through `component(c, props)`**
  (`Segmented<T>`, `NavStack<R>`). Fix: the JSX compiler calls the
  component directly inside `untrack`.
- **A function with properties** can only be built inside a function, not
  at module top level (`Window.open` / `.get`).
- **One function type cannot be taken out of a union of function types**
  (no `as`), so `WindowRef.on` takes `any`.

- **Inference from an optional generic parameter**: `equalsOf(options)` with
  `options?: SignalOptions<T>` infers `T` as `unknown` (tsc: from the
  argument). Worked around with explicit type arguments in `nsh.ts`.
- **Fixed in ts-lite**: `ReturnType<typeof f>` where `f` has an inferred
  return type (`LinkMenu` in RichEditorDemo) cached the alias as an error
  while `f` was still waiting; a bare `return;` in a callback whose
  contextual return type is `unknown` was rejected.
- **Fixed in ts-lite**: errors in the types of generated code
  (`satisfies Parameters<typeof Input>[0]["contextMenu"]`) pointed into the
  generated text (a wrong line), and inside a function checked for a
  constant's `typeof` they left the constant's type unknown ("the type of
  `TABS` is not known yet") and were lost; `unknown as () => T` is
  converted as `any` is.
- **Fixed in ts-lite**: `Promise<any>` and `Promise<T>` convert either
  way, and `any` / `unknown` to `Promise<T>` (a new promise following the
  old one, its value checked; tsc only retypes). An interface's or object
  type's overloads returning promises of different values dispatch through
  a `Promise<unknown>`; a function taking `...args: any[]` converts to one
  with fixed parameters. A promise rejected with no handler once the
  microtasks are done is now an uncaught error, as in node (it was
  silent). A module variable a closure or a module function assigns is no
  longer narrowed by its initializer (`let sink: S | null = null` then
  `sink!` threw). `any as (x: T) => void` converts as assignment does.
- **Fixed in ts-lite**: `(): void => …` where `() => void | (() => void)`
  is expected, and generally a function returning a narrower type where
  one returning a wider type is expected (`() => number` as
  `() => number | null`): converted by an adapter closure (a wrapper per
  conversion, a call's cost). `resource(planet, (p) => …)` with `planet` a
  `Signal<string>` (a callable interface) for a parameter
  `S | false | (() => S | …) | …`: `S` is inferred from its call
  signature and the signal converts by its function. An object literal
  missing a property of type `unknown` / `any` fits an open object type
  (Canvas's `dragValue`).
- **Fixed in ts-lite**: `await` of an `unknown` / `any` value holding a
  `Promise<X>` gave the promise itself, and `Promise.resolve(x)` wrapped
  it; both now follow it (two microtask ticks later than node, where
  `Promise.resolve(p)` is `p`). A closure passed to a method of an `any`
  value could not be (function-typed parameters were not supported by
  reflective calls); now it is when its calling convention matches (an
  unannotated `(x) => …` has an `any` parameter and fails against a
  `number` one).
- **`x instanceof Promise` on an `unknown` narrows to a bare `Promise`**
  with no members (tsc: `Promise<any>`), and a cast of it to
  `Promise<unknown>` fails at run time for another instantiation:
  `resource.ts` goes through `Promise.resolve<unknown>(x as unknown)`.
- **`.length` of a `T[] | Iface` union** (`ReadonlyListSource`) cannot be
  read: `rt.ts`'s `rowsOf` narrows with `Array.isArray` first.
- **Fixed in ts-lite**: a value of an object type (`richEditorClasses`'s
  `nodes: { paragraph: string, ... }`) for `Record<string, string>`, also
  as an interface's property: a copy (writes through the dictionary are
  not seen through the object, unlike TypeScript); a closure with fewer
  parameters for a function-typed parameter of a reflective call.
- **Fixed in ts-lite**: a MIR panic ("boxed value") on a `void` value
  boxed; a field assigned on both branches of a constructor's `if` (or
  before a `throw` / `return`) was "not initialized"; overloads returning
  `void` and a value dispatch through an `unknown` result converted at the
  call; `Promise.resolve([])` takes its element type from the expected
  type; a typed `var x = x` reads the hoisted `undefined`; an object type's
  field named as an accessor anywhere in the program (`code`, a JSX prop's
  getter) made it unfit for `Record<string, string>` (the gallery's
  RichEditorClasses errors). Rejected promises now being reported also
  showed hidden failures in ts-lite's own std tests: `events.once` (a
  closure with a rest parameter called by reflection; fixed), stream
  `Writable.end` calling `_final` before pending writes finished (writes
  are now serialized, as in node).
- **Found by the keymap and web ports, not fixed yet** (repros in
  `E:/tmp-build/repro-keymap/` and `repro-web/`): a class's overloaded
  method does not implement the same overloads of an interface, and an
  overloaded function becomes an interface's overloaded member only when
  its implementation takes `...args: any[]` (ts-lite merges an interface's
  overloads into one dispatch signature of union parameters);
  `typeof` of an `any` number passed to a function-typed parameter is
  `"function"` (it is wrapped); an array literal is not an
  `Iterable<[string, string]>`; an object literal does not go to
  `Record<string, string> | Iterable<…>`; a class's `readonly` field of a
  class type does not match an interface's `readonly` field of an
  interface type (`web.ts` wraps the `url` module's `URL`); a global file
  runs after the modules it imports.
- **Fixed in ts-lite**: a tuple (`["a", "c"] as const`) for a type
  parameter constrained to an array of a supertype of its elements
  (`readonly (keyof T)[]`, `split`'s keys).
- **Fixed in ts-lite**: a property of a non-function value assigned right
  after a function's declaration (`read.key = key`, nsh's `context()`)
  is part of the function object; an object type, array or function for
  `object` (and `object` for `{}`) in structural checks, also through an
  accessor named so elsewhere (`get#key`).
- **Fixed in ts-lite**: a method call on an `any` value whose property is
  an accessor (`Object.defineProperty`, a merged props object's `ref`)
  reads the property, then calls it (el-dock).
- **Fixed in ts-lite**: `in` on `any` / `object` (looked up by name at run
  time); `any` (an array, as from `JSON.parse`) to a tuple stored as an
  object (`[string, boolean][]`), also through `JSON.parse<T>`.
- **Fixed in ts-lite**: `JSON.stringify` left out the properties of an
  object's dynamic area (`const out: any = {}; out[k] = v`): the deep
  `encodeValue` of a call's arguments sent `{}`, and the gallery's
  `defineExtension` lost its `name`.
- **Method calls on `any` strings and arrays** (fixed 2026-12-25):
  `x.m(args)` on `any` tests at run time whether the value is a string or
  an array and calls the method of `string` / `any[]` (checked as a call
  on that type), the method looked up by name otherwise. A callback whose
  parameters are expected as `any` may declare them of other types
  (`xs.map((x: number) => …)`), converted, checked, at its start. Debt:
  each such call is checked once per candidate type; a number array held
  in `any` is read as a boxed copy, and a method changing it (`push`) is
  only called on arrays of references (a new `RefArray` type test), so on
  a number array it still throws.
- **Found while porting, not fixed yet**: `.name` of a function is not typed
  (`() => void` has no `name`) and functions have no inferred names (JS:
  `const g = () => {}` is `g`, a property's arrow the property's).
- **Function fields of another signature** (found with the responder,
  fixed 2026-12-25): `{ g: () => boolean }` as `{ g?: (x: number) =>
  boolean }` (fewer parameters) or `{ g: (x: number) => boolean }` as
  `{ g: (x: number) => boolean | void }` (a wider result), as tsc allows.
  The interface's itable entry for the property converts what it reads
  (`converting_field_thunk`: an adapter made per read) and what it writes
  (the result narrowed as `as` does, `undefined` passing). An object type
  read by name (an alias, a union with a function, as `merge`'s spread
  sources: `const h = { onResponderGrant: () => true }; <Canvas {...h} />`)
  takes such a property too (`open_fit`): its class is not among the
  property's holders, so the value is read by name and adapted. Debt: an
  adapter is allocated on every read through the interface (no cache); a
  write that cannot be converted throws a `TypeError`, where JavaScript
  stores it. Only optional properties (getter / setter entries) convert:
  a required one is read by field index, so `{ g: () => boolean }` as
  `{ g: (x: number) => boolean }` is still TSL2001 (nsh's props are
  optional). Fix: function-typed required properties as getter entries
  too, at the cost of a call per read.
- **Optional discriminants narrowed to `never` (fixed)**: `tone?: "danger"`
  was recorded as a discriminant with the single value `"danger"`, so
  `o.tone === "danger" ? … : o.variant …` narrowed `o` to `never` in the
  `else` branch; reading through it in a closure hit "reached unreachable
  code" (the gallery's `iconButtonGlyph` `tint` getter, `onLayout` errors
  in the website survey). An optional property's discriminant values now
  include `undefined` (also for unions: `{ kind?: "a" } | { kind: "b" }`).
  The website survey after it (2026-12-25): 86 of 87, no error at run
  time.
- **Accessor names are program-wide**: an object type's field whose name
  is an accessor's anywhere (`accessor_names`) is read through get/set
  methods on every object type; one more name used as a getter changes the
  members of unrelated object types.
- **`JSON.stringify` key order** of an object built in `animated.ts` came
  out in another order than the literal once (not reproduced alone).
- **`f.x = value` expandos** only take function expressions on the right;
  **`typeof param`** in a signature is not supported.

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

- **Generated getters keep the narrowing around them**: the transform
  lists the spans of its code in `Module::narrowing_fns`, and ts-lite
  carries the enclosing narrowed property paths (`p.icon`) into those
  closures, as tsc reads the source without them. Variables were already
  captured with their narrowed types.
- **`<If when={x}>{(v) => …}</If>` calls `condWith<T>`**, so `v` is typed
  `() => NonNullable<T>` from `when` (it was `any`).
- **Outermost JSX is typed `JSX.Element`** (`NshJsx::jsx_types`: `(… as
  JSX.Element)` and a type import of `nsh:types`), as tsc types JSX; the
  `<If>` function-child lowering is typed `any`. Typing it exposed an
  exponential check in ts-lite (a generic call's expected type lost its
  `null` / `undefined`, so a lambda returning a nullable `Element` failed
  its contextual check and was checked three times per nesting level);
  fixed in ts-lite.
- **`ref={(el) => …}` is wrapped as `(… satisfies Props["ref"])`** so the
  lambda's parameter is typed from the element's ref type; `ref={props.x}`
  (forwarded refs) lowers to an IIFE whose parameters are typed `any`.

## Runtime typing (`nsh:rt`)

- **`runtime/types.ts` is a copy of nsh's generated `types.d.ts`**
  (2026-12-01, from `examples/gallery/.nsh`), with its imports from other
  modules (`StatusBar`, `AnimatedValue`, `MenuItem`, `ScrollbarTheme`, …)
  and `File` replaced by `any`, and `AnimatedNode` by an empty class. Fix:
  generate it with nsh-js's `element_types()` (move that into nsh-core so
  nsh-tsl can call it), and real types for the imported names.
- **Host attributes are checked with `satisfies`**: the JSX compiler wraps
  each attribute value of a host element as
  `(v satisfies Parameters<typeof View>[0]["name"])`, which types it as TSX
  would (contextual types for handlers, literal styles). Constant
  attributes packed into templates are not checked. Fix: check JSX in the
  checker (TSX's rules) before the transform.
- **Element refs are stubs**: `ViewNode` implements `ViewRef`, `InputRef`,
  `ScrollRef` and `ListRef` so refs type-check; the methods warn and do
  nothing, but `measure()` (answered by the core).

- **Untyped renderer.** `rt.ts` takes and returns `any` for children, props
  and spread sources, so compiled JSX is checked only where it calls user
  code. Fix: precise generic signatures (the draft `rt.d.ts` in nsh-jsx).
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
- **Missing arguments of dynamic calls** are padded with the raw `undefined`
  value before the parameter casts; a primitive parameter may then fail its
  cast instead of being `undefined`.
- **`Object.keys` / `for...in` on a static object** list declared optional
  fields that are absent (as `undefined`), unlike node (see `merge`).
- **Functions read by name from dynamic objects are wrapped**: an open
  interface's function-typed field read from an object whose class does not
  hold it (props merged by `merge`) goes through an adapter `(v: any) => T`
  made for the field's type: each call converts the arguments to `any` and
  checks the result. Slower than a direct call, and the function read is a
  new wrapper each time (`p.f === p.f` is false). A function made with
  exactly the field's type is read as itself.
- **Absent optional properties of unchecked types are allowed**: an object
  converted to a type it lacks optional properties of (`as const` page
  props spread into `NavPage`, whose `children?: JSX.Element` cannot be
  checked) reads them as `undefined`; a value of such a type put there
  dynamically throws when read.
- **Function parameters are opened when the function becomes `any`**: any
  interface in a parameter of a function converted to `any` is open (read
  by name), since a dynamic call may pass a `JSON.parse` object. Reads
  through those interfaces are slower everywhere. Fix: convert at the call
  (copy the dynamic object into the interface's layout) or open per
  function entry.
- **Expando functions** are only recognized when the property assignments
  of function expressions directly follow `const f = <function>`.
- **Closures passed through `any` are checked by calling convention**, not
  by type: a closure goes to a function-typed parameter of a method called
  by reflection when its parameters' and result's machine types match
  (`(s: string) => …` for `(x: number) => …` throws; `(o: A) => …` for
  `(o: B) => …` passes unchecked).
- **Promises reached through `unknown` / `any` are followed, not adopted**:
  every `Promise<T>` extends the prelude's `__AnyPromise`, whose
  `followSettled` passes the value on as `unknown`; `Promise.resolve` and
  `await` of a dynamic value make a new promise settled from it.
