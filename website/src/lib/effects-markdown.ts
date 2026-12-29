// The Effects pages as Markdown: `/effects.md`, `/effects/<id>.md` and their
// place in `llms.txt` and `llms-full.txt`.
import { CREDITED, effectSource, photographers, pictureSets, PLAYER, sourcesOf, type Effect } from './effects';
import { SITE_URL, url } from './site';

const href = (path: string) => `${SITE_URL}${url(path)}`;

/** The list of effects, each linking its Markdown; empty without effects. */
export function effectsIndex(effects: Effect[]): string {
  if (effects.length === 0) return '';
  const items = effects.map((effect) => `- [${effect.name}](${href(`effects/${effect.id}`)}.md): ${effect.description} ${effect.goodFor}`);
  return `## Effects\n\n${items.join('\n')}\n`;
}

export function effectsMarkdown(effects: Effect[]): string {
  return `---\nurl: ${href('effects')}\n---\n\n# Effects\n\nMotion and visual effects built with Native Shell, each a runnable app with its source.\n\n${effectsIndex(effects)}`;
}

/** What "Copy prompt" copies: the effect's brief, and where an agent finds what else it needs. */
export function effectPrompt(effect: Effect): string | undefined {
  if (!effect.prompt) return undefined;
  const links = [
    `- Native Shell: one TSX file that imports only \`nsh\` and \`nsh/base\`. Its documentation, for agents: ${href('llms.txt')}`,
    `- The complete source of this effect, to compare with or start from: ${href(`effects/${effect.id}.md`)}`,
    `- The effect running: ${href(`effects/${effect.id}`)}`,
  ];
  if (effect.pictures.length > 0) links.push(`- The pictures it shows, credited with the source: ${effect.pictures.map((name) => `${SITE_URL}/effects/photos/${name}.webp`).join(' ')}`);
  return `${effect.prompt}\n\n## Build with\n${links.join('\n')}\n`;
}

/** An effect's page: what the page says, then its source. */
export function effectMarkdown(effect: Effect): string {
  const front = [
    `url: ${href(`effects/${effect.id}`)}`,
    `description: ${JSON.stringify(effect.description)}`,
    `demo: ${SITE_URL}${PLAYER}index.html#${effect.demo}`,
  ];
  const sources = sourcesOf(effect.credit).map((source) => `[${source.title}](${source.url}) by ${source.creator}`);
  const credit = [CREDITED[effect.credit.kind], sources.join(' and ')].join(' ').trim();
  const facts = [
    `- Techniques: ${effect.techniques.join(', ')}`,
    `- Platforms: ${effect.platforms.join(', ')}`,
  ];
  const photos = photographers(effect.photos).flatMap(({ name, pages }) => pages.map((page) => `[${name}](${page})`));
  if (photos.length > 0) facts.push(`- Photographs: ${photos.join(', ')}`);
  for (const { name, page, by, licence } of pictureSets(effect.photos)) facts.push(`- Things: [${name}](${page}) by ${by}, ${licence}`);
  return `---\n${front.join('\n')}\n---\n\n# ${effect.name}\n\n${credit}\n\n${effect.description} ${effect.goodFor}\n\n${facts.join('\n')}\n\n## Source\n\n\`\`\`tsx\n${effectSource(effect.id) ?? ''}\n\`\`\`\n`;
}
