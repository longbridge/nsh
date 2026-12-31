// A `var` with a written type reads as `undefined` before its declaration
// runs (hoisted, as in JavaScript).
var kept: number[] | undefined = kept;
console.log(kept === undefined);
var count: number | undefined = count === undefined ? 1 : count + 1;
console.log(count);
