use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.register_extension(tsl_std_net::entry).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

fn generate_test_cert() -> (String, String) {
    let cert =
        rcgen::generate_simple_self_signed(vec!["localhost".to_string(), "127.0.0.1".to_string()])
            .expect("rcgen cert");
    (cert.cert.pem(), cert.key_pair.serialize_pem())
}

fn js_str_literal(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

#[test]
fn net_tcp_echo_and_ip_checks() {
    run_both_modes(
        r#"
import net, { isIP, isIPv4, isIPv6, createServer, createConnection, Socket } from "net";
import { Buffer } from "buffer";
import assert from "assert";

assert.strictEqual(isIP("127.0.0.1"), 4);
assert.strictEqual(isIP("::1"), 6);
assert.strictEqual(isIP("not-an-ip"), 0);
assert.strictEqual(isIPv4("192.168.1.1"), true);
assert.strictEqual(isIPv6("2001:db8::1"), true);

let gotReply = "";
const server = createServer((sock: Socket) => {
  sock.on("data", (chunk: unknown) => {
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
  client.on("data", (chunk: unknown) => {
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
import dgram, { RemoteInfo } from "dgram";
import dnsP from "dns/promises";
import { Buffer } from "buffer";
import assert from "assert";

async function testDns(): Promise<void> {
  const res = await dnsP.lookup("localhost", { family: 4 });
  assert.strictEqual(res.address, "127.0.0.1");
  assert.strictEqual(res.family, 4);
  const v4s = await dnsP.resolve4("localhost");
  assert.ok(v4s.includes("127.0.0.1"));
}
testDns();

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
fn http_server_and_client_loopback_with_streaming() {
    run_both_modes(
        r#"
import http, { IncomingMessage, ServerResponse } from "http";
import { Buffer } from "buffer";
import assert from "assert";

assert.strictEqual(http.STATUS_CODES["200"], "OK");
assert.strictEqual(http.STATUS_CODES["404"], "Not Found");
assert.ok(http.METHODS.includes("GET"));
assert.ok(http.METHODS.includes("POST"));

const server = http.createServer((req: IncomingMessage, res: ServerResponse) => {
  let body = "";
  req.on("data", (chunk: unknown) => {
    body += chunk instanceof Buffer ? chunk.toString("utf8") : String(chunk);
  });
  req.on("end", () => {
    res.writeHead(201, {
      "Content-Type": "application/json",
      "X-Method": req.method,
    });
    const full = JSON.stringify({ url: req.url, body, header: req.headers["x-custom"] });
    // Stream response in two chunks via Hyper ChannelBody
    res.write(full.slice(0, 10));
    res.end(full.slice(10));
  });
});

let done = false;
server.listen(0, "127.0.0.1", () => {
  const addr = server.address();
  assert.ok(addr !== null && addr.port > 0);

  const req = http.request(
    `http://127.0.0.1:${addr!.port}/api/items?k=1`,
    {
      method: "POST",
      headers: { "X-Custom": "ts-lite-hyper" },
    },
    (res: IncomingMessage) => {
      assert.strictEqual(res.statusCode, 201);
      assert.strictEqual(res.httpVersion, "1.1");
      assert.strictEqual(res.headers["x-method"], "POST");
      let text = "";
      res.setEncoding("utf8");
      res.on("data", (chunk: unknown) => {
        text += String(chunk);
      });
      res.on("end", () => {
        const parsed = JSON.parse<{ url: string; body: string; header: string }>(text);
        assert.strictEqual(parsed.url, "/api/items?k=1");
        assert.strictEqual(parsed.body, "payload-123");
        assert.strictEqual(parsed.header, "ts-lite-hyper");
        done = true;
        server.close();
      });
    }
  );
  req.end("payload-123");
});

setTimeout(() => {
  server.close();
  assert.strictEqual(done, true);
}, 2000);
"#,
    );
}

#[test]
fn tls_server_and_client_loopback() {
    let (cert_pem, key_pem) = generate_test_cert();
    let src = format!(
        r#"
import tls, {{ TLSSocket }} from "tls";
import {{ Buffer }} from "buffer";
import assert from "assert";

const CERT = {cert};
const KEY = {key};

let gotReply = "";
let negotiated = "";
const server = tls.createServer(
  {{ cert: CERT, key: KEY, ALPNProtocols: ["tsl-proto", "http/1.1"] }},
  (sock: TLSSocket) => {{
    assert.strictEqual(sock.encrypted, true);
    assert.strictEqual(sock.alpnProtocol, "tsl-proto");
    sock.on("data", (chunk: unknown) => {{
      const s = chunk instanceof Buffer ? chunk.toString("utf8") : String(chunk);
      sock.end("tls-echo:" + s);
    }});
  }}
);

server.listen(0, "127.0.0.1", () => {{
  const addr = server.address();
  assert.ok(addr !== null && addr.port > 0);
  const client = tls.connect(
    {{
      host: "127.0.0.1",
      port: addr!.port,
      servername: "localhost",
      ca: CERT,
      ALPNProtocols: ["tsl-proto"],
    }},
    () => {{
      assert.strictEqual(client.authorized, true);
      negotiated = String(client.alpnProtocol);
      client.write("secret-tls-msg");
    }}
  );
  client.on("data", (chunk: unknown) => {{
    gotReply += chunk instanceof Buffer ? chunk.toString("utf8") : String(chunk);
  }});
  client.on("end", () => {{
    assert.strictEqual(negotiated, "tsl-proto");
    assert.strictEqual(gotReply, "tls-echo:secret-tls-msg");
    server.close();
  }});
}});
"#,
        cert = js_str_literal(&cert_pem),
        key = js_str_literal(&key_pem),
    );
    run_both_modes(&src);
}

#[test]
fn https_server_and_client_loopback() {
    let (cert_pem, key_pem) = generate_test_cert();
    let src = format!(
        r#"
import https, {{ IncomingMessage, ServerResponse }} from "https";
import assert from "assert";

const CERT = {cert};
const KEY = {key};

const server = https.createServer({{ cert: CERT, key: KEY }}, (req: IncomingMessage, res: ServerResponse) => {{
  res.writeHead(200, {{ "Content-Type": "text/plain", "X-TLS": "ok" }});
  res.end("https-ok:" + req.url);
}});

let done = false;
server.listen(0, "127.0.0.1", () => {{
  const addr = server.address();
  assert.ok(addr !== null && addr.port > 0);
  https.get(
    `https://localhost:${{addr!.port}}/secure-check`,
    {{ ca: CERT }},
    (res: IncomingMessage) => {{
      assert.strictEqual(res.statusCode, 200);
      assert.strictEqual(res.headers["x-tls"], "ok");
      let body = "";
      res.setEncoding("utf8");
      res.on("data", (c: unknown) => {{ body += String(c); }});
      res.on("end", () => {{
        assert.strictEqual(body, "https-ok:/secure-check");
        done = true;
        server.close();
      }});
    }}
  );
}});

setTimeout(() => {{
  server.close();
  assert.strictEqual(done, true);
}}, 2000);
"#,
        cert = js_str_literal(&cert_pem),
        key = js_str_literal(&key_pem),
    );
    run_both_modes(&src);
}

#[test]
fn http2_h2c_and_secure_h2_multiplexed_loopback() {
    let (cert_pem, key_pem) = generate_test_cert();
    let src = format!(
        r#"
import http2, {{ ServerHttp2Stream }} from "http2";
import {{ Buffer }} from "buffer";
import assert from "assert";
import {{ getField }} from "reflect";

const CERT = {cert};
const KEY = {key};

// 1. Cleartext HTTP/2 (h2c) with multiplexed streams on a single ClientHttp2Session
const h2cServer = http2.createServer();
h2cServer.on("stream", (stream: ServerHttp2Stream, headers: unknown) => {{
  const path = String(getField(headers, ":path"));
  let reqBody = "";
  stream.on("data", (c: unknown) => {{
    reqBody += c instanceof Buffer ? c.toString("utf8") : String(c);
  }});
  stream.on("end", () => {{
    stream.respond({{ ":status": 200, "x-proto": "h2c" }});
    stream.end(`h2c:${{path}}:${{reqBody}}`);
  }});
}});

let h2cCount = 0;
let h2TlsDone = false;
let errs: string[] = [];

const errStr = (e: unknown): string => (e instanceof Error ? e.message : String(e));
h2cServer.on("error", (e: unknown) => {{ errs.push("h2cServer:" + errStr(e)); }});
h2cServer.listen(0, "127.0.0.1", () => {{
  const addr = h2cServer.address();
  assert.ok(addr !== null && addr.port > 0);
  const client = http2.connect(`http://127.0.0.1:${{addr!.port}}`);
  client.on("error", (e: unknown) => {{ errs.push("h2cClient:" + errStr(e)); }});

  const s1 = client.request({{ ":path": "/one", ":method": "GET" }});
  s1.on("error", (e: unknown) => {{ errs.push("s1:" + errStr(e)); }});
  let b1 = "";
  s1.setEncoding("utf8");
  s1.on("response", (h: unknown) => {{
    assert.strictEqual(getField(h, ":status"), 200);
    assert.strictEqual(getField(h, "x-proto"), "h2c");
  }});
  s1.on("data", (c: unknown) => {{ b1 += String(c); }});
  s1.on("end", () => {{
    assert.strictEqual(b1, "h2c:/one:");
    h2cCount += 1;
    if (h2cCount === 2) {{
      client.close();
      h2cServer.close();
    }}
  }});

  const s2 = client.request({{ ":path": "/two", ":method": "POST" }}, {{ endStream: false }});
  s2.on("error", (e: unknown) => {{ errs.push("s2:" + errStr(e)); }});
  let b2 = "";
  s2.setEncoding("utf8");
  s2.on("response", (h: unknown) => {{
    assert.strictEqual(getField(h, ":status"), 200);
  }});
  s2.on("data", (c: unknown) => {{ b2 += String(c); }});
  s2.on("end", () => {{
    assert.strictEqual(b2, "h2c:/two:hello-h2c-post");
    h2cCount += 1;
    if (h2cCount === 2) {{
      client.close();
      h2cServer.close();
    }}
  }});
  s2.end("hello-h2c-post");
}});

// 2. Secure HTTP/2 (h2 over TLS ALPN)
const h2Server = http2.createSecureServer({{ cert: CERT, key: KEY }});
h2Server.on("stream", (stream: ServerHttp2Stream, headers: unknown) => {{
  stream.respond({{ ":status": 200, "x-scheme": String(getField(headers, ":scheme")) }});
  stream.end("secure-h2:" + String(getField(headers, ":path")));
}});

h2Server.listen(0, "127.0.0.1", () => {{
  const addr = h2Server.address();
  assert.ok(addr !== null && addr.port > 0);
  const session = http2.connect(`https://localhost:${{addr!.port}}`, {{ ca: CERT }});
  session.on("error", (e: unknown) => {{ errs.push("h2Session:" + errStr(e)); }});
  const st = session.request({{ ":path": "/alpn-h2" }});
  st.on("error", (e: unknown) => {{ errs.push("h2St:" + errStr(e)); }});
  let body = "";
  st.setEncoding("utf8");
  st.on("response", (h: unknown) => {{
    assert.strictEqual(getField(h, ":status"), 200);
    assert.strictEqual(session.alpnProtocol, "h2");
  }});
  st.on("data", (c: unknown) => {{ body += String(c); }});
  st.on("end", () => {{
    assert.strictEqual(body, "secure-h2:/alpn-h2");
    h2TlsDone = true;
    session.close();
    h2Server.close();
  }});
}});

setTimeout(() => {{
  h2cServer.close();
  h2Server.close();
  assert.strictEqual(errs.join("; "), "");
  assert.strictEqual(h2cCount, 2);
  assert.strictEqual(h2TlsDone, true);
}}, 3000);
"#,
        cert = js_str_literal(&cert_pem),
        key = js_str_literal(&key_pem),
    );
    run_both_modes(&src);
}
