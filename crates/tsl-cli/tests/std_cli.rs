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
import { createHash } from "node:crypto";
import { gzipSync, gunzipSync } from "node:zlib";
import { argv, exit } from "node:process";
import assert from "node:assert/strict";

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

    // 1. `tsl check` succeeds with node:* stdlib enabled.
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

    // 2. `tsl run` runs with node:* stdlib and forwards script arguments.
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

    let _ = std::fs::remove_dir_all(&dir);
}
