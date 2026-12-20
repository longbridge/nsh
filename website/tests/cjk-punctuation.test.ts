import { expect, test } from 'bun:test';
import { unified } from 'unified';
import remarkParse from 'remark-parse';
import remarkRehype from 'remark-rehype';
import rehypeStringify from 'rehype-stringify';
import { rehypeCjkPunctuation } from '../src/lib/rehype-cjk-punctuation.js';

async function render(markdown: string): Promise<string> {
  const file = await unified().use(remarkParse).use(remarkRehype).use(rehypeCjkPunctuation).use(rehypeStringify).process(markdown);
  return String(file).trim();
}

const halt = (mark: string) => `<span class="cjk-halt">${mark}</span>`;

test('full-width marks touching inline code are set at half width', async () => {
  expect(await render('方法（`.p_4()`、`.bg(color)`）；在 TSX 中')).toBe(
    `<p>方法${halt('（')}<code>.p_4()</code>${halt('、')}<wbr><code>.bg(color)</code>${halt('）')}；在 TSX 中</p>`,
  );
});

test('a line may break after a mark before code, never after an opening bracket', async () => {
  expect(await render('长度，`px` 与「`rem`」')).toBe(`<p>长度${halt('，')}<wbr><code>px</code> 与${halt('「')}<code>rem</code>${halt('」')}</p>`);
});

test('marks away from code, English text and code blocks are left alone', async () => {
  expect(await render('一次构建，全平台。English `code`, text.')).toBe('<p>一次构建，全平台。English <code>code</code>, text.</p>');
  expect(await render('```\n（`x`、\n```')).toBe('<pre><code>（`x`、\n</code></pre>');
});
