/* SPDX-License-Identifier: GPL-3.0-only */
/*
 * The page media probe (spec §8.1.2, plan Task 12).
 *
 * Injected into every tab twice — before any page content, and again after the
 * page has loaded — from `src/pageprobe.rs` (`include_str!`). Both passes run
 * this same text: the script is idempotent (its state lives on `window` under a
 * non-enumerable symbol, and it is installed once) and it reads
 * `document.readyState` to tell whether it is booting a page or arriving after
 * one has already finished.
 *
 * It watches for container-level media URLs (manifests, progressive video and
 * audio files, `blob:` MediaSource streams) and posts one JSON snapshot —
 * `{v, href, candidates, hasBlob, truncated}` — to `window.nsh`. `href` is
 * `location.href` **verbatim**, because the snapshot describes one page *view*, not
 * the document: Task 14 drops a report whose `href` is not the tab's current url,
 * so the number can never be attributed to a page it was not measured on (R14). Two
 * places enforce that: the address is re-read at post time, and an in-page
 * navigation demotes everything the previous view had asked for.
 *
 * **Counting is not here**: the registrable-domain collapse needs a public suffix
 * list this script does not have, and the fold of a title's renditions onto its
 * manifest is a rule with nine corner cases, so both live in `src/pageprobe.rs` and
 * there is exactly one of each. What is mirrored here is the *candidate* rule only:
 *   MAX_KEYS       == pageprobe::MAX_CANDIDATES
 *   MAX_URL_BYTES  == pageprobe::MAX_ENTRY_BYTES
 *   MEDIA_EXT      == pageprobe::MEDIA_EXTENSIONS   (same last-segment rule)
 *   key form       == pageprobe::dedup_key
 *
 * What it never does: read the page's content or forms, touch storage, make a
 * request of its own, or send anything anywhere but `window.nsh` (spec §8.4 —
 * zero telemetry is this app's most valuable asset). The `href` it reports goes to
 * the app's own process and no further; nothing this script learns ever leaves the
 * machine.
 *
 * ── top frame only ──────────────────────────────────────────────────────
 *
 * nsh's injection scope is not the same on the three platforms: macOS uses a
 * `WKUserScript` with `forMainFrameOnly: YES`, Linux
 * `UserContentInjectedFrames::TopFrame`, and Windows
 * `AddScriptToExecuteOnDocumentCreated`, which reaches **subframes** too. The
 * payload carries no frame identity and Rust receives a bare string, so an
 * unguarded script would let an iframe's empty snapshot replace the main
 * frame's count on Windows — the card would not open on a real video page, or
 * would open on a blog because of a player inside an ad frame. `W.top !== W` is
 * therefore a cross-platform consistency precondition for this whole module,
 * not an optimization.
 *
 * ── no page function is replaced ────────────────────────────────────────
 *
 * An earlier revision wrapped `fetch`, `XMLHttpRequest.prototype.open`,
 * `MediaSource`, `URL.createObjectURL` and `history.pushState` in `Proxy`
 * objects, on the theory that a Proxy keeps `name`, `length`, own properties and
 * a native-looking `toString`. That theory holds in V8 and fails in
 * JavaScriptCore, which is the shipping engine on macOS (`WKWebView`): there
 * `String(proxy)` answers `function ProxyObject() { [native code] }`, leaking an
 * internal class name — a stronger fingerprint than the missing name it
 * degrades to in V8. Identity checks (`window.fetch === iframe.fetch.fetch`) and
 * `Object.getOwnPropertySymbols` give the rest of it away, and a clean
 * same-origin realm in an iframe is all a detector needs to compare.
 *
 * There is no way for a page-side value to be indistinguishable from a native
 * function, so the script stops trying. Everything here is **observation**,
 * which costs nothing to detect and loses nothing worth having:
 *
 *   - a manifest request is a resource-timing entry, so a `PerformanceObserver`
 *     with `buffered: true` sees every `fetch`/`XHR`/element request the page
 *     makes, past and future — which is what the `fetch` and `XMLHttpRequest`
 *     hooks were for, and it does not need to intercept anything;
 *   - a MediaSource is recognised by duck-typing its `addSourceBuffer` where it
 *     is actually used (`video.srcObject`, and the `blob:` URL assigned to a
 *     media element), which is what the `MediaSource` and `createObjectURL`
 *     hooks were for;
 *   - an in-page navigation is seen by comparing `location.href` on a timer,
 *     which is what the `history.pushState` hook was for. (A player that mounts
 *     its MediaSource on play produces no new URL at all, so `loadedmetadata` —
 *     a listener, not a hook — is what triggers that report.)
 *
 * Disabling the probe is the caller's decision: pass an empty string to both
 * injection slots. There is deliberately no in-page kill switch, because a flag
 * on `window` would be exactly the marker this design avoids leaving.
 *
 * ── two shapes that decide the number ───────────────────────────────────
 *
 * Segments are not streams. `.ts`, `.m4s`, `.ogg-seg` and every other shard name
 * are absent from the whitelist: one HLS title fetches 40+ segment files, so
 * counting them would make every site read "detected 200 videos". A whitelist is
 * used rather than a blacklist because sharding schemes multiply (`.m4s`,
 * `-1-a1.m4s`, `seg-00023.ts`) while the containers that mean "a stream starts
 * here" are eleven and stable. What the whitelist *cannot* tell is an init
 * segment from a progressive file — that is what `fold_manifests` is for, in Rust.
 *
 * A MediaSource is a *kind*, not a count. Mounting one sets `hasBlob` and
 * triggers a report; the stream itself arrives as the `blob:` URL on the
 * element, and counting both halves would report two videos for one.
 */
(() => {
  'use strict';
  try {
    const W = window;
    if (W.top !== W) return; // see the header: one report stream per tab

    const D = document;

    // The one footprint this script leaves anywhere: a non-enumerable symbol on
    // `window`. A per-tab random key would hide even that, and it is a real
    // option — but it is not free here: both injection passes must agree on the
    // key, so `INJECT_BEFORE`/`INJECT_AFTER` would stop being a compile-time
    // `include_str!` and become a template formatted per injection, and the
    // value it varies on (one key per tab, reused by both passes) belongs to
    // `ui/shell.rs`, not to this file. Measured, the residue is exactly this:
    // `getOwnPropertyNames(window)` unchanged, `getOwnPropertySymbols(window)`
    // +1. Moving it to `document` would change the host, not the count.
    const KEY = Symbol.for('__nsh_media_probe__');

    // Three numbers, three questions — do not merge them:
    //   MAX_KEYS      how many candidates to remember (== pageprobe::MAX_CANDIDATES)
    //   TIMING_BUFFER how many resource entries the page's timeline keeps
    //   MAX_REPORTS   how many bridge messages one document may send
    const MAX_KEYS = 500;
    const MAX_REPORTS = 200;
    const MAX_URL_BYTES = 4096; // pageprobe::MAX_ENTRY_BYTES
    const TIMING_BUFFER = 500;
    const DEBOUNCE_MS = 500;
    const NAV_POLL_MS = 1000;

    // spec §8.1.2, and pageprobe::MEDIA_EXTENSIONS: containers and manifests
    // only. The `/[^/]+` prefix is the same rule Rust applies — the extension
    // must belong to a name, not be the whole name — so `/.mp4` is not a stream
    // on either side of the bridge.
    const MEDIA_EXT = /\/[^/]+\.(?:m3u8|mpd|mp4|webm|mkv|mov|flv|m4a|mp3|aac|opus)$/i;
    const CONTROL = /[\u0000-\u001f\u007f]/; // pageprobe rejects these too

    const state =
      W[KEY] ||
      (() => {
        const fresh = {
          v: 2,
          keys: new Set(), // origin + pathname, query and hash stripped
          before: null, // what the previous view of this page had asked for
          blob: false, // a MediaSource-backed stream was seen
          full: false, // MAX_KEYS reached: no candidate is added anymore
          installed: false,
          reports: 0,
          timer: 0,
          href: '',
          observer: null,
          nav: 0,
        };
        try {
          Object.defineProperty(W, KEY, {
            value: fresh,
            configurable: true,
            enumerable: false,
            writable: false,
          });
        } catch (e) {
          W[KEY] = fresh;
        }
        return fresh;
      })();

    /** `location.href`, verbatim: Task 14 compares it against the tab's own url. */
    const currentHref = () => {
      try {
        return String((W.location && W.location.href) || '');
      } catch (e) {
        return '';
      }
    };

    /**
     * An in-page navigation ends the measured page (R14). Task 14 clears the tab's
     * report when its url changes; a probe that kept a cumulative set would re-post
     * the previous page's numbers a moment later and re-arm the badge on a page
     * nobody measured — and the user then spends a `promo_seen` entry on it.
     *
     * The old keys are demoted rather than dropped: a URL the page asks for **again**
     * after the navigation is a live signal and counts, while one that only the
     * element scan or the page's own timeline still remembers does not. Both sets
     * stay capped at MAX_KEYS, so this does not grow with the session.
     */
    const resetForNavigation = () => {
      state.before = state.keys;
      state.keys = new Set();
      state.blob = false;
      state.full = false;
    };

    /** Whether the address moved since the last look; resets when it did. */
    const syncHref = () => {
      const here = currentHref();
      if (here === state.href) return false;
      state.href = here;
      resetForNavigation();
      return true;
    };

    const post = () => {
      try {
        const nsh = W.nsh;
        // The bridge is a page-visible property, so it is read inside the try:
        // a site that replaced it with a throwing getter must not turn our own
        // report into an uncaught error on its page.
        if (!nsh || typeof nsh.postMessage !== 'function') return;
        if (state.reports >= MAX_REPORTS) return;
        // Never label old numbers with a new address: a navigation noticed here
        // clears the set first, so this snapshot describes the page it names.
        syncHref();
        state.reports++;
        nsh.postMessage(
          JSON.stringify({
            v: 2,
            href: state.href,
            candidates: Array.from(state.keys),
            hasBlob: state.blob,
            truncated: state.full,
          })
        );
        if (state.reports >= MAX_REPORTS && state.nav) {
          clearInterval(state.nav);
          state.nav = 0;
        }
      } catch (e) {}
    };

    const schedule = () => {
      if (state.timer || state.reports >= MAX_REPORTS) return;
      try {
        state.timer = setTimeout(() => {
          state.timer = 0;
          try {
            collect();
            post();
          } catch (e) {}
        }, DEBOUNCE_MS);
      } catch (e) {}
    };

    /**
     * One candidate URL, normalised to the key this page view may still grow.
     * `live` says whether the page asked for it *now* (a resource-timing entry
     * arriving through the observer) or whether we are only re-reading something
     * the document still remembers (the element scan, the timeline sweep).
     *
     * Returns whether the set changed. Never throws: a candidate this script cannot
     * parse is a candidate that does not exist, and a page must not be able to break
     * by having its own URLs looked at.
     */
    const record = (value, live) => {
      try {
        if (state.full || typeof value !== 'string') return false;
        const raw = value.trim();
        if (!raw || raw.length > MAX_URL_BYTES || CONTROL.test(raw)) return false;
        const isBlob = raw.slice(0, 5) === 'blob:';
        const body = isBlob ? raw.slice(5) : raw;
        let key;
        if (isBlob) {
          // blob: URLs are opaque-path, so parse what the prefix wraps.
          try {
            const inner = new URL(body, D.baseURI);
            if (inner.protocol === 'http:' || inner.protocol === 'https:') {
              key = 'blob:' + inner.origin + inner.pathname;
            } else {
              key = 'blob:' + body; // blob:null/<uuid> from a sandboxed frame
            }
          } catch (e) {
            key = body.indexOf('/') >= 0 ? 'blob:' + body : '';
          }
          if (!key) return false;
        } else {
          let url;
          try {
            url = new URL(body, D.baseURI);
          } catch (e) {
            return false;
          }
          if (url.protocol !== 'http:' && url.protocol !== 'https:') return false;
          // A query token that rotates on every refresh is the same stream, and
          // 40 segments are one title; the fold of renditions onto their
          // manifest is Rust's, because it needs the public suffix list.
          if (!MEDIA_EXT.test(url.pathname)) return false;
          key = url.origin + url.pathname;
        }
        if (state.keys.has(key)) return false;
        // After an in-page navigation the previous view's URLs stay out unless the
        // page asks for them again (see `resetForNavigation`).
        if (!live && state.before && state.before.has(key)) return false;
        if (state.keys.size >= MAX_KEYS) {
          // The one wall between a page and the size of every bridge message
          // after it: stop growing, and make sure the truncation is reported.
          state.full = true;
          schedule();
          return false;
        }
        state.keys.add(key);
        if (isBlob) state.blob = true; // only once the stream is actually counted
        schedule();
        return true;
      } catch (e) {
        return false;
      }
    };

    /**
     * An MSE object where it is actually used. Duck-typed instead of hooked, and
     * a MediaStream (webcam, screen share) is deliberately not a stream this app
     * could download.
     *
     * It only raises the flag: the report is scheduled by the caller — the
     * `loadedmetadata` listener, or `collect`, which every caller posts right
     * after. A second `schedule()` here would be a code path no test can
     * distinguish from those two (that is exactly what the harness found), so
     * there is one trigger, in one place.
     */
    const markMediaSource = (candidate) => {
      try {
        if (candidate && typeof candidate.addSourceBuffer === 'function') state.blob = true;
      } catch (e) {}
    };

    const collect = () => {
      try {
        const nodes = D.querySelectorAll('video,audio,source');
        for (let i = 0; i < nodes.length; i++) {
          const el = nodes[i];
          try {
            record(el.currentSrc, false);
            const fresh = record(el.src, false);
            // A `srcObject`-only player (no `src` at all) is the one case the
            // element scan cannot see as a URL. When there *is* a `src`, the
            // scan already answered: accepted means it is this view's stream,
            // refused means it is last view's leftover and must not raise the flag.
            if (!el.src || fresh) markMediaSource(el.srcObject);
          } catch (e) {}
        }
      } catch (e) {}
      try {
        const entries = performance.getEntriesByType('resource') || [];
        for (let i = 0; i < entries.length; i++) {
          try {
            record(entries[i].name, false);
          } catch (e) {}
        }
      } catch (e) {}
    };

    if (!state.installed) {
      state.installed = true;

      // The resource timeline holds 250 entries by default, which on a
      // segment-heavy page is the manifests we came for, evicted.
      try {
        if (performance.setResourceTimingBufferSize) {
          performance.setResourceTimingBufferSize(TIMING_BUFFER);
        }
      } catch (e) {}

      // Every request the page makes or has made, without touching `fetch` or
      // `XMLHttpRequest`: the entries are the signal, the interception was
      // never needed. `buffered: true` is what covers requests made before this
      // line ran.
      try {
        if (typeof PerformanceObserver === 'function') {
          const observer = new PerformanceObserver((list) => {
            try {
              const entries = list.getEntries();
              for (let i = 0; i < entries.length; i++) record(entries[i].name, true);
            } catch (e) {}
          });
          observer.observe({ type: 'resource', buffered: true });
          // Held, because an unreachable PerformanceObserver is collected.
          state.observer = observer;
        }
      } catch (e) {}

      // Belt for an engine without the observer: the buffer stops accepting
      // entries once it is full, so sweep at that moment. `clearResourceTimings`
      // is deliberately not called — it would take data the page itself may use.
      try {
        if (performance.addEventListener) {
          performance.addEventListener('resourcetimingbufferfull', () => {
            try {
              collect();
            } catch (e) {}
          });
        }
      } catch (e) {}

      W.addEventListener(
        'load',
        () => {
          collect();
          post();
        },
        { once: true }
      );
      W.addEventListener('popstate', schedule);
      W.addEventListener('pageshow', schedule);
      D.addEventListener('visibilitychange', () => {
        if (!D.hidden) schedule();
      });
      // Capture phase, on the document: `srcObject` is assigned by a script, not
      // by an attribute, and mounting one produces no new URL — so without this
      // event the page goes quiet and the `hasBlob` it earns would never be
      // reported. The listener only triggers the report; the scan in `collect`,
      // which the debounce then runs, is what reads `srcObject`.
      D.addEventListener('loadedmetadata', schedule, true);

      // In-page navigation, without hooking `history`: the address is what Task
      // 14/15 re-runs its judgement on, so a change both **ends the measured page**
      // (R14: the shell clears its copy on url change, and a cumulative set would
      // re-arm the badge on a page nobody measured) and re-reports. One string read
      // a second; the loop ends with the report ceiling.
      try {
        state.href = currentHref();
        state.nav = setInterval(() => {
          try {
            if (syncHref()) schedule();
          } catch (e) {}
        }, NAV_POLL_MS);
      } catch (e) {}
    }

    // The phase split: arriving before content, wait for `load`; arriving after
    // it, report now, because the event is already behind us.
    if (D.readyState === 'complete') {
      collect();
      post();
    } else if (D.readyState !== 'loading') {
      schedule();
    }
  } catch (e) {
    /* A probe that can break a page is not a probe worth shipping: the
     * whitelist sites must load exactly as they do without this script. */
  }
})();
