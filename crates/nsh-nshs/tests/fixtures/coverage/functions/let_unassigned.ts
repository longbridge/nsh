// let without a type or a value is undefined until assigned.
function g() { let z; console.log(z); z = 3; return z; } console.log(g());
let m; console.log(m); if (Math.random() < 2) m = "s"; console.log(m);
let k; k = 5; console.log(k + 1); function rk() { return k! + 1; } console.log(rk());
function c() { let q; if (Math.random() > 2) q = 1; return q; } console.log(c());
