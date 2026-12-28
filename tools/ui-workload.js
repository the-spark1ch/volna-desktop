  // Synthetic data only. The test build filters API and playback messages.
  const measure = (phase, elapsed = 0) => ipc('measure', {
    phase, elapsed, rows: document.querySelectorAll('.track-row').length,
    queue: dom.drawerQueue.querySelectorAll('.queue-item').length,
    index: state.queueIndex,
  });
  const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
  (async () => {
    window.__volnaReceive({event:'ready', user:{uid:'0', displayName:'Test', login:'test'}});
    await delay(2500);
    measure('wave');
    await delay(1500);
    const tracks = Array.from({length:1000}, (_, i) => ({
      id:String(i), title:'Track ' + i, albumTitle:'Album ' + i,
      artists:[{id:'4',name:'Artist ' + i}], durationMs:200000, available:true,
    }));
    window.__volnaReceive({event:'playlist_detail', detail:{uid:'0',kind:'123',title:'Test',tracks}});
    await delay(500);
    measure('playlist');
    await delay(1500);
    const content = $('content');
    content.scrollTop = content.scrollHeight;
    await delay(350);
    const last = document.querySelector('.track-row[data-idx="999"]');
    if (!last || !last.querySelector('[data-rm-idx="999"]')) throw Error('playlist index');
    playTrackFromList(tracks, 0, 'list', 'playlist:0:123');
    switchView('settings');
    let elapsed = 0;
    for (let i=0; i<12; i++) {
      const t = performance.now();
      nextTrack(true);
      elapsed += performance.now() - t;
      await delay(150);
    }
    await delay(800);
    measure('closed',elapsed);
    await delay(1500);
    setDrawer('queue');
    await delay(500);
    measure('open');
    await delay(1500);
    dom.drawerQueue.scrollTop = dom.drawerQueue.scrollHeight;
    await delay(350);
    dom.drawerQueue.querySelector('[data-queue-idx="999"]').click();
    if (state.currentTrack.id !== '999') throw Error('queue index');
    ipc('win_close');
    await delay(2500);
    measure('tray');
    await delay(1500);
    ipc('win_quit');
  })().catch(error => ipc('measure', {phase:'error', message:String(error)}));
