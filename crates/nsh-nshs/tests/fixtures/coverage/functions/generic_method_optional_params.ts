// A generic interface method with optional parameters, called with fewer
// arguments.
interface Host {
  call<T = string>(name: string, data?: unknown, options?: { timeout?: number }): T;
}
class Impl implements Host {
  call<T = string>(name: string, data?: unknown, options?: { timeout?: number }): T {
    return `${name}:${data === undefined}:${options?.timeout}` as unknown as T;
  }
}
const h: Host = new Impl();
const s: string = h.call<string>("now");
const t: string = h.call("later", 1, { timeout: 5 });
console.log(s, t);
