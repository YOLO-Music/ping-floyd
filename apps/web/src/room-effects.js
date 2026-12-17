// The room's effects (today's magic.ts, MAGIC_STYLES and MAGIC_SOUNDS in the room server's rules): words that set off a
// look and a sound in chat. The page names them "room effects". Built-in ones can be turned off; an admin adds their own.
export const STYLES = [
  ['rain', 'Rain'], ['float', 'Float'], ['burst', 'Burst'], ['sweep', 'Sweep'], ['shake', 'Shake'], ['flash', 'Flash'], ['stamp', 'Stamp'], ['walk', 'Walk']
];
export const SOUNDS = [['', 'None'], ['whoosh', 'Whoosh'], ['pop', 'Pop'], ['chime', 'Chime'], ['drumroll', 'Drum roll']];
export const BUILTIN = Object.entries({
  rain: '🌧️', storm: '⛈️', snow: '❄️', pizza: '🍕', sun: '☀️', rainbow: '🌈', fire: '🔥', love: '❤️', party: '🎉', birthday: '🎂', money: '💸', ghost: '👻', space: '🌌', bubbles: '🫧',
  earthquake: '🫨', disco: '🪩', rocket: '🚀', boom: '💥', taco: '🌮', donut: '🍩', cookie: '🍪', icecream: '🍦', coffee: '☕', cheers: '🍻', cat: '🐈', dog: '🐕', bees: '🐝', gg: '🏆'
});
