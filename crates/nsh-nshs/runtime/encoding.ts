// `nsh:encoding`: `TextEncoder` and `TextDecoder` (Encoding Standard), and
// `atob` / `btoa`, over the decoders nsh-js uses (`nsh_core::web_body`).
// (nshs's own, in `util`, know fewer encodings, and bring all of
// `util`.)
import { Decoder, decodeBase64, encodeBase64, encodeUtf8, encodeUtf8Into } from "native:web";

/** The bytes of `source`: its buffer's when it has all of them, else a
 * copy (what the host's functions take). */
export function bytesOf(source: BufferSource) {
  if (source instanceof ArrayBuffer) return source.__bytes;
  const all = source.buffer.__bytes;
  const start = source.byteOffset;
  const end = start + source.byteLength;
  return start === 0 && end === all.length ? all : all.slice(start, end);
}

/** `text` in UTF-8. */
export function utf8(text: string): Uint8Array {
  return new Uint8Array(__adoptBytes(encodeUtf8(text)));
}

export class TextEncoder {
  readonly encoding: "utf-8" = "utf-8";
  encode(input?: string): Uint8Array {
    return utf8(input === undefined ? "" : String(input));
  }
  encodeInto(source: string, destination: Uint8Array): { read: number; written: number } {
    const bytes = encodeUtf8Into(String(source), destination.length);
    destination.set(new Uint8Array(__adoptBytes(bytes)));
    let read = 0;
    // (A character is one unit, two when it takes four bytes.)
    for (const b of bytes) read += b >= 0xf0 ? 2 : b < 0x80 || b >= 0xc0 ? 1 : 0;
    return { read, written: bytes.length };
  }
  get [Symbol.toStringTag](): string {
    return "TextEncoder";
  }
}

export class TextDecoder {
  readonly encoding: string;
  readonly fatal: boolean;
  readonly ignoreBOM: boolean;
  __decoder: Decoder;
  constructor(label?: string, options?: { fatal?: boolean; ignoreBOM?: boolean }) {
    this.fatal = options?.fatal ?? false;
    this.ignoreBOM = options?.ignoreBOM ?? false;
    this.__decoder = new Decoder(label ?? "utf-8", this.fatal, this.ignoreBOM);
    this.encoding = this.__decoder.encoding();
  }
  decode(input?: BufferSource, options?: { stream?: boolean }): string {
    const stream = options?.stream ?? false;
    return this.__decoder.decode(input === undefined ? [] : bytesOf(input), stream);
  }
  get [Symbol.toStringTag](): string {
    return "TextDecoder";
  }
}

/** The bytes of base64 `data` as a string of them (forgiving base64). */
export function atob(data: string): string {
  const out = decodeBase64(String(data));
  if (out === null) throw new DOMException("The string to be decoded is not correctly encoded", "InvalidCharacterError");
  return out;
}

/** `data`, a string of bytes, in base64. */
export function btoa(data: string): string {
  const out = encodeBase64(String(data));
  if (out === null) throw new DOMException("String contains an invalid character", "InvalidCharacterError");
  return out;
}
