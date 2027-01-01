// Writes to properties of `any` values and dictionaries that calls return.
const x: any = { k: 0 }; let n = 0; function h(): any { n += 100; return x; }
h().k = 1; h()["z"] = 2; console.log(n, x.k, x.z);
function dd(): Record<string, number> { n++; return dict; } const dict: Record<string, number> = {};
dd()["q"] = 4; dd().r = 5; const arr: any[] = [{}, {}]; arr[0].x = 1; arr[1]["y"] = 2; arr[1].y += 3; console.log(n, JSON.stringify(dict), JSON.stringify(arr));
(x as any).kk = 8; console.log(x.kk);
