type N = { text?: string | null; content?: N[] | null };
const root: N = { content: [{ content: [{ text: "leaf" }] }] };
let inside = 0;
for (let node = root as N | null; node?.content?.[0] && node.content[0].text == null; node = node.content[0]) inside++;
console.log(inside);
