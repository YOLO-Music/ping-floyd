// A running joke in the group (Beth loves it): "beth is gay", "beths gay", "beth's so gay", "beth = gay", "gay beth"…
// in a live chat message sets off a little party (bethParty in soundboard.js). Loaded by index.html, required by host.test.js.
const BETH = /\bbeth(?:['’]?s|\s+i[sz]|\s*=)?(?:\s+(?:so+|very|totally|super|really|hella|mega|extremely))*\s*(?<=[\s=])ga+y+\b|\bga+y+\s+beth\b/i;
// Extra phrases room admins add with /ee (rules.js eeChange; .claude/notes/chat.md), stored as eeNorm gives them: lower
// case, no apostrophes, anything but letters and digits a single space. eeHit matches them as whole words, letters run
// together too ("sooo  Cool!!" says "so cool").
const eeNorm = (s) =>
  s
    .normalize('NFKC')
    .toLowerCase()
    .replace(/['’]/g, '')
    .replace(/[^\p{L}\p{N}]+/gu, ' ')
    .trim();
const squeeze = (s) => s.replace(/(.)\1+/gu, '$1');
const eeHit = (text, phrases) => {
  if (!phrases.length) return false; // most rooms: no work per message
  const t = ` ${squeeze(eeNorm(text))} `;
  return phrases.some((p) => typeof p === 'string' && t.includes(` ${squeeze(p)} `));
};
if (typeof module !== 'undefined') module.exports = { BETH, eeNorm, eeHit, squeeze };
