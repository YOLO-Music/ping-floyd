// The Worker with a clock a test can put forward (POST /__ahead?ms=), for what only shows after hours. Tests only:
// wrangler.toml's main is worker.ts.
import worker from './worker.ts';
export { Room, Accounts } from './worker.ts';

const now = Date.now;
let ahead = 0;
Date.now = () => now() + ahead;

export default {
  fetch(req, env, ctx) {
    const url = new URL(req.url);
    if (url.pathname !== '/__ahead') return worker.fetch(req, env, ctx);
    ahead = Number(url.searchParams.get('ms'));
    return new Response('ok');
  }
};
