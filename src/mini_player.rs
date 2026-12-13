use crate::ipc::{UserEvent, WindowCommand};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder};
use wry::{WebContext, WebView, WebViewBuilder};

pub const MINI_PLAYER_HTML: &str = r##"<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8" />
<title>Orbit Mini Player</title>
<style>
  * { box-sizing: border-box; margin: 0; padding: 0; }
  html, body {
    width: 100%;
    height: 100%;
    overflow: hidden;
    background: #0b0f19;
    font-family: 'Google Sans', 'Segoe UI', system-ui, -apple-system, sans-serif;
    color: #f8fafc;
    user-select: none;
    -webkit-user-select: none;
  }
  #mini {
    position: relative;
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: hidden;
    background: linear-gradient(135deg, var(--bg1, #1e293b) 0%, var(--bg2, #0f172a) 100%);
    opacity: 0;
    transform: scale(0.90);
    transition: opacity 0.24s cubic-bezier(0.22,1,0.36,1), transform 0.28s cubic-bezier(0.22,1,0.36,1), background 0.45s ease;
  }
  #mini.ready { opacity: 1; transform: scale(1); }
  #mini.closing { opacity: 0; transform: scale(0.84); transition: opacity 0.20s ease, transform 0.22s ease; }

  .cover-stage {
    position: relative;
    height: 100%;
    aspect-ratio: 1 / 1;
    max-width: 100%;
    flex-shrink: 0;
    overflow: hidden;
    background: #0b0f19;
    box-shadow: 0 0 36px rgba(0, 0, 0, 0.42);
  }
  .cover-img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
    transform: scale(1);
    filter: blur(0px) brightness(1);
    transition: filter 0.34s cubic-bezier(0.22,1,0.36,1), transform 0.38s cubic-bezier(0.22,1,0.36,1), opacity 0.3s ease;
  }
  #mini:hover .cover-img {
    filter: blur(11px) brightness(0.54) saturate(130%);
    transform: scale(1.07);
  }
  .cover-fb {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    color: rgba(255,255,255,0.55);
  }
  .cover-fb svg { width: 42%; height: 42%; }

  @keyframes nextIn  { from { transform: translateX(100%) scale(1.02); opacity: 0.35; } to { transform: translateX(0) scale(1); opacity: 1; } }
  @keyframes nextOut { from { transform: translateX(0) scale(1); opacity: 1; } to { transform: translateX(-100%) scale(0.96); opacity: 0.2; } }
  @keyframes prevIn  { from { transform: translateX(-100%) scale(1.02); opacity: 0.35; } to { transform: translateX(0) scale(1); opacity: 1; } }
  @keyframes prevOut { from { transform: translateX(0) scale(1); opacity: 1; } to { transform: translateX(100%) scale(0.96); opacity: 0.2; } }
  .anim-next-in  { animation: nextIn  0.36s cubic-bezier(0.22,1,0.36,1) forwards !important; }
  .anim-next-out { animation: nextOut 0.36s cubic-bezier(0.22,1,0.36,1) forwards !important; }
  .anim-prev-in  { animation: prevIn  0.36s cubic-bezier(0.22,1,0.36,1) forwards !important; }
  .anim-prev-out { animation: prevOut 0.36s cubic-bezier(0.22,1,0.36,1) forwards !important; }

  .top-bar {
    position: absolute;
    top: 8px;
    left: 10px;
    right: 10px;
    z-index: 6;
    display: flex;
    align-items: center;
    justify-content: space-between;
    pointer-events: none;
    opacity: 0;
    transform: translateY(-10px);
    transition: opacity 0.26s cubic-bezier(0.22,1,0.36,1), transform 0.30s cubic-bezier(0.22,1,0.36,1);
  }
  #mini:hover .top-bar { opacity: 1; transform: translateY(0); }

  .drag-btn, .close-btn {
    pointer-events: auto;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    height: 26px;
    border-radius: 999px;
    border: 1px solid rgba(255,255,255,0.20);
    background: rgba(8,12,22,0.58);
    backdrop-filter: blur(12px);
    -webkit-backdrop-filter: blur(12px);
    color: rgba(248,250,252,0.94);
    transition: background 0.16s ease, transform 0.16s ease, color 0.16s ease;
  }
  .drag-btn { width: 34px; cursor: grab; }
  .drag-btn:active { cursor: grabbing; transform: scale(0.94); }
  .drag-btn:hover { background: rgba(255,255,255,0.22); }
  .close-btn { width: 26px; cursor: pointer; }
  .close-btn:hover { background: rgba(239,68,68,0.82); color: #fff; transform: scale(1.06); }

  .body {
    position: absolute;
    inset: 0;
    z-index: 4;
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    padding: 36px 14px 12px;
    background: linear-gradient(180deg, rgba(6,9,16,0.12) 0%, rgba(6,9,16,0.38) 50%, rgba(6,9,16,0.78) 100%);
    opacity: 0;
    transform: translateY(10px);
    pointer-events: none;
    transition: opacity 0.28s cubic-bezier(0.22,1,0.36,1), transform 0.32s cubic-bezier(0.22,1,0.36,1);
  }
  #mini:hover .body { opacity: 1; transform: translateY(0); pointer-events: auto; }

  .meta { display: flex; flex-direction: column; gap: 4px; min-width: 0; margin-bottom: 10px; }
  .title {
    font-size: 15px;
    font-weight: 800;
    line-height: 1.2;
    color: var(--title-col, #93c5fd);
    text-shadow: 0 2px 10px rgba(0,0,0,0.45);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    transition: color 0.35s ease;
  }
  .artist-row { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .avatar {
    width: 19px;
    height: 19px;
    border-radius: 50%;
    object-fit: cover;
    flex-shrink: 0;
    border: 1px solid rgba(255,255,255,0.28);
    background: rgba(255,255,255,0.10);
    display: none;
  }
  .artist {
    font-size: 12px;
    font-weight: 500;
    color: rgba(241,245,249,0.88);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .controls {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    width: 100%;
    -webkit-app-region: no-drag;
  }
  .cbtn {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    border: none;
    background: rgba(255,255,255,0.09);
    color: rgba(248,250,252,0.92);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    flex-shrink: 0;
    transition: background 0.16s ease, transform 0.16s ease, color 0.16s ease, opacity 0.16s ease;
  }
  .cbtn svg { width: 14px; height: 14px; fill: currentColor; }
  .cbtn.stroke svg { fill: none; }
  .cbtn:hover { background: rgba(255,255,255,0.22); transform: scale(1.08); color: #fff; }
  .cbtn:active { transform: scale(0.92); }
  .cbtn.primary {
    width: 36px;
    height: 36px;
    background: var(--title-col, #60a5fa);
    color: #090d16;
    box-shadow: 0 6px 18px rgba(0,0,0,0.35);
  }
  .cbtn.primary svg { width: 16px; height: 16px; }
  .cbtn.active { color: var(--title-col, #60a5fa); background: rgba(255,255,255,0.16); }
  .cbtn.off { opacity: 0.54; }

  .rz { position: fixed; z-index: 20; -webkit-app-region: no-drag; }
  .rz[data-dir="North"]     { top: 0; left: 10px; right: 10px; height: 6px; cursor: ns-resize; }
  .rz[data-dir="South"]     { bottom: 0; left: 10px; right: 10px; height: 6px; cursor: ns-resize; }
  .rz[data-dir="East"]      { right: 0; top: 10px; bottom: 10px; width: 6px; cursor: ew-resize; }
  .rz[data-dir="West"]      { left: 0; top: 10px; bottom: 10px; width: 6px; cursor: ew-resize; }
  .rz[data-dir="NorthEast"] { top: 0; right: 0; width: 12px; height: 12px; cursor: nesw-resize; }
  .rz[data-dir="NorthWest"] { top: 0; left: 0; width: 12px; height: 12px; cursor: nwse-resize; }
  .rz[data-dir="SouthEast"] { bottom: 0; right: 0; width: 12px; height: 12px; cursor: nwse-resize; }
  .rz[data-dir="SouthWest"] { bottom: 0; left: 0; width: 12px; height: 12px; cursor: nesw-resize; }
</style>
</head>
<body>
<div id="mini" data-wide="0">
  <div class="cover-stage" id="stage">
    <div class="cover-fb" id="fb"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg></div>
  </div>
  <div class="top-bar">
    <button type="button" class="drag-btn" id="btn-drag" title="Переместить">
      <svg width="16" height="10" viewBox="0 0 16 10" fill="currentColor"><circle cx="3" cy="2.5" r="1.35"/><circle cx="8" cy="2.5" r="1.35"/><circle cx="13" cy="2.5" r="1.35"/><circle cx="3" cy="7.5" r="1.35"/><circle cx="8" cy="7.5" r="1.35"/><circle cx="13" cy="7.5" r="1.35"/></svg>
    </button>
    <button type="button" class="close-btn" id="btn-close" title="Закрыть мини-режим">
      <svg width="10" height="10" viewBox="0 0 10 10"><path d="M1.5 1.5l7 7M8.5 1.5l-7 7" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>
    </button>
  </div>
  <div class="body">
    <div class="meta">
      <div class="title" id="m-title">Нет трека</div>
      <div class="artist-row">
        <img class="avatar" id="m-avatar" alt="" />
        <div class="artist" id="m-artist"></div>
      </div>
    </div>
    <div class="controls">
      <button type="button" class="cbtn stroke" id="btn-shuf" title="Перемешать"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="16 3 21 3 21 8"/><line x1="4" y1="20" x2="21" y2="3"/><polyline points="21 16 21 21 16 21"/><line x1="15" y1="15" x2="21" y2="21"/><line x1="4" y1="4" x2="9" y2="9"/></svg></button>
      <button type="button" class="cbtn" id="btn-prev" title="Предыдущий"><svg viewBox="0 0 24 24"><rect x="4" y="5.5" width="2.6" height="13" rx="1.3"/><path d="M19.2 6.4c.6-.35 1.3.08 1.3.78v9.64c0 .7-.7 1.13-1.3.78l-8.4-4.82a.9.9 0 0 1 0-1.56l8.4-4.82z"/></svg></button>
      <button type="button" class="cbtn primary" id="btn-toggle" title="Пауза / Воспроизведение"><svg viewBox="0 0 24 24"><path d="M7.6 5.2c-.82-.48-1.85.11-1.85 1.06v11.48c0 .95 1.03 1.54 1.85 1.06l9.95-5.74a1.22 1.22 0 0 0 0-2.12L7.6 5.2z"/></svg></button>
      <button type="button" class="cbtn" id="btn-next" title="Следующий"><svg viewBox="0 0 24 24"><rect x="17.4" y="5.5" width="2.6" height="13" rx="1.3"/><path d="M4.8 6.4c-.6-.35-1.3.08-1.3.78v9.64c0 .7.7 1.13 1.3.78l8.4-4.82a.9.9 0 0 0 0-1.56L4.8 6.4z"/></svg></button>
      <button type="button" class="cbtn stroke" id="btn-rep" title="Повтор"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="17 2 21 6 17 10"/><path d="M3 11V9a3.5 3.5 0 0 1 3.5-3.5H21"/><polyline points="7 22 3 18 7 14"/><path d="M21 13v2a3.5 3.5 0 0 1-3.5 3.5H3"/></svg></button>
    </div>
  </div>
  <div class="rz" data-dir="North"></div><div class="rz" data-dir="South"></div>
  <div class="rz" data-dir="East"></div><div class="rz" data-dir="West"></div>
  <div class="rz" data-dir="NorthEast"></div><div class="rz" data-dir="NorthWest"></div>
  <div class="rz" data-dir="SouthEast"></div><div class="rz" data-dir="SouthWest"></div>
</div>
<script>
(function () {
  const mini = document.getElementById('mini');
  const stage = document.getElementById('stage');
  const fb = document.getElementById('fb');
  const PLAY_SVG = '<svg viewBox="0 0 24 24"><path d="M7.6 5.2c-.82-.48-1.85.11-1.85 1.06v11.48c0 .95 1.03 1.54 1.85 1.06l9.95-5.74a1.22 1.22 0 0 0 0-2.12L7.6 5.2z"/></svg>';
  const PAUSE_SVG = '<svg viewBox="0 0 24 24"><rect x="6" y="4.8" width="4.4" height="14.4" rx="2.2"/><rect x="13.6" y="4.8" width="4.4" height="14.4" rx="2.2"/></svg>';
  const REP_SVG = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="17 2 21 6 17 10"/><path d="M3 11V9a3.5 3.5 0 0 1 3.5-3.5H21"/><polyline points="7 22 3 18 7 14"/><path d="M21 13v2a3.5 3.5 0 0 1-3.5 3.5H3"/></svg>';
  const REP1_SVG = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="17 2 21 6 17 10"/><path d="M3 11V9a3.5 3.5 0 0 1 3.5-3.5H21"/><polyline points="7 22 3 18 7 14"/><path d="M21 13v2a3.5 3.5 0 0 1-3.5 3.5H3"/><text x="12" y="15.2" text-anchor="middle" fill="currentColor" stroke="none" font-size="9.5" font-weight="800" font-family="system-ui,sans-serif">1</text></svg>';

  const post = (msg) => {
    try {
      if (window.__wry_ipc && typeof window.__wry_ipc.postMessage === 'function') window.__wry_ipc.postMessage(msg);
      else if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === 'function') window.chrome.webview.postMessage(msg);
      else if (window.ipc && typeof window.ipc.postMessage === 'function') window.ipc.postMessage(msg);
      else if (window.__qusaElectronMiniSend) window.__qusaElectronMiniSend(msg);
    } catch {}
  };

  const syncLayout = () => {
    const w = window.innerWidth || 216;
    const h = window.innerHeight || 216;
    mini.style.setProperty('--mini-h', h + 'px');
    mini.setAttribute('data-wide', w > h * 1.16 ? '1' : '0');
  };
  window.addEventListener('resize', syncLayout);
  syncLayout();
  requestAnimationFrame(() => mini.classList.add('ready'));

  let lastTrackKey = '';
  let lastCover = '';
  let swipeDir = 'next';
  let currentCoverImg = null;
  let coverCleanupTimer = null;

  document.getElementById('btn-drag').addEventListener('mousedown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    post('drag');
  });
  document.getElementById('btn-close').addEventListener('click', (e) => {
    e.preventDefault();
    e.stopPropagation();
    mini.classList.add('closing');
    setTimeout(() => post('close'), 190);
  });
  document.querySelectorAll('.rz').forEach((el) => {
    el.addEventListener('mousedown', (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      e.stopPropagation();
      post('resize:' + el.getAttribute('data-dir'));
    });
  });

  const bindBtn = (id, act) => {
    document.getElementById(id).addEventListener('click', (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (act === 'prev') swipeDir = 'prev';
      else if (act === 'next') swipeDir = 'next';
      post('ctrl:' + act);
    });
  };
  bindBtn('btn-shuf', 'shuffle');
  bindBtn('btn-prev', 'prev');
  bindBtn('btn-toggle', 'toggle');
  bindBtn('btn-next', 'next');
  bindBtn('btn-rep', 'repeat');

  window.__applyMiniState = (st) => {
    if (!st || typeof st !== 'object') return;
    mini.classList.remove('closing');
    mini.classList.add('ready');
    if (st.titleColor) mini.style.setProperty('--title-col', st.titleColor);
    if (st.bg1) mini.style.setProperty('--bg1', st.bg1);
    if (st.bg2) mini.style.setProperty('--bg2', st.bg2);
    if (st.swipeDir === 'prev' || st.swipeDir === 'next') swipeDir = st.swipeDir;

    document.getElementById('m-title').textContent = st.title || 'Нет трека';
    document.getElementById('m-artist').textContent = st.artist || 'Неизвестный исполнитель';
    const av = document.getElementById('m-avatar');
    av.referrerPolicy = 'no-referrer';
    const avSrc = st.artistAvatar || st.thumb || '';
    if (avSrc) {
      if (av.getAttribute('src') !== avSrc) av.src = avSrc;
      av.style.display = 'block';
    } else {
      av.style.display = 'none';
    }

    document.getElementById('btn-toggle').innerHTML = st.playing ? PAUSE_SVG : PLAY_SVG;
    const sh = document.getElementById('btn-shuf');
    sh.classList.toggle('active', Boolean(st.shuffle));
    sh.classList.toggle('off', !st.shuffle);
    sh.style.display = st.isInternal ? 'inline-flex' : 'none';
    const rp = document.getElementById('btn-rep');
    const repM = st.repeatMode || 'ALL';
    rp.innerHTML = repM === 'ONE' ? REP1_SVG : REP_SVG;
    rp.classList.toggle('active', repM !== 'OFF');
    rp.classList.toggle('off', repM === 'OFF');
    rp.style.display = st.isInternal ? 'inline-flex' : 'none';

    const tk = (st.artist || '') + '|' + (st.title || '');
    const isNew = tk !== lastTrackKey && lastTrackKey !== '';
    lastTrackKey = tk;
    const src = st.thumb || '';
    if (!src) {
      if (coverCleanupTimer) { clearTimeout(coverCleanupTimer); coverCleanupTimer = null; }
      stage.querySelectorAll('img.cover-img').forEach((im) => im.remove());
      currentCoverImg = null;
      fb.style.display = 'flex';
      lastCover = '';
    } else if (src !== lastCover || isNew || !currentCoverImg || !currentCoverImg.isConnected) {
      lastCover = src;
      fb.style.display = 'none';
      if (coverCleanupTimer) { clearTimeout(coverCleanupTimer); coverCleanupTimer = null; }
      if (!isNew && currentCoverImg && currentCoverImg.isConnected) {
        stage.querySelectorAll('img.cover-img').forEach((im) => { if (im !== currentCoverImg) im.remove(); });
        currentCoverImg.referrerPolicy = 'no-referrer';
        if (currentCoverImg.src !== src) currentCoverImg.src = src;
      } else {
        const prevImg = (currentCoverImg && currentCoverImg.isConnected)
          ? currentCoverImg
          : stage.querySelector('img.cover-img:last-of-type');
        stage.querySelectorAll('img.cover-img').forEach((im) => { if (im !== prevImg) im.remove(); });
        const nextImg = document.createElement('img');
        nextImg.className = 'cover-img';
        nextImg.referrerPolicy = 'no-referrer';
        nextImg.src = src;
        nextImg.alt = '';
        currentCoverImg = nextImg;
        if (isNew && prevImg) {
          const dir = swipeDir === 'prev' ? 'prev' : 'next';
          swipeDir = 'next';
          prevImg.classList.remove('anim-next-in', 'anim-prev-in');
          prevImg.classList.add(dir === 'prev' ? 'anim-prev-out' : 'anim-next-out');
          nextImg.classList.add(dir === 'prev' ? 'anim-prev-in' : 'anim-next-in');
          stage.appendChild(nextImg);
          coverCleanupTimer = setTimeout(() => {
            coverCleanupTimer = null;
            stage.querySelectorAll('img.cover-img').forEach((im) => { if (im !== currentCoverImg) im.remove(); });
            if (currentCoverImg) currentCoverImg.classList.remove('anim-next-in', 'anim-prev-in');
          }, 390);
        } else {
          if (prevImg) prevImg.remove();
          stage.appendChild(nextImg);
        }
      }
    }
  };
  post('ready');
})();
</script>
</body>
</html>"##;

pub fn create_mini_player_window(
    target: &EventLoopWindowTarget<UserEvent>,
    web_context: &mut WebContext,
    proxy: EventLoopProxy<UserEvent>,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    browser_args: &str,
) -> Option<(Window, WebView)> {
    let w = width.clamp(150, 620) as f64;
    let h = height.clamp(150, 460) as f64;
    let mut wb = WindowBuilder::new()
        .with_title("Orbit Mini Player")
        .with_decorations(false)
        .with_always_on_top(true)
        .with_resizable(true)
        .with_inner_size(LogicalSize::new(w, h))
        .with_min_inner_size(LogicalSize::new(150.0, 150.0))
        .with_max_inner_size(LogicalSize::new(620.0, 460.0))
        .with_position(PhysicalPosition::new(x.max(0), y.max(0)));

    #[cfg(windows)]
    {
        use tao::platform::windows::WindowBuilderExtWindows;
        wb = wb.with_skip_taskbar(true);
    }

    let win = wb.build(target).ok()?;

    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        use windows_sys::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_ROUND,
        };
        let hwnd = win.hwnd() as *mut core::ffi::c_void;
        let dark: i32 = 1;
        let corner: u32 = DWMWCP_ROUND as u32;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                &dark as *const i32 as *const core::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &corner as *const u32 as *const core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }

    let ipc_proxy = proxy.clone();
    let mut wvb = WebViewBuilder::new_with_web_context(web_context)
        .with_background_color((11, 15, 25, 255))
        .with_html(MINI_PLAYER_HTML)
        .with_ipc_handler(move |req| {
            let body = req.body().trim();
            if body == "ready" {
                let _ = ipc_proxy.send_event(UserEvent::WindowCmd(WindowCommand::MiniPlayerReady));
            } else if body == "drag" {
                let _ = ipc_proxy.send_event(UserEvent::WindowCmd(WindowCommand::MiniPlayerStartDrag));
            } else if body == "close" {
                let _ = ipc_proxy.send_event(UserEvent::WindowCmd(WindowCommand::MiniPlayerClosedByUser));
            } else if let Some(dir) = body.strip_prefix("resize:") {
                let _ = ipc_proxy.send_event(UserEvent::WindowCmd(WindowCommand::MiniPlayerStartResize(
                    dir.to_string(),
                )));
            } else if let Some(act) = body.strip_prefix("ctrl:") {
                let _ = ipc_proxy.send_event(UserEvent::WindowCmd(WindowCommand::MiniPlayerControl(
                    act.to_string(),
                )));
            }
        });

    #[cfg(windows)]
    {
        use wry::WebViewBuilderExtWindows;
        if !browser_args.is_empty() {
            wvb = wvb.with_additional_browser_args(browser_args);
        }
    }

    match wvb.build(&win) {
        Ok(wv) => Some((win, wv)),
        Err(err) => {
            eprintln!("[mini-player] WebView2 build failed: {err:?}");
            win.set_visible(false);
            None
        }
    }
}
