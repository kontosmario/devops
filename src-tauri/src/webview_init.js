// Injected into the AI webview and every OAuth popup at document_start on
// every navigation. Subsystems sharing one MutationObserver:
//   1. Cursor lock       — CSS rule forcing default arrow over every element.
//   2. Predictive lock   — strips autocomplete/autocorrect/spellcheck attrs.
//   3. Link overlay      — tactical scanline overlay during page loads.
//   4. Popup bridge      — real popup webview support for OAuth flows:
//                            parent: window.open → invoke('open_popup');
//                                    listens for popup:message → dispatches
//                                    a real MessageEvent on `window`.
//                            popup:  window.opener.postMessage → invoke
//                                    ('popup_post_message') relays to parent;
//                                    window.close → invoke('popup_close').
//   5. OAuth callback rescue — conservative redirect-to-home if stuck on a
//                              callback-shaped URL after 4s.

(function () {
  const CURSOR_CSS = '*, *::before, *::after { cursor: default !important; }';

  // ── Webview role detection ──────────────────────────────────
  // Determine whether we are the parent AI webview ("ai") or a popup
  // webview ("auth-popup-<id>"). Done up-front so the rest of the script
  // can branch on __isPopup. Falls back to parent if anything fails.
  let __wvLabel = '';
  let __popupId = null;
  try {
    if (window.__TAURI__ && window.__TAURI__.webview && window.__TAURI__.webview.getCurrentWebview) {
      __wvLabel = window.__TAURI__.webview.getCurrentWebview().label;
      if (__wvLabel && __wvLabel.indexOf('auth-popup-') === 0) {
        __popupId = __wvLabel.slice('auth-popup-'.length);
      }
    }
  } catch (_) {}
  const __isPopup = !!__popupId;
  // Diagnostic side-channel via location.hash. Rust polls webview.url()
  // so hash changes are visible in [ai:url] logs without affecting page
  // navigation (hash changes don't reload).
  try {
    const tag = `__diag_wv=${__wvLabel || '?'}_T=${(window.__TAURI__ && window.__TAURI__.core) ? '1' : '0'}`;
    if (location.hash.indexOf('__diag_') === -1) {
      // Use replaceState so we don't add history entries.
      history.replaceState(null, '', `${location.pathname}${location.search}#${tag}`);
    }
  } catch (_) {}

  // ── Link overlay ─────────────────────────────────────────────
  const OVERLAY_CSS = `
    #__link_overlay {
      position: fixed; inset: 0; z-index: 2147483647;
      background: #0a0a0a; color: #eaeaea;
      font-family: "JetBrains Mono","IBM Plex Mono","SF Mono",ui-monospace,Menlo,monospace;
      font-size: 11px; letter-spacing: 0.16em; text-transform: uppercase;
      display: flex; flex-direction: column; align-items: center; justify-content: center;
      gap: 14px; pointer-events: none;
      opacity: 0;
      transition: opacity 200ms cubic-bezier(0.23, 1, 0.32, 1);
      will-change: opacity;
    }
    #__link_overlay.in { opacity: 1; }
    #__link_overlay.instant { transition: none; }
    #__link_overlay.gone {
      opacity: 0;
      transition: opacity 140ms cubic-bezier(0.23, 1, 0.32, 1);
    }
    #__link_overlay::before {
      content: ''; position: absolute; inset: 0; pointer-events: none;
      background-image: repeating-linear-gradient(0deg,
        transparent 0, transparent 3px,
        rgba(255,42,42,0.07) 3px, rgba(255,42,42,0.07) 4px);
      animation: __scan 0.6s linear infinite;
    }
    #__link_overlay::after {
      content: ''; position: absolute; inset: 0; pointer-events: none;
      background: radial-gradient(ellipse at center, transparent 40%, rgba(0,0,0,0.6) 100%);
    }
    @keyframes __scan { to { background-position: 0 4px; } }
    @keyframes __blink { 0%,100% { opacity: 1 } 50% { opacity: 0.3 } }
    #__link_overlay .__dot {
      width: 8px; height: 8px; background: #ff2a2a;
      animation: __blink 0.5s ease-out infinite;
    }
    #__link_overlay .__status { font-weight: 700; }
    #__link_overlay .__status .__chev { color: #ff2a2a; margin-right: 6px; }
    #__link_overlay .__target {
      color: #ff2a2a; font-weight: 800; letter-spacing: 0.24em; font-size: 10px;
    }
    #__link_overlay .__rev { color: #2a2a2a; font-size: 9px; letter-spacing: 0.2em; }
  `;

  window.__injectLinkOverlay = function (target, instant) {
    if (!document.getElementById('__link_overlay_style')) {
      const style = document.createElement('style');
      style.id = '__link_overlay_style';
      style.textContent = OVERLAY_CSS;
      (document.head || document.documentElement).appendChild(style);
    }
    let root = document.getElementById('__link_overlay');
    if (!root) {
      root = document.createElement('div');
      root.id = '__link_overlay';
      const host = (target || location.hostname || '').toUpperCase();
      root.innerHTML = `
        <div class="__dot"></div>
        <div class="__status"><span class="__chev">▸</span>ESTABLISHING LINK</div>
        <div class="__target">${host || 'TARGET'}</div>
        <div class="__rev">REV 0.1 // SECURE CHANNEL</div>
      `;
      (document.body || document.documentElement).appendChild(root);
    }
    root.classList.remove('gone');
    if (instant) {
      root.classList.add('instant', 'in');
    } else {
      void root.offsetWidth;
      root.classList.add('in');
    }
  };

  window.__dismissLinkOverlay = function () {
    const el = document.getElementById('__link_overlay');
    if (!el) return;
    el.classList.add('gone');
    setTimeout(() => el.remove(), 200);
  };

  // ── Context-menu lock ─────────────────────────────────────────
  // WKWebView's native context menu (Reload / Back / Inspect Element / etc.)
  // is a system-owned NSMenu, NOT one of our windows — so NSWindowSharingNone
  // does NOT hide it from screen capture. A single accidental right-click in
  // any DEVOPS webview during a meeting would surface the menu floating over
  // the visible feed. Block contextmenu in capture phase so no page handler
  // can re-enable it. Also block long-press (touchstart-hold) for completeness.
  document.addEventListener(
    'contextmenu',
    (e) => { e.preventDefault(); e.stopPropagation(); },
    true
  );

  // Popups get the overlay too — keeps the visual consistent during the IdP
  // page network round-trip. Skip overlay only in popups where the IdP page
  // is fully styled (gemini login etc. would look fine without our overlay).
  window.__injectLinkOverlay(null, true);
  document.addEventListener('DOMContentLoaded',
    () => setTimeout(window.__dismissLinkOverlay, 120), { once: true });
  window.addEventListener('load',
    () => setTimeout(window.__dismissLinkOverlay, 120), { once: true });
  // Also dismiss on pageshow — fires on back-forward cache restores when
  // load/DOMContentLoaded don't.
  window.addEventListener('pageshow',
    () => setTimeout(window.__dismissLinkOverlay, 120), { once: true });
  // Safety net (longer than before to give slow IdP redirects time to land).
  setTimeout(window.__dismissLinkOverlay, 3000);

  // ── OAuth callback rescue ────────────────────────────────────
  // After redirect-mode OAuth (rare with popup support enabled, but still
  // possible), if we stay on a callback URL too long without rendering
  // useful content, force a redirect to the service's home so the auth
  // cookies actually get used. Tightened from the previous version:
  //   * Excludes accounts.google.com and *.googleusercontent.com (those are
  //     legitimate IdP infrastructure).
  //   * Only matches narrow callback paths, not anything containing /auth/.
  //   * 4s timeout instead of 1.8s — gives Auth0/Google callback handlers
  //     enough time to actually process the code.
  //   * No-op inside popup webviews (the popup bridge handles closing).
  function looksLikeAuthCallback() {
    const p = location.pathname.toLowerCase();
    return (
      /\/(auth|oauth)\/[a-z0-9_-]+\/callback(\/|$)/.test(p) ||
      /\/sso\/callback(\/|$)/.test(p) ||
      /\/oauth\/callback(\/|$)/.test(p) ||
      /\/login\/callback(\/|$)/.test(p)
    );
  }
  function isIdPInfra() {
    const h = location.hostname;
    return (
      h === 'accounts.google.com' ||
      h.endsWith('.googleusercontent.com') ||
      h === 'login.live.com' ||
      h.endsWith('.microsoftonline.com') ||
      h === 'appleid.apple.com' ||
      h.endsWith('.auth0.com')
    );
  }
  function forceHomeIfStuck() {
    if (__isPopup) return;
    if (isIdPInfra()) return;
    if (!looksLikeAuthCallback()) return;
    const h = location.hostname;
    if (h.includes('claude.ai')) location.assign('https://claude.ai/new');
    else if (h.includes('chatgpt.com')) location.assign('https://chatgpt.com');
    else if (h.includes('gemini.google.com')) location.assign('https://gemini.google.com');
  }
  setTimeout(forceHomeIfStuck, 4000);

  // ── Lock subsystems ──────────────────────────────────────────
  function ensureCursorStyle(root) {
    const host = root === document ? document.head : root;
    if (!host) return;
    if (host.querySelector(':scope > style[data-lock="cursor"]')) return;
    const tag = document.createElement('style');
    tag.dataset.lock = 'cursor';
    tag.textContent = CURSOR_CSS;
    host.appendChild(tag);
  }

  function killPredictive(el) {
    if (!el || el.dataset.locked === '1') return;
    el.setAttribute('autocomplete', 'off');
    el.setAttribute('autocorrect', 'off');
    el.setAttribute('autocapitalize', 'off');
    el.setAttribute('spellcheck', 'false');
    el.dataset.locked = '1';
  }

  const SELECTOR = 'input, textarea, [contenteditable=""], [contenteditable="true"]';

  function scan(root) {
    if (!root) return;
    if (root.nodeType === 1 && root.matches && root.matches(SELECTOR)) {
      killPredictive(root);
    }
    const all = root.querySelectorAll ? root.querySelectorAll(SELECTOR) : [];
    for (const el of all) killPredictive(el);
    const hosts = root.querySelectorAll ? root.querySelectorAll('*') : [];
    for (const h of hosts) {
      if (h.shadowRoot) {
        ensureCursorStyle(h.shadowRoot);
        scan(h.shadowRoot);
      }
    }
  }

  function tick() {
    ensureCursorStyle(document);
    scan(document);
  }

  const obs = new MutationObserver(tick);
  const start = () => {
    tick();
    obs.observe(document.documentElement, { childList: true, subtree: true, attributes: false });
  };
  if (document.documentElement) start();
  else document.addEventListener('readystatechange', start, { once: true });

  // ── Popup bridge ─────────────────────────────────────────────
  // Bridges window.open / window.opener.postMessage / window.close across
  // separate Tauri webviews. The parent webview opens a popup webview via
  // a Rust command; the popup posts back via another command which the
  // Rust side fans out as a Tauri event the parent listens to and
  // re-dispatches as a real MessageEvent on `window`.
  //
  // Bypass when __TAURI__ isn't available — falls back to legacy in-place
  // navigation (the previous behavior) so the app still half-works.
  const __hasTauri =
    !!(window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke);

  if (!__isPopup) {
    // ── PARENT (AI webview) ────────────────────────────────────
    const __popupRegistry = new Map(); // popupId → proxy returned from open()

    // Map from real contentWindow (returned as the popup proxy) to its
    // backing iframe element + popupId. Used to remove the iframe (which
    // natively flips contentWindow.closed to true) when the popup webview
    // dies.
    const __popupBacking = new WeakMap();

    function makePopupProxy(popupId) {
      // The OAuth caller (GSI) stores the return value as `popupWindow` and
      // later checks `event.source === popupWindow`. For that strict
      // identity check to pass we MUST return a real WindowProxy — plain
      // objects fail WebKit's IDL coercion in the MessageEvent.source field.
      //
      // Trick: open a 0x0 hidden iframe → its contentWindow is a real
      // WindowProxy that we hand back as the popup. Override .close() to
      // invoke our Rust command, and remove the iframe on popup:closed so
      // .closed flips to true natively without us touching its getter.
      const frame = document.createElement('iframe');
      frame.style.cssText = 'display:none;width:0;height:0;border:0;position:fixed;top:-9999px';
      frame.setAttribute('aria-hidden', 'true');
      frame.src = 'about:blank';
      (document.body || document.documentElement).appendChild(frame);
      const realWin = frame.contentWindow;

      // close() override — Window.close is writable on same-origin
      // (about:blank inherits parent's origin), so this assignment sticks.
      try {
        realWin.close = function () {
          if (__hasTauri) {
            window.__TAURI__.core.invoke('popup_close', { popupId: popupId })
              .catch(() => {});
          }
        };
      } catch (_) {}

      __popupBacking.set(realWin, { frame: frame, popupId: popupId });
      return realWin;
    }

    let __openCount = 0;
    function __diag(tag) {
      try {
        history.replaceState(null, '', `${location.pathname}${location.search}#${tag}`);
      } catch (_) {}
    }

    window.open = function (url, target, features) {
      __openCount++;
      if (!url) { __diag(`__diag_open${__openCount}_nourl`); return null; }
      let absUrl = url;
      try { absUrl = new URL(url, location.href).href; } catch (_) {}
      __diag(`__diag_open${__openCount}_attempt_T${__hasTauri ? 1 : 0}`);

      if (!__hasTauri) {
        try { location.assign(absUrl); } catch (_) {}
        return null;
      }

      const popupId =
        Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
      const proxy = makePopupProxy(popupId);
      __popupRegistry.set(popupId, proxy);
      window.__TAURI__.core.invoke('open_popup', {
        popupId: popupId,
        url: absUrl,
        parentLabel: __wvLabel || 'ai',
      }).then(() => {
        __diag(`__diag_open${__openCount}_ok`);
      }).catch((e) => {
        const msg = String((e && e.message) || e).slice(0, 60).replace(/[^a-zA-Z0-9_-]/g, '_');
        __diag(`__diag_open${__openCount}_err_${msg}`);
        console.error('open_popup failed', e);
      });
      return proxy;
    };

    // Listen for messages relayed from popup → parent (only once globally).
    if (__hasTauri && !window.__popupBridgeListening) {
      window.__popupBridgeListening = true;
      window.__TAURI__.event.listen('popup:message', (event) => {
        const p = event.payload || {};
        const realWin = __popupRegistry.get(p.popupId);
        if (!realWin) {
          __diag(`__diag_msg_norecv`);
          return;
        }
        const origin = p.senderOrigin || p.origin || '*';
        try {
          // realWin is an iframe contentWindow — a genuine WindowProxy —
          // so MessageEvent.source accepts it and claude's
          // `event.source === popupWindow` identity check passes.
          const me = new MessageEvent('message', {
            data: p.data,
            origin: origin,
            source: realWin,
            bubbles: false,
            cancelable: false,
          });
          window.dispatchEvent(me);
          __diag(`__diag_msg_disp_${origin.replace(/[^a-zA-Z0-9_-]/g, '_').slice(0, 30)}`);
        } catch (e) {
          const m = String((e && e.message) || e).slice(0, 30)
            .replace(/[^a-zA-Z0-9_-]/g, '_');
          __diag(`__diag_msg_err_${m}`);
          console.error('popup:message dispatch failed', e);
        }
      });

      window.__TAURI__.event.listen('popup:closed', (event) => {
        try {
          const p = event.payload || {};
          const realWin = __popupRegistry.get(p.popupId);
          if (!realWin) return;
          // Remove the backing iframe — its contentWindow.closed flips to
          // true natively, which is what claude polls.
          const meta = __popupBacking.get(realWin);
          if (meta && meta.frame && meta.frame.parentNode) {
            meta.frame.parentNode.removeChild(meta.frame);
          }
          __popupRegistry.delete(p.popupId);
        } catch (_) {}
      });
    }

    // Parent's own close is a no-op — we never want to close the AI pane.
    window.close = function () {};

  } else {
    // ── POPUP (auth-popup-<id> webview) ────────────────────────
    // Synthesize window.opener so the IdP callback page can call
    // opener.postMessage(token, origin) → relays to parent AI webview.
    let __pmCount = 0;
    function __popupDiag(tag) {
      try {
        history.replaceState(null, '', `${location.pathname}${location.search}#${tag}`);
      } catch (_) {}
    }
    try {
      Object.defineProperty(window, 'opener', {
        configurable: true,
        get: function () {
          return {
            closed: false,
            focus: function () {},
            blur: function () {},
            postMessage: function (data, targetOrigin) {
              __pmCount++;
              __popupDiag(`__diag_pm${__pmCount}_T${__hasTauri ? 1 : 0}`);
              if (!__hasTauri) return;
              try {
                // The `origin` we send is the SENDER's origin (the popup's
                // current location) — that's what a real browser sets on the
                // MessageEvent the opener receives. `targetOrigin` is what
                // the popup CALLER specified, used by the browser to filter
                // delivery; we forward it but the parent treats senderOrigin
                // as MessageEvent.origin.
                window.__TAURI__.core.invoke('popup_post_message', {
                  popupId: __popupId,
                  data: data,
                  senderOrigin: location.origin,
                  targetOrigin: targetOrigin || '*',
                }).then(() => {
                  __popupDiag(`__diag_pm${__pmCount}_ok`);
                }).catch((e) => {
                  const msg = String((e && e.message) || e)
                    .slice(0, 50).replace(/[^a-zA-Z0-9_-]/g, '_');
                  __popupDiag(`__diag_pm${__pmCount}_err_${msg}`);
                  console.error('popup_post_message failed', e);
                });
              } catch (e) {
                console.error('opener.postMessage threw', e);
              }
            },
            location: {
              get href() { return ''; },
              set href(_v) {},
              assign: function () {},
              replace: function () {},
            },
          };
        },
      });
    } catch (e) {
      console.error('window.opener override failed', e);
    }

    window.close = function () {
      __popupDiag(`__diag_close_T${__hasTauri ? 1 : 0}`);
      if (!__hasTauri) return;
      window.__TAURI__.core.invoke('popup_close', { popupId: __popupId })
        .catch(() => {});
    };

    // Popups that open more popups (rare) — chain in place.
    window.open = function (url) {
      if (!url) return null;
      try {
        const u = new URL(url, location.href).href;
        location.assign(u);
      } catch (_) {}
      return null;
    };
  }
})();
