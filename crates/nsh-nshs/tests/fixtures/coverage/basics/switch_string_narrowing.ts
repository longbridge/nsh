function g1(id: string) {
  if (id === "h1" || id === "h2") { const k: "h1" | "h2" = id; console.log(k); }
}
function g2(k: "h1" | "h2") { console.log({ h1: 12, h2: 10, h3: 8 }[k]); }
function g3(id: string) {
  switch (id) { case "h1": case "h2": { const k: "h1" | "h2" = id; console.log(k); } }
}
g1("h1"); g2("h2"); g3("h2");
