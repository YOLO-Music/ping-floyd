// Magic words (#721): a word in a live chat message sets off an animation for everyone. The room server matches them
// (rules.js magicFx, on the message as typed, so baby talk never stops one) and sends a small marker with the message: a
// built-in's id, or a custom word's look. The words and the room's toggles go to admins only: finding them is the fun.
// soundboard.js magicParty plays a marker; admin.js lists them in Room settings. Dual-format: rules.js requires it.

// A built-in: id, the words that set it off (whole words, any case; each also with -s or -es), what it does (Room
// settings' line), its tile and its look: layers [kind, particles, count]. Particles: emoji (one at random per bit), or
// '.class' for a drawn one (style.css .mw). The 8 custom styles are kinds too; the rest are built-ins' own touches.
type Layer = [kind: string, particles?: string | string[], count?: number];
type Magic = { id: string; words: string[]; says: string; icon: string; fx: Layer[]; sound: string; re?: RegExp };
const MAGIC: Magic[] = [
  {
    id: 'rain',
    words: ['rain', 'rainy', 'raining', 'rainfall'],
    says: 'Falling drops and a grey sky',
    icon: '🌧️',
    fx: [
      ['wash', 'grey'],
      ['rain', '.drop', 90]
    ],
    sound: 'rain'
  },
  {
    id: 'storm',
    words: ['storm', 'stormy', 'thunder', 'thunderstorm', 'lightning'],
    says: 'Rain, lightning, a shake and a rumble',
    icon: '⛈️',
    fx: [['wash', 'dark'], ['rain', '.drop', 110], ['flash'], ['shake']],
    sound: 'rumble'
  },
  { id: 'snow', words: ['snow', 'snowy', 'snowing', 'snowflake', 'snowfall'], says: 'Flakes drift down and settle', icon: '❄️', fx: [['settle', ['❄️', '.flake', '.flake'], 70]], sound: 'chime' },
  { id: 'pizza', words: ['pizza'], says: 'Slices rain down', icon: '🍕', fx: [['rain', '🍕', 40]], sound: 'pop' },
  {
    id: 'sun',
    words: ['sun', 'sunny', 'sunshine'],
    says: 'Warm rays',
    icon: '☀️',
    fx: [
      ['wash', 'warm'],
      ['rays', '☀️', 1]
    ],
    sound: 'chime'
  },
  {
    id: 'rainbow',
    words: ['rainbow'],
    says: 'An arc sweeps across',
    icon: '🌈',
    fx: [
      ['arc', '', 1],
      ['twinkle', '✨', 14]
    ],
    sound: 'chime'
  },
  {
    id: 'fire',
    words: ['fire', 'lit', '🔥'],
    says: 'Flames rise from the bottom',
    icon: '🔥',
    fx: [
      ['wash', 'fire'],
      ['flames', '🔥', 26],
      ['float', '✨', 12]
    ],
    sound: 'whoosh'
  },
  { id: 'love', words: ['love', 'luv', '❤️', '❤', '♥️', '😍', '🥰'], says: 'Hearts float up', icon: '❤️', fx: [['float', ['❤️', '💖', '💕', '💗'], 36]], sound: 'chime' },
  { id: 'party', words: ['party', 'celebrate', 'celebration', '🎉'], says: 'Confetti', icon: '🎉', fx: [['confetti', '', 90]], sound: 'pop' },
  {
    id: 'birthday',
    words: ['happy birthday', 'hbd', 'birthday', '🎂'],
    says: 'Balloons rise and a cake pops up',
    icon: '🎂',
    fx: [
      ['float', ['🎈', '🎈', '🎁'], 26],
      ['pop', '🎂', 1]
    ],
    sound: 'birthday'
  },
  { id: 'money', words: ['money', 'cash', 'moneys', '💸', '💰', '💵'], says: 'Bills fall', icon: '💸', fx: [['rain', ['💸', '💵', '💵'], 40]], sound: 'kaching' },
  {
    id: 'ghost',
    words: ['boo', 'ghost', 'spooky', '👻'],
    says: 'Ghosts drift across',
    icon: '👻',
    fx: [
      ['wash', 'dark'],
      ['sweep', '👻', 7]
    ],
    sound: 'ghost'
  },
  {
    id: 'space',
    words: ['stars', 'space', 'starry', 'galaxy', '🌌'],
    says: 'A starfield twinkles',
    icon: '🌌',
    fx: [
      ['wash', 'space'],
      ['twinkle', ['✨', '⭐', '.star', '.star', '.star'], 70]
    ],
    sound: 'chime'
  },
  { id: 'bubbles', words: ['bubble', 'bubbles', 'bubbly', '🫧'], says: 'Bubbles rise and pop', icon: '🫧', fx: [['float', '.bubble', 34]], sound: 'pop' },
  { id: 'earthquake', words: ['earthquake', 'quake'], says: 'Everything shakes', icon: '🫨', fx: [['shake', 'big']], sound: 'rumble' },
  {
    id: 'disco',
    words: ['disco', '🪩'],
    says: 'Coloured lights sweep',
    icon: '🪩',
    fx: [
      ['wash', 'space'],
      ['lights', '', 7],
      ['ball', '🪩', 1]
    ],
    sound: 'disco'
  },
  {
    id: 'rocket',
    words: ['rocket', 'launch', '🚀'],
    says: 'A rocket flies up',
    icon: '🚀',
    fx: [
      ['rocket', '🚀', 1],
      ['float', '💨', 10]
    ],
    sound: 'whoosh'
  },
  { id: 'boom', words: ['boom', 'kaboom', 'explode', 'explosion', '💥'], says: 'A burst and a flash', icon: '💥', fx: [['flash'], ['burst', ['💥', '🔥', '✨', '⭐'], 36], ['shake']], sound: 'boom' },
  { id: 'taco', words: ['taco', '🌮'], says: 'Tacos rain down', icon: '🌮', fx: [['rain', '🌮', 36]], sound: 'pop' },
  { id: 'donut', words: ['donut', 'doughnut', '🍩'], says: 'Donuts rain down', icon: '🍩', fx: [['rain', '🍩', 36]], sound: 'pop' },
  { id: 'cookie', words: ['cookie', 'cookies', '🍪'], says: 'Cookies rain down', icon: '🍪', fx: [['rain', '🍪', 36]], sound: 'pop' },
  { id: 'icecream', words: ['ice cream', 'icecream', '🍦'], says: 'Ice creams rain down', icon: '🍦', fx: [['rain', ['🍦', '🍨'], 36]], sound: 'pop' },
  {
    id: 'coffee',
    words: ['coffee', '☕'],
    says: 'A cup steams',
    icon: '☕',
    fx: [
      ['pop', '☕', 1],
      ['steam', '.steam', 14]
    ],
    sound: 'whoosh'
  },
  { id: 'cheers', words: ['cheers', 'beer', '🍻'], says: 'Two mugs clink', icon: '🍻', fx: [['clink', '🍺', 3]], sound: 'clink' },
  { id: 'cat', words: ['meow', 'cat', 'kitty', '🐈'], says: 'A cat walks across', icon: '🐈', fx: [['walk', '🐈', 1]], sound: 'meow' },
  { id: 'dog', words: ['woof', 'dog', 'doggo', 'puppy', '🐕'], says: 'A dog walks across', icon: '🐕', fx: [['walk', '🐕', 1]], sound: 'woof' },
  { id: 'bees', words: ['bee', 'bees', '🐝'], says: 'A swarm zigzags across', icon: '🐝', fx: [['zig', '🐝', 16]], sound: 'buzz' },
  {
    id: 'gg',
    words: ['gg', 'ggs'],
    says: 'GG stamps in',
    icon: '🏆',
    fx: [
      ['stamp', 'GG', 1],
      ['burst', '⭐', 16]
    ],
    sound: 'drumroll'
  }
];
const escapeMagic = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
// a built-in's words as one pattern: never inside another word, a space also as - or none ("ice-cream", "icecream")
for (const m of MAGIC) m.re = new RegExp(`(?<![\\p{L}\\p{N}])(?:${m.words.map((w) => `${escapeMagic(w).replace(/ /g, '[\\s-]*')}(?:e?s)?`).join('|')})(?![\\p{L}\\p{N}])`, 'iu');

// What admins build custom words from (Room settings > + Add magic word)
const MAGIC_STYLES = [
  ['rain', 'Rain', 'Falls from the top'],
  ['float', 'Float', 'Rises from the bottom'],
  ['burst', 'Burst', 'Explodes from the middle'],
  ['sweep', 'Sweep', 'Crosses the screen'],
  ['shake', 'Shake', 'The screen shakes'],
  ['flash', 'Flash', 'A flash, then everywhere'],
  ['stamp', 'Stamp', 'Big, in the middle'],
  ['walk', 'Walk', 'Along the bottom']
];
const MAGIC_SOUNDS = [
  ['', 'None', 'Silent'],
  ['whoosh', 'Whoosh', 'A rush of air'],
  ['pop', 'Pop', 'A few pops'],
  ['chime', 'Chime', 'Bright bells'],
  ['drumroll', 'Drum roll', 'A roll and a hit']
];
// a custom word's look: its style with its emoji
const CUSTOM_FX: Record<string, (emoji: string[]) => Layer[]> = {
  rain: (e) => [['rain', e, 40]],
  float: (e) => [['float', e, 32]],
  burst: (e) => [['burst', e, 36]],
  sweep: (e) => [['sweep', e, 8]],
  shake: (e) => [['shake'], ['burst', e, 14]],
  flash: (e) => [['flash'], ['twinkle', e, 26]],
  stamp: (e) => [['stamp', e.join(''), 1]],
  walk: (e) => [['walk', e, 3]]
};
// a marker from the server ({ id } or { style, emoji, sound }) as { key, fx, sound }; null when it isn't one
function magicLook(m: any) {
  if (!m || typeof m !== 'object') return null;
  const b = typeof m.id === 'string' && MAGIC.find((x) => x.id === m.id);
  if (b) return { key: b.id, fx: b.fx, sound: b.sound };
  const emoji = Array.isArray(m.emoji) ? m.emoji.filter((e: unknown) => typeof e === 'string' && e.length <= 16).slice(0, 3) : [];
  if (!CUSTOM_FX[m.style] || !emoji.length) return null;
  return { key: `${m.style}:${emoji.join('')}`, fx: CUSTOM_FX[m.style](emoji), sound: MAGIC_SOUNDS.some(([s]) => s && s === m.sound) ? m.sound : '' };
}
export { MAGIC_STYLES, MAGIC_SOUNDS, MAGIC, magicLook };
