// `nsh:crypto`: the global `crypto` (nsh's globals.d.ts): the functions of
// `crypto` it has, and Web Crypto.
import { Hash, Hmac, createHash, createHmac, randomBytes, randomFill, randomFillSync, randomInt, randomUUID } from "crypto";
import { Buffer } from "buffer";
import { CryptoKey, SubtleCrypto, setErrors, subtle } from "crypto/web";

export { CryptoKey, SubtleCrypto, subtle };
// (`import { webcrypto } from "crypto"`: its types, and `subtle`.)
export * as webcrypto from "crypto/web";

setErrors((message, name) => new DOMException(message, name));

class Own {}
const own = new Own();

export class Crypto {
  readonly subtle: SubtleCrypto = subtle;
  constructor(by: Own) {
    if (by !== own) throw new TypeError("Illegal constructor");
  }
  get [Symbol.toStringTag](): string {
    return "Crypto";
  }
  createHash(algorithm: string): Hash {
    return createHash(algorithm);
  }
  createHmac(algorithm: string, key: string | Buffer): Hmac {
    return createHmac(algorithm, key);
  }
  randomBytes(size: number): Buffer {
    return randomBytes(size);
  }
  randomInt(min: number, max?: number): number {
    return randomInt(min, max);
  }
  randomUUID(): string {
    return randomUUID();
  }
  randomFill<T extends ArrayBufferView>(
    buffer: T,
    offset: number | ((err: Error | null, buf: T) => void),
    size?: number | ((err: Error | null, buf: T) => void),
    callback?: (err: Error | null, buf: T) => void,
  ): void {
    randomFill(buffer, offset, size, callback);
  }
  randomFillSync<T extends ArrayBufferView>(buffer: T, offset?: number, size?: number): T {
    return randomFillSync(buffer, offset, size);
  }
  /** Fills an integer array of at most 65536 bytes. */
  getRandomValues<T extends ArrayBufferView>(array: T): T {
    if (array instanceof Float32Array || array instanceof Float64Array || array instanceof DataView) {
      throw new DOMException("getRandomValues requires an integer TypedArray", "TypeMismatchError");
    }
    if (array.byteLength > 65536) {
      throw new DOMException("The requested length exceeds 65,536 bytes", "QuotaExceededError");
    }
    return randomFillSync(array);
  }
}

export const crypto: Crypto = new Crypto(own);
