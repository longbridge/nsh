export {};
const s = "\ud83d"; console.log(s.length, s.charCodeAt(0)); console.log(("a\udc00b" + "\ud83d" + "\ude00").length, `x\ud800${1}y`.length); console.log("\ud83d" === "\ud83d", /\ud83d/.test("\ud83d"));
