// A promise rejected with no handler once no callback is left is an
// uncaught error (Node's unhandled rejection); a handler added in the same
// turn handles it.
const late = Promise.reject(new Error("late"));
late.catch((e: Error) => console.log("handled", e.message));
async function main(): Promise<void> {
  throw new Error("boom");
}
main();
console.log("end");
