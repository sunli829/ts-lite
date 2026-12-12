use std::process::Command;

#[test]
fn tsl_run_and_check_with_node_stdlib() {
    let bin = env!("CARGO_BIN_EXE_tsl");
    let dir = std::env::temp_dir().join(format!("tsl-cli-std-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let script = dir.join("std_demo.ts");
    std::fs::write(
        &script,
        r#"
import { createHash } from "tsl:crypto";
import { gzipSync, gunzipSync } from "tsl:zlib";
import { argv, exit } from "tsl:process";
import assert from "tsl:assert/strict";

const msg = "hello-tsl-cli";
assert.strictEqual(gunzipSync(gzipSync(msg)).toString("utf8"), msg);
const digest: string = createHash("sha256").update(msg).digest("hex");
print(`${digest.slice(0, 12)}:${argv[2]}:${argv[3]}`);
if (argv[2] === "--exit7") {
  exit(7);
}
"#,
    )
    .unwrap();

    // 1. `tsl check` succeeds with tsl:* stdlib enabled.
    let chk = Command::new(bin)
        .arg("check")
        .arg(&script)
        .output()
        .expect("run tsl check");
    assert!(
        chk.status.success(),
        "tsl check failed:\n{}",
        String::from_utf8_lossy(&chk.stderr)
    );

    // 2. `tsl run` runs with tsl:* stdlib and forwards script arguments.
    let run = Command::new(bin)
        .arg("run")
        .arg(&script)
        .arg("alpha")
        .arg("beta")
        .output()
        .expect("run tsl run");
    assert!(
        run.status.success(),
        "tsl run failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(out.contains(":alpha:beta"), "unexpected stdout: {out}");

    // 3. `process.exit(7)` exits with status code 7.
    let ex = Command::new(bin)
        .arg("run")
        .arg(&script)
        .arg("--exit7")
        .arg("x")
        .output()
        .expect("run tsl exit");
    assert_eq!(ex.status.code(), Some(7));

    // 4. `tsl build` compiles to `.tslc` and `tsl run` runs the binary
    //    directly.
    let bin_out = dir.join("std_demo.tslc");
    let built = Command::new(bin)
        .args(["build", "-o"])
        .arg(&bin_out)
        .arg(&script)
        .output()
        .expect("run tsl build");
    assert!(
        built.status.success(),
        "tsl build failed:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let raw = std::fs::read(&bin_out).expect("read .tslc");
    assert!(raw.starts_with(b"TSLC"), "missing TSLC header");

    let run_bin = Command::new(bin)
        .args(["run", "--time"])
        .arg(&bin_out)
        .arg("bin1")
        .arg("bin2")
        .output()
        .expect("run tsl .tslc");
    assert!(
        run_bin.status.success(),
        "tsl run .tslc failed:\n{}",
        String::from_utf8_lossy(&run_bin.stderr)
    );
    let out_bin = String::from_utf8_lossy(&run_bin.stdout);
    assert!(
        out_bin.contains(":bin1:bin2"),
        "unexpected .tslc stdout: {out_bin}"
    );

    // 5. `tsl build --no-jit` produces a smaller bytecode-only `.tslc` that
    //    runs cleanly.
    let slim_out = dir.join("std_demo_slim.tslc");
    let built_slim = Command::new(bin)
        .args(["build", "--no-jit", "-o"])
        .arg(&slim_out)
        .arg(&script)
        .output()
        .expect("run tsl build --no-jit");
    assert!(built_slim.status.success());
    let slim_raw = std::fs::read(&slim_out).expect("read slim .tslc");
    assert!(slim_raw.len() < raw.len());
    let run_slim = Command::new(bin)
        .arg("run")
        .arg(&slim_out)
        .arg("slim1")
        .arg("slim2")
        .output()
        .expect("run slim .tslc");
    assert!(run_slim.status.success());
    assert!(String::from_utf8_lossy(&run_slim.stdout).contains(":slim1:slim2"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tsl_cli_loads_dynamic_extension_via_ext_flag() {
    let bin = env!("CARGO_BIN_EXE_tsl");
    let workspace = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = workspace.join("target").join("native-tests");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = Command::new(cargo)
        .args(["build", "-q", "-p", "tsl-native-example", "--target-dir"])
        .arg(&target)
        .current_dir(&workspace)
        .status()
        .expect("build tsl-native-example");
    assert!(status.success(), "building tsl-native-example failed");
    let dll = target.join("debug").join(format!(
        "{}tsl_native_example{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));

    let dir = std::env::temp_dir().join(format!("tsl-cli-ext-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let script = dir.join("ext_demo.ts");
    std::fs::write(
        &script,
        r#"
import { Greeter, vmArgs } from "ext:example";

async function main(): Promise<void> {
  const g = new Greeter("cli");
  const out = await g.greetAsync("ext", 2);
  print(out + ":" + vmArgs()[2]);
}
main();
"#,
    )
    .unwrap();

    // 1. `tsl dts --no-std --ext <dll>` emits declarations for the extension.
    let dts = Command::new(bin)
        .args(["dts", "--no-std", "--ext"])
        .arg(&dll)
        .output()
        .expect("run tsl dts");
    assert!(dts.status.success());
    let dts_out = String::from_utf8_lossy(&dts.stdout);
    assert!(
        dts_out.contains("export function asyncShout("),
        "unexpected dts:\n{dts_out}"
    );

    // 2. `tsl check --no-std --ext <dll>` type-checks against the embedded TS
    //    module.
    let chk = Command::new(bin)
        .args(["check", "--no-std", "--ext"])
        .arg(&dll)
        .arg(&script)
        .output()
        .expect("run tsl check --ext");
    assert!(
        chk.status.success(),
        "tsl check --ext failed:\n{}",
        String::from_utf8_lossy(&chk.stderr)
    );

    // 3. `tsl run --no-std --ext <dll>` executes both sync & async extension
    //    calls.
    let run = Command::new(bin)
        .args(["run", "--no-std", "--ext"])
        .arg(&dll)
        .arg(&script)
        .arg("ok-arg")
        .output()
        .expect("run tsl run --ext");
    assert!(
        run.status.success(),
        "tsl run --ext failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(out.contains("cli: EXT!:ok-arg"), "unexpected stdout: {out}");

    // 4. `tsl run --no-std --ext-dir <dir>` scans the directory and loads
    //    extensions while ignoring unrelated files.
    let ext_dir = dir.join("plugins");
    std::fs::create_dir_all(&ext_dir).unwrap();
    std::fs::copy(&dll, ext_dir.join(dll.file_name().unwrap())).unwrap();
    std::fs::write(ext_dir.join("notes.txt"), "ignored").unwrap();
    let run_dir = Command::new(bin)
        .args(["run", "--no-std", "--ext-dir"])
        .arg(&ext_dir)
        .arg(&script)
        .arg("dir-arg")
        .output()
        .expect("run tsl run --ext-dir");
    assert!(
        run_dir.status.success(),
        "tsl run --ext-dir failed:\n{}",
        String::from_utf8_lossy(&run_dir.stderr)
    );
    let out_dir = String::from_utf8_lossy(&run_dir.stdout);
    assert!(
        out_dir.contains("cli: EXT!:dir-arg"),
        "unexpected stdout: {out_dir}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
