import type { APIRoute } from 'astro';
import { sourceParts } from '../../../lib/effect-source';
import { builtEffects } from '../../../lib/effects';

// The part of an effect's source its page leaves out; none for a short one.
export async function getStaticPaths() {
  const sources = await Promise.all(builtEffects().map(async ({ id, demo }) => ({ id, rest: (await sourceParts(demo)).rest })));
  return sources.filter(({ rest }) => rest).map(({ id, rest }) => ({ params: { id }, props: { rest } }));
}

export const GET: APIRoute = ({ props }) => Response.json({ rest: props.rest });
