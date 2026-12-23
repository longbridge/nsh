// A picture of what a page shows, drawn by the browser itself: a copy of the
// document inside an SVG image, with its styles, fonts and images in it (an
// image loads nothing from outside).

const files = new Map<string, Promise<string>>();

/** The file at `url` as a data URL, loaded once; empty when it cannot be read. */
function dataUrl(url: string): Promise<string> {
  if (url.startsWith('data:')) return Promise.resolve(url);
  let file = files.get(url);
  if (!file) {
    file = fetch(url)
      .then((response) => response.blob())
      .then(
        (blob) =>
          new Promise<string>((resolve, reject) => {
            const reader = new FileReader();
            reader.onload = () => resolve(reader.result as string);
            reader.onerror = reject;
            reader.readAsDataURL(blob);
          }),
      )
      .catch(() => '');
    files.set(url, file);
  }
  return file;
}

const plain = (text: string) => text.replace(/["'\s]/g, '').toLowerCase();

/** Whether the rules' text has lost values: a browser gives a shorthand with a
 * `var()` in it as empty longhands once a later declaration sets one of them. */
const lossy = (rules: CSSRuleList) => [...rules].some((rule) => /[a-z]: ;/.test(rule.cssText));

/** The text a sheet was made from; empty for one made by script. */
async function sourceOf(sheet: CSSStyleSheet): Promise<string> {
  if (!sheet.href) return sheet.ownerNode?.textContent ?? '';
  return fetch(sheet.href).then((response) => (response.ok ? response.text() : ''), () => '');
}

/** The document's styles as text, with the fonts it uses in them. */
async function stylesOf(doc: Document): Promise<string> {
  const used = new Set([...doc.fonts].filter((f) => f.status === 'loaded').map((f) => plain(f.family + f.unicodeRange)));
  const rules: Promise<string>[] = [];
  for (const sheet of [...doc.styleSheets, ...doc.adoptedStyleSheets]) {
    let list: CSSRuleList;
    try {
      list = sheet.cssRules;
    } catch {
      continue; // Another site's sheet.
    }
    const base = sheet.href ?? doc.baseURI;
    const source = lossy(list) ? await sourceOf(sheet) : '';
    if (source) {
      const needed = source.replace(/@font-face\s*\{[^}]*\}/g, (face) => {
        const value = (name: string) => face.match(new RegExp(`${name}\\s*:\\s*([^;}]+)`))?.[1];
        // As the browser writes it: a build may shorten `U+0000-00FF` to `U+??`.
        const range = new FontFace('x', 'local(x)', { unicodeRange: value('unicode-range') ?? 'U+0-10FFFF' }).unicodeRange;
        return used.has(plain((value('font-family') ?? '') + range)) ? face : '';
      });
      rules.push(inlineUrls(needed, base));
      continue;
    }
    for (const rule of list) {
      if (rule.constructor.name === 'CSSFontFaceRule') {
        const face = (rule as CSSFontFaceRule).style;
        const range = face.getPropertyValue('unicode-range') || 'U+0-10FFFF';
        if (!used.has(plain(face.getPropertyValue('font-family') + range))) continue;
      }
      rules.push(inlineUrls(rule.cssText, base));
    }
  }
  // The copy's root is not the image's: `:root` has to find it all the same.
  return (await Promise.all(rules)).join('\n').replaceAll(':root', '[data-page-root]');
}

async function inlineUrls(css: string, base: string): Promise<string> {
  const URLS = /url\(\s*(?:"([^"#][^"]*)"|'([^'#][^']*)'|([^"'#)\s][^)\s]*))\s*\)/g;
  const found = [...css.matchAll(URLS)].map((m) => m[1] ?? m[2] ?? m[3]);
  const data = await Promise.all(found.map((url) => dataUrl(url.startsWith('data:') ? url : new URL(url, base).href)));
  let i = 0;
  return css.replace(URLS, () => `url("${data[i++].replaceAll('"', '%22')}")`);
}

/** What a canvas shows. WebGL's is only there to read in the frame that drew
 * it, and may be drawn every other frame: a few are tried. */
async function canvasPicture(canvas: HTMLCanvasElement): Promise<string> {
  const view = canvas.ownerDocument.defaultView!;
  const probe = document.createElement('canvas');
  probe.width = probe.height = 16;
  const cx = probe.getContext('2d', { willReadFrequently: true })!;
  for (let i = 0; i < 4; i++) {
    const url = await new Promise<string>((resolve) =>
      view.requestAnimationFrame(() => {
        try {
          cx.drawImage(canvas, 0, 0, 16, 16);
          const { data } = cx.getImageData(0, 0, 16, 16);
          const solid = data.every((v, at) => at % 4 !== 3 || v === 255);
          // A large PNG takes longer to write and read than the sweep waits.
          resolve(data.some((v) => v) ? canvas.toDataURL(solid ? 'image/jpeg' : 'image/png', 0.92) : '');
        } catch {
          resolve('');
        }
      }),
    );
    if (url) return url;
  }
  return '';
}

const BOX = ['display', 'position', 'top', 'left', 'width', 'height', 'margin', 'transform', 'transform-origin', 'border-radius', 'opacity', 'z-index', 'mask-image', 'object-fit'];

/** An image in the place of an element the copy cannot show. */
function standIn(element: Element, src: string): HTMLElement {
  const image = document.createElement('img');
  const style = getComputedStyle(element);
  for (const name of BOX) image.style.setProperty(name, style.getPropertyValue(name));
  image.style.maxWidth = 'none';
  if (src) image.src = src;
  else image.style.visibility = 'hidden';
  return image;
}

/** The values the running animations give each element now: the copy has none
 * running, so they are written on it. */
function animated(doc: Document): Map<Element, Set<string>> {
  const found = new Map<Element, Set<string>>();
  for (const { effect } of doc.getAnimations()) {
    const { target, pseudoElement } = (effect ?? {}) as KeyframeEffect;
    if (!target || pseudoElement) continue;
    const names = found.get(target) ?? new Set();
    found.set(target, names);
    for (const frame of (effect as KeyframeEffect).getKeyframes()) {
      for (const name of Object.keys(frame)) {
        if (!/^(offset|computedOffset|easing|composite)$/.test(name)) names.add(name.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`));
      }
    }
  }
  return found;
}

/** The page of `doc` as it stands on the screen, as an SVG image's data URL. */
async function pagePicture(doc: Document = document): Promise<string> {
  const view = doc.defaultView!;
  const root = doc.documentElement;
  const width = root.clientWidth, height = view.innerHeight, top = view.scrollY;
  const styles = stylesOf(doc);

  const copy = root.cloneNode(true) as HTMLElement;
  const live = [root, ...root.querySelectorAll<HTMLElement>('*')];
  const copies = [copy, ...copy.querySelectorAll<HTMLElement>('*')];
  const waits: Promise<unknown>[] = [];
  const stuck: [HTMLElement, HTMLElement, number][] = [];
  const drop: Element[] = [];
  const moving = animated(doc);
  live.forEach((element, i) => {
    const twin = copies[i];
    const tag = element.localName;
    if (/^(head|script|noscript|template)$/.test(tag) || element.hasAttribute('data-picture-skip')) {
      drop.push(twin);
      return;
    }
    const style = view.getComputedStyle(element);
    const position = style.position;
    for (const name of moving.get(element) ?? []) twin.style.setProperty(name, style.getPropertyValue(name));
    if (position === 'fixed' || position === 'sticky') {
      const y = element.getBoundingClientRect().top;
      // Its height too: one held by its top and bottom would have none.
      if (position === 'fixed') twin.style.cssText += `;top:${y + top}px;bottom:auto;box-sizing:border-box;height:${element.offsetHeight}px`;
      else stuck.push([element, twin, y]);
    }
    if (element !== root && (element.scrollTop || element.scrollLeft)) {
      for (const child of twin.children) (child as HTMLElement).style.translate = `${-element.scrollLeft}px ${-element.scrollTop}px`;
    }
    if (tag === 'canvas' || tag === 'iframe' || tag === 'img') {
      const box = element.getBoundingClientRect();
      if (!box.width || box.bottom < 0 || box.top > height) {
        if (tag !== 'canvas') twin.removeAttribute('src');
        return;
      }
      if (tag === 'canvas') {
        waits.push(canvasPicture(element as HTMLCanvasElement).then((src) => twin.replaceWith(standIn(element, src))));
      } else if (tag === 'iframe') {
        const inner = (element as HTMLIFrameElement).contentDocument;
        const picture = inner?.body ? pagePicture(inner).catch(() => '') : Promise.resolve('');
        waits.push(picture.then((src) => twin.replaceWith(standIn(element, src))));
      } else {
        twin.removeAttribute('srcset');
        twin.removeAttribute('loading');
        waits.push(dataUrl((element as HTMLImageElement).currentSrc).then((src) => twin.setAttribute('src', src)));
      }
    } else if (tag === 'input') {
      twin.setAttribute('value', (element as HTMLInputElement).value);
    }
  });
  // Nothing scrolls in an image, so nothing sticks: such an element is moved
  // from its place in the flow to where it is on the screen.
  const inline = stuck.map(([element]) => element.style.position);
  for (const [element] of stuck) element.style.position = 'static';
  const flow = stuck.map(([element]) => element.getBoundingClientRect().top);
  stuck.forEach(([element, twin, y], i) => {
    element.style.position = inline[i];
    twin.style.cssText += `;position:relative;top:${y - flow[i]}px;bottom:auto`;
  });

  const css = await styles;
  await Promise.all(waits);
  for (const twin of drop) twin.remove();
  const comments = document.createTreeWalker(copy, NodeFilter.SHOW_COMMENT);
  const notes: Node[] = [];
  while (comments.nextNode()) notes.push(comments.currentNode);
  for (const note of notes) (note as Comment).remove();
  copy.setAttribute('data-page-root', '');

  const text = css.replaceAll('&', '&amp;').replaceAll('<', '&lt;');
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"><style>${text}\n` +
    '*,*::before,*::after{animation:none!important;transition:none!important}</style>' +
    `<foreignObject x="0" y="${-top}" width="${width}" height="${Math.max(height, root.scrollHeight)}">` +
    `${new XMLSerializer().serializeToString(copy)}</foreignObject></svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

/** The page as it stands on the screen, on a canvas of `width` by `height`
 * CSS px at `scale` device pixels each. */
export async function drawPage(width: number, height: number, scale: number): Promise<HTMLCanvasElement> {
  const picture = new Image(width, height);
  picture.src = await pagePicture();
  await picture.decode();
  const canvas = document.createElement('canvas');
  canvas.width = Math.round(width * scale);
  canvas.height = Math.round(height * scale);
  const cx = canvas.getContext('2d', { alpha: false })!;
  const draw = () => {
    cx.fillStyle = getComputedStyle(document.body).backgroundColor;
    cx.fillRect(0, 0, canvas.width, canvas.height);
    cx.drawImage(picture, 0, 0, canvas.width, canvas.height);
  };
  draw();
  // Safari decodes the images inside an image only once it has been drawn.
  if (picture.src.includes('%3Cimg')) {
    await new Promise((resolve) => setTimeout(resolve, 80));
    draw();
  }
  return canvas;
}
