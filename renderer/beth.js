// A running joke in the group (Beth loves it): "beth is gay", "beths gay", "beth's so gay", "beth = gay", "gay beth"…
// in a live chat message sets off a little party (bethParty in soundboard.js). Loaded by index.html, required by host.test.js.
const BETH = /\bbeth(?:['’]?s|\s+i[sz]|\s*=)?(?:\s+(?:so+|very|totally|super|really|hella|mega|extremely))*\s*(?<=[\s=])ga+y+\b|\bga+y+\s+beth\b/i;
// "chocolate milk" (#684), any case and spacing, "choco milk", "chocolate-milk", "chocomilk"; never inside another word
const CHOCO = /\bchoco(?:late)?[\s-]*milk\b/i;
// both also keep their words as typed under baby talk (shared/rules.js babyTalk), so the effects still fire
if (typeof module !== 'undefined') module.exports = { BETH, CHOCO };
