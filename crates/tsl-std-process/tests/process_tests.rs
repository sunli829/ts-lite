use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.set_args(vec!["tsl".into(), "script.ts".into(), "--flag".into()]);
        vm.register_extension(tsl_std_process::entry).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn process_timers_perf_and_child_process_parity() {
    run_both_modes(
        r#"
import process, { argv, pid, cwd, hrtime, hrtimeBigInt, nextTick, memoryUsage, setEnv, getEnv, deleteEnv } from "process";
import { execSync, exec, spawn } from "child_process";
import { Buffer } from "buffer";
import timers from "timers";
import timersP from "timers/promises";
import { performance } from "perf_hooks";
import assert from "assert";

// process
assert.deepStrictEqual(argv, ["tsl", "script.ts", "--flag"]);
assert.ok(pid > 0);
assert.ok(cwd().length > 0);
assert.ok(process.platform.length > 0);
assert.ok(process.arch.length > 0);
assert.ok(memoryUsage().rss > 0);
setEnv("TSL_TEST_ENV_VAR", "ok-123");
assert.strictEqual(getEnv("TSL_TEST_ENV_VAR"), "ok-123");
deleteEnv("TSL_TEST_ENV_VAR");
assert.strictEqual(getEnv("TSL_TEST_ENV_VAR"), undefined);
const h0 = hrtime();
const h1 = hrtime(h0);
assert.ok(h1[0] >= 0 && h1[1] >= 0);
assert.ok(hrtimeBigInt() >= 0n);


// perf_hooks
const t0 = performance.now();
performance.mark("start");
performance.mark("end");
const m = performance.measure("span", "start", "end");
assert.strictEqual(m.entryType, "measure");
assert.ok(m.duration >= 0);
assert.ok(performance.now() >= t0);
assert.strictEqual(performance.getEntriesByType("mark").length, 2);
performance.clearMarks();
assert.strictEqual(performance.getEntriesByType("mark").length, 0);

// child_process sync
const out: string = execSync("echo hello-from-child", { encoding: "utf8" });
assert.ok(out.includes("hello-from-child"));

// timers + nextTick + child_process async
let tickRan = false;
nextTick(() => {
  tickRan = true;
});

let intervalCount = 0;
const iv = timers.setInterval(() => {
  intervalCount++;
  if (intervalCount >= 2) {
    timers.clearInterval(iv);
  }
}, 5);

async function testAsync(): Promise<void> {
  const val = await timersP.setTimeout<string>(60, "done");
  assert.strictEqual(val, "done");
  assert.strictEqual(tickRan, true);
  assert.ok(intervalCount >= 2);
  const res = await exec("echo async-child-ok");
  assert.ok(res.stdout.includes("async-child-ok"));

  // Streaming async child_process.spawn via tokio::process
  const childOut = await new Promise<string>((resolve, reject) => {
    const child = spawn("echo", ["streaming-spawn-ok"], { shell: true });
    assert.ok(child.pid > 0);
    let out = "";
    child.stdout.on("data", (chunk: unknown) => {
      out += chunk instanceof Buffer ? chunk.toString("utf8") : String(chunk);
    });
    child.on("error", reject);
    child.on("close", (code: unknown, _sig: unknown) => {
      assert.strictEqual(code, 0);
      resolve(out);
    });
  });
  assert.ok(childOut.includes("streaming-spawn-ok"));

  timers.clearTimeout(timers.setTimeout(() => {
    assert.fail("should be cancelled");
  }, 500));
}
testAsync();
"#,
    );
}

#[test]
fn exit_cannot_be_caught_and_carries_the_code() {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.register_extension(tsl_std_process::entry).unwrap();
        vm.register_fn(
            "print",
            &[ts_lite::Type::Str],
            ts_lite::Type::Void,
            |cx, args| {
                panic!("reached print: {}", cx.str(args[0]));
            },
        )
        .unwrap();
        let err = vm
            .load(
                "test.ts",
                r#"
import process from "process";
function f(): void {
  try {
    process.exit(42.9);
  } catch (e) {
    print("caught");
  } finally {
    print("finally");
  }
}
f();
print("after");
"#,
            )
            .and_then(|()| vm.block_on_idle())
            .expect_err("process.exit ends the program");
        match err {
            ts_lite::Error::Runtime(e) => {
                assert_eq!(e.kind, ts_lite::ErrorKind::Exit(42), "jit={jit}")
            }
            e => panic!("jit={jit}: {e}"),
        }
    }
}
