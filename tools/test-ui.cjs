// Exercise the queue without a WebView, device or live account.
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');

const messages = [];
const element = () => ({
  scrollTop: 0, dataset: {}, style: {}, children: [], innerHTML: '',
  classList: { toggle() {}, add() {}, remove() {}, contains() { return false; } },
  setAttribute() {},
  replaceChildren() { this.innerHTML = ''; },
  querySelectorAll() { return []; },
});
const document = {
  getElementById: element, querySelector: element, querySelectorAll: () => [], body: element(),
};
const window = { ipc: { postMessage(msg) { messages.push(JSON.parse(msg)); } } };
const code = fs.readFileSync(path.join(__dirname, '../assets/app.js'), 'utf8').replace(
  '  bindEvents();',
  '  window.test = { state, requestWave, nextTrack, playTrackFromList, dom, togglePlayPause, rowWindow };'
);
vm.runInNewContext(code, { document, window, clearTimeout, setTimeout() {} });
const { state, requestWave, nextTrack, playTrackFromList, dom, togglePlayPause, rowWindow } = window.test;
const receive = window.__volnaReceive;
const tracks = (n, offset = 0) => Array.from({ length: n }, (_, i) => ({
  id: String(i + offset), title: 'Title', artists: [], durationMs: 6000,
}));
const loads = () => messages.filter(m => m.type === 'load_wave');

// A manual skip at the end must reuse the pending prefetch.
requestWave({ append: false });
receive({ event: 'wave_tracks', requestId: loads().at(-1).requestId, batchId: 'a', tracks: tracks(2) });
assert.equal(loads().length, 2);
nextTrack(true);
nextTrack(true);
assert.equal(loads().length, 2);
receive({
  event: 'wave_tracks', requestId: loads().at(-1).requestId, batchId: 'b',
  tracks: [...tracks(3, 1), ...tracks(2, 2)],
});
assert.equal(state.currentTrack.id, '2');
assert.equal(state.queue.length, 4);
assert.equal(state.queue[1].waveBatchId, 'a');
assert.equal(state.queue[2].waveBatchId, 'b');

// Stale responses must not replace the new list or advance playback.
const late = loads().at(-1);
playTrackFromList(tracks(2, 500), 0);
receive({ event: 'wave_tracks', requestId: late.requestId, batchId: 'late', tracks: tracks(2) });
assert.equal(state.queue.length, 2);
receive({ event: 'audio_ended', trackId: '2' });
assert.equal(state.currentTrack.id, '500');
receive({ event: 'lyrics', trackId: '2', data: { synced: true, lines: [] } });
assert.equal(state.lyrics, null);
nextTrack(false);
nextTrack(true);
assert.equal(state.isPlaying, true);
receive({ event: 'audio_ended', trackId: '501' });
assert.equal(state.isPlaying, false);
togglePlayPause();
assert.equal(messages.at(-1).type, 'play_track');

playTrackFromList(tracks(204), 0, 'wave');
for (let i = 0; i < 200; i++) nextTrack(false);
assert.equal(state.queueIndex, 100);
assert.equal(state.currentTrack.id, '200');
assert.equal(state.queue.length, 104);
assert.equal(dom.drawerQueue.innerHTML, '');

for (const size of [61, 300, 1000, 10000]) {
  for (const height of [48, 52]) {
    const el = element();
    let range;
    for (let px = -400; px < size * height + 400; px += 23) {
      range = rowWindow(el, size, height, px, 640) || range;
      assert.ok(range.start <= Math.max(0, Math.floor(px / height)));
      assert.ok(range.end >= Math.min(size, Math.ceil((px + 640) / height)));
      assert.ok(range.end - range.start <= 33);
    }
  }
}
console.log('Passed queue, prefetch, stale event, replay, history and viewport checks.');
