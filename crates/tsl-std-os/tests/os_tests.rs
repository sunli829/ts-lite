use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.register_extension(tsl_std_os::entry).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn os_parity() {
    run_both_modes(
        r#"
import os, { platform, arch, endianness, EOL, tmpdir, homedir, hostname, cpus, availableParallelism, totalmem, freemem, uptime, loadavg, networkInterfaces, userInfo } from "node:os";
import assert from "node:assert/strict";

assert.ok(platform().length > 0);
assert.ok(arch().length > 0);
assert.ok(endianness() === "LE" || endianness() === "BE");
assert.ok(EOL === "\n" || EOL === "\r\n");
assert.ok(tmpdir().length > 0);
assert.ok(homedir().length > 0);
assert.ok(hostname().length > 0);
assert.ok(availableParallelism() >= 1);
const cpuList = cpus();
assert.strictEqual(cpuList.length, availableParallelism());
assert.ok(cpuList[0].model.length > 0);
assert.ok(totalmem() > 0);
assert.ok(freemem() >= 0);
assert.ok(uptime() >= 0);
assert.strictEqual(loadavg().length, 3);
const ifaces = networkInterfaces();
assert.ok(Object.keys(ifaces).length >= 0);
assert.ok(userInfo().username.length > 0);
assert.strictEqual(os.type().length > 0, true);
assert.ok(os.release().length > 0);
assert.ok(os.version().length > 0);
assert.strictEqual(os.constants.signals.SIGINT, 2);
"#,
    );
}
