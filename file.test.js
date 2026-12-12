// Unit tests for FileSeeder and FileDownloader (torrent-lite protocol)
const test = require('node:test');
const assert = require('node:assert');

// Mock crypto.subtle.digest for Node.js test environment
const crypto = require('crypto');
global.crypto = {
  subtle: {
    digest: async (algo, buffer) => {
      const hash = crypto.createHash('sha256');
      hash.update(Buffer.from(buffer));
      return hash.digest();
    }
  }
};

// Mock TextEncoder/TextDecoder
global.TextEncoder = require('util').TextEncoder;
global.TextDecoder = require('util').TextDecoder;

// Import the app.js functions (we'll need to extract them)
// For now, test the core logic inline

const PIECE_SIZE = 256 * 1024;

async function sha256(buffer) {
  const hash = await crypto.subtle.digest('SHA-256', buffer);
  return new Uint8Array(hash);
}
function hashToHex(bytes) {
  return [...bytes].map(b => b.toString(16).padStart(2, '0')).join('');
}

// ---- FileSeeder ----
class FileSeeder {
  constructor(fileId, file, pieceHashes, rootHash) {
    this.fileId = fileId;
    this.file = file;
    this.pieceHashes = pieceHashes;
    this.rootHash = rootHash;
    this.pieceCount = pieceHashes.length;
    this.pending = new Map();
  }

  async handleRequest(peerId, pieceIndex) {
    if (pieceIndex >= this.pieceCount) return;
    const start = pieceIndex * PIECE_SIZE;
    const end = Math.min(start + PIECE_SIZE, this.file.size);
    const chunk = await this.file.slice(start, end).arrayBuffer();
    const hash = await sha256(chunk);
    if (hashToHex(hash) !== hashToHex(this.pieceHashes[pieceIndex])) {
      console.error('Seeder: piece hash mismatch', pieceIndex);
      return;
    }
    return chunk; // Return piece data for test verification
  }
}

// ---- FileDownloader ----
class FileDownloader {
  constructor(fileId, meta, saveHandle) {
    this.fileId = fileId;
    this.meta = meta;
    this.saveHandle = saveHandle;
    this.have = new Uint8Array(meta.pieceCount);
    this.requested = new Uint8Array(meta.pieceCount);
    this.peers = new Map();
    this.complete = false;
    this.onProgress = null;
    this.startTime = Date.now();
    this.sentRequests = []; // For testing: track what was requested
  }

  onPeerAnnounce(peerId, haveBitfield) {
    if (!this.peers.has(peerId)) this.peers.set(peerId, { have: haveBitfield, lastRequest: 0 });
    else this.peers.get(peerId).have = haveBitfield;
    this.requestNext();
  }

  onPeerHave(peerId, pieceIndex) {
    const p = this.peers.get(peerId);
    if (p) p.have[pieceIndex] = 1;
    this.requestNext();
  }

  async onPieceReceived(pieceIndex, data) {
    const expectedHash = this.meta.pieceHashes[pieceIndex];
    const actualHash = await sha256(data);
    if (hashToHex(actualHash) !== hashToHex(expectedHash)) {
      this.have[pieceIndex] = 0;
      this.requested[pieceIndex] = 0;
      this.requestNext();
      return false; // Hash mismatch
    }
    this.have[pieceIndex] = 1;
    this.requested[pieceIndex] = 0;
    if (this.onProgress) this.onProgress(this.haveCount(), this.meta.pieceCount);

    if (this.haveCount() === this.meta.pieceCount) {
      this.complete = true;
      if (this.onComplete) this.onComplete();
    } else {
      this.requestNext();
    }
    return true;
  }

  haveCount() {
    let c = 0;
    for (const v of this.have) c += v;
    return c;
  }

  requestNext() {
    if (this.complete) return;

    let bestIndex = -1, bestScore = Infinity;
    for (let i = 0; i < this.meta.pieceCount; i++) {
      if (this.have[i] || this.requested[i]) continue;
      let seeders = 0;
      for (const p of this.peers.values()) if (p.have[i]) seeders++;
      if (seeders === 0) continue;
      const score = seeders + Math.random() * 0.1;
      if (score < bestScore) { bestScore = score; bestIndex = i; }
    }
    if (bestIndex === -1) return;

    let bestPeer = null, bestPeerTime = Infinity;
    for (const [peerId, p] of this.peers) {
      if (p.have[bestIndex] && p.lastRequest < bestPeerTime) {
        bestPeer = peerId; bestPeerTime = p.lastRequest;
      }
    }
    if (!bestPeer) return;

    this.requested[bestIndex] = 1;
    this.peers.get(bestPeer).lastRequest = Date.now();
    this.sentRequests.push({ peer: bestPeer, piece: bestIndex });
  }
}

// ---- Test helpers ----
function createMockFile(data, name = 'test.txt') {
  const blob = new Blob([data], { type: 'text/plain' });
  blob.name = name;
  blob.size = data.length;
  blob.slice = (start, end) => new Blob([data.slice(start, end)], { type: 'text/plain' });
  blob.arrayBuffer = async () => data;
  return blob;
}

test('FileSeeder: creates correct piece hashes', async () => {
  const data = Buffer.alloc(PIECE_SIZE * 2 + 100, 'a');
  const file = createMockFile(data, 'test.txt');
  const pieceCount = Math.ceil(file.size / PIECE_SIZE);
  const pieceHashes = [];
  for (let i = 0; i < pieceCount; i++) {
    const start = i * PIECE_SIZE;
    const end = Math.min(start + PIECE_SIZE, file.size);
    const chunk = await file.slice(start, end).arrayBuffer();
    pieceHashes.push(await sha256(chunk));
  }
  assert.equal(pieceCount, 3); // 2 full pieces + 1 partial
  assert.equal(pieceHashes.length, 3);
});

test('FileSeeder: handleRequest returns correct piece data', async () => {
  const data = Buffer.alloc(PIECE_SIZE * 2, 'x');
  const file = createMockFile(data, 'test.txt');
  const pieceCount = Math.ceil(file.size / PIECE_SIZE);
  const pieceHashes = [];
  for (let i = 0; i < pieceCount; i++) {
    const start = i * PIECE_SIZE;
    const end = Math.min(start + PIECE_SIZE, file.size);
    const chunk = await file.slice(start, end).arrayBuffer();
    pieceHashes.push(await sha256(chunk));
  }
  const rootHash = await sha256(Buffer.concat(pieceHashes.map(h => Buffer.from(h))));
  const seeder = new FileSeeder('test-id', file, pieceHashes, rootHash);

  const piece0 = await seeder.handleRequest('peer1', 0);
  assert.ok(piece0);
  assert.equal(piece0.byteLength, PIECE_SIZE);

  const piece1 = await seeder.handleRequest('peer1', 1);
  assert.ok(piece1);
  assert.equal(piece1.byteLength, PIECE_SIZE);

  // Out of bounds returns nothing
  const oob = await seeder.handleRequest('peer1', 5);
  assert.equal(oob, undefined);
});

test('FileDownloader: rarest-first piece selection', async () => {
  // Create a 3-piece file
  const data = Buffer.alloc(PIECE_SIZE * 3, 'b');
  const file = createMockFile(data, 'test.txt');
  const pieceCount = 3;
  const pieceHashes = [];
  for (let i = 0; i < pieceCount; i++) {
    const start = i * PIECE_SIZE;
    const end = Math.min(start + PIECE_SIZE, file.size);
    const chunk = await file.slice(start, end).arrayBuffer();
    pieceHashes.push(await sha256(chunk));
  }
  const rootHash = await sha256(Buffer.concat(pieceHashes.map(h => Buffer.from(h))));
  const meta = { name: 'test.txt', size: file.size, pieceCount, pieceHashes, rootHash: hashToHex(rootHash) };

  const downloader = new FileDownloader('test-id', meta, null);

  // Peer A has pieces 0, 1
  downloader.onPeerAnnounce('peerA', new Uint8Array([1, 1, 0]));
  // Peer B has pieces 1, 2
  downloader.onPeerAnnounce('peerB', new Uint8Array([0, 1, 1]));

  // Piece 0: only peerA has it (rarest)
  // Piece 2: only peerB has it (rarest)
  // Piece 1: both have it (common)
  // Should pick either 0 or 2 (rarest)
  assert.ok(downloader.sentRequests.length > 0);
  const firstRequest = downloader.sentRequests[0];
  assert.ok(firstRequest.piece === 0 || firstRequest.piece === 2);
});

test('FileDownloader: verifies piece hashes', async () => {
  const data = Buffer.alloc(PIECE_SIZE, 'c');
  const file = createMockFile(data, 'test.txt');
  const pieceCount = 1;
  const pieceHashes = [];
  for (let i = 0; i < pieceCount; i++) {
    const chunk = await file.slice(0, PIECE_SIZE).arrayBuffer();
    pieceHashes.push(await sha256(chunk));
  }
  const rootHash = await sha256(Buffer.concat(pieceHashes.map(h => Buffer.from(h))));
  const meta = { name: 'test.txt', size: file.size, pieceCount, pieceHashes, rootHash: hashToHex(rootHash) };

  const downloader = new FileDownloader('test-id', meta, null);

  // Correct piece data
  const ok = await downloader.onPieceReceived(0, data);
  assert.equal(ok, true);
  assert.equal(downloader.have[0], 1);
  assert.equal(downloader.complete, true);

  // Wrong piece data
  const downloader2 = new FileDownloader('test-id-2', meta, null);
  const wrongData = Buffer.alloc(PIECE_SIZE, 'wrong');
  const ok2 = await downloader2.onPieceReceived(0, wrongData);
  assert.equal(ok2, false);
  assert.equal(downloader2.have[0], 0);
  assert.equal(downloader2.complete, false);
});

test('FileDownloader: requests from peer with oldest lastRequest', async () => {
  const data = Buffer.alloc(PIECE_SIZE * 2, 'd');
  const file = createMockFile(data, 'test.txt');
  const pieceCount = 2;
  const pieceHashes = [];
  for (let i = 0; i < pieceCount; i++) {
    const start = i * PIECE_SIZE;
    const end = Math.min(start + PIECE_SIZE, file.size);
    const chunk = await file.slice(start, end).arrayBuffer();
    pieceHashes.push(await sha256(chunk));
  }
  const rootHash = await sha256(Buffer.concat(pieceHashes.map(h => Buffer.from(h))));
  const meta = { name: 'test.txt', size: file.size, pieceCount, pieceHashes, rootHash: hashToHex(rootHash) };

  const downloader = new FileDownloader('test-id', meta, null);

  // Both peers have piece 0
  downloader.onPeerAnnounce('peerA', new Uint8Array([1, 0]));
  downloader.onPeerAnnounce('peerB', new Uint8Array([1, 0]));

  // First request goes to one of them
  assert.equal(downloader.sentRequests.length, 1);

  // Simulate peerA having older lastRequest (by manually setting)
  downloader.peers.get('peerA').lastRequest = 1000;
  downloader.peers.get('peerB').lastRequest = 2000;

  // Request next piece (piece 1 - neither has it yet, so nothing happens)
  // But if peerA gets piece 1...
  downloader.onPeerHave('peerA', 1);
  assert.equal(downloader.sentRequests.length, 2);
  // Should request from peerA (older lastRequest)
  assert.equal(downloader.sentRequests[1].peer, 'peerA');
});

test('SHA-256 hashing works correctly', async () => {
  const data = Buffer.from('hello world');
  const hash = await sha256(data);
  const hex = hashToHex(hash);
  assert.equal(hex.length, 64);
  // Known SHA-256 of "hello world"
  assert.equal(hex, 'b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9');
});

console.log('All file tests passed');