/**
 * HTTPS (HTTP over TLS) client and server networking (`tsl:https`),
 * compatible with Node.js `https`.
 *
 * Backed by Hyper 1.x and Rustls, reusing the core HTTP request/response types
 * from `tsl:http`.
 *
 * @example
 * ```ts
 * import { createServer, get } from "tsl:https";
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

import { URL } from "tsl:url";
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
} from "tsl:http";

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
 * TLS-encrypted HTTPS server extending `tsl:http` {@link HttpServer}.
 *
 * Emits `"listening"`, `"request"`, `"error"`, and `"close"` events.
 */
export class Server extends HttpServer {
  /**
   * Creates a new HTTPS `Server` configured with the provided TLS certificate and key.
   *
   * @param options - TLS server options containing PEM-encoded `cert` and `key`.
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
 * @param options - TLS server options containing PEM-encoded `cert` and `key`.
 * @param requestListener - Optional `"request"` event listener.
 * @returns The newly created HTTPS server.
 *
 * @example
 * ```ts
 * import { createServer } from "tsl:https";
 *
 * const server = createServer({ cert: certPem, key: keyPem }, (req, res) => {
 *   res.end("ok");
 * });
 * server.listen(8443);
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
 * Defaults to the `"https:"` protocol and port `443`. Call {@link ClientRequest.end}
 * to transmit the request.
 *
 * @param urlOrOpts - Target URL string, {@link URL}, or {@link RequestOptions}.
 * @param optsOrCb - Additional {@link RequestOptions} or a one-time `"response"` listener.
 * @param maybeCb - Optional one-time `"response"` listener when options are supplied.
 * @returns The created `ClientRequest`.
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
 * @param urlOrOpts - Target URL string, {@link URL}, or {@link RequestOptions}.
 * @param optsOrCb - Additional {@link RequestOptions} or a one-time `"response"` listener.
 * @param maybeCb - Optional one-time `"response"` listener when options are supplied.
 * @returns The dispatched `ClientRequest`.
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

/** Default export providing the `tsl:https` namespace object. */
export default new HttpsModule();
