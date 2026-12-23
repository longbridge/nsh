import type { APIRoute } from 'astro';
import { builtEffects } from '../lib/effects';
import { effectsMarkdown } from '../lib/effects-markdown';

export const GET: APIRoute = () =>
  new Response(effectsMarkdown(builtEffects()), { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
