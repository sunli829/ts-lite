import { URL } from "node:url";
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
} from "node:http";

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

export const globalAgent: Agent = new Agent({ keepAlive: true });

export class Server extends HttpServer {
  constructor(
    options: HttpServerOptions,
    requestListener?: HttpRequestListener
  ) {
    super(options, requestListener, "https");
  }
}

export function createServer(
  options: HttpServerOptions,
  requestListener?: HttpRequestListener
): Server {
  return new Server(options, requestListener);
}

export function request(
  urlOrOpts: string | URL | RequestOptions,
  optsOrCb?: RequestOptions | HttpResponseListener,
  maybeCb?: HttpResponseListener
): ClientRequest {
  const parsed = _parseRequestArgs(urlOrOpts, optsOrCb, maybeCb, "https:");
  return new ClientRequest(parsed.opts, parsed.cb, "https:");
}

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

export default new HttpsModule();
