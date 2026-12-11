use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        tsl_std_net::register(&mut vm).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn net_tcp_echo_and_ip_checks() {
    run_both_modes(
        r#"
import net, { isIP, isIPv4, isIPv6, createServer, createConnection, Socket } from "node:net";
import { Buffer } from "node:buffer";
import assert from "node:assert/strict";

assert.strictEqual(isIP("127.0.0.1"), 4);
assert.strictEqual(isIP("::1"), 6);
assert.strictEqual(isIP("not-an-ip"), 0);
assert.strictEqual(isIPv4("192.168.1.1"), true);
assert.strictEqual(isIPv6("2001:db8::1"), true);

let gotReply = "";
const server = createServer((sock: Socket) => {
  sock.on("data", (chunk: any) => {
    const msg = chunk instanceof Buffer ? chunk.toString("utf8") : String(chunk);
    sock.end(`echo:${msg}`);
  });
});

server.listen(0, "127.0.0.1", () => {
  const addr = server.address();
  assert.ok(addr !== null && addr.port > 0);
  const client = createConnection(addr!.port, "127.0.0.1", () => {
    client.write("ping-tcp");
  });
  client.on("data", (chunk: any) => {
    gotReply += chunk instanceof Buffer ? chunk.toString("utf8") : String(chunk);
  });
  client.on("end", () => {
    assert.strictEqual(gotReply, "echo:ping-tcp");
    server.close();
  });
});
"#,
    );
}

#[test]
fn dgram_udp_and_dns_lookup() {
    run_both_modes(
        r#"
import dgram, { RemoteInfo } from "node:dgram";
import dnsP from "node:dns/promises";
import { Buffer } from "node:buffer";
import assert from "node:assert/strict";

// DNS lookup on localhost
async function testDns(): Promise<void> {
  const res = await dnsP.lookup("localhost", { family: 4 });
  assert.strictEqual(res.address, "127.0.0.1");
  assert.strictEqual(res.family, 4);
  const v4s = await dnsP.resolve4("localhost");
  assert.ok(v4s.includes("127.0.0.1"));
}
testDns();

// UDP loopback
const receiver = dgram.createSocket("udp4");
const sender = dgram.createSocket("udp4");
let gotMsg = "";

receiver.on("message", (msg: Buffer, rinfo: RemoteInfo) => {
  gotMsg = msg.toString("utf8");
  assert.strictEqual(rinfo.family, "IPv4");
  assert.ok(rinfo.port > 0);
  assert.strictEqual(gotMsg, "hello-udp");
  receiver.close();
  sender.close();
});

receiver.bind(0, "127.0.0.1", () => {
  const addr = receiver.address();
  sender.send("hello-udp", addr.port, "127.0.0.1");
});
"#,
    );
}

#[test]
fn http_server_and_client_loopback() {
    run_both_modes(
        r#"
import http, { IncomingMessage, ServerResponse } from "node:http";
import { Buffer } from "node:buffer";
import assert from "node:assert/strict";

assert.strictEqual(http.STATUS_CODES["200"], "OK");
assert.strictEqual(http.STATUS_CODES["404"], "Not Found");
assert.ok(http.METHODS.includes("GET"));
assert.ok(http.METHODS.includes("POST"));

const server = http.createServer((req: IncomingMessage, res: ServerResponse) => {
  let body = "";
  req.on("data", (chunk: any) => {
    body += chunk instanceof Buffer ? chunk.toString("utf8") : String(chunk);
  });
  req.on("end", () => {
    res.writeHead(201, {
      "Content-Type": "application/json",
      "X-Method": req.method,
    });
    res.end(JSON.stringify({ url: req.url, body, header: req.headers["x-custom"] }));
  });
});

let stage = "init";
server.listen(0, "127.0.0.1", () => {
  stage = "listening";
  const addr = server.address();
  assert.ok(addr !== null && addr.port > 0);

  const req = http.request(
    `http://127.0.0.1:${addr!.port}/api/items?k=1`,
    {
      method: "POST",
      headers: { "X-Custom": "ts-lite" },
    },
    (res: IncomingMessage) => {
      stage = `response:${res.statusCode}`;
      assert.strictEqual(res.statusCode, 201);
      assert.strictEqual(res.headers["x-method"], "POST");
      let text = "";
      res.setEncoding("utf8");
      res.on("data", (chunk: any) => {
        text += String(chunk);
      });
      res.on("end", () => {
        stage = `end:${text}`;
        const parsed: any = JSON.parse(text);
        assert.strictEqual(parsed.url, "/api/items?k=1");
        assert.strictEqual(parsed.body, "payload-123");
        assert.strictEqual(parsed.header, "ts-lite");
        stage = "done";
        server.close();
      });
    }
  );
  req.on("error", (err: any) => {
    stage = `err:${err instanceof Error ? err.message : String(err)}`;
  });
  req.end("payload-123");
});

setTimeout(() => {
  server.close();
  assert.strictEqual(stage, "done");
}, 500);
"#,
    );
}
