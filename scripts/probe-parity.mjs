/* SPDX-License-Identifier: GPL-3.0-only */
/*
 * Probe parity harness (plan Task 12 Step 3).
 *
 *   node scripts/probe-parity.mjs
 *
 * Runs `assets/probe.js` for real — twice, the way nsh injects it, once before
 * content and once after — against `tests/fixtures/probe-*.html` in a stubbed
 * DOM. No network: the fixtures' hosts are RFC 2606 reservations, and every
 * request the page makes is answered by a stub that only records the URL, which
 * is all the probe looks at.
 *
 * The questions a Rust test cannot answer:
 *   1. does the script survive a real page, and the page survive it?
 *   2. do media elements, the resource timeline and the observer report what the
 *      page actually asked for?
 *   3. does an SPA session accumulate candidates without doubling them, and does
 *      an in-page navigation that brings no new media still re-report?
 *   4. does the probe replace anything? It must not: on JavaScriptCore a `Proxy`
 *      over a native function answers `function ProxyObject() { [native code] }`
 *      and hands a site a fingerprint (see `assets/probe.js`'s header).
 *
 * The candidate list it prints is the payload's own. The registrable-domain
 * collapse and the manifest fold belong to `src/pageprobe.rs`, whose
 * `the_fold_matches_the_acceptance_table` test is the other half of the parity
 * claim; the numbers both halves have to agree on are recorded in
 * `docs/superpowers/notes/promo-threshold.md`.
 */

import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..');
// `PROBE_JS` lets a mutation test run a copy without touching the shared tree.
const probe = readFileSync(process.env.PROBE_JS || resolve(root, 'assets/probe.js'), 'utf8');

/** A browser-shaped context with deterministic timers and no network. */
function makePage({ name, baseURI, html = '', inFrame = false }) {
  const media = []; // <video>/<audio>/<source>, as live objects
  const timeline = []; // performance resource entries, as the page makes them
  const payloads = [];
  const timeouts = [];
  const intervals = [];
  const observers = [];
  const listeners = { window: {}, document: {}, performance: {} };
  const seen = { buffer: 0 };
  let blobSeq = 0;

  const request = (url) => {
    if (typeof url !== 'string' || !url) return;
    const entry = { name: url, startTime: timeline.length, initiatorType: 'fetch' };
    timeline.push(entry);
    for (const observer of observers.slice()) {
      try {
        observer.callback({ getEntries: () => [entry] });
      } catch (e) {
        /* an observer that throws is the page's own bug */
      }
    }
  };

  for (const tag of html.matchAll(/<(video|audio|source)\b([^>]*)>/gi)) {
    const attrs = tag[2];
    const src = /\bsrc\s*=\s*"([^"]*)"/i.exec(attrs);
    const el = {
      tagName: tag[1].toUpperCase(),
      src: src ? src[1] : '',
      currentSrc: '',
      srcObject: null,
      dispatchEvent(event) {
        event.target = el;
        for (const fn of listeners.document[event.type] || []) fn(event);
        return true;
      },
    };
    const id = /\bid\s*=\s*"([^"]*)"/i.exec(attrs);
    if (id) el.id = id[1];
    media.push(el);
  }

  const document = {
    baseURI,
    readyState: 'loading',
    hidden: false,
    querySelectorAll(selector) {
      const wanted = selector
        .split(',')
        .map((part) => part.trim().toUpperCase())
        .filter(Boolean);
      return media.filter((el) => wanted.includes(el.tagName));
    },
    getElementById(id) {
      return media.find((el) => el.id === id) ?? null;
    },
    addEventListener(type, fn) {
      (listeners.document[type] ||= []).push(fn);
    },
    removeEventListener() {},
  };

  class Event {
    constructor(type) {
      this.type = type;
      this.target = null;
    }
  }

  class MediaSource {
    addSourceBuffer() {
      return { appendBuffer() {} };
    }
  }

  class MediaStream {
    // A webcam or a screen share: not something this app could download, so the
    // probe must not read it as an MSE stream.
    getTracks() {
      return [];
    }
  }

  class XMLHttpRequest {
    open(method, url) {
      this._url = url;
    }
    send() {
      request(this._url);
    }
    setRequestHeader() {}
  }

  class Image {
    set src(url) {
      request(url);
    }
  }

  class Blob {
    constructor(parts) {
      this.parts = parts;
    }
  }

  class URLStub extends URL {}
  const blobBase = `blob:${new URL(baseURI).origin}`;
  URLStub.createObjectURL = (obj) => {
    blobSeq += 1;
    return `${blobBase}/${obj instanceof MediaSource ? 'mse' : 'blob'}-${blobSeq}`;
  };
  URLStub.revokeObjectURL = () => {};

  class PerformanceObserverStub {
    constructor(callback) {
      this.callback = callback;
    }
    observe(options) {
      if (options && options.buffered) {
        const already = timeline.slice();
        if (already.length) this.callback({ getEntries: () => already });
      }
      observers.push(this);
    }
    disconnect() {
      const at = observers.indexOf(this);
      if (at >= 0) observers.splice(at, 1);
    }
  }

  const location = {
    href: baseURI,
    origin: new URL(baseURI).origin,
    get pathname() {
      return new URL(this.href).pathname;
    },
  };

  const navigate = (url) => {
    if (!url) return;
    location.href = new URL(url, location.href).href;
    document.baseURI = location.href;
  };

  const sandbox = {
    document,
    console,
    JSON,
    Math,
    Date,
    Event,
    Blob,
    Image,
    URL: URLStub,
    XMLHttpRequest,
    MediaSource,
    MediaStream,
    PerformanceObserver: PerformanceObserverStub,
    location,
    history: {
      pushState: (state, title, url) => navigate(url),
      replaceState: (state, title, url) => navigate(url),
    },
    performance: {
      getEntriesByType: (type) => (type === 'resource' ? timeline.slice() : []),
      clearResourceTimings: () => {
        timeline.length = 0;
      },
      setResourceTimingBufferSize: (size) => {
        seen.buffer = size;
      },
      addEventListener: (type, fn) => {
        (listeners.performance[type] ||= []).push(fn);
      },
      now: () => 0,
    },
    nsh: { postMessage: (text) => payloads.push(text) },
    fetch: (input) => {
      request(typeof input === 'string' ? input : input && input.url);
      return Promise.resolve({ ok: true, status: 200 });
    },
    setTimeout: (fn) => {
      timeouts.push(fn);
      return timeouts.length;
    },
    clearTimeout: () => {},
    setInterval: (fn) => {
      intervals.push(fn);
      return intervals.length;
    },
    clearInterval: (id) => {
      if (id) intervals[id - 1] = null;
    },
    addEventListener: (type, fn) => {
      (listeners.window[type] ||= []).push(fn);
    },
    removeEventListener: () => {},
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  // The frame identity the probe reads: `window.top === window` in the main
  // frame, another realm's object inside an iframe.
  sandbox.top = inFrame ? { name: 'the-host-page' } : sandbox;

  const context = vm.createContext(sandbox, { name });
  return {
    name,
    context,
    document,
    media,
    timeline,
    payloads,
    seen,
    listeners,
    scripts: [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)].map((match) => match[1]),
    run(code) {
      return vm.runInContext(code, context);
    },
    /** Drain the debounce queue the way a real clock would. */
    flush(rounds = 8) {
      for (let i = 0; i < rounds && timeouts.length; i++) {
        const due = timeouts.splice(0, timeouts.length);
        for (const timer of due) timer();
      }
    },
    /** Let the navigation poll run `times` rounds, each with its debounce. */
    tick(times = 1) {
      for (let i = 0; i < times; i++) {
        for (const timer of intervals) if (timer) timer();
        this.flush();
      }
    },
    fire(target, type) {
      for (const fn of listeners[target][type] || []) fn({ type, target: null });
    },
    fillTimingBuffer() {
      for (const fn of listeners.performance.resourcetimingbufferfull || []) fn({ type: 'resourcetimingbufferfull' });
    },
    /** Timers the script still has running: the report ceiling is meant to end
     *  the navigation poll instead of leaving it ticking for the tab's life. */
    activeIntervals() {
      return intervals.filter(Boolean).length;
    },
    last() {
      return JSON.parse(payloads[payloads.length - 1] || '{}');
    },
  };
}

/** The two nsh passes and the page's own scripts, in the order a tab does them. */
function loadFixture(file, baseURI, options = {}) {
  const html = readFileSync(resolve(root, 'tests/fixtures', file), 'utf8');
  const page = makePage({ name: file, baseURI, html, ...options });
  page.run(probe); // injected_java_script_before_content
  for (const script of page.scripts) page.run(script);
  page.flush();
  page.document.readyState = 'complete';
  page.fire('window', 'load');
  page.flush();
  page.run(probe); // injected_java_script
  return page;
}

let failed = 0;
const check = (label, ok, detail) => {
  if (!ok) failed += 1;
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${label}${detail ? ` — ${detail}` : ''}`);
};

const fixtures = [
  {
    file: 'probe-hls.html',
    baseURI: 'https://vod.example.com/watch/42',
    // The MSE blob, one master manifest (fetched twice with a rotated token), the
    // ad spot, the preloaded next episode. 40 `.ts` segments, images, css and js
    // stay out. Rust reads these four as four streams: the two manifests live in
    // different directories, so none of them is another's piece.
    expect: [
      'blob:https://vod.example.com/mse-1',
      'https://vod.example.com/hls/movie-42/master.m3u8',
      'https://ads.example.com/spots/15s.mp4',
      'https://vod.example.com/hls/movie-77/master.m3u8',
    ],
    folded: 4,
  },
  {
    file: 'probe-blog.html',
    baseURI: 'https://blog.example.com/posts/42',
    // One clip, referenced by the element and by a range request.
    expect: ['https://media.example.com/posts/42/clip.mp4'],
    folded: 1,
  },
  {
    file: 'probe-mse.html',
    baseURI: 'https://dash.example.net/streams/9',
    // Four candidates — blob, manifest, one init segment per representation —
    // which the fold reads as **2**: one title played through one MediaSource.
    // This is the case that made folding necessary: 4 is over the gate, 2 is not.
    expect: [
      'blob:https://dash.example.net/mse-1',
      'https://dash.example.net/streams/9/manifest.mpd',
      'https://dash.example.net/streams/9/video/init.mp4',
      'https://dash.example.net/streams/9/audio/init.mp4',
    ],
    folded: 2,
  },
];

for (const { file, baseURI, expect, folded } of fixtures) {
  const page = loadFixture(file, baseURI);
  const payload = page.last();
  const got = payload.candidates || [];
  console.log(`\n== ${file}`);
  console.log(`   posts      : ${page.payloads.length}`);
  console.log(`   hasBlob    : ${payload.hasBlob}`);
  console.log(`   truncated  : ${payload.truncated}`);
  console.log(`   candidates : ${got.length}  (Rust reads ${folded} streams)`);
  for (const url of got) console.log(`     ${url}`);
  check(
    `${file}: exactly the candidates the page holds`,
    JSON.stringify([...got].sort()) === JSON.stringify([...expect].sort()),
    got.filter((u) => !expect.includes(u)).concat(expect.filter((u) => !got.includes(u))).join(' ')
  );
  check(
    `${file}: the blob is marked and the list is not capped`,
    payload.hasBlob === expect.some((url) => url.startsWith('blob:')) && payload.truncated === false
  );
  check(
    `${file}: the payload names the page it was measured on`,
    payload.href === baseURI,
    `${payload.href} vs ${baseURI}`
  );
  check(`${file}: schema v2`, payload.v === 2, `${payload.v}`);
  const reports = page.payloads.map((report) => JSON.parse(report));
  check(
    `${file}: re-injecting the probe did not double the set`,
    reports[0].candidates.length === reports[reports.length - 1].candidates.length,
    `${reports[0].candidates.length} → ${reports[reports.length - 1].candidates.length}`
  );
}

// --- the candidate ceiling, in the script (review item 3) ---
console.log('\n== candidate ceiling');
{
  const page = loadFixture('probe-flood.html', 'https://vod.example.com/catalog');
  const payload = page.last();
  console.log(`   candidates : ${(payload.candidates || []).length}`);
  console.log(`   truncated  : ${payload.truncated}`);
  check('flood: stops at MAX_KEYS', (payload.candidates || []).length === 500, `${(payload.candidates || []).length}`);
  check('flood: and says it truncated', payload.truncated === true);
  check(
    'flood: the truncation reaches Rust, not just the set',
    page.payloads.some((report) => JSON.parse(report).truncated === true),
    `${page.payloads.length} posts`
  );
  check('flood: no segment entered the set', !(payload.candidates || []).some((url) => url.endsWith('.ts')));
}

// --- a MediaSource mounted after load (review item 4) ---
console.log('\n== lazy MediaSource');
{
  const page = loadFixture('probe-lazy.html', 'https://streams.example.org/7');
  const before = page.last();
  console.log(
    `   after load : ${page.payloads.length} posts, hasBlob ${before.hasBlob}, ${(before.candidates || []).length} candidate(s)`
  );
  check(
    'lazy: the manifest was seen and no MSE yet',
    (before.candidates || []).includes('https://streams.example.org/7/manifest.mpd') && before.hasBlob === false
  );
  const postsBefore = page.payloads.length;
  // The user presses play: a MediaSource attached, `loadedmetadata` fired, and
  // not one request made. This is the snapshot a probe that only reports on new
  // candidates would never send. No `tick()` here on purpose: the 1 s address
  // poll must not be what makes this pass — the report has to come from the
  // media event, through the debounce, on its own.
  page.run(`window.__pressPlay()`);
  page.flush();
  console.log(`   after play : ${page.payloads.length} posts, hasBlob ${page.last().hasBlob}`);
  check('lazy: the attach posted a later snapshot', page.payloads.length > postsBefore, `${postsBefore} → ${page.payloads.length}`);
  check('lazy: and that snapshot says MSE', page.last().hasBlob === true);
  check('lazy: mounting added no candidate', (page.last().candidates || []).length === 1);
}

// --- an iframe must stay silent (review item 1) ---
console.log('\n== subframe');
{
  const page = loadFixture('probe-mse.html', 'https://dash.example.net/streams/9', { inFrame: true });
  check('iframe: no report from a subframe', page.payloads.length === 0, `${page.payloads.length} posts`);
  check('iframe: and no observer left running', page.run('0') === 0);
}

// --- the SPA session (R14: an in-page navigation ends the measured page) ---
console.log('\n== single-page app');
{
  const spaHtml = `
    <video id="v" controls></video>
    <script>
      (() => {
        const media = new MediaSource();
        document.getElementById('v').src = URL.createObjectURL(media);
        fetch('https://cdn.example.com/v/1/master.m3u8?token=a');
      })();
    </script>`;
  const spa = makePage({ name: 'spa', baseURI: 'https://stream.example.com/watch/1', html: spaHtml });
  spa.run(probe);
  for (const script of spa.scripts) spa.run(script);
  spa.flush();
  spa.document.readyState = 'complete';
  spa.fire('window', 'load');
  spa.run(probe);
  const first = spa.last();
  console.log(`   first view : ${first.candidates.length} candidates at ${first.href}`);
  check(
    'spa: the first view is measured and named',
    first.candidates.length === 2 && first.href === 'https://stream.example.com/watch/1',
    `${first.candidates.length} at ${first.href}`
  );

  // The case R14 found: the user clicks to another page, nothing new is requested
  // (all cached), the document does not reload — and the old page's URLs are still
  // in `performance` and still on the `<video>`. The snapshot taken after the
  // navigation must not carry them: Rust clears its copy on the url change, and a
  // cumulative set would re-arm the badge on a page nobody measured.
  const beforeNav = spa.payloads.length;
  spa.run(`history.pushState({}, '', '/watch/2')`);
  spa.tick(1);
  const blank = spa.last();
  console.log(`   after nav  : ${blank.candidates.length} candidates at ${blank.href}`);
  check('spa: the navigation re-reports', spa.payloads.length > beforeNav, `${beforeNav} → ${spa.payloads.length}`);
  check(
    'spa: with the new address',
    blank.href === 'https://stream.example.com/watch/2',
    blank.href
  );
  check(
    "spa: and none of the previous page's urls",
    !(blank.candidates || []).some((url) => url.includes('/v/1/') || url.startsWith('blob:')),
    (blank.candidates || []).join(' ') || '(empty)'
  );
  check('spa: the MSE flag did not survive the navigation', blank.hasBlob === false);

  // What the new view asks for counts on its own — and the old page still does
  // not come back, even though the timeline has held its entries all along.
  spa.run(`(() => {
    const media = new MediaSource();
    document.getElementById('v').src = URL.createObjectURL(media);
    fetch('https://cdn.example.com/v/2/master.m3u8?token=z');
    for (let i = 0; i < 40; i++) fetch('https://cdn.example.com/v/2/seg-' + i + '.ts');
  })()`);
  spa.flush();
  const second = spa.last();
  console.log(`   second view: ${second.candidates.length} candidates at ${second.href}`);
  check(
    'spa: the new view is measured on its own',
    second.candidates.length === 2 &&
      second.candidates.some((url) => url.includes('/v/2/master.m3u8')) &&
      second.candidates.some((url) => url.startsWith('blob:')),
    second.candidates.join(' ')
  );
  check('spa: segments never entered the set', !second.candidates.some((url) => url.endsWith('.ts')));
  check('spa: the new view says MSE', second.hasBlob === true);

  // A request that arrives between the navigation and the next poll tick must
  // not be labelled with the old address: `post` syncs the href as well.
  spa.run(`history.pushState({}, '', '/watch/3'); fetch('https://cdn.example.com/v/3/master.m3u8')`);
  spa.flush(); // no tick(): the poll has not seen the change yet
  check(
    'spa: a post between navigation and the next tick carries the new address',
    spa.last().href === 'https://stream.example.com/watch/3',
    spa.last().href
  );

  // The report ceiling, with a scenario that reaches it: 260 separate candidate
  // arrivals, each with its own debounce settling.
  for (let i = 0; i < 260; i++) {
    spa.run(`fetch('https://cdn.example.com/wall/${i}.mp4')`);
    spa.flush();
  }
  check('spa: the report ceiling holds under 260 waves', spa.payloads.length === 200, `${spa.payloads.length} posts`);
  check('spa: the poll was stopped with the ceiling', spa.activeIntervals() === 0, `${spa.activeIntervals()} timers left`);
}

// --- nothing of the page's is replaced (review item 5) ---
console.log('\n== nothing is replaced');
{
  const page = makePage({
    name: 'identity',
    baseURI: 'https://vod.example.com/watch/1',
    html: '<video id="v"></video>',
  });
  // Everything the probe could leave behind, read before it runs: the script's
  // claim is that it replaces nothing, so every one of these must be untouched
  // afterwards, byte for byte. (`__harness*` keys belong to this file; a
  // same-origin realm comparison in a real detector would catch a Proxy on
  // sight, which is why there is none.)
  const shape = () =>
    JSON.parse(
      page.run(`JSON.stringify({
        fetch: String(window.fetch),
        open: String(XMLHttpRequest.prototype.open),
        mediaSource: String(window.MediaSource),
        createObjectURL: String(URL.createObjectURL),
        pushState: String(history.pushState),
        names: Object.getOwnPropertyNames(window)
          .filter((k) => !k.startsWith('on') && !k.startsWith('__harness'))
          .sort(),
        symbols: Object.getOwnPropertySymbols(window).length,
      })`)
    );
  page.run(`globalThis.__harness = {
    fetch: window.fetch,
    open: XMLHttpRequest.prototype.open,
    pushState: history.pushState,
  };`);
  const before = shape();
  page.run(probe);
  page.run(`fetch('https://cdn.example.com/z.mp4')
    const x = new XMLHttpRequest(); x.open('GET', 'https://cdn.example.com/y.mp4'); x.send();
    history.pushState({}, '', '/watch/2');`);
  page.flush();
  const after = shape();
  const changed = Object.keys(before).filter((key) => JSON.stringify(before[key]) !== JSON.stringify(after[key]));
  console.log(`   String(fetch) : ${after.fetch.split('\n')[0]}`);
  console.log(`   changed       : ${changed.join(', ') || 'nothing'}`);
  check(
    'identity: no page function was replaced',
    changed.filter((key) => !['names', 'symbols'].includes(key)).length === 0,
    changed.join(', ')
  );
  check('identity: the fetch object is the page’s own', page.run('window.fetch === __harness.fetch') === true);
  check('identity: XMLHttpRequest.prototype.open too', page.run('XMLHttpRequest.prototype.open === __harness.open') === true);
  check('identity: history.pushState too', page.run('history.pushState === __harness.pushState') === true);
  check(
    'identity: no new named window property',
    JSON.stringify(before.names) === JSON.stringify(after.names),
    after.names.filter((key) => !before.names.includes(key)).join(',') || 'none'
  );
  check(
    'identity: the only footprint is one non-enumerable symbol',
    after.symbols === before.symbols + 1,
    `${before.symbols} → ${after.symbols}`
  );
  console.log(`   window symbols: ${before.symbols} → ${after.symbols} (the probe's state, non-enumerable)`);

  // A webcam is not a downloadable stream, and a name that is only an extension
  // is not a container: the two readings Rust rejects, the script must reject.
  page.run(`const cam = new MediaStream(); document.getElementById('v').srcObject = cam;`);
  page.flush();
  check('parity: a MediaStream is not an MSE stream', page.last().hasBlob === false, JSON.stringify(page.last()));
  page.run(`fetch('https://cdn.example.com/.mp4')`);
  page.flush();
  check(
    'parity: /.mp4 names no stream',
    !(page.last().candidates || []).some((url) => url.endsWith('/.mp4')),
    (page.last().candidates || []).join(' ')
  );

  // The observer, not the timeline sweep, is what survives a page that clears
  // its own timings (analytics code does this).
  const cleared = makePage({ name: 'cleared', baseURI: 'https://vod.example.com/3', html: '<video id="v"></video>' });
  cleared.run(probe);
  cleared.run(`fetch('https://cdn.example.com/3/master.m3u8')`);
  // Cleared before the probe's debounce settles: only what the observer
  // delivered at arrival time survives, so this is the check that would fail if
  // the observer went away and the sweep were the only source.
  cleared.run(`performance.clearResourceTimings()`);
  cleared.document.readyState = 'complete';
  cleared.fire('window', 'load');
  check(
    'observer: a candidate survives the page clearing its timings',
    (cleared.last().candidates || []).includes('https://cdn.example.com/3/master.m3u8'),
    (cleared.last().candidates || []).join(' ')
  );

  // The `buffered: true` replay, tested where it is the only source: the page
  // asked for its manifest before the probe existed, the probe arrives late and
  // replays the timeline at that moment, and *then* the page clears its timings
  // before any report is taken. A sweep at report time finds nothing; the replay
  // already had it.
  const late = makePage({ name: 'late', baseURI: 'https://vod.example.com/4', html: '<video id="v"></video>' });
  late.run(`fetch('https://cdn.example.com/4/master.m3u8')`);
  late.run(probe); // arrives after the request
  late.run(`performance.clearResourceTimings()`);
  late.document.readyState = 'complete';
  late.fire('window', 'load');
  check(
    'observer: buffered replay covers a request made before the probe existed',
    (late.last().candidates || []).includes('https://cdn.example.com/4/master.m3u8'),
    (late.last().candidates || []).join(' ') || 'no report'
  );
}

// --- a page must survive the script, and the script a broken page ---
console.log('\n== the page survives');
{
  const hostile = makePage({
    name: 'hostile',
    baseURI: 'https://broken.example.com/',
    html: '<video id="v"></video>',
  });
  hostile.run(`Object.defineProperty(window, 'nsh', { get() { throw new Error('bridge gone'); } });`);
  let threw = null;
  try {
    hostile.run(probe);
    hostile.run(`window.pageErrors = [];
      try { fetch({ get url() { throw new Error('page owned'); } }); }
      catch (e) { pageErrors.push(String(e)); }
      fetch('https://cdn.example.com/a.mp4');
      history.pushState({}, '', '/x');`);
    hostile.flush();
    hostile.tick(2);
    hostile.document.readyState = 'complete';
    hostile.fire('window', 'load');
    hostile.run(probe);
    hostile.run(`const media = new MediaSource(); document.getElementById('v').srcObject = media;`);
    hostile.flush();
  } catch (e) {
    threw = e;
  }
  check('hostile: nothing from the probe reached the page', threw === null, threw ? String(threw) : 'clean');
  check('hostile: a page throwing inside its own fetch argument kept its own error', hostile.run('pageErrors.length') === 1);
  check(
    'hostile: a throwing window.nsh did not stop the timeline scan',
    hostile.timeline.some((entry) => entry.name.includes('a.mp4'))
  );
  check('hostile: a MediaSource still attached', hostile.run('typeof document.getElementById("v").srcObject') === 'object');

  const broken = makePage({ name: 'broken', baseURI: 'https://odd.example.com/', html: '<video id="v"></video>' });
  broken.run(`Object.defineProperty(window, 'PerformanceObserver', { value: undefined, writable: true });
    performance.getEntriesByType = null;
    performance.setResourceTimingBufferSize = null;
    document.querySelectorAll = () => { throw new Error('no dom for you'); };`);
  let broke = null;
  try {
    broken.run(probe);
    broken.run(`fetch('https://cdn.example.com/b.mp4')`);
    broken.flush();
    broken.document.readyState = 'complete';
    broken.fire('window', 'load');
    broken.run(probe);
  } catch (e) {
    broke = e;
  }
  check('broken: an engine missing every API did not throw', broke === null, broke ? String(broke) : 'clean');
  check('broken: a throwing querySelectorAll did not take the page down', broken.run('typeof document.querySelectorAll') === 'function');

  const swept = makePage({ name: 'swept', baseURI: 'https://vod.example.com/long', html: '<video id="v"></video>' });
  // An engine without the observer, and nothing scheduling a report: the
  // bufferfull sweep is the only path that can find these 40 requests.
  swept.run(`Object.defineProperty(window, 'PerformanceObserver', { value: undefined, writable: true });`);
  swept.run(probe);
  swept.document.readyState = 'complete';
  swept.fire('window', 'load');
  check('buffer: the resource timeline was raised', swept.seen.buffer === 500, `${swept.seen.buffer}`);
  swept.run(`for (let i = 0; i < 40; i++) fetch('https://cdn.example.com/seg/' + i + '.mp4')`);
  const postsBefore = swept.payloads.length;
  swept.fillTimingBuffer();
  swept.flush();
  check(
    'buffer: a full timeline is swept when it fills',
    swept.payloads.length > postsBefore && (swept.last().candidates || []).length === 40,
    `${postsBefore} → ${swept.payloads.length} posts, ${(swept.last().candidates || []).length} candidates`
  );
}

console.log(`\n${failed === 0 ? 'PASS' : 'FAIL'}: ${failed} failing checks`);
process.exit(failed === 0 ? 0 : 1);
