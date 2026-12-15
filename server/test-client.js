const WS = require('ws'); // the built-in WebSocket can't set headers

// A member of a room: next(type, ms?) resolves with the next message of that type.
// ip: as if from that address (Cloudflare's CF-Connecting-IP), for bans
function client(room, { ip, port } = {}) {
  const url = `ws://127.0.0.1:${port}/room/${room}`;
  const ws = ip ? new WS(url, { headers: { 'CF-Connecting-IP': ip } }) : new WebSocket(url);
  const inbox = [];
  const waiters = [];
  ws.onmessage = ({ data }) => {
    const msg = data === 'pong' ? { t: 'pong' } : JSON.parse(data);
    const i = waiters.findIndex((w) => w.t === msg.t);
    if (i >= 0) waiters.splice(i, 1)[0].res(msg);
    else inbox.push(msg);
  };
  const closed = new Promise((res) => {
    ws.onclose = res;
  });
  // ms: resolves undefined if nothing of that type came by then
  const next = (t, ms) => {
    const i = inbox.findIndex((m) => m.t === t);
    if (i >= 0) return Promise.resolve(inbox.splice(i, 1)[0]);
    return new Promise((res) => {
      const w = { t, res };
      waiters.push(w);
      if (ms)
        setTimeout(() => {
          const j = waiters.indexOf(w);
          if (j >= 0) {
            waiters.splice(j, 1);
            res(undefined);
          }
        }, ms);
    });
  };
  const opened = new Promise((res) => {
    ws.onopen = res;
  });
  const send = async (m) => {
    await opened;
    ws.send(typeof m === 'string' ? m : JSON.stringify(m));
  };
  return { ws, next, closed, send, inbox, join: (name, password, key) => send({ t: 'join', name, password, key }) };
}

module.exports = { client };
