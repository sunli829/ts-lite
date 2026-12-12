import {
  Agent,
  ClientRequest,
  IncomingMessage,
  Server as HttpServer,
  ServerResponse,
  _parseRequestArgs,
} from "node:http";

export { Agent, ClientRequest, IncomingMessage, ServerResponse };

export const globalAgent: Agent = new Agent({ keepAlive: true });

export class Server extends HttpServer {
  constructor(
    options: any,
    requestListener?: (req: IncomingMessage, res: ServerResponse) => void
  ) {
    super(options, requestListener, "https");
  }
}

export function createServer(
  options: any,
  requestListener?: (req: IncomingMessage, res: ServerResponse) => void
): Server {
  return new Server(options, requestListener);
}

export function request(
  urlOrOpts: any,
  optsOrCb?: any,
  maybeCb?: any
): ClientRequest {
  const parsed = _parseRequestArgs(urlOrOpts, optsOrCb, maybeCb, "https:");
  return new ClientRequest(parsed.opts, parsed.cb, "https:");
}

export function get(
  urlOrOpts: any,
  optsOrCb?: any,
  maybeCb?: any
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
    options: any,
    requestListener?: (req: IncomingMessage, res: ServerResponse) => void
  ): Server {
    return createServer(options, requestListener);
  }
  request(urlOrOpts: any, optsOrCb?: any, maybeCb?: any): ClientRequest {
    return request(urlOrOpts, optsOrCb, maybeCb);
  }
  get(urlOrOpts: any, optsOrCb?: any, maybeCb?: any): ClientRequest {
    return get(urlOrOpts, optsOrCb, maybeCb);
  }
}

export default new HttpsModule();
