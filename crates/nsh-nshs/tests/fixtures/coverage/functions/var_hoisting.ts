// var used before its declaration, in functions before it, and declared again.
console.log(x); var x = 5; var x = 6; console.log(x);
function h() { if (true) { var q = 1; } for (var i = 0; i < 3; i++) { } console.log(q, i, z); var z = 3; return z; } console.log(h());
function a(n: number) { if (n > 0) { r = n * 2; } var r: number | undefined; return r; } console.log(a(2), a(0));
for (var i = 0; i < 2; i++) { var t = i * 2; } for (var i = 5; i < 7; i++) { var t = i; } console.log(i, t);
var ff = function () { return later; }; var later = "L"; console.log(ff());
function loop() { for (var j = 0; j < 3; j++) { if (j > 0) console.log(prev); var prev = j; } return prev; } console.log(loop());
var s: string = "a"; var s: string = s + "b"; console.log(s);
