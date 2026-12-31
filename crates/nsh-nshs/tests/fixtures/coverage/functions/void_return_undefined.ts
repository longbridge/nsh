const qty = () => [1, 2, 3];
console.log(qty().reduce<number>((a, b) => a + b, 0));
let moving = true;
function stop(at: number | null): void { if (at === null) return void (moving = false); console.log("at", at); }
stop(null); stop(3); console.log(moving);
