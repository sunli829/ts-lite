import { Buffer } from "node:buffer";
import { Readable } from "node:stream";

export function buffer(stream: Readable): Promise<Buffer> {
  return new Promise<Buffer>((resolve, reject) => {
    const chunks: Buffer[] = [];
    stream.on("data", (chunk: any) => {
      if (chunk instanceof Buffer) {
        chunks.push(chunk);
      } else {
        chunks.push(Buffer.from(String(chunk), "utf8"));
      }
    });
    stream.on("error", (err: Error) => {
      reject(err);
    });
    stream.on("end", () => {
      resolve(Buffer.concat(chunks));
    });
  });
}

export async function text(stream: Readable): Promise<string> {
  const buf = await buffer(stream);
  return buf.toString("utf8");
}

export async function json(stream: Readable): Promise<any> {
  const s = await text(stream);
  return JSON.parse(s);
}

export default {
  buffer,
  text,
  json,
};
