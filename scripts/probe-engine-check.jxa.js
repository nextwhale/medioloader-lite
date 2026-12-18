/* SPDX-License-Identifier: GPL-3.0-only */
/*
 * Real-engine check for the page media probe (plan Task 12 Step 3, review item 5b).
 *
 *   python3 -m http.server 8731 --bind 127.0.0.1   # in a dir holding your page + media
 *   osascript -l JavaScript scripts/probe-engine-check.jxa.js \
 *       assets/probe.js http://127.0.0.1:8731/page.html true
 *
 * Why this exists: `scripts/probe-parity.mjs` runs the probe on Node's V8, and the
 * shipping engine on macOS is WKWebView's **JavaScriptCore**, where the two things
 * this probe depends on behave differently — `String(proxy)` answers
 * `function ProxyObject() { [native code] }` (the engine's internal class name,
 * which is why the probe replaces nothing), and resource timing is what the probe
 * reads instead of hooking `fetch`. Only the real engine can say whether
 * observation sees the manifests.
 *
 * What it prints: the payloads the page's `window.nsh.postMessage` received, and an
 * identity record — `String(fetch)`, its own properties, whether the descriptor is
 * writable, `getOwnPropertyNames/symbols(window)`, `window.top === window`, and
 * what a freshly made `Proxy` stringifies to on this engine. The bridge comes back
 * through `document.title` so the check needs no delegate or run-loop plumbing.
 *
 * The third argument is nsh's per-platform injection scope: `true` is macOS
 * (`forMainFrameOnly: YES`) and Linux (`TopFrame`); `false` is what Windows
 * `AddScriptToExecuteOnDocumentCreated` does, and with a page that embeds an
 * iframe it shows the difference the top-frame guard makes: `childLast` is the
 * last payload the **subframe** produced, `null` when the guard is in place.
 *
 * Nothing here leaves the machine: the pages are served from 127.0.0.1 and the
 * media URLs are the RFC 2606 reservations used by `tests/fixtures/probe-*.html`.
 */
ObjC.import('Cocoa');
ObjC.import('WebKit');

// Usage: osascript -l JavaScript wk.jxa.js <probe.js> <page-url-or-path> <mainFrameOnly>
function run(argv) {
  const probePath = argv[0];
  const pagePath = argv[1];
  const mainFrameOnly = argv[2] !== 'false';
  const probe = $.NSString.stringWithContentsOfFileEncodingError(probePath, $.NSUTF8StringEncoding, null).js;
  const isHttp = /^http/.test(pagePath);
  const url = isHttp ? $.NSURL.URLWithString(pagePath) : $.NSURL.fileURLWithPath(pagePath);

  // One message per title write, and the loop below reads the title repeatedly:
  // a window title has its own length cap, so the whole transcript would not fit
  // in a single write.
  const shim = [
    'window.__seq = 0; window.__last = null;',
    'window.nsh = { postMessage: function (m) {',
    '  window.__seq += 1;',
    '  window.__last = String(m);',
    '  try { document.title = "MSG" + window.__seq + "|" + String(m); } catch (e) {}',
    '} };',
  ].join('\n');

  // One extra page-side script, injected after the probe, that reports through
  // the same bridge: what the page's own natives still look like, how many
  // reports each frame produced, and the subframe's last payload.
  const reporter = [
    'setTimeout(function () {',
    '  try {',
    '    var d = Object.getOwnPropertyDescriptor(window, "fetch");',
    '    var child = null, childSeq = -1;',
    '    try {',
    '      var w = window.frames[0];',
    '      if (w) { child = w.__last || null; childSeq = w.__seq; }',
    '    } catch (e) { child = "unreadable"; }',
    '    window.nsh.postMessage(JSON.stringify({',
    '      kind: "identity",',
    '      fetch: String(window.fetch),',
    '      fetchOwn: Object.getOwnPropertyNames(window.fetch),',
    '      fetchWritable: d ? d.writable : null,',
    '      open: String(XMLHttpRequest.prototype.open),',
    '      mediaSource: String(window.MediaSource),',
    '      createObjectURL: String(URL.createObjectURL),',
    '      pushState: String(history.pushState),',
    '      proxyToString: String(new Proxy(function nativeThing() {}, {})),',
    '      ownProps: Object.getOwnPropertyNames(window).length,',
    '      symbols: Object.getOwnPropertySymbols(window).length,',
    '      isTop: window.top === window,',
    '      ownReports: window.__seq,',
    '      childReports: childSeq,',
    '      childLast: child',
    '    }));',
    '  } catch (e) {',
    '    window.nsh.postMessage(JSON.stringify({ kind: "identity-error", error: String(e) }));',
    '  }',
    '}, 1800);',
  ].join('\n');

  const config = $.WKWebViewConfiguration.alloc.init;
  const ucc = config.userContentController;
  const add = function (source, atStart) {
    ucc.addUserScript(
      $.WKUserScript.alloc.initWithSourceInjectionTimeForMainFrameOnly(
        $(source),
        atStart ? $.WKUserScriptInjectionTimeAtDocumentStart : $.WKUserScriptInjectionTimeAtDocumentEnd,
        mainFrameOnly
      )
    );
  };
  add(shim, true);
  add(probe, true);
  add(reporter, false);

  const app = $.NSApplication.sharedApplication;
  app.setActivationPolicy(2);

  const frame = $.NSMakeRect(0, 0, 960, 640);
  const view = $.WKWebView.alloc.initWithFrameConfiguration(frame, config);
  const win = $.NSWindow.alloc.initWithContentRectStyleMaskBackingDefer(frame, 0, $.NSBackingStoreBuffered, false);
  win.contentView = view;
  win.orderBack(null);
  if (isHttp) {
    view.loadRequest($.NSURLRequest.requestWithURL(url));
  } else {
    view.loadFileURLAllowingReadAccessToURL(url, url.URLByDeletingLastPathComponent);
  }

  // The title channel is one string and WebKit caps it, so the loop reads it
  // repeatedly and keeps every distinct `MSG<n>|…` value it sees: that is one
  // message per report, of any length, with no delegate plumbing.
  const loop = $.NSRunLoop.currentRunLoop;
  const stop = $.NSDate.dateWithTimeIntervalSinceNow(6.0);
  const seenTitles = new Set();
  const messages = [];
  const harvest = () => {
    const t = view.title.js || '';
    if (t.startsWith('MSG') && !seenTitles.has(t)) {
      seenTitles.add(t);
      messages.push(t.slice(t.indexOf('|') + 1));
    }
  };
  while (loop.runModeBeforeDate($.NSDefaultRunLoopMode, $.NSDate.dateWithTimeIntervalSinceNow(0.2))) {
    harvest();
    if ($.NSDate.date.timeIntervalSinceDate(stop) >= 0) break;
  }
  harvest();
  return (
    'mainFrameOnly=' + mainFrameOnly + ' ' + pagePath + '\n' +
    (messages.length ? messages.join('\n') : '(nothing was posted — the bridge never received a message)')
  );
}
