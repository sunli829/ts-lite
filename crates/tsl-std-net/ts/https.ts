/**
 * HTTPS (HTTP over TLS) client and server networking (`https`),
 * compatible with Node.js `https`.
 *
 * Backed by Hyper 1.x and Rustls, reusing the core HTTP request/response types
 * from `http`.
 *
 * @example
 * ```ts
 * import { createServer, get } from "https";
 *
 * const server = createServer({ cert, key }, (req, res) => {
 *   res.writeHead(200);
 *   res.end("secure hello");
 * });
 * server.listen(0, "127.0.0.1");
 * ```
 *
 * @module
 */

import { URL } from "url";
import {
  Agent,
  ClientRequest,
  HttpRequestListener,
  HttpResponseListener,
  HttpServerOptions,
  IncomingMessage,
  RequestOptions,
  Server as HttpServer,
  ServerResponse,
  _parseRequestArgs,
} from "http";

export {
  Agent,
  ClientRequest,
  HttpRequestListener,
  HttpResponseListener,
  HttpServerOptions,
  IncomingMessage,
  RequestOptions,
  ServerResponse,
};

/** Default global {@link Agent} instance used for HTTPS client requests. */
export const globalAgent: Agent = new Agent({ keepAlive: true });

/**
 * TLS-encrypted HTTPS server extending `http` {@link HttpServer}.
 *
 * Accepts TLS connections configured with PEM-encoded certificate and private key material
 * and serves HTTP/1.1 requests over them using the same {@link IncomingMessage} and
 * {@link ServerResponse} primitives as `http`.
 *
 * Lifecycle events:
 * - `"listening"`: emitted once bound via {@link listen}.
 * - `"request"`: emitted with `(req: IncomingMessage, res: ServerResponse)` for each incoming request.
 * - `"error"`: emitted on server transport errors.
 * - `"close"`: emitted once {@link close} stops accepting connections.
 */
export class Server extends HttpServer {
  /**
   * Creates a new HTTPS `Server` configured with the provided TLS certificate and private key.
   *
   * Call {@link listen} on the returned server to bind a TCP port and start accepting TLS connections.
   *
   * @param options - TLS server options containing PEM-encoded `cert` and `key` (as strings or `Buffer`s).
   * @param requestListener - Optional listener automatically attached to the `"request"` event.
   */
  constructor(
    options: HttpServerOptions,
    requestListener?: HttpRequestListener
  ) {
    super(options, requestListener, "https");
  }
}

/**
 * Creates a new TLS-encrypted HTTPS {@link Server}.
 *
 * The server uses Rustls with the provided PEM-encoded certificate chain (`options.cert`)
 * and private key (`options.key`). Call {@link Server.listen} to begin accepting connections,
 * {@link Server.address} to inspect the bound port, and {@link Server.close} to shut down.
 *
 * @param options - TLS server options containing PEM-encoded `cert` and `key`.
 * @param requestListener - Optional `"request"` event listener receiving `(req, res)`.
 * @returns The newly created HTTPS {@link Server}.
 *
 * @example
 * ```ts
 * import { createServer } from "https";
 * import { readFileSync } from "fs";
 *
 * const options = {
 *   cert: readFileSync("server-cert.pem"),
 *   key: readFileSync("server-key.pem"),
 * };
 *
 * const server = createServer(options, (req, res) => {
 *   res.writeHead(200, { "content-type": "application/json" });
 *   res.end(JSON.stringify({ method: req.method, url: req.url }));
 * });
 *
 * server.listen(8443, "127.0.0.1", () => {
 *   console.log(`HTTPS server listening on port ${server.address()!.port}`);
 * });
 * ```
 */
export function createServer(
  options: HttpServerOptions,
  requestListener?: HttpRequestListener
): Server {
  return new Server(options, requestListener);
}

/**
 * Initiates an HTTPS client request and returns a writable {@link ClientRequest}.
 *
 * Defaults to protocol `"https:"`, port `443`, method `"GET"`, and TLS certificate
 * verification enabled (`rejectUnauthorized: true`). Supply `ca` in {@link RequestOptions}
 * to trust a custom PEM-encoded CA certificate (or `rejectUnauthorized: false` for local
 * self-signed testing). You MUST call {@link ClientRequest.end} to transmit the request.
 *
 * Emits `"response"` with an {@link IncomingMessage} when the server replies, or `"error"`
 * if DNS, TCP, or TLS handshake/verification fails.
 *
 * @param urlOrOpts - Target URL string, {@link URL}, or {@link RequestOptions}.
 * @param optsOrCb - Additional {@link RequestOptions} (merging over URL parts) or a one-time `"response"` listener.
 * @param maybeCb - Optional one-time `"response"` listener when options are supplied as the second argument.
 * @returns The created {@link ClientRequest}.
 *
 * @example
 * ```ts
 * import { request } from "https";
 *
 * const body = JSON.stringify({ event: "deploy" });
 * const req = request(
 *   "https://api.example.com/webhooks",
 *   {
 *     method: "POST",
 *     headers: {
 *       "content-type": "application/json",
 *       "content-length": body.length,
 *     },
 *   },
 *   (res) => {
 *     res.setEncoding("utf8");
 *     let data = "";
 *     res.on("data", (chunk) => (data += chunk));
 *     res.on("end", () => console.log(res.statusCode, data));
 *   }
 * );
 * req.on("error", (err) => console.error("HTTPS request failed:", err.message));
 * req.write(body);
 * req.end();
 * ```
 */
export function request(
  urlOrOpts: string | URL | RequestOptions,
  optsOrCb?: RequestOptions | HttpResponseListener,
  maybeCb?: HttpResponseListener
): ClientRequest {
  const parsed = _parseRequestArgs(urlOrOpts, optsOrCb, maybeCb, "https:");
  return new ClientRequest(parsed.opts, parsed.cb, "https:");
}

/**
 * Convenience wrapper around {@link request} that performs an HTTPS `GET` request
 * and immediately calls {@link ClientRequest.end}.
 *
 * Because most `GET` requests have no request body, this avoids having to call
 * `req.end()` manually. Attach an `"error"` listener on the returned {@link ClientRequest}
 * to handle connection or TLS verification failures.
 *
 * @param urlOrOpts - Target URL string, {@link URL}, or {@link RequestOptions}.
 * @param optsOrCb - Additional {@link RequestOptions} (such as `headers` or `ca`) or a one-time `"response"` listener.
 * @param maybeCb - Optional one-time `"response"` listener when options are supplied as the second argument.
 * @returns The dispatched {@link ClientRequest}.
 *
 * @example
 * ```ts
 * import { get } from "https";
 *
 * const req = get("https://example.com/status", (res) => {
 *   console.log(`Status: ${res.statusCode} ${res.statusMessage}`);
 *   res.setEncoding("utf8");
 *   let body = "";
 *   res.on("data", (chunk) => (body += chunk));
 *   res.on("end", () => console.log(body));
 * });
 * req.on("error", (err) => console.error("GET error:", err.message));
 * ```
 */
export function get(
  urlOrOpts: string | URL | RequestOptions,
  optsOrCb?: RequestOptions | HttpResponseListener,
  maybeCb?: HttpResponseListener
): ClientRequest {
  const req = request(urlOrOpts, optsOrCb, maybeCb);
  req.end();
  return req;
}

class HttpsModule {
  Agent = Agent;
  globalAgent: Agent = globalAgent;
  Server = Server;

  createServer(
    options: HttpServerOptions,
    requestListener?: HttpRequestListener
  ): Server {
    return createServer(options, requestListener);
  }
  request(
    urlOrOpts: string | URL | RequestOptions,
    optsOrCb?: RequestOptions | HttpResponseListener,
    maybeCb?: HttpResponseListener
  ): ClientRequest {
    return request(urlOrOpts, optsOrCb, maybeCb);
  }
  get(
    urlOrOpts: string | URL | RequestOptions,
    optsOrCb?: RequestOptions | HttpResponseListener,
    maybeCb?: HttpResponseListener
  ): ClientRequest {
    return get(urlOrOpts, optsOrCb, maybeCb);
  }
}

/** Default export providing the `https` namespace object. */
export default new HttpsModule();
