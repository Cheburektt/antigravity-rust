/// Preload JavaScript injected into the main WebView2 before any page script executes.
/// Implements the complete Antigravity 2.39.0 `window.*` host contract bridged to Rust
/// over `window.__wry_ipc.postMessage(...)`.
pub const PRELOAD_JS: &str = r#"
(function () {
  if (window.__agyRustHostInitialized) return;
  window.__agyRustHostInitialized = true;

  let nextReqId = 1;
  const pending = new Map();
  const listeners = new Map();
  let currentZoom = 1.0;

  function postRaw(obj) {
    try {
      const payload = JSON.stringify(obj);
      if (window.__wry_ipc && typeof window.__wry_ipc.postMessage === 'function') {
        window.__wry_ipc.postMessage(payload);
        return true;
      }
      if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === 'function') {
        window.chrome.webview.postMessage(payload);
        return true;
      }
    } catch (e) {
      console.error('[AntigravityRust] ipc.postMessage failed:', e);
    }
    return false;
  }

  function invoke(channel, ...args) {
    return new Promise((resolve, reject) => {
      const id = nextReqId++;
      pending.set(id, { resolve, reject });
      if (!postRaw({ kind: 'invoke', id, channel, args })) {
        pending.delete(id);
        reject(new Error('Rust IPC bridge unavailable'));
      }
    });
  }

  function send(channel, ...args) {
    postRaw({ kind: 'send', channel, args });
  }

  function subscribe(channel, callback) {
    if (typeof callback !== 'function') return () => {};
    let set = listeners.get(channel);
    if (!set) {
      set = new Set();
      listeners.set(channel, set);
    }
    set.add(callback);
    return () => {
      set.delete(callback);
      if (set.size === 0) listeners.delete(channel);
    };
  }

  window.__agyRustDispatchResponse = function (id, ok, value) {
    const entry = pending.get(id);
    if (!entry) return;
    pending.delete(id);
    if (ok) {
      entry.resolve(value);
    } else {
      entry.reject(new Error(typeof value === 'string' ? value : JSON.stringify(value)));
    }
  };

  window.__agyRustEmitEvent = function (channel, payload) {
    if (channel === 'window:zoom-changed' && typeof payload === 'number') {
      currentZoom = payload;
    }
    const set = listeners.get(channel);
    if (!set) return;
    for (const cb of Array.from(set)) {
      try {
        cb(payload);
      } catch (e) {
        console.error('[AntigravityRust] event listener error on ' + channel + ':', e);
      }
    }
  };

  // Expose internal helper so future Stage-2 addons (e.g. Qusa Custom UI) can hook cleanly
  window.__agyRustBridge = {
    version: '2.39.0-rust',
    invoke,
    send,
    subscribe,
  };

  const storageAPI = {
    getItems: () => invoke('storage:get-items'),
    updateItems: (changes) => invoke('storage:update-items', changes),
    onChanged: (callback) => subscribe('storage:changed', callback),
  };

  const notificationAPI = {
    send: (options) => invoke('notification:send', options),
    openSystemPreferences: () => invoke('notification:open-system-preferences'),
    onClicked: (callback) => subscribe('notification:clicked', callback),
  };

  const dialogAPI = {
    showOpenDialog: () => invoke('dialog:open-workspace'),
    showOpenMultipleFolderDialog: () => invoke('dialog:open-workspaces'),
  };

  const agentAPI = {
    updateActiveAgentCount: (count) => invoke('agent:update-active-count', count),
  };

  const extensionsAPI = {
    sendAuthorities: (authoritiesMap) => invoke('extensions:send-authorities', authoritiesMap),
  };

  const updaterAPI = {
    onStateChanged: (callback) => subscribe('updater:state-changed', callback),
    applyUpdate: () => invoke('updater:apply'),
    quitAndInstall: () => invoke('updater:quit-and-install'),
    checkForUpdates: () => invoke('updater:check-for-updates'),
    getState: () => invoke('updater:get-state'),
  };

  const logsAPI = {
    getElectronLogs: () => invoke('logs:electron'),
  };

  const deepLinkAPI = {
    onDeepLink: (callback) => subscribe('deep-link', callback),
    getStoredDeepLink: () => invoke('deep-link:get-stored'),
  };

  const ideAPI = {
    isInstalled: () => invoke('ide:is-installed'),
  };

  const wslAPI = {
    getState: () => invoke('wsl:get-state'),
    connect: (distro) => invoke('wsl:connect', distro),
  };

  const desktopMicAPI = {
    getAccessStatus: () => invoke('mic:get-access-status'),
    requestAccess: () => invoke('mic:request-access'),
    openSystemPreferences: () => invoke('mic:open-system-preferences'),
  };

  const sshRemoteAPI = {
    kind: 'local',
    getState: () => invoke('ssh:get-state'),
    listHosts: (opts) => invoke('ssh:list-hosts', opts),
    connect: (host, opts) => invoke('ssh:connect', host, opts),
    stopServer: () => invoke('ssh:stop-server'),
    chooseConfigFile: () => invoke('ssh:choose-config-file'),
    forgetRecentHost: (entry) => invoke('ssh:forget-recent-host', entry),
    openLocalWindow: () => invoke('ssh:open-local-window'),
    takeIntent: () => invoke('ssh:take-intent'),
    onIntent: (cb) => subscribe('ssh:intent', cb),
    onProgress: (cb) => subscribe('ssh:progress', cb),
  };

  const wcvBrowserAPI = {
    isThreeLayerStack: false,
    acquire: (opts) => invoke('wcv:acquire', opts),
    show: (id, bounds) => invoke('wcv:show', id, bounds),
    hide: (id) => invoke('wcv:hide', id),
    setBounds: (id, bounds) => invoke('wcv:set-bounds-sync', id, bounds),
    setThemeColor: (id, color) => invoke('wcv:set-theme-color', id, color),
    setPinned: (id, pinned) => invoke('wcv:set-pinned', id, pinned),
    setAgentControlling: (id, active) => invoke('wcv:set-agent-controlling', id, active),
    setOverlayActive: (active) => invoke('wcv:set-overlay-active', active),
    setPortalOverlayOpen: (open) => invoke('wcv:set-portal-overlay-open', open),
    elevate: (id) => invoke('wcv:elevate', id),
    setDragOver: (active) => invoke('wcv:set-drag-over', active),
    demote: (id) => invoke('wcv:demote', id),
    find: (id, text, opts) => invoke('wcv:find', id, text, opts),
    stopFind: (id, action) => invoke('wcv:stop-find', id, action),
    focusHub: () => invoke('wcv:focus-hub'),
    navigate: (id, url) => invoke('wcv:navigate', id, url),
    control: (id, action) => invoke('wcv:control', id, action),
    sendMouse: (id, ev) => invoke('wcv:send-mouse', id, ev),
    sendKey: (id, ev) => invoke('wcv:send-key', id, ev),
    insertText: (id, text) => invoke('wcv:insert-text', id, text),
    setViewportSize: (id, size) => invoke('wcv:set-viewport-size', id, size),
    capturePage: (id) => invoke('wcv:capture-page', id),
    dispose: (id) => invoke('wcv:dispose', id),
    onGuestEvent: (cb) => subscribe('wcv:guest-event', cb),
    onZOrderChanged: (cb) => subscribe('wcv:z-order-changed', cb),
    onShortcutForwarded: (cb) => subscribe('wcv:shortcut-forwarded', cb),
    onCursorChanged: (cb) => subscribe('wcv:cursor-changed', cb),
    pushCursorState: (state) => send('wcv:push-cursor-state', state),
    onRemoteControlCommand: (cb) => subscribe('wcv:remote-control-command', cb),
    ackRemoteControlCommand: (ack) => send('wcv:remote-control-command-ack', ack),
    reclaimRemoteControl: () => invoke('wcv:reclaim-remote-control'),
  };

  const electronNativeAPI = {
    getZoomLevel: () => currentZoom,
    getPathForFile: (file) => (file && typeof file.path === 'string' ? file.path : ''),
    setTitleBarOverlay: (options) => invoke('window:set-title-bar-overlay', options),
    minimize: () => invoke('window:minimize'),
    maximize: () => invoke('window:maximize'),
    unmaximize: () => invoke('window:unmaximize'),
    isMaximized: () => invoke('window:is-maximized'),
    customWindowControls: true,
    onMaximizedChange: (callback) => subscribe('window:maximized-changed', (v) => callback(v === true)),
    close: () => invoke('window:close'),
    toggleDevTools: () => invoke('window:toggle-devtools'),
    zoomIn: () => { void invoke('window:zoom-in'); },
    zoomOut: () => { void invoke('window:zoom-out'); },
    resetZoom: () => { void invoke('window:reset-zoom'); },
    openExternal: (url) => invoke('shell:open-external', url),
    relaunchApp: () => invoke('app:relaunch'),
    revealInFilePicker: (p) => invoke('shell:reveal-in-file-picker', p),
    // NOTE: Do NOT expose mcpAppViews on WebView2/wry: when present, main.js mounts an
    // Electron-only <webview> element that never fires `dom-ready` in WebView2 and times out
    // after 15s. Omitting it makes main.js use its standard Chromium <iframe> SafeContentFrame.
    wcvBrowser: wcvBrowserAPI,
    getDefaultDownloadDirectory: () => invoke('dialog:get-default-download-dir'),
    selectDownloadDirectory: () => invoke('dialog:select-download-dir'),
    showContextMenu: (items) => window.__agyRustShowContextMenu ? window.__agyRustShowContextMenu(items) : Promise.resolve(null),
    closeContextMenu: () => { if (window.__agyRustCloseContextMenu) window.__agyRustCloseContextMenu(); return Promise.resolve(); },
    onWebviewDeviceChooserEvent: (cb) => subscribe('webview:device-chooser-event', cb),
    respondWebviewDeviceChooser: (resp) => invoke('webview:device-chooser-response', resp),
    getWebviewMemoryUsage: () => Promise.resolve({}),
    executeJavaScriptInIsolatedWorld: (id, worldId, code) => invoke('webview:execute-js-isolated-world', id, worldId, code),
    scriptJailProtocol: 'agy-script-jail',
    listWebviewFrames: () => Promise.resolve([]),
    executeJavaScriptInFrameIsolatedWorld: () => Promise.resolve(null),
    runScriptInJail: () => Promise.resolve({ ok: false, error: 'not implemented' }),
    abortScriptJail: () => Promise.resolve(),
    warmScriptJail: () => Promise.resolve(),
    subscribeWebviewSecurityState: () => () => {},
    allowWebviewCertificate: () => Promise.resolve(),
    clearWebviewSiteData: () => Promise.resolve(),
    listChromeProfiles: () => Promise.resolve([]),
    listChromeCookieSites: () => Promise.resolve([]),
    importChromeCookiesForSite: () => Promise.resolve({ imported: 0 }),
    listWebviewCookieSites: () => Promise.resolve([]),
    clearWebviewCookiesForSite: () => Promise.resolve(),
    clearAllWebviewData: () => Promise.resolve(),
    onWebviewOpenNewTab: (cb) => subscribe('webview:open-new-tab', cb),
    setWebviewDownloadDirectory: () => Promise.resolve(),
    onWebviewDownloadProgress: (cb) => subscribe('webview:download-progress', cb),
    onWebviewFaviconUpdated: (cb) => subscribe('webview:favicon-updated', cb),
    onWebviewPromptEvent: (cb) => subscribe('webview:prompt-event', cb),
    onWebviewPromptRequest: (cb) => subscribe('webview:prompt-request', cb),
    respondWebviewPrompt: (r) => invoke('webview:prompt-response', r),
    onWebviewSecurityStateChanged: (cb) => subscribe('webview:security-state-changed', cb),
    // Antigravity 2.42.0 webview agent/dialog/file-chooser/network/download/WebMCP APIs
    setWebviewAgentControlled: () => Promise.resolve(),
    openWebviewDownload: () => Promise.resolve(),
    showWebviewDownloadInFolder: () => Promise.resolve(),
    cancelWebviewDownload: () => Promise.resolve(),
    resolveWebviewDownload: () => Promise.resolve(),
    downloadWebviewImage: () => Promise.resolve({ ok: false }),
    setWebviewDialogPolicy: () => Promise.resolve(),
    handleWebviewDialog: () => Promise.resolve(),
    onWebviewDialogOpening: (cb) => subscribe('webview:javascript-dialog-opening', cb),
    getWebviewNetworkRequests: () => Promise.resolve([]),
    clearWebviewNetworkRequests: () => Promise.resolve(),
    onWebviewNetworkRequest: (cb) => subscribe('webview:network-request-updated', cb),
    setWebviewFileChooserPolicy: () => Promise.resolve(),
    handleWebviewFileChooser: () => Promise.resolve(),
    setWebviewInputFiles: () => Promise.resolve(),
    resolveWebviewUploadFiles: () => Promise.resolve({ files: [] }),
    onWebviewFileChooserOpened: (cb) => subscribe('webview:file-chooser-opened', cb),
    setWebviewWebMcpEnabled: () => Promise.resolve(),
    listWebviewWebMcpTools: () => Promise.resolve([]),
    callWebviewWebMcpTool: () => Promise.resolve({ ok: false, error: 'not implemented' }),
    cancelWebviewWebMcpToolCall: () => Promise.resolve(),
    actuatorProxy: {
      unary: () => Promise.resolve(null),
      startStream: () => {},
      cancelStream: () => {},
      onStreamEvent: (cb) => subscribe('actuator:stream-event', cb),
    },
  };

  const computerPreviewAPI = {
    open: () => Promise.resolve(),
    answer: () => Promise.resolve(),
    renew: () => Promise.resolve(),
    close: () => Promise.resolve(),
    getActive: () => Promise.resolve(null),
    onActive: (cb) => subscribe('computer-preview:active', cb),
    getActiveAgents: () => Promise.resolve([]),
    onActiveAgents: (cb) => subscribe('computer-preview:active-agents', cb),
    getActiveAgentScopes: () => Promise.resolve([]),
    onActiveAgentScopes: (cb) => subscribe('computer-preview:active-agent-scopes', cb),
    getFinalScreenshots: () => Promise.resolve([]),
    onFinalScreenshots: (cb) => subscribe('computer-preview:final-screenshots', cb),
    dismissFinalScreenshots: () => Promise.resolve(),
    clearConversationFinalScreenshots: () => Promise.resolve(),
    openFinishedApp: () => Promise.resolve(),
    stopAgent: () => Promise.resolve(),
    stopAll: () => Promise.resolve(),
    onStoppedAll: (cb) => subscribe('computer-preview:stopped-all', cb),
    getPermissions: () => Promise.resolve({ granted: true }),
    openPermissionSettings: () => Promise.resolve(),
    closePermissionGuide: () => Promise.resolve(),
    relaunchApp: () => invoke('app:relaunch'),
    syncAgentAttention: () => Promise.resolve(),
    getParkedConfirmation: () => Promise.resolve(null),
    confirmParkedOp: () => Promise.resolve(),
    getAppPolicies: () => Promise.resolve([]),
    setAppPolicy: () => Promise.resolve(),
    getAppConsent: () => Promise.resolve(null),
    setAppPolicyFromCard: () => Promise.resolve(),
    revokeAllAlways: () => Promise.resolve(),
    // Antigravity 2.42.0 Computer Preview foreground stage & app icon APIs
    getAppIcon: () => Promise.resolve(null),
    onStopAll: (cb) => subscribe('computer-preview:stopped-all', cb),
    getFgStageState: () => Promise.resolve(null),
    getFgStageActive: () => Promise.resolve(false),
    getFgStageSplitHeld: () => Promise.resolve(false),
    exitFgStageSplit: () => Promise.resolve(false),
    onFgStageActive: (cb) => subscribe('computer:fg-stage-active', cb),
    onFgStageSplitHeld: (cb) => subscribe('computer:fg-stage-split-held', cb),
  };

  function expose(name, api) {
    try {
      Object.defineProperty(window, name, {
        value: api,
        writable: false,
        configurable: true,
        enumerable: true,
      });
    } catch {
      window[name] = api;
    }
  }

  expose('nativeStorage', storageAPI);
  expose('nativeNotifications', notificationAPI);
  expose('dialog', dialogAPI);
  expose('agent', agentAPI);
  expose('extensions', extensionsAPI);
  expose('electronUpdater', updaterAPI);
  expose('logs', logsAPI);
  expose('deepLink', deepLinkAPI);
  expose('ide', ideAPI);
  expose('wsl', wslAPI);
  expose('desktopMic', desktopMicAPI);
  expose('sshRemote', sshRemoteAPI);
  expose('electronNative', electronNativeAPI);
  expose('agyComputerPreview', computerPreviewAPI);

  // Frameless window: native drag on titlebar, double-click maximize, and 8-edge resize
  (function installFramelessWindowChrome() {
    let isMax = false;
    subscribe('window:maximized-changed', (v) => { isMax = v === true; });
    setTimeout(() => {
      invoke('window:is-maximized').then((v) => { isMax = v === true; }).catch(() => {});
    }, 100);

    const INTERACTIVE_SEL = 'button, a, input, select, textarea, label, [role="button"], [role="menuitem"], [role="menu"], [role="tab"], [role="option"], [contenteditable="true"]';
    const EDGE = 6;
    const CORNER = 12;

    function detectResizeEdge(x, y) {
      if (isMax) return null;
      const w = window.innerWidth;
      const h = window.innerHeight;
      const left = x < EDGE;
      const right = x >= w - EDGE;
      const top = y < EDGE;
      const bottom = y >= h - EDGE;
      if ((top && x < CORNER) || (left && y < CORNER)) return 'NorthWest';
      if ((top && x >= w - CORNER) || (right && y < CORNER)) return 'NorthEast';
      if ((bottom && x < CORNER) || (left && y >= h - CORNER)) return 'SouthWest';
      if ((bottom && x >= w - CORNER) || (right && y >= h - CORNER)) return 'SouthEast';
      if (top) return 'North';
      if (bottom) return 'South';
      if (left) return 'West';
      if (right) return 'East';
      return null;
    }

    function cursorForEdge(edge) {
      switch (edge) {
        case 'North': case 'South': return 'ns-resize';
        case 'East': case 'West': return 'ew-resize';
        case 'NorthWest': case 'SouthEast': return 'nwse-resize';
        case 'NorthEast': case 'SouthWest': return 'nesw-resize';
        default: return '';
      }
    }

    function isDragTarget(target, y) {
      if (!target || !(target instanceof Element)) return false;
      if (target.closest(INTERACTIVE_SEL)) return false;
      let cur = target;
      let sawDrag = false;
      while (cur && cur !== document.documentElement) {
        const cs = window.getComputedStyle(cur);
        const region = cs.webkitAppRegion || cs.getPropertyValue('-webkit-app-region') || cs.getPropertyValue('app-region');
        if (region === 'no-drag') return false;
        if (region === 'drag') {
          sawDrag = true;
          break;
        }
        cur = cur.parentElement;
      }
      return sawDrag || y <= 36;
    }

    let activeResizeCursor = '';
    window.addEventListener('pointermove', function (e) {
      const edge = detectResizeEdge(e.clientX, e.clientY);
      const cur = cursorForEdge(edge);
      if (cur !== activeResizeCursor) {
        activeResizeCursor = cur;
        if (document.documentElement) {
          document.documentElement.style.cursor = cur;
        }
      }
    }, { passive: true, capture: true });

    window.addEventListener('mousedown', function (e) {
      if (e.button !== 0) return;
      const edge = detectResizeEdge(e.clientX, e.clientY);
      if (edge) {
        // Don't block top-right window close/min/max buttons when near edge
        const t = e.target;
        if (!(t instanceof Element && t.closest(INTERACTIVE_SEL) && e.clientY <= 36)) {
          e.preventDefault();
          send('window:start-resize', edge);
          return;
        }
      }
      if (isDragTarget(e.target, e.clientY)) {
        e.preventDefault();
        if (e.detail === 2) {
          send('window:toggle-maximize');
        } else if (e.detail === 1) {
          send('window:start-drag');
        }
      }
    }, true);
  })();

  // Native-styled dark popup context menu (powers top bar menus & right-click "Reveal in File Explorer")
  (function installContextMenu() {
    let lastX = 120;
    let lastY = 40;
    let activeOverlay = null;
    let activeResolve = null;

    window.addEventListener('pointerdown', (e) => {
      lastX = e.clientX;
      lastY = e.clientY;
    }, { capture: true, passive: true });
    window.addEventListener('contextmenu', (e) => {
      lastX = e.clientX;
      lastY = e.clientY;
    }, { capture: true, passive: true });

    function closeMenu(resultId) {
      if (activeOverlay) {
        try { activeOverlay.remove(); } catch {}
        activeOverlay = null;
      }
      if (activeResolve) {
        const fn = activeResolve;
        activeResolve = null;
        fn(resultId !== undefined ? resultId : null);
      }
    }

    function buildMenuBox(items, x, y, onPick) {
      const box = document.createElement('div');
      Object.assign(box.style, {
        position: 'fixed',
        left: '0px',
        top: '0px',
        minWidth: '210px',
        maxWidth: '340px',
        padding: '5px',
        borderRadius: '10px',
        background: '#191b22',
        border: '1px solid rgba(255,255,255,0.12)',
        boxShadow: '0 14px 36px rgba(0,0,0,0.58)',
        color: '#e5e7eb',
        fontFamily: 'Segoe UI, system-ui, sans-serif',
        fontSize: '13px',
        zIndex: '2147483647',
        userSelect: 'none',
        boxSizing: 'border-box',
      });

      let openSub = null;
      const closeSub = () => {
        if (openSub) {
          try { openSub.remove(); } catch {}
          openSub = null;
        }
      };

      for (const item of items) {
        if (!item) continue;
        if (item.type === 'separator') {
          const sep = document.createElement('div');
          Object.assign(sep.style, {
            height: '1px',
            margin: '4px 6px',
            background: 'rgba(255,255,255,0.09)',
          });
          box.appendChild(sep);
          continue;
        }

        const hasSub = Array.isArray(item.submenu) && item.submenu.length > 0;
        const disabled = Boolean(item.disabled);
        const row = document.createElement('div');
        Object.assign(row.style, {
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: '14px',
          padding: '6px 10px',
          borderRadius: '6px',
          cursor: disabled ? 'default' : 'pointer',
          opacity: disabled ? '0.45' : '1',
          whiteSpace: 'nowrap',
        });

        const left = document.createElement('span');
        left.style.display = 'flex';
        left.style.alignItems = 'center';
        left.style.gap = '7px';
        left.style.overflow = 'hidden';
        left.style.textOverflow = 'ellipsis';
        if (item.checked) {
          const chk = document.createElement('span');
          chk.textContent = '✓';
          chk.style.color = '#60a5fa';
          left.appendChild(chk);
        }
        const lbl = document.createElement('span');
        lbl.textContent = String(item.label || '');
        left.appendChild(lbl);
        row.appendChild(left);

        if (hasSub) {
          const arr = document.createElement('span');
          arr.textContent = '▸';
          arr.style.opacity = '0.65';
          row.appendChild(arr);
        } else if (item.accelerator) {
          const acc = document.createElement('span');
          acc.textContent = String(item.accelerator);
          acc.style.opacity = '0.5';
          acc.style.fontSize = '11.5px';
          row.appendChild(acc);
        }

        if (!disabled) {
          row.addEventListener('mouseenter', () => {
            row.style.background = 'rgba(255,255,255,0.09)';
            closeSub();
            if (hasSub) {
              const r = row.getBoundingClientRect();
              openSub = buildMenuBox(item.submenu, r.right + 2, r.top - 5, onPick);
              if (activeOverlay) activeOverlay.appendChild(openSub);
            }
          });
          row.addEventListener('mouseleave', () => {
            row.style.background = 'transparent';
          });
          row.addEventListener('mousedown', (ev) => {
            ev.stopPropagation();
            if (!hasSub) {
              onPick(item.id != null ? item.id : null);
            }
          });
        }

        box.appendChild(row);
      }

      // Position clamped inside viewport
      requestAnimationFrame(() => {
        const rect = box.getBoundingClientRect();
        const px = Math.max(6, Math.min(x, window.innerWidth - rect.width - 8));
        const py = Math.max(6, Math.min(y, window.innerHeight - rect.height - 8));
        box.style.left = px + 'px';
        box.style.top = py + 'px';
      });
      return box;
    }

    window.__agyRustCloseContextMenu = () => closeMenu(null);
    window.__agyRustShowContextMenu = function (items) {
      closeMenu(null);
      if (!Array.isArray(items) || items.length === 0 || !document.body) {
        return Promise.resolve(null);
      }
      return new Promise((resolve) => {
        activeResolve = resolve;
        const overlay = document.createElement('div');
        Object.assign(overlay.style, {
          position: 'fixed',
          inset: '0',
          zIndex: '2147483646',
          background: 'transparent',
        });
        const onKey = (ev) => {
          if (ev.key === 'Escape') {
            window.removeEventListener('keydown', onKey, true);
            closeMenu(null);
          }
        };
        window.addEventListener('keydown', onKey, true);
        overlay.addEventListener('mousedown', () => {
          window.removeEventListener('keydown', onKey, true);
          closeMenu(null);
        });
        overlay.addEventListener('contextmenu', (ev) => {
          ev.preventDefault();
          window.removeEventListener('keydown', onKey, true);
          closeMenu(null);
        });

        const menuBox = buildMenuBox(items, lastX, lastY, (pickedId) => {
          window.removeEventListener('keydown', onKey, true);
          closeMenu(pickedId);
        });
        overlay.appendChild(menuBox);
        document.body.appendChild(overlay);
        activeOverlay = overlay;
      });
    };
  })();

  // Native host shortcuts: F12 DevTools, Ctrl+=/Ctrl+-/Ctrl+0 Zoom
  window.addEventListener('keydown', function (e) {
    if (e.key === 'F12') {
      e.preventDefault();
      void invoke('window:toggle-devtools');
    } else if ((e.ctrlKey || e.metaKey) && !e.altKey) {
      if (e.key === '=' || e.key === '+') {
        e.preventDefault();
        void invoke('window:zoom-in');
      } else if (e.key === '-') {
        e.preventDefault();
        void invoke('window:zoom-out');
      } else if (e.key === '0') {
        e.preventDefault();
        void invoke('window:reset-zoom');
      }
    }
  }, true);
})();
"#;
