// A variable without a type or a value in the head of a for loop.
const queue = ["a", "b", null, "c"];
let i = 0;
async function next(): Promise<string | null> {
  return queue[i++];
}
let n = 0;
for (let message; (message = await next()) !== null; n++)
  console.log(message, message.length);
console.log(n);
for (let x, j = 0; j < 2; j++) {
  x = j * 2;
  console.log(x);
}
function sync(): number | null {
  return i < 6 ? i++ : null;
}
for (let v; (v = sync()) !== null; ) console.log(v + 1);
let late;
while ((late = sync()) !== null) console.log(late);
console.log(late);
