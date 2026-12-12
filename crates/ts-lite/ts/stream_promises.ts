import { finished as _finished, pipeline as _pipeline } from "node:stream";

export function finished(stream: any): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    _finished(stream, (err?: Error | null) => {
      if (err !== undefined && err !== null) {
        reject(err);
      } else {
        resolve(undefined);
      }
    });
  });
}

export function pipeline(...streams: any[]): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    if (streams.length < 2) {
      reject(new TypeError("pipeline requires at least two streams"));
      return;
    }
    let cur: any = streams[0];
    for (let i = 1; i < streams.length; i++) {
      cur = cur.pipe(streams[i]);
    }
    _finished(cur, (err?: Error | null) => {
      if (err !== undefined && err !== null) {
        reject(err);
      } else {
        resolve(undefined);
      }
    });
  });
}

class StreamPromises {
  finished(stream: any): Promise<void> {
    return finished(stream);
  }
  pipeline(...streams: any[]): Promise<void> {
    return pipeline(...streams);
  }
}

export default new StreamPromises();
