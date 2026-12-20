import { visit } from 'unist-util-visit';

// Full-width punctuation fills a whole em, half of it blank. Next to inline
// code, whose box has its own padding, that blank reads as a hole:
// "方法（ .p_4() 、". The mark touching the code is set at half width (the
// `halt` feature of the CJK fonts the site falls back to); punctuation
// elsewhere keeps its full width, as body text should.
//
// A line may also break after such a mark, before the code: code starting
// with "." or ")" otherwise allows no break there (Unicode line breaking), so
// a narrow screen split the code itself (".bg(colo" / "r)").
const FULL_WIDTH = /[、，。．；：！？（）［］【】〔〕「」『』《》〈〉“”‘’]/;
const OPENING = /[（［【〔「『《〈“‘]/;

function isInlineCode(node) {
  return node?.type === 'element' && node.tagName === 'code';
}

function halt(value) {
  return { type: 'element', tagName: 'span', properties: { className: ['cjk-halt'] }, children: [{ type: 'text', value }] };
}

export function rehypeCjkPunctuation() {
  return (tree) => {
    visit(tree, 'element', (parent) => {
      if (parent.tagName === 'pre' || parent.tagName === 'code') return;
      const out = [];
      let changed = false;
      parent.children.forEach((node, i) => {
        if (node.type !== 'text') return out.push(node);
        let text = node.value;
        let head = null;
        let tail = null;
        if (isInlineCode(parent.children[i - 1]) && FULL_WIDTH.test(text[0] ?? '')) {
          head = text[0];
          text = text.slice(1);
        }
        if (isInlineCode(parent.children[i + 1]) && text && FULL_WIDTH.test(text[text.length - 1])) {
          tail = text[text.length - 1];
          text = text.slice(0, -1);
        }
        if (!head && !tail) return out.push(node);
        changed = true;
        const wbr = { type: 'element', tagName: 'wbr', properties: {}, children: [] };
        if (head) out.push(halt(head));
        // A lone mark between two pieces of code ("、") is both: it may break after.
        if (head && !text && !tail && isInlineCode(parent.children[i + 1]) && !OPENING.test(head)) out.push(wbr);
        if (text) out.push({ type: 'text', value: text });
        if (tail) {
          out.push(halt(tail));
          if (!OPENING.test(tail)) out.push(wbr);
        }
      });
      if (changed) parent.children = out;
    });
  };
}
