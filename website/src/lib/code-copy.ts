// The copy button on a code block (`.doc-code-copy`), and "Copy prompt" on an effect's page.
import { checkIcon, copyIcon } from './copy-icons';
import { playSound } from './sound';

/** Adds the button to `pre`; it copies `text()`, by default what the block shows. */
export function addCopyButton(pre: HTMLPreElement, text?: () => Promise<string>) {
  const code = pre.querySelector('code');
  if (!code) return;
  const isZh = document.documentElement.lang === 'zh-CN';
  const copyLabel = isZh ? '复制代码' : 'Copy code';
  const copiedLabel = isZh ? '已复制' : 'Copied';
  const failedLabel = isZh ? '复制失败' : 'Copy failed';
  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'doc-code-copy';
  button.setAttribute('aria-label', copyLabel);
  button.innerHTML = copyIcon;
  let timer: ReturnType<typeof setTimeout> | undefined;
  /** Says for a moment how it went. */
  const show = (state: 'copied' | 'failed', label: string, content: string) => {
    clearTimeout(timer);
    delete button.dataset.copied;
    delete button.dataset.failed;
    button.dataset[state] = '';
    button.setAttribute('aria-label', label);
    button.innerHTML = content;
    timer = setTimeout(() => {
      delete button.dataset[state];
      button.setAttribute('aria-label', copyLabel);
      button.innerHTML = copyIcon;
    }, 1600);
  };
  button.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(text ? await text() : (code.textContent ?? ''));
      playSound('success', 0.3);
      show('copied', copiedLabel, checkIcon);
    } catch {
      // No permission, or `text()` did not come.
      show('failed', failedLabel, failedLabel);
    }
  });
  // A demo's code fades at its edges, and that mask would hide a button in the bar above it.
  (pre.closest('.demo--source-only') ?? pre).append(button);
}

/** Makes "Copy prompt" work: it copies its `data-prompt`, which the page has, as Safari only copies at once after a press. */
export function initPromptButton(button: HTMLButtonElement) {
  const [icon, label] = button.querySelectorAll('span');
  const name = label.textContent;
  let timer: ReturnType<typeof setTimeout> | undefined;
  button.addEventListener('click', async () => {
    // The buttons beside it stay where they are while its words change.
    button.style.minWidth = `${button.getBoundingClientRect().width}px`;
    let copied = true;
    try {
      await navigator.clipboard.writeText(button.dataset.prompt!);
      playSound('success', 0.3);
    } catch {
      copied = false;
    }
    clearTimeout(timer);
    icon.innerHTML = copied ? checkIcon : copyIcon;
    // Said aloud, but not that the button has its name again.
    label.ariaLive = 'polite';
    label.textContent = copied ? 'Copied' : 'Copy failed';
    timer = setTimeout(() => {
      icon.innerHTML = copyIcon;
      label.ariaLive = 'off';
      label.textContent = name;
    }, 1600);
  });
}
