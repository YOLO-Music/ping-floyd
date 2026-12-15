// A running joke in the group (Beth loves it): "beth is gay", "beths gay", "beth's so gay", "beth = gay", "gay beth"…
// in a live chat message sets off a little party (bethParty in soundboard.js). Loaded by index.html, required by host.test.js.
const BETH = /\bbeth(?:['’]?s|\s+i[sz]|\s*=)?(?:\s+(?:so+|very|totally|super|really|hella|mega|extremely))*\s*(?<=[\s=])ga+y+\b|\bga+y+\s+beth\b/i;
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({ BETH: { get: () => BETH } }).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export { BETH };
