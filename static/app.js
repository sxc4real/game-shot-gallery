"use strict";

/* ---------------- 基础 ---------------- */
const $ = (sel) => document.querySelector(sel);
const view = $("#view");
const lightboxEl = $("#lightbox");
const settingsEl = $("#settings");

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => (
  { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const enc = encodeURIComponent;
const fileName = (p) => String(p).split(/[\\/]/).pop();

async function api(url, opts) {
  const r = await fetch(url, opts);
  if (!r.ok) {
    let msg = `HTTP ${r.status}`;
    try { const j = await r.json(); if (j.error) msg = j.error; } catch (e) { /* ignore */ }
    throw new Error(msg);
  }
  return r.json();
}
const post = (url, body) => api(url, {
  method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body || {})
});

function humanSize(n) {
  if (n == null) return "—";
  if (n < 1024) return n + " B";
  const u = ["KB", "MB", "GB"]; let i = -1;
  do { n /= 1024; i++; } while (n >= 1024 && i < u.length - 1);
  return n.toFixed(1) + " " + u[i];
}

/* ---------------- 状态与全局缓存 ---------------- */
let settings = { roots: [], sgdb_key: "", tray_on_close: false };
const homeState = {
  favOnly: false,
  mode: localStorage.getItem("gsg-home-mode") || "sphere", // "sphere" | "grid"
  search: "",
  sort: "recent", // "recent" | "count" | "name"
};
const savedCols = parseInt(localStorage.getItem("gsg-grid-cols") || "3", 10);
const gridState = {
  cols: (savedCols >= 1 && savedCols <= 5) ? savedCols : 3,
};
const gameState = { name: "", sort: "time", favOnly: false };
let currentRoute = "home";
let shots = [];                      // 当前视图截图列表
let cachedGames = null;              // 缓存游戏列表，返回主页零延迟秒开
const globalSpriteCache = new Map(); // 全局封面离屏精灵与主色缓存
let returningGame = "";              // 记录刚退出的游戏名，用于封面球 / 平铺网格反向归位动画
let leavingDetail = false;           // 退场过渡锁定，防重复触发
let switchingView = false;           // 视图切换锁定
let stopGridPreload = null;          // 平铺模式下后台主色提取取消器
let lbState = null;                  // {list, idx}
let lbDirty = false;                 // 灯箱里动过收藏或删除
let lbWheelLock = 0;                 // 灯箱滚轮防抖时间戳
let scanWasRunning = false;
let coverWasRunning = false;
let pollTimers = [];
let sphereCtl = null;                // 首页封面球控制器
let dotFieldCtl = null;              // 平铺 / 详情页交互点阵背景

function dotFieldShouldShow() {
  if (currentRoute === "game") return true;
  if (currentRoute !== "home") return false;
  return homeState.favOnly || homeState.mode === "grid";
}

function syncDotField() {
  if (dotFieldCtl) dotFieldCtl.setActive(dotFieldShouldShow());
}

/* 全局离屏背景贴图缓存（避免每次从平铺模式切回封面球时重复计算微点阵） */
const sharedBgCanvas = document.createElement("canvas");
const sharedBgCtx = sharedBgCanvas.getContext("2d", { alpha: false });
let sharedBgW = 0, sharedBgH = 0;

function ensureSharedBg(W, H) {
  if (sharedBgW === W && sharedBgH === H && W > 0 && H > 0) return sharedBgCanvas;
  sharedBgW = W;
  sharedBgH = H;
  sharedBgCanvas.width = Math.max(1, W);
  sharedBgCanvas.height = Math.max(1, H);
  const grad = sharedBgCtx.createRadialGradient(W / 2, H * 0.45, 0, W / 2, H * 0.45, Math.max(W, H) * 0.65);
  grad.addColorStop(0, "#10141f");
  grad.addColorStop(0.55, "#080a0f");
  grad.addColorStop(1, "#050608");
  sharedBgCtx.fillStyle = grad;
  sharedBgCtx.fillRect(0, 0, W, H);

  sharedBgCtx.fillStyle = "rgba(255, 255, 255, 0.045)";
  const maxDist = Math.max(W, H) * 0.54;
  for (let gx = 14; gx < W; gx += 28) {
    for (let gy = 14; gy < H; gy += 28) {
      if (Math.hypot(gx - W / 2, gy - H / 2) < maxDist) {
        sharedBgCtx.fillRect(gx, gy, 1.2, 1.2);
      }
    }
  }
  return sharedBgCanvas;
}

/* ---------------- 动态氛围背景色同步 ---------------- */
function setAmbientRgb(rgb) {
  const [r, g, b] = rgb || [59, 130, 246];
  const rootStyle = document.documentElement.style;
  rootStyle.setProperty("--ar", String(r));
  rootStyle.setProperty("--ag", String(g));
  rootStyle.setProperty("--ab", String(b));
}

/* ---------------- 左上角按钮状态同步 ---------------- */
function syncTopLeftButtons() {
  const isDetailOrFav = currentRoute === "game" || (currentRoute === "home" && homeState.favOnly);
  const backBtn = $("#btn-back");
  const modeBtn = $("#btn-view-mode");

  backBtn.classList.toggle("hidden", !isDetailOrFav);
  modeBtn.classList.toggle("hidden", isDetailOrFav);

  if (!isDetailOrFav) {
    const isGrid = homeState.mode === "grid";
    $("#icon-mode-grid").classList.toggle("hidden", isGrid);
    $("#icon-mode-sphere").classList.toggle("hidden", !isGrid);
    modeBtn.title = isGrid ? "切换为 3D 封面球" : "平铺显示全部游戏";
  }
}

/* ---------------- 路由与退场过渡 ---------------- */
function destroySphere() {
  if (sphereCtl) { sphereCtl.destroy(); sphereCtl = null; }
}

/* 隐藏视口外的离屏卡片，防止容器缩放退场时 WebView2 光栅化几十张离屏大图 */
function hideOffscreenItems(container, selector) {
  if (!container) return;
  const vh = window.innerHeight;
  container.querySelectorAll(selector).forEach((el) => {
    const r = el.getBoundingClientRect();
    if (r.bottom < -40 || r.top > vh + 40) {
      el.style.visibility = "hidden";
    }
  });
}

/* 二级截图页 / 收藏页平滑缩小退场，再切回首页（支持 3D 球或平铺网格） */
function exitDetailToHome() {
  if (leavingDetail || lbState || lbClosing) return;
  const detailEl = view.querySelector(".detail-root");
  const targetGame = currentRoute === "game" ? gameState.name : "";

  const go = () => {
    leavingDetail = false;
    returningGame = targetGame;
    if (currentRoute === "home" && homeState.favOnly) {
      homeState.favOnly = false;
      renderHomePage();
    } else {
      location.hash = "#/";
    }
  };

  if (!detailEl || REDUCED) { go(); return; }
  leavingDetail = true;
  $("#btn-back").classList.add("hidden");
  hideOffscreenItems(detailEl, ".tile");
  detailEl.classList.add("leaving");
  setTimeout(go, 220);
}

/* 首页：3D 封面球 <-> Steam 平铺网格 丝滑切换（含平铺卡片向中心聚拢收起动画） */
function toggleHomeViewMode() {
  if (currentRoute !== "home" || homeState.favOnly || switchingView) return;
  if (stopGridPreload) { stopGridPreload(); stopGridPreload = null; }

  const nextMode = homeState.mode === "grid" ? "sphere" : "grid";
  homeState.mode = nextMode;
  localStorage.setItem("gsg-home-mode", nextMode);
  syncTopLeftButtons();
  setAmbientRgb(null);

  if (REDUCED) {
    destroySphere();
    renderHomePage();
    return;
  }

  switchingView = true;
  const stage = $("#sphere-stage");
  const libRoot = view.querySelector(".lib-root");

  if (nextMode === "grid" && stage) {
    stage.classList.add("leaving");
    setTimeout(() => {
      switchingView = false;
      destroySphere();
      renderHomePage();
    }, 380);
  } else if (nextMode === "sphere" && libRoot) {
    const cx = window.innerWidth / 2;
    const cy = window.innerHeight / 2;
    const vh = window.innerHeight;
    const maxDist = Math.max(cx, cy) || 1;

    libRoot.querySelectorAll(".game-card").forEach((card) => {
      const r = card.getBoundingClientRect();
      if (r.bottom < -40 || r.top > vh + 40) {
        card.style.visibility = "hidden";
        return;
      }
      const cardCx = r.left + r.width / 2;
      const cardCy = r.top + r.height / 2;
      const dx = (cx - cardCx) * 0.34;
      const dy = (cy - cardCy) * 0.34;
      const delay = Math.min(28, Math.round((Math.hypot(cardCx - cx, cardCy - cy) / maxDist) * 28));
      card.style.setProperty("--collapse-dx", `${dx.toFixed(1)}px`);
      card.style.setProperty("--collapse-dy", `${dy.toFixed(1)}px`);
      card.style.willChange = "transform, opacity";
      card.style.animation = `card-collapse 0.36s cubic-bezier(0.45, 0.05, 0.55, 0.95) ${delay}ms forwards`;
    });

    libRoot.classList.add("collapsing");
    setTimeout(() => {
      switchingView = false;
      renderHomePage(true);
    }, 400);
  } else {
    switchingView = false;
    destroySphere();
    renderHomePage();
  }
}

function route() {
  leavingDetail = false;
  switchingView = false;
  if (stopGridPreload) { stopGridPreload(); stopGridPreload = null; }
  closeLightbox();
  destroySphere();
  const m = location.hash.match(/^#\/game\/(.+)$/);
  if (m) {
    currentRoute = "game";
    gameState.name = decodeURIComponent(m[1]);
    renderGamePage();
  } else {
    currentRoute = "home";
    renderHomePage();
  }
  syncTopLeftButtons();
  syncDotField();
}
window.addEventListener("hashchange", route);

function refreshCurrentView() { route(); }

/* ---------------- FLIP 封面飞入/飞出动画代理 ---------------- */
function flyCoverToAlbum(cardEl, game) {
  if (stopGridPreload) { stopGridPreload(); stopGridPreload = null; }
  const rect = cardEl.getBoundingClientRect();
  const imgEl = cardEl.querySelector("img");
  const proxy = document.createElement("div");
  proxy.className = "cover-fly-proxy";
  proxy.style.left = `${rect.left}px`;
  proxy.style.top = `${rect.top}px`;
  proxy.style.width = `${rect.width}px`;
  proxy.style.height = `${rect.height}px`;
  if (imgEl && imgEl.complete && imgEl.naturalWidth > 0) {
    const clone = document.createElement("img");
    clone.src = imgEl.src;
    proxy.appendChild(clone);
  }
  document.body.appendChild(proxy);

  const libRoot = view.querySelector(".lib-root");
  if (libRoot) {
    hideOffscreenItems(libRoot, ".game-card");
    libRoot.classList.add("leaving");
  }

  const targetH = Math.min(window.innerHeight * 0.62, 560);
  const targetW = targetH * (2 / 3);
  const dx = (window.innerWidth / 2 - targetW / 2) - rect.left;
  const dy = (window.innerHeight / 2 - targetH / 2) - rect.top;
  const scale = targetW / Math.max(1, rect.width);

  requestAnimationFrame(() => {
    proxy.style.transition =
      "transform 0.4s cubic-bezier(0.22, 1, 0.36, 1), opacity 0.16s ease 0.26s";
    proxy.style.transformOrigin = "top left";
    proxy.style.transform = `translate3d(${dx.toFixed(1)}px, ${dy.toFixed(1)}px, 0) scale(${scale.toFixed(4)})`;
    proxy.style.opacity = "0";
  });

  setTimeout(() => {
    location.hash = "#/game/" + enc(game.name);
  }, 280);
  setTimeout(() => {
    proxy.remove();
  }, 440);
}

function flyCoverBackToGrid(gameName) {
  const cardEl = [...view.querySelectorAll(".game-card")].find((el) => el.dataset.game === gameName);
  if (!cardEl || REDUCED) return;
  cardEl.classList.add("is-return-target");
  cardEl.style.opacity = "0";

  // 1. 修正滚动位置：若目标位于首屏上部则直接回顶；若被悬浮顶栏遮挡或超出视口则居中对齐
  if (cardEl.offsetTop < window.innerHeight * 0.65) {
    if (window.scrollY !== 0) window.scrollTo({ top: 0, behavior: "instant" });
  } else {
    const pre = cardEl.getBoundingClientRect();
    if (pre.top < 96 || pre.bottom > window.innerHeight - 20) {
      cardEl.scrollIntoView({ block: "center", behavior: "instant" });
    }
  }

  const target = cardEl.getBoundingClientRect();
  if (target.width <= 0) {
    cardEl.style.opacity = "";
    return;
  }

  // 2. 根据目标高度微调起点，避免第一行卡片从过低的屏幕正中硬切上窜
  const startH = Math.min(window.innerHeight * 0.5, 460);
  const startW = startH * (2 / 3);
  const centerTop = window.innerHeight / 2 - startH / 2;
  const startLeft = window.innerWidth / 2 - startW / 2;
  const startTop = target.top < centerTop
    ? centerTop - (centerTop - target.top) * 0.35
    : centerTop;

  const proxy = document.createElement("div");
  proxy.className = "cover-fly-proxy";
  proxy.style.left = `${startLeft}px`;
  proxy.style.top = `${startTop}px`;
  proxy.style.width = `${startW}px`;
  proxy.style.height = `${startH}px`;
  proxy.style.transformOrigin = "top left";
  proxy.style.opacity = "0";
  proxy.style.transform = "translate3d(0, 0, 0) scale(1.06)";

  const imgEl = cardEl.querySelector("img");
  if (imgEl && imgEl.src) {
    const clone = document.createElement("img");
    clone.src = imgEl.src;
    proxy.appendChild(clone);
  }
  document.body.appendChild(proxy);
  void proxy.offsetWidth;

  const dx = target.left - startLeft;
  const dy = target.top - startTop;
  const scale = target.width / startW;

  // 3. 代理封面先快速显影并向目标网格平滑收拢，末尾与真实卡片交叉溶解
  requestAnimationFrame(() => {
    proxy.style.transition =
      "transform 0.44s cubic-bezier(0.16, 1, 0.3, 1), opacity 0.1s ease";
    proxy.style.transform = `translate3d(${dx.toFixed(1)}px, ${dy.toFixed(1)}px, 0) scale(${scale.toFixed(4)})`;
    proxy.style.opacity = "1";

    setTimeout(() => {
      cardEl.style.opacity = "1";
      proxy.style.transition =
        "transform 0.44s cubic-bezier(0.16, 1, 0.3, 1), opacity 0.16s ease";
      proxy.style.opacity = "0";
    }, 280);
  });

  setTimeout(() => {
    proxy.remove();
    cardEl.style.opacity = "";
    // 保留 is-return-target，避免移除类后重新触发周围卡片的 card-return-fade
  }, 460);
}

/* ---------------- 首页渲染入口（3D 封面球 / Steam 平铺网格） ---------------- */
const REDUCED = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
const easeOutCubic = (t) => 1 - Math.pow(1 - t, 3);
const easeInOutCubic = (t) => (t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2);

/* 3x3 行主序矩阵：屏幕空间增量左乘当前朝向，保证任意角度下拖拽方向都跟手 */
function mat3Mul(a, b) {
  return [
    a[0] * b[0] + a[1] * b[3] + a[2] * b[6],
    a[0] * b[1] + a[1] * b[4] + a[2] * b[7],
    a[0] * b[2] + a[1] * b[5] + a[2] * b[8],
    a[3] * b[0] + a[4] * b[3] + a[5] * b[6],
    a[3] * b[1] + a[4] * b[4] + a[5] * b[7],
    a[3] * b[2] + a[4] * b[5] + a[5] * b[8],
    a[6] * b[0] + a[7] * b[3] + a[8] * b[6],
    a[6] * b[1] + a[7] * b[4] + a[8] * b[7],
    a[6] * b[2] + a[7] * b[5] + a[8] * b[8],
  ];
}
function mat3RotX(a) {
  const c = Math.cos(a), s = Math.sin(a);
  return [1, 0, 0, 0, c, -s, 0, s, c];
}
function mat3RotY(a) {
  const c = Math.cos(a), s = Math.sin(a);
  return [c, 0, s, 0, 1, 0, -s, 0, c];
}

function renderHomePage(fromGridSwitch = false) {
  syncTopLeftButtons();
  syncDotField();
  if (homeState.favOnly) { renderFavHome(); return; }

  const renderByMode = (games) => {
    if (!settings.roots.length) { renderNoRoots(); return; }
    if (!games.length) {
      glassEmpty("还没扫到截图",
        `确认根目录正确后，点右上角 ⚙ 里的「重新扫描」。<br>抓取官方封面也需要在设置里填一次 SteamGridDB API Key。`,
        `<button class="btn" id="btn-rescan-empty">重新扫描</button>`);
      $("#btn-rescan-empty").onclick = () => triggerScan();
      return;
    }
    if (homeState.mode === "grid") {
      buildGameGrid(games);
    } else {
      try { sphereCtl = buildSphere(games, fromGridSwitch); }
      catch (err) {
        view.innerHTML = `<div class="empty"><div class="big">封面球初始化失败</div>
          <p style="text-align:left;max-width:720px;margin:0 auto;white-space:pre-wrap">${esc(err.stack || err.message)}</p></div>`;
      }
    }
  };

  if (cachedGames && cachedGames.length && settings.roots.length) {
    renderByMode(cachedGames);
    api("/api/games").then((d) => { if (d && d.games) cachedGames = d.games; }).catch(() => {});
    return;
  }

  view.innerHTML = `<div class="empty" style="padding-top:40vh"><div class="big">加载中…</div></div>`;
  api("/api/games").then((d) => {
    if (currentRoute !== "home" || homeState.favOnly) return;
    cachedGames = d.games || [];
    renderByMode(cachedGames);
  }).catch((e) => {
    view.innerHTML = `<div class="empty"><div class="big">加载失败</div><p>${esc(e.message)}</p></div>`;
  });
}

/* ---------------- Steam 风格平铺游戏库视图 ---------------- */
function buildGameGrid(games) {
  const backFrom = returningGame;
  returningGame = "";

  let preloadCancelled = false;
  const preloadTimer = setTimeout(() => {
    let idx = 0;
    function step() {
      if (preloadCancelled || idx >= games.length) return;
      getOrLoadCoverSprite(games[idx++]);
      setTimeout(step, 35);
    }
    step();
  }, 450);
  stopGridPreload = () => {
    preloadCancelled = true;
    clearTimeout(preloadTimer);
  };

  view.innerHTML = `
    <div class="lib-root${backFrom ? " returning" : ""}">
      <div class="lib-header">
        <div class="lib-title-group">
          <span class="lib-title">游戏库</span>
          <span class="lib-badge" id="lib-count">${games.length} 款游戏</span>
        </div>
        <div class="lib-tools">
          <div class="search-box">
            <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <circle cx="11" cy="11" r="8"></circle>
              <line x1="21" y1="21" x2="16.65" y2="16.65"></line>
            </svg>
            <input type="search" id="lib-search-input" value="${esc(homeState.search)}" placeholder="搜索游戏名称… ( / )">
            <button type="button" class="search-clear ${homeState.search ? "" : "hidden"}" id="btn-lib-clear" title="清空">×</button>
          </div>
          <div class="seg" id="lib-sort">
            <button data-v="recent" class="${homeState.sort === "recent" ? "on" : ""}">最近</button>
            <button data-v="count" class="${homeState.sort === "count" ? "on" : ""}">数量</button>
            <button data-v="name" class="${homeState.sort === "name" ? "on" : ""}">名称</button>
          </div>
        </div>
      </div>
      <div class="lib-grid" id="lib-grid"></div>
    </div>`;

  const gridEl = $("#lib-grid");
  const countEl = $("#lib-count");
  const searchInput = $("#lib-search-input");
  const clearBtn = $("#btn-lib-clear");

  gridEl.addEventListener("mouseleave", () => setAmbientRgb(null));

  function renderCards() {
    const q = homeState.search.trim().toLowerCase();
    let list = games.filter((g) => !q || g.name.toLowerCase().includes(q));

    if (homeState.sort === "count") {
      list.sort((a, b) => (b.count || 0) - (a.count || 0));
    } else if (homeState.sort === "name") {
      list.sort((a, b) => a.name.localeCompare(b.name, "zh-CN"));
    } else {
      list.sort((a, b) => String(b.last_at || "").localeCompare(String(a.last_at || "")));
    }

    countEl.textContent = q ? `匹配 ${list.length} / ${games.length} 款` : `${games.length} 款游戏`;

    if (!list.length) {
      gridEl.style.display = "block";
      gridEl.innerHTML = `<div class="empty-glass static"><div class="glass-card empty-card">
        <span class="glow-badge">无匹配结果</span>
        <div class="empty-title">没有找到 “${esc(homeState.search)}”</div>
        <p>试试更换关键词，或清空搜索框查看全部游戏。</p>
        <button type="button" class="btn soft" id="btn-reset-search">清空搜索</button>
      </div></div>`;
      const resetBtn = $("#btn-reset-search");
      if (resetBtn) resetBtn.onclick = () => {
        homeState.search = "";
        searchInput.value = "";
        clearBtn.classList.add("hidden");
        renderCards();
      };
      return;
    }

    gridEl.style.display = "grid";
    gridEl.innerHTML = list.map((g, i) => {
      const initChar = [...(g.name || "?")][0] || "?";
      const coverUrl = "/cover?game=" + enc(g.name) + "&t=" + (g.cover_t || 0);
      const isReturnTarget = backFrom && !REDUCED && g.name === backFrom;
      return `
        <div class="game-card${isReturnTarget ? " is-return-target" : ""}" data-game="${esc(g.name)}" style="--i:${i}${isReturnTarget ? "; opacity:0" : ""}">
          <div class="game-card-fallback">
            <span class="init">${esc(initChar)}</span>
            <span class="fname">${esc(g.name)}</span>
          </div>
          <img loading="lazy" src="${coverUrl}" alt="${esc(g.name)}" onerror="this.style.display='none'">
          <div class="game-card-overlay">
            <div class="game-card-name">${esc(g.name)}</div>
            <span class="game-card-pill">${g.count || 0} 张截图</span>
          </div>
        </div>`;
    }).join("");

    gridEl.querySelectorAll(".game-card").forEach((card) => {
      card.addEventListener("mouseenter", () => {
        const gObj = games.find((x) => x.name === card.dataset.game);
        if (!gObj) return;
        const cached = getOrLoadCoverSprite(gObj, () => {
          if (card.matches(":hover") && cached.rgb) setAmbientRgb(cached.rgb);
        });
        if (cached && cached.ready && cached.rgb) setAmbientRgb(cached.rgb);
      });

      card.addEventListener("click", () => {
        const gName = card.dataset.game;
        const gObj = games.find((x) => x.name === gName) || { name: gName };
        if (REDUCED) {
          location.hash = "#/game/" + enc(gName);
        } else {
          flyCoverToAlbum(card, gObj);
        }
      });
    });
  }

  searchInput.addEventListener("input", () => {
    homeState.search = searchInput.value;
    clearBtn.classList.toggle("hidden", !homeState.search);
    renderCards();
  });

  clearBtn.addEventListener("click", () => {
    homeState.search = "";
    searchInput.value = "";
    clearBtn.classList.add("hidden");
    searchInput.focus();
    renderCards();
  });

  $("#lib-sort").querySelectorAll("button").forEach((btn) => {
    btn.onclick = () => {
      homeState.sort = btn.dataset.v;
      $("#lib-sort").querySelectorAll("button").forEach((b) => b.classList.toggle("on", b === btn));
      renderCards();
    };
  });

  renderCards();

  if (backFrom) {
    requestAnimationFrame(() => flyCoverBackToGrid(backFrom));
  }
}

/* 空状态玻璃卡片 */
function glassEmpty(title, desc, btnHtml) {
  view.innerHTML = `<div class="empty-glass"><div class="glass-card empty-card">
    <span class="glow-badge">开始使用</span>
    <div class="empty-title">${esc(title)}</div>
    <p>${desc}</p>${btnHtml || ""}</div></div>`;
}

function renderNoRoots() {
  glassEmpty("还没有配置截图文件夹",
    `点右上角 ⚙ 或下方按钮，添加你的截图根目录<br>（根目录下每个子文件夹 = 一个游戏）。`,
    `<button class="btn btn-primary" id="btn-first-setup">打开设置</button>`);
  $("#btn-first-setup").onclick = () => openSettings();
}

function renderFavHome() {
  syncTopLeftButtons();
  syncDotField();
  view.innerHTML = `<div class="empty" style="padding-top:40vh"><div class="big">加载中…</div></div>`;
  api("/api/favorites").then((d) => {
    shots = d.shots;
    renderShotGrid(shots, "全部收藏", `${shots.length} 张`, true);
  }).catch((e) => {
    glassEmpty("加载失败", esc(e.message), "");
  });
}

const SPHERE_DEBUG = location.search.includes("e2e");

/* 居中裁 2:3 绘到固定 240×360 离屏画布，并把 1px 半透明白边一并烘焙 */
function bakeCoverSprite(img, gameName, isError) {
  const cv = document.createElement("canvas");
  cv.width = 240; cv.height = 360;
  const c = cv.getContext("2d");
  if (img && !isError && img.naturalWidth > 0) {
    const sw = img.naturalWidth, sh = img.naturalHeight, target = 2 / 3;
    let sx, sy, cw, ch;
    if (sw / sh > target) { ch = sh; cw = sh * target; sx = (sw - cw) / 2; sy = 0; }
    else { cw = sw; ch = sw / target; sx = 0; sy = (sh - ch) / 2; }
    c.drawImage(img, sx, sy, cw, ch, 0, 0, 240, 360);
  } else {
    c.fillStyle = "#12151e"; c.fillRect(0, 0, 240, 360);
    if (isError) {
      c.fillStyle = "#2c3342";
      c.font = '700 96px "Segoe UI", "Microsoft YaHei", sans-serif';
      c.textAlign = "center"; c.textBaseline = "middle";
      c.fillText([...(gameName || "?")][0] || "?", 120, 180);
    }
  }
  c.strokeStyle = "rgba(255,255,255,0.16)";
  c.lineWidth = 1;
  c.strokeRect(0.5, 0.5, 239, 359);
  return cv;
}

/* 从离屏精灵图中采样提取高饱和主色调 [r, g, b] */
function extractDominantRgb(spriteCanvas) {
  try {
    const c = document.createElement("canvas");
    c.width = 8; c.height = 12;
    const cx = c.getContext("2d", { willReadFrequently: true });
    cx.drawImage(spriteCanvas, 0, 0, 8, 12);
    const d = cx.getImageData(0, 0, 8, 12).data;
    let r = 0, g = 0, b = 0, total = 0;
    for (let i = 0; i < d.length; i += 4) {
      const mx = Math.max(d[i], d[i + 1], d[i + 2]);
      const mn = Math.min(d[i], d[i + 1], d[i + 2]);
      if (mx < 36 || mn > 224) continue;
      const w = 1 + (mx - mn) / 96;
      r += d[i] * w; g += d[i + 1] * w; b += d[i + 2] * w;
      total += w;
    }
    return total > 0
      ? [Math.round(r / total), Math.round(g / total), Math.round(b / total)]
      : [59, 130, 246];
  } catch (e) {
    return [59, 130, 246];
  }
}

function getOrLoadCoverSprite(g, onReady) {
  const key = `${g.name}::${g.cover_t || 0}`;
  let entry = globalSpriteCache.get(key);
  if (entry) {
    if (entry.ready && onReady) onReady();
    return entry;
  }
  entry = { sprite: null, rgb: [59, 130, 246], ready: false, error: false };
  globalSpriteCache.set(key, entry);

  const img = new Image();
  const finish = (isErr) => {
    if (entry.ready) return;
    entry.ready = true;
    entry.error = isErr;
    entry.sprite = bakeCoverSprite(isErr ? null : img, g.name, isErr);
    entry.rgb = isErr ? [59, 130, 246] : extractDominantRgb(entry.sprite);
    img.src = "";
    if (onReady) onReady();
  };
  img.onload = () => {
    if (img.decode) img.decode().then(() => finish(false), () => finish(false));
    else finish(false);
  };
  img.onerror = () => finish(true);
  img.src = "/cover?game=" + enc(g.name) + "&t=" + (g.cover_t || 0);
  return entry;
}

function buildSphere(games, withEnterAnim = false) {
  const backFrom = returningGame;
  returningGame = "";

  view.innerHTML = `
    <div class="sphere-stage" id="sphere-stage">
      <canvas id="sphere-canvas"></canvas>
      <div class="sphere-hint" id="sphere-hint">拖 拽 旋 转 · 左 键 进 入 · 右 键 管 理</div>
      <div class="sphere-cap" id="sphere-cap"></div>
      <div class="sphere-count" id="sphere-count"></div>
    </div>`;
  const stage = $("#sphere-stage");
  const canvas = $("#sphere-canvas");
  const ctx = canvas.getContext("2d", { alpha: false });
  const capEl = $("#sphere-cap");
  const hintEl = $("#sphere-hint");
  const countEl = $("#sphere-count");

  let W = 0, H = 0, bgCanvas = null;
  function resize() {
    const dpr = Math.min(window.devicePixelRatio || 1, 1.5);
    W = stage.clientWidth; H = stage.clientHeight;
    canvas.width = Math.round(W * dpr);
    canvas.height = Math.round(H * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    bgCanvas = ensureSharedBg(W, H);
  }
  resize();

  const N = Math.max(games.length, 14);
  const GOLDEN = Math.PI * (3 - Math.sqrt(5));
  const fibPoint = (i, n) => {
    const y = 2 * (i + 0.5) / n - 1, r = Math.sqrt(1 - y * y), a = GOLDEN * i;
    return { x: Math.cos(a) * r, y, z: Math.sin(a) * r };
  };

  let readyGames = 0;
  const uniqueGames = [...new Map(games.map((g) => [g.name, g])).values()];
  const totalUnique = uniqueGames.length;
  const spriteMap = new Map();
  for (const g of uniqueGames) {
    const entry = getOrLoadCoverSprite(g, () => { readyGames++; });
    spriteMap.set(g.name, entry);
  }

  const planes = Array.from({ length: N }, (_, i) => {
    const g = games[i % games.length];
    return {
      game: g, dir: fibPoint(i, N),
      sprite: spriteMap.get(g.name) || null,
      vis: { x: 0, y: 0, size: 0, alpha: 0 },
      rect: null, delay: i * Math.min(45, 900 / N),
    };
  });

  let curGlow = [36, 76, 152];
  let targetGlow = [36, 76, 152];
  const dust = Array.from({ length: 45 }, () => ({
    x: (Math.random() - 0.5) * 2.6,
    y: (Math.random() - 0.5) * 2.6,
    z: (Math.random() - 0.5) * 2.6,
    r: 0.8 + Math.random() * 1.4,
    a: 0.16 + Math.random() * 0.34,
  }));

  let vel = { x: 0, y: 0 };
  // 屏幕空间朝向矩阵（行主序）；拖拽增量左乘，任意角度下都沿屏幕横/纵轴旋转
  let rot = [1, 0, 0, 0, 1, 0, 0, 0, 1];

  const skipIntro = REDUCED || sessionStorage.getItem("gsg-intro") === "1";
  let phase = skipIntro ? "live" : "load";
  let phaseT0 = performance.now();
  let fadeT0 = performance.now();
  let enterAnim = withEnterAnim && !REDUCED && phase === "live";
  let enterT0 = performance.now();
  let lastInteractAt = -1e9;
  let warmupFrames = enterAnim ? 2 : 0;
  const circleDur = 1500, collapseDur = 700, explodeDur = 950, expandDur = 680, returnDur = 540, enterDur = 380;
  if (!skipIntro) countEl.textContent =
    `${String(readyGames).padStart(3, "0")} / ${String(totalUnique).padStart(3, "0")}`;

  let returnPlane = null;
  if (backFrom && !REDUCED) {
    for (const p of planes) {
      if (p.game.name === backFrom && (!returnPlane || Math.abs(p.dir.y) < Math.abs(returnPlane.dir.y))) {
        returnPlane = p;
      }
    }
    if (returnPlane) {
      const d = returnPlane.dir;
      // 构建把该方向转到屏幕正前方的朝向矩阵（Rx(pitch) * Ry(yaw)）
      const r = Math.hypot(d.x, d.z);
      const yaw = Math.atan2(-d.x, d.z);
      const pitch = Math.atan2(d.y, r);
      rot = mat3Mul(mat3RotX(pitch), mat3RotY(yaw));
      phase = "return";
      enterAnim = false;
      warmupFrames = 2;
      phaseT0 = performance.now();
    }
  }

  function fastForward() {
    if (phase === "live" || phase === "expand") return;
    phase = "live";
    sessionStorage.setItem("gsg-intro", "1");
    countEl.style.display = "none";
    hintEl.classList.add("show");
  }

  let dragging = false, lastX = 0, lastY = 0, path = 0, movedFar = false;
  let sawPointer = false;
  let expandPlane = null, navigating = false;

  function localXY(e) {
    const r = canvas.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  }
  function onMouseDown(e) { if (!sawPointer) onDown(e); }
  function onMouseMove(e) { if (!sawPointer) onMove(e); }
  function onMouseUp(e)   { if (!sawPointer) onUp(e); }

  function onDown(e) {
    if (phase === "expand") return;
    if (e.button !== 0) return;
    lastInteractAt = performance.now();
    vel.x = 0; vel.y = 0;
    hintEl.classList.remove("show"); hintEl.classList.add("gone");
    if (phase !== "live") fastForward();
    dragging = true; movedFar = false; path = 0;
    lastX = e.clientX; lastY = e.clientY;
    try { canvas.setPointerCapture(e.pointerId); } catch (err) { /* ignore */ }
    stage.classList.add("grabbing");
  }
  function onMove(e) {
    if (dragging) {
      const dx = e.clientX - lastX, dy = e.clientY - lastY;
      lastX = e.clientX; lastY = e.clientY;
      path += Math.abs(dx) + Math.abs(dy);
      if (path > 8) movedFar = true;
      vel.x += dx * 0.0011;
      // 纵向取反：向下拖动时球面也应向下走（跟手），而不是反向
      vel.y -= dy * 0.0011;
    } else {
      const l = localXY(e);
      updateHover(l.x, l.y);
    }
  }
  function onUp(e) {
    if (e.button !== undefined && e.button !== 0) return;
    dragging = false;
    lastInteractAt = performance.now();
    stage.classList.remove("grabbing");
    if (phase !== "live" || movedFar || path >= 10) return;
    const l = localXY(e);
    const hit = pick(l.x, l.y);
    if (hit && hit.rect && hit.rect.z > 0.05) {
      expandPlane = hit;
      phase = "expand";
      phaseT0 = performance.now();
      for (const q of planes) q.from = { ...q.vis };
      canvas.style.cursor = "default";
      setCap(null);
      hintEl.classList.remove("show");
    }
  }
  function markPointer() { sawPointer = true; }
  function onWheel(e) {
    e.preventDefault();
    lastInteractAt = performance.now();
    vel.x += (e.deltaY || 0) * 0.0002;
  }
  function onLeave() {
    if (!dragging) {
      setCap(null);
      targetGlow = [36, 76, 152];
    }
  }

  canvas.addEventListener("pointerdown", (e) => { markPointer(); onDown(e); });
  canvas.addEventListener("pointermove", (e) => { markPointer(); onMove(e); });
  canvas.addEventListener("pointerup", onUp);
  canvas.addEventListener("mousedown", onMouseDown);
  canvas.addEventListener("mousemove", onMouseMove);
  canvas.addEventListener("mouseup", onMouseUp);
  canvas.addEventListener("wheel", onWheel, { passive: false });
  canvas.addEventListener("pointerleave", onLeave);
  canvas.addEventListener("mouseleave", () => { if (!sawPointer && !dragging) onLeave(); });

  let capName = "";
  function setCap(c) {
    const name = c ? c.name : "";
    if (name === capName) return;
    capName = name;
    capEl.innerHTML = c
      ? `<div class="cap-line">${esc(c.name)}</div><div class="cap-sub">${esc(c.sub)}</div>`
      : "";
  }
  function pick(x, y) {
    let best = null;
    let bestZ = -Infinity;
    for (const p of planes) {
      const r = p.rect;
      if (!r || r.z <= 0.05) continue;
      if (Math.abs(x - r.sx) < r.w / 2 && Math.abs(y - r.sy) < r.h / 2) {
        if (r.z > bestZ) { best = p; bestZ = r.z; }
      }
    }
    return best;
  }
  function updateHover(x, y) {
    if (phase === "expand" || phase === "return") {
      setCap(null);
      targetGlow = [36, 76, 152];
      canvas.style.cursor = "default";
      return;
    }
    const hit = pick(x, y);
    if (hit && hit.rect && hit.rect.z > 0.05) {
      const g = hit.game;
      if (hit.sprite && hit.sprite.rgb) targetGlow = hit.sprite.rgb;
      setCap({ name: g.name, sub: `${g.count} 张 · 最近 ${g.last_at ? g.last_at.slice(0, 10) : "—"}` });
      canvas.style.cursor = "pointer";
    } else {
      setCap(null);
      targetGlow = [36, 76, 152];
      const nearCenter = Math.hypot(x - W / 2, y - H / 2) < Math.min(W, H) * 0.25;
      canvas.style.cursor = nearCenter ? "grab" : "default";
    }
  }

  let alive = true, raf = 0;
  function frame(now) {
    if (!alive) return;
    raf = requestAnimationFrame(frame);
    if (SPHERE_DEBUG) {
      stage.dataset.tick = (parseInt(stage.dataset.tick || "0", 10) + 1) + "";
    }

    if (phase === "load") {
      countEl.textContent = `${String(readyGames).padStart(3, "0")} / ${String(totalUnique).padStart(3, "0")}`;
      if (readyGames >= totalUnique || now - phaseT0 > 2200) {
        phase = "warmup"; warmupFrames = 0;
        countEl.style.display = "none";
      }
    } else if (phase === "warmup") {
      if (++warmupFrames >= 2) { phase = "circle"; phaseT0 = now; }
    } else if (phase === "circle" && now - phaseT0 > circleDur) {
      phase = "collapse"; phaseT0 = now;
      for (const p of planes) p.from = { ...p.vis };
    } else if (phase === "collapse" && now - phaseT0 > collapseDur) {
      phase = "explode"; phaseT0 = now;
      sessionStorage.setItem("gsg-intro", "1");
    } else if (phase === "explode" && now - phaseT0 > explodeDur) {
      phase = "live";
      hintEl.classList.add("show");
    }

    vel.x *= 0.94; vel.y *= 0.94;
    const idleFor = now - lastInteractAt;
    if (phase === "live" && !dragging && idleFor > 1000) {
      const spin = 0.0013 * Math.min(1, (idleFor - 1000) / 800);
      rot = mat3Mul(mat3RotY(spin), rot);
    }
    if (vel.x || vel.y) {
      // 左乘屏幕空间增量：水平绕屏幕 Y，垂直绕屏幕 X
      rot = mat3Mul(mat3RotY(vel.x), mat3Mul(mat3RotX(vel.y), rot));
    }

    const R = Math.min(W, H) * 0.36;
    const persp = 3.1;
    const shrink = N <= 36 ? 1 : Math.sqrt(36 / N);
    const planeH = Math.min(W, H) * 0.235 * shrink;

    ctx.drawImage(bgCanvas, 0, 0, W, H);

    curGlow[0] += (targetGlow[0] - curGlow[0]) * 0.06;
    curGlow[1] += (targetGlow[1] - curGlow[1]) * 0.06;
    curGlow[2] += (targetGlow[2] - curGlow[2]) * 0.06;
    const glowR = Math.min(W, H) * 0.5;
    const gGrad = ctx.createRadialGradient(W / 2, H / 2, 0, W / 2, H / 2, glowR);
    gGrad.addColorStop(0, `rgba(${curGlow[0] | 0}, ${curGlow[1] | 0}, ${curGlow[2] | 0}, 0.22)`);
    gGrad.addColorStop(1, "rgba(0, 0, 0, 0)");
    ctx.fillStyle = gGrad;
    ctx.fillRect(W / 2 - glowR, H / 2 - glowR, glowR * 2, glowR * 2);

    ctx.fillStyle = "#cbd5e1";
    for (const pt of dust) {
      const x1 = rot[0] * pt.x + rot[1] * pt.y + rot[2] * pt.z;
      const y1 = rot[3] * pt.x + rot[4] * pt.y + rot[5] * pt.z;
      const z1 = rot[6] * pt.x + rot[7] * pt.y + rot[8] * pt.z;
      const s = 2.8 / (3.4 - z1);
      if (s <= 0) continue;
      ctx.globalAlpha = pt.a * Math.min(1, s * 0.7);
      ctx.beginPath();
      ctx.arc(W / 2 + x1 * R * 1.15 * s, H / 2 + y1 * R * 1.15 * s, pt.r * s, 0, Math.PI * 2);
      ctx.fill();
    }
    ctx.globalAlpha = 1;

    const R1 = Math.min(W, H) * 0.33;
    for (let i = 0; i < N; i++) {
      const p = planes[i];
      const d = p.dir;
      const x1 = rot[0] * d.x + rot[1] * d.y + rot[2] * d.z;
      const y1 = rot[3] * d.x + rot[4] * d.y + rot[5] * d.z;
      const z1 = rot[6] * d.x + rot[7] * d.y + rot[8] * d.z;
      const s = persp / (persp - z1);
      p.target = {
        x: W / 2 + x1 * R * s,
        y: H / 2 + y1 * R * s,
        size: planeH * s,
        alpha: z1 > 0 ? 0.35 + 0.65 * z1 : 0.1,
        z: z1,
      };
    }

    const drawList = planes.map((p, i) => ({ p, i }));
    if (phase === "live") {
      if (warmupFrames > 0) {
        warmupFrames--;
        enterT0 = now;
        fadeT0 = now;
      }
      let zoomMult = 1;
      let alphaMult = skipIntro ? Math.min(1, (now - fadeT0) / 380) : 1;

      if (enterAnim) {
        const et = Math.min(1, (now - enterT0) / enterDur);
        const ek = easeOutCubic(et);
        zoomMult = 0.84 + 0.16 * ek;
        alphaMult = ek;
        if (et >= 1) {
          enterAnim = false;
          hintEl.classList.add("show");
        }
      }

      const cx = W / 2, cy2 = H / 2;
      for (const { p } of drawList) {
        p.vis.x = cx + (p.target.x - cx) * zoomMult;
        p.vis.y = cy2 + (p.target.y - cy2) * zoomMult;
        p.vis.size = p.target.size * zoomMult;
        p.vis.alpha = p.target.alpha * alphaMult;
        p.vis.z = p.target.z;
      }
      drawList.sort((a, b) => a.p.target.z - b.p.target.z);
    } else if (phase === "return") {
      if (warmupFrames > 0) {
        warmupFrames--;
        phaseT0 = now;
      }
      const t0 = Math.min(1, (now - phaseT0) / returnDur);
      const t = easeOutCubic(t0);
      const cx = W / 2, cy2 = H / 2;
      const startH = H * 0.52;
      for (const { p } of drawList) {
        const tg = p.target;
        if (p === returnPlane) {
          p.vis.x = cx + (tg.x - cx) * t;
          p.vis.y = cy2 + (tg.y - cy2) * t;
          p.vis.size = startH + (tg.size - startH) * t;
          p.vis.alpha = Math.min(1, 0.35 + 0.65 * t);
          p.vis.z = 2 - t;
        } else {
          const ox = tg.x - cx, oy = tg.y - cy2;
          p.vis.x = cx + ox * (1.65 - 0.65 * t);
          p.vis.y = cy2 + oy * (1.65 - 0.65 * t);
          p.vis.size = tg.size * (0.86 + 0.14 * t);
          p.vis.alpha = tg.alpha * t;
          p.vis.z = tg.z;
        }
      }
      drawList.sort((a, b) => (a.p === returnPlane ? 1 : 0) - (b.p === returnPlane ? 1 : 0) || a.p.vis.z - b.p.vis.z);
      if (t0 >= 1 && warmupFrames === 0) {
        phase = "live";
        hintEl.classList.add("show");
      }
    } else if (phase === "circle") {
      const pCircle = Math.min(1, (now - phaseT0) / circleDur);
      const intEase = Math.max(0, pCircle - 0.25 + Math.pow(1 - pCircle, 4) / 4);
      const spinOffset = -Math.PI / 2 + 0.78 * pCircle + 4.95 * intEase;
      for (const { p, i } of drawList) {
        const a = spinOffset + (i / N) * Math.PI * 2;
        const tt = Math.max(0, Math.min(1, (now - phaseT0 - p.delay) / 550));
        const k = easeOutCubic(tt);
        const sc = 0.25 + 0.75 * Math.min(1, Math.max(0, 1.2 * tt - 0.1));
        p.vis.x = W / 2 + Math.cos(a) * R1;
        p.vis.y = H / 2 + Math.sin(a) * R1 * 0.92;
        p.vis.size = planeH * 0.72 * sc;
        p.vis.alpha = k;
        p.vis.z = 1;
      }
      drawList.sort((a, b) => a.i - b.i);
    } else if (phase === "collapse") {
      const t = easeInOutCubic(Math.min(1, (now - phaseT0) / collapseDur));
      for (const { p, i } of drawList) {
        const f = p.from || p.vis;
        p.vis.x = f.x + (W / 2 - f.x) * t;
        p.vis.y = f.y + (H / 2 - f.y) * t;
        p.vis.size = f.size + (planeH * 1.5 - f.size) * t;
        p.vis.alpha = 1;
        p.vis.z = 1 - i * 0.001;
      }
      drawList.sort((a, b) => a.i - b.i);
    } else if (phase === "explode") {
      const t0 = Math.min(1, (now - phaseT0) / explodeDur);
      const t = easeOutCubic(t0) * (1 + 0.1 * Math.sin(Math.PI * t0));
      for (const { p } of drawList) {
        const tg = p.target;
        p.vis.x = W / 2 + (tg.x - W / 2) * t;
        p.vis.y = H / 2 + (tg.y - H / 2) * t;
        p.vis.size = planeH * 1.5 + (tg.size - planeH * 1.5) * Math.min(1, t);
        p.vis.alpha = Math.min(tg.alpha, t * 1.4);
        p.vis.z = tg.z * t;
      }
      drawList.sort((a, b) => a.p.vis.z - b.p.vis.z);
    } else if (phase === "expand") {
      const t0 = Math.min(1, (now - phaseT0) / expandDur);
      const t = 1 - Math.pow(1 - t0, 4);
      const cx = W / 2, cy2 = H / 2;
      const targetH = H * 0.66;
      for (const { p } of drawList) {
        const f = p.from || p.vis;
        if (p === expandPlane) {
          p.vis.x = f.x + (cx - f.x) * t;
          p.vis.y = f.y + (cy2 - f.y) * t;
          p.vis.size = f.size + (targetH - f.size) * t;
          p.vis.alpha = 1;
          p.vis.z = 2;
        } else {
          const ox = f.x - cx, oy = f.y - cy2;
          p.vis.x = cx + ox * (1 + 0.9 * t);
          p.vis.y = cy2 + oy * (1 + 0.9 * t);
          p.vis.size = f.size;
          p.vis.alpha = Math.max(0.05, f.alpha * (1 - t * 0.95));
          p.vis.z = f.z || 0;
        }
      }
      drawList.sort((a, b) => (a.p === expandPlane ? 1 : 0) - (b.p === expandPlane ? 1 : 0));
      if (t0 >= 1 && !navigating) {
        navigating = true;
        location.hash = "#/game/" + enc(expandPlane.game.name);
      }
    } else {
      return;
    }

    // 清掉上一帧的命中矩形，避免被剔除/缩小的平面仍以旧矩形参与点击命中
    for (const p of planes) p.rect = null;
    for (const { p } of drawList) {
      const v = p.vis;
      if (v.alpha <= 0.01 || v.size < 8) continue;
      const w = v.size * (2 / 3), h = v.size;
      const x0 = v.x - w / 2, y0 = v.y - h / 2;
      p.rect = { sx: v.x, sy: v.y, w, h, z: v.z };
      ctx.globalAlpha = Math.min(1, v.alpha);
      const spr = p.sprite;
      if (spr && spr.ready && spr.sprite) {
        ctx.drawImage(spr.sprite, x0, y0, w, h);
      } else {
        ctx.fillStyle = "#12151e";
        ctx.fillRect(x0, y0, w, h);
      }
      ctx.globalAlpha = 1;
    }

    if (SPHERE_DEBUG) {
      stage.dataset.rot = Math.atan2(rot[2], rot[8]).toFixed(3);
      stage.dataset.rects = planes.filter((p) => p.rect)
        .map((p) => `${p.game.name}:${p.rect.sx | 0},${p.rect.sy | 0},${p.rect.w | 0}x${p.rect.h | 0},z${p.rect.z.toFixed(2)}`)
        .join(" | ");
    }
  }
  raf = requestAnimationFrame(frame);

  function destroy() {
    alive = false;
    cancelAnimationFrame(raf);
    window.removeEventListener("resize", resize);
    setAmbientRgb(null);
  }
  window.addEventListener("resize", resize);
  return {
    destroy,
    pickAt(cx, cy) {
      if (phase !== "live") return null;
      const l = localXY({ clientX: cx, clientY: cy });
      const hit = pick(l.x, l.y);
      return hit && hit.rect && hit.rect.z > 0.05 ? hit.game : null;
    },
  };
}

/* ---------------- 截图网格（每行 1~5 列可调 + 快捷删除 & 打开文件夹） ---------------- */
const ICON_FOLDER_SVG = `<svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path></svg>`;
const ICON_TRASH_SVG = `<svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 6 5 6 21 6"></polyline><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"></path></svg>`;

function shotGridHtml(list, showGame) {
  if (!list.length) {
    return `<div class="empty-glass static"><div class="glass-card empty-card">
      <span class="glow-badge">空空如也</span>
      <div class="empty-title">这里还什么都没有</div>
      <p>${showGame ? "在截图卡片右上角点 ♥ 收藏，就会出现在这里。" : "当前筛选条件下没有可显示的截图。"}</p></div></div>`;
  }
  const oneCol = gridState.cols === 1;
  return `<div class="detail-grid ${oneCol ? "cols-1" : ""}" style="--cols:${gridState.cols}">` + list.map((s, i) => `
    <figure class="tile" data-i="${i}" style="--i:${i}">
      <div class="shot" data-i="${i}">
        <img loading="lazy" decoding="async" src="${oneCol ? "/image?path=" + enc(s.path) : "/thumb?path=" + enc(s.path)}" alt="">
        <span class="heart ${s.fav ? "on" : ""}" data-i="${i}" title="收藏">♥</span>
        <button type="button" class="shot-more" data-i="${i}" title="更多操作" aria-label="更多操作">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="currentColor"><circle cx="5" cy="12" r="1.7"></circle><circle cx="12" cy="12" r="1.7"></circle><circle cx="19" cy="12" r="1.7"></circle></svg>
        </button>
      </div>
      <figcaption title="${esc(fileName(s.path))}">
        <div class="tile-sub">${showGame ? esc(s.game) + " · " : ""}${esc(s.taken_at || "—")}</div>
      </figcaption>
    </figure>`).join("") + `</div>`;
}

async function openShotFolder(shotPath) {
  if (!shotPath) return;
  try {
    await post("/api/shots/open-folder", { path: shotPath });
  } catch (err) {
    alert("打开所在文件夹失败：" + err.message);
  }
}

function updateDetailHeadlineCount(count) {
  const subEl = view.querySelector(".detail-headline-sub");
  if (!subEl) return;
  if (currentRoute === "game") {
    subEl.textContent = `${count} 张截图${gameState.favOnly ? " · 仅收藏" : ""}`;
  } else {
    subEl.textContent = `${count} 张`;
  }
}

function removeShotFromDomAndList(list, idx, showGame) {
  const removed = list[idx];
  list.splice(idx, 1);
  cachedGames = null;
  if (removed) {
    const prefix = removed.game + "::";
    for (const key of [...globalSpriteCache.keys()]) {
      if (key.startsWith(prefix)) globalSpriteCache.delete(key);
    }
  }
  updateDetailHeadlineCount(list.length);

  if (!list.length) {
    const oldGrid = view.querySelector(".detail-grid");
    if (oldGrid) {
      oldGrid.outerHTML = shotGridHtml(list, showGame);
    }
    return;
  }

  const tile = view.querySelector(`.tile[data-i="${idx}"]`);
  if (tile) tile.remove();

  // 重新同步剩余卡片的索引
  view.querySelectorAll(".tile").forEach((t, newIdx) => {
    t.dataset.i = String(newIdx);
    const shotEl = t.querySelector(".shot");
    if (shotEl) shotEl.dataset.i = String(newIdx);
    const heartEl = t.querySelector(".heart");
    if (heartEl) heartEl.dataset.i = String(newIdx);
    const moreEl = t.querySelector(".shot-more");
    if (moreEl) moreEl.dataset.i = String(newIdx);
  });
}

async function deleteShot(list, idx, btnEl, showGame) {
  const s = list[idx];
  if (!s) return;
  if (btnEl) {
    btnEl.disabled = true;
    btnEl.textContent = "删除中…";
  }
  try {
    await post("/api/shots/delete", { path: s.path, delete_file: true, confirmed: true });
    const tile = view.querySelector(`.tile[data-i="${idx}"]`);
    if (tile && !REDUCED) {
      tile.classList.add("removing");
      setTimeout(() => removeShotFromDomAndList(list, idx, showGame), 200);
    } else {
      removeShotFromDomAndList(list, idx, showGame);
    }
    return true;
  } catch (err) {
    alert("删除截图失败：" + err.message);
    if (btnEl) {
      btnEl.disabled = false;
      btnEl.classList.remove("armed");
      btnEl.innerHTML = ICON_TRASH_SVG;
    }
    return false;
  }
}

/* ---------------- 截图右下角 ⋯ 二级菜单 ---------------- */
const ShotContextMenu = (() => {
  const menu = $("#shot-ctx-menu");
  const nameEl = $("#shot-ctx-name");
  const metaEl = $("#shot-ctx-meta");
  const colsEl = $("#shot-cols");
  const delBtn = menu ? menu.querySelector('.ctx-item[data-action="delete"]') : null;
  const delLabel = delBtn ? delBtn.querySelector("span") : null;
  let state = null;
  let armTimer = null;

  function resetDelete() {
    if (armTimer) { clearTimeout(armTimer); armTimer = null; }
    if (delBtn) {
      delBtn.classList.remove("armed");
      delBtn.disabled = false;
    }
    if (delLabel) delLabel.textContent = "删除截图";
  }

  function syncCols() {
    if (!colsEl) return;
    colsEl.querySelectorAll("button").forEach((b) => {
      b.classList.toggle("on", +b.dataset.c === gridState.cols);
    });
  }

  function close() {
    if (!menu || !menu.classList.contains("show")) return;
    menu.classList.remove("show");
    menu.setAttribute("aria-hidden", "true");
    if (state && state.anchor) state.anchor.classList.remove("on");
    resetDelete();
    state = null;
  }

  function isOpenFor(anchorEl) {
    return !!menu && menu.classList.contains("show") && !!state && state.anchor === anchorEl;
  }

  function open(list, idx, showGame, anchorEl) {
    const s = list[idx];
    if (!menu || !s) return;
    if (state && state.anchor && state.anchor !== anchorEl) state.anchor.classList.remove("on");
    if (anchorEl) anchorEl.classList.add("on");
    state = { list, idx, showGame, anchor: anchorEl };
    resetDelete();
    syncCols();
    nameEl.textContent = fileName(s.path);
    metaEl.textContent = [s.w && s.h ? `${s.w}×${s.h}` : "", s.taken_at || ""].filter(Boolean).join(" · ");

    menu.classList.remove("show");
    menu.style.left = "0px";
    menu.style.top = "0px";
    const rect = menu.getBoundingClientRect();
    const pad = 10;
    let x, y, originX = "right", originY = "bottom";
    if (anchorEl) {
      const ar = anchorEl.getBoundingClientRect();
      x = ar.right - rect.width;
      y = ar.top - rect.height - 8;
      if (y < pad) { y = ar.bottom + 8; originY = "top"; }
    } else {
      x = window.innerWidth - rect.width - 20;
      y = window.innerHeight - rect.height - 20;
    }
    x = Math.min(Math.max(pad, x), window.innerWidth - rect.width - pad);
    y = Math.min(Math.max(pad, y), window.innerHeight - rect.height - pad);
    menu.style.transformOrigin = `${originY} ${originX}`;
    menu.style.left = `${Math.round(x)}px`;
    menu.style.top = `${Math.round(y)}px`;
    menu.setAttribute("aria-hidden", "false");
    requestAnimationFrame(() => menu.classList.add("show"));
  }

  if (menu) {
    menu.addEventListener("click", async (e) => {
      const colBtn = e.target.closest("#shot-cols button");
      if (colBtn) {
        const c = parseInt(colBtn.dataset.c, 10);
        if (c >= 1 && c <= 5) {
          gridState.cols = c;
          localStorage.setItem("gsg-grid-cols", String(c));
          syncCols();
          view.querySelectorAll(".detail-grid").forEach((g) => {
            g.style.setProperty("--cols", String(c));
            g.classList.toggle("cols-1", c === 1);
            g.querySelectorAll(".tile img").forEach((img) => {
              const raw = img.getAttribute("src") || "";
              if (c === 1 && raw.startsWith("/thumb?path=")) {
                img.src = raw.replace("/thumb?path=", "/image?path=");
              } else if (c !== 1 && raw.startsWith("/image?path=")) {
                img.src = raw.replace("/image?path=", "/thumb?path=");
              }
            });
          });
        }
        return;
      }
      const item = e.target.closest(".ctx-item");
      if (!item || !state) return;
      const st = state;
      if (item.dataset.action === "folder") {
        close();
        openShotFolder(st.list[st.idx]?.path);
        return;
      }
      if (item.dataset.action === "delete") {
        if (!delBtn.classList.contains("armed")) {
          delBtn.classList.remove("armed");
          void delBtn.offsetWidth;
          delBtn.classList.add("armed");
          if (delLabel) delLabel.textContent = "再次点击确认删除";
          if (armTimer) clearTimeout(armTimer);
          armTimer = setTimeout(resetDelete, 3500);
          return;
        }
        if (armTimer) { clearTimeout(armTimer); armTimer = null; }
        if (delLabel) delLabel.textContent = "删除中…";
        delBtn.disabled = true;
        const ok = await deleteShot(st.list, st.idx, null, st.showGame);
        if (ok) close();
        else resetDelete();
      }
    });
    document.addEventListener("pointerdown", (e) => { if (!menu.contains(e.target) && !e.target.closest(".shot-more")) close(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape") close(); });
    window.addEventListener("wheel", close, { passive: true });
    window.addEventListener("blur", close);
    window.addEventListener("hashchange", close);
  }
  return { open, close, isOpenFor };
})();

function bindShotGrid(list, showGame = false) {
  view.querySelectorAll(".shot").forEach((el) => {
    el.addEventListener("click", () => {
      lbDirty = false;
      openLightbox(list, +el.dataset.i, showGame);
    });
  });

  view.querySelectorAll(".heart").forEach((el) => {
    el.addEventListener("click", (e) => {
      e.stopPropagation();
      toggleFav(list, +el.dataset.i, el);
    });
  });

  view.querySelectorAll(".shot-more").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      if (ShotContextMenu.isOpenFor(btn)) {
        ShotContextMenu.close();
      } else {
        ShotContextMenu.open(list, +btn.dataset.i, showGame, btn);
      }
    });
  });

  const grid = view.querySelector(".detail-grid");
  if (grid) {
    grid.addEventListener("mousemove", (e) => {
      if (leavingDetail) return;
      const shotEl = e.target.closest(".shot");
      if (shotEl) {
        const r = shotEl.getBoundingClientRect();
        shotEl.style.setProperty("--mx", (e.clientX - r.left) + "px");
        shotEl.style.setProperty("--my", (e.clientY - r.top) + "px");
      }
    });
  }
}

function renderShotGrid(list, title, sub, showGame) {
  view.innerHTML = `<div class="detail-root">
    <div class="detail-bar">
      <div class="detail-title-wrap">
        <h2 class="detail-headline">${esc(title)}</h2>
        <span class="detail-headline-sub">${esc(sub || "")}</span>
      </div>
    </div>
    ${shotGridHtml(list, showGame)}</div>`;
  bindShotGrid(list, showGame);
}

/* ---------------- 游戏页（烟熏黑磨砂顶栏 + 详情网格） ---------------- */
async function renderGamePage() {
  syncTopLeftButtons();
  syncDotField();
  const name = gameState.name;
  view.innerHTML = `<div class="empty" style="padding-top:40vh"><div class="big">加载中…</div></div>`;
  try {
    const d = await api(`/api/games/${enc(name)}/shots?sort=${gameState.sort}&fav=${gameState.favOnly ? 1 : 0}`);
    shots = d.shots;
    view.innerHTML = `<div class="detail-root">
      <div class="detail-bar">
        <div class="detail-title-wrap">
          <h2 class="detail-headline">${esc(name)}</h2>
          <span class="detail-headline-sub">${shots.length} 张截图${gameState.favOnly ? " · 仅收藏" : ""}</span>
        </div>
        <div class="detail-controls">
          <div class="seg" id="game-sort">
            <button data-v="time" class="${gameState.sort === "time" ? "on" : ""}">时间</button>
            <button data-v="name" class="${gameState.sort === "name" ? "on" : ""}">文件名</button>
          </div>
          <button class="btn ${gameState.favOnly ? "on" : ""}" id="btn-gfavonly" title="只看收藏">♥ 收藏</button>
        </div>
      </div>
      ${shotGridHtml(shots, false)}</div>`;
    $("#game-sort").querySelectorAll("button").forEach((b) => {
      b.onclick = () => { gameState.sort = b.dataset.v; renderGamePage(); };
    });
    $("#btn-gfavonly").onclick = () => { gameState.favOnly = !gameState.favOnly; renderGamePage(); };
    bindShotGrid(shots, false);
  } catch (e) {
    view.innerHTML = `<div class="empty"><div class="big">加载失败</div><p>${esc(e.message)}</p></div>`;
  }
}

/* ---------------- 收藏（带 Q 弹爆发反馈） ---------------- */
async function toggleFav(list, i, heartEl) {
  const s = list[i];
  if (!s) return;
  const nf = s.fav ? 0 : 1;
  try {
    await post("/api/fav", { path: s.path, fav: nf });
    s.fav = nf;
    if (heartEl) {
      heartEl.classList.toggle("on", !!nf);
      heartEl.classList.remove("pop");
      if (nf) {
        void heartEl.offsetWidth;
        heartEl.classList.add("pop");
      }
    }
    const tileHeart = view.querySelector(`.heart[data-i="${i}"]`);
    if (tileHeart && tileHeart !== heartEl) {
      tileHeart.classList.toggle("on", !!nf);
    }
    lbDirty = true;
  } catch (e) { console.warn("fav failed", e); }
}

/* ---------------- 灯箱（左右按钮同层居中 + 快捷操作 + 飞回缩略图退场） ---------------- */
const lbCur = () => lbState.list[lbState.idx];
let lbActiveImg = null;
let lbClosing = false;
let lbCloseTimer = null;
let lbDelArmTimer = null;

function resetLbDelBtn() {
  if (lbDelArmTimer) { clearTimeout(lbDelArmTimer); lbDelArmTimer = null; }
  const delBtn = $("#lb-del");
  if (delBtn) {
    delBtn.disabled = false;
    delBtn.classList.remove("armed");
    delBtn.innerHTML = `${ICON_TRASH_SVG}<span>删除</span>`;
  }
}

function openLightbox(list, idx, showGame = false) {
  if (lbCloseTimer) {
    clearTimeout(lbCloseTimer);
    lbCloseTimer = null;
  }
  lbClosing = false;

  lbState = { list, idx, showGame };
  lightboxEl.classList.remove("hidden", "closing");
  lightboxEl.innerHTML = `
    <div class="lb-stage">
      <img class="lb-img" id="lb-img-a" alt="">
      <img class="lb-img" id="lb-img-b" alt="">
      <button class="lb-nav prev" id="lb-prev" title="上一张 (←)">‹</button>
      <button class="lb-nav next" id="lb-next" title="下一张 (→)">›</button>
    </div>
    <div class="lb-bar">
      <span class="name" id="lb-name"></span>
      <span id="lb-meta"></span>
      <span class="path" id="lb-path"></span>
      <button type="button" class="lb-tool-btn" id="lb-folder" title="打开所在文件夹">${ICON_FOLDER_SVG}<span>打开文件夹</span></button>
      <button type="button" class="lb-tool-btn danger" id="lb-del" title="删除截图 (Delete)">${ICON_TRASH_SVG}<span>删除</span></button>
      <button class="lb-fav" id="lb-fav" title="收藏 (F)">♥</button>
    </div>
    <button class="lb-close" id="lb-close" title="关闭 (Esc)">×</button>`;
  $("#lb-prev").onclick = (e) => { e.stopPropagation(); lbStep(-1); };
  $("#lb-next").onclick = (e) => { e.stopPropagation(); lbStep(1); };
  $("#lb-close").onclick = closeLightbox;
  $("#lb-fav").onclick = (e) => { e.stopPropagation(); toggleFav(lbState.list, lbState.idx, $("#lb-fav")); };
  $("#lb-folder").onclick = (e) => {
    e.stopPropagation();
    const s = lbCur();
    if (s) openShotFolder(s.path);
  };
  $("#lb-del").onclick = async (e) => {
    e.stopPropagation();
    if (!lbState) return;
    const delBtn = $("#lb-del");
    if (!delBtn.classList.contains("armed")) {
      delBtn.classList.remove("armed");
      void delBtn.offsetWidth;
      delBtn.classList.add("armed");
      delBtn.textContent = "再次点击确认删除";
      if (lbDelArmTimer) clearTimeout(lbDelArmTimer);
      lbDelArmTimer = setTimeout(resetLbDelBtn, 3500);
      return;
    }
    if (lbDelArmTimer) { clearTimeout(lbDelArmTimer); lbDelArmTimer = null; }
    const curIdx = lbState.idx;
    const curShot = lbCur();
    if (!curShot) return;
    delBtn.disabled = true;
    delBtn.textContent = "删除中…";
    try {
      await post("/api/shots/delete", { path: curShot.path, delete_file: true, confirmed: true });
      removeShotFromDomAndList(lbState.list, curIdx, lbState.showGame);
      if (!lbState.list.length) {
        closeLightbox();
        return;
      }
      lbState.idx = Math.min(curIdx, lbState.list.length - 1);
      resetLbDelBtn();
      lbShow();
    } catch (err) {
      alert("删除截图失败：" + err.message);
      resetLbDelBtn();
    }
  };
  lightboxEl.onwheel = (e) => {
    e.preventDefault();
    const now = performance.now();
    if (now - lbWheelLock < 180) return;
    lbWheelLock = now;
    lbStep((e.deltaY || e.deltaX) > 0 ? 1 : -1);
  };
  // 点击图片以外的空白区域退出
  lightboxEl.onclick = (e) => {
    if (!lbState) return;
    if (e.target !== lightboxEl && !e.target.classList.contains("lb-stage")) return;
    const img = lbActiveImg;
    if (img) {
      const r = img.getBoundingClientRect();
      if (e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom) return;
    }
    closeLightbox();
  };
  document.addEventListener("keydown", onLbKey);
  lbActiveImg = null;
  lbShow();
}

function lbShow() {
  resetLbDelBtn();
  const s = lbCur();
  const a = $("#lb-img-a"), b = $("#lb-img-b");
  const incoming = (lbActiveImg === a) ? b : a;
  const outgoing = lbActiveImg;
  incoming.classList.remove("active");
  incoming.onload = () => {
    if (!lbState) return;
    incoming.classList.add("active");
    if (outgoing && outgoing !== incoming) outgoing.classList.remove("active");
    lbActiveImg = incoming;
  };
  incoming.onerror = () => { if (outgoing) outgoing.classList.remove("active"); lbActiveImg = incoming; };
  incoming.src = "/image?path=" + enc(s.path);
  $("#lb-name").textContent = fileName(s.path);
  $("#lb-meta").textContent =
    `${s.w || "?"}×${s.h || "?"} · ${s.taken_at || ""} · ${humanSize(s.size)}`;
  const pathEl = $("#lb-path");
  pathEl.textContent = s.path;
  pathEl.title = s.path;
  $("#lb-fav").classList.toggle("on", !!s.fav);
}

function lbStep(d) {
  if (!lbState || !lbState.list.length) return;
  lbState.idx = (lbState.idx + d + lbState.list.length) % lbState.list.length;
  lbShow();
}

function closeLightbox() {
  if (!lbState && !lbClosing) return;
  if (lbClosing) return;

  if (lbDelArmTimer) { clearTimeout(lbDelArmTimer); lbDelArmTimer = null; }
  const dirty = lbDirty;
  const closingIdx = lbState ? lbState.idx : -1;
  const img = lbActiveImg;

  lbState = null;
  lbDirty = false;
  lbActiveImg = null;
  document.removeEventListener("keydown", onLbKey);

  const finish = () => {
    lbCloseTimer = null;
    lbClosing = false;
    lightboxEl.classList.add("hidden");
    lightboxEl.classList.remove("closing");
    lightboxEl.innerHTML = "";
    lightboxEl.onwheel = null;
    lightboxEl.onclick = null;
    if (dirty) {
      if (currentRoute === "game" && gameState.favOnly) renderGamePage();
      else if (currentRoute === "home" && homeState.favOnly) renderFavHome();
    }
  };

  if (REDUCED) { finish(); return; }

  lbClosing = true;
  lightboxEl.classList.add("closing");

  const targetShot = closingIdx >= 0 ? view.querySelector(`.shot[data-i="${closingIdx}"]`) : null;
  if (img && img.naturalWidth > 0 && targetShot) {
    const pre = targetShot.getBoundingClientRect();
    if (pre.bottom < 0 || pre.top > window.innerHeight) {
      targetShot.scrollIntoView({ block: "center", behavior: "instant" });
    }
    const ir = img.getBoundingClientRect();
    const tr = targetShot.getBoundingClientRect();
    if (ir.width > 0 && tr.width > 0) {
      const dx = (tr.left + tr.width / 2) - (ir.left + ir.width / 2);
      const dy = (tr.top + tr.height / 2) - (ir.top + ir.height / 2);
      const scale = Math.max(0.08, tr.width / ir.width);
      img.style.transition =
        "transform 0.34s cubic-bezier(0.22, 1, 0.36, 1), opacity 0.14s ease 0.20s, border-radius 0.34s cubic-bezier(0.22, 1, 0.36, 1)";
      img.style.transform = `translate(calc(-50% + ${dx.toFixed(1)}px), calc(-50% + ${dy.toFixed(1)}px)) scale(${scale.toFixed(4)})`;
      img.style.borderRadius = `${Math.round(12 / scale)}px`;
      img.style.opacity = "0";
    }
  } else if (img) {
    img.style.transition = "transform 0.26s cubic-bezier(0.22, 1, 0.36, 1), opacity 0.22s ease";
    img.style.transform = "translate(-50%, -50%) scale(0.88)";
    img.style.opacity = "0";
  }

  lbCloseTimer = setTimeout(finish, 350);
}

function onLbKey(e) {
  if (!lbState) return;
  if (e.key === "Escape") closeLightbox();
  else if (e.key === "ArrowLeft") lbStep(-1);
  else if (e.key === "ArrowRight") lbStep(1);
  else if (e.key === "f" || e.key === "F") toggleFav(lbState.list, lbState.idx, $("#lb-fav"));
  else if (e.key === "Delete") { const delBtn = $("#lb-del"); if (delBtn) delBtn.click(); }
}

/* ---------------- 右键菜单 & 弹窗管理控制器 ---------------- */
const GameContextMenu = (() => {
  const menu = $("#game-ctx-menu");
  const nameEl = $("#ctx-game-name");
  const metaEl = $("#ctx-game-meta");
  let currentGame = null;

  function open(clientX, clientY, game) {
    if (!menu) return;
    currentGame = game;
    nameEl.textContent = game.name;
    metaEl.textContent = `${game.count ?? 0} 张截图`;

    menu.classList.remove("show");
    menu.style.left = "0px";
    menu.style.top = "0px";
    const rect = menu.getBoundingClientRect();
    const pad = 10;
    let x = clientX, y = clientY;
    let originX = "left", originY = "top";
    if (x + rect.width + pad > window.innerWidth) {
      x = Math.max(pad, clientX - rect.width);
      originX = "right";
    }
    if (y + rect.height + pad > window.innerHeight) {
      y = Math.max(pad, clientY - rect.height);
      originY = "bottom";
    }
    menu.style.transformOrigin = `${originY} ${originX}`;
    menu.style.left = `${Math.round(x)}px`;
    menu.style.top = `${Math.round(y)}px`;
    menu.setAttribute("aria-hidden", "false");
    requestAnimationFrame(() => menu.classList.add("show"));
  }

  function close() {
    if (!menu || !menu.classList.contains("show")) return;
    menu.classList.remove("show");
    menu.setAttribute("aria-hidden", "true");
    currentGame = null;
  }

  if (menu) {
    menu.addEventListener("click", (e) => {
      const btn = e.target.closest(".ctx-item");
      if (!btn || !currentGame) return;
      const action = btn.dataset.action;
      const game = currentGame;
      close();
      if (action === "open-folder") {
        post("/api/games/open-folder", { name: game.name }).catch((err) => alert("打开文件夹失败：" + err.message));
      } else if (action === "custom-cover") {
        triggerCustomCover(game);
      } else if (action === "clear-cover") {
        clearGameCover(game);
      } else if (action === "rename") {
        RenameGameModal.open(game);
      } else if (action === "delete") {
        DeleteGameModal.open(game);
      }
    });
    document.addEventListener("pointerdown", (e) => { if (!menu.contains(e.target)) close(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape") close(); });
    window.addEventListener("wheel", close, { passive: true });
    window.addEventListener("blur", close);
  }
  return { open, close };
})();

function triggerCustomCover(game) {
  const input = $("#custom-cover-input");
  if (!input) return;
  input.value = "";
  input.onchange = async () => {
    const file = input.files && input.files[0];
    if (!file) return;
    const fd = new FormData();
    fd.append("name", game.name);
    fd.append("file", file);
    try {
      const r = await fetch("/api/games/cover", { method: "POST", body: fd });
      if (!r.ok) throw new Error(await r.text());
      globalSpriteCache.clear();
      cachedGames = null;
      refreshCurrentView();
    } catch (err) {
      alert("设置自定义封面失败：" + err.message);
    }
  };
  input.click();
}

async function clearGameCover(game) {
  const ok = confirm(
    `确定要清除「${game.name}」的当前封面吗？\n\n` +
      "会删除游戏文件夹里的手动 cover 图片以及画廊缓存的封面。" +
      "清除后重新扫描 / 同步封面即可获取新封面。"
  );
  if (!ok) return;
  try {
    const r = await post("/api/games/cover/clear", { name: game.name });
    if (!r || r.ok !== true) throw new Error("清除失败");
    globalSpriteCache.clear();
    cachedGames = null;
    refreshCurrentView();
  } catch (err) {
    alert("清除封面失败：" + err.message);
  }
}

const RenameGameModal = (() => {
  const modal = $("#rename-game-modal");
  const input = $("#rename-game-input");
  const errEl = $("#rename-game-err");
  const btnCancel = $("#btn-rename-cancel");
  const btnConfirm = $("#btn-rename-confirm");
  let targetGame = null;

  function open(game) {
    targetGame = game;
    errEl.hidden = true;
    input.value = game.name;
    btnConfirm.disabled = false;
    modal.classList.remove("hidden");
    setTimeout(() => { input.focus(); input.select(); }, 40);
  }
  function close() {
    modal.classList.add("hidden");
    targetGame = null;
  }
  async function submit() {
    if (!targetGame) return;
    const newName = input.value.trim();
    if (!newName || newName === targetGame.name) { close(); return; }
    btnConfirm.disabled = true;
    errEl.hidden = true;
    try {
      await post("/api/games/rename", { old_name: targetGame.name, new_name: newName });
      globalSpriteCache.clear();
      cachedGames = null;
      close();
      refreshCurrentView();
    } catch (err) {
      errEl.textContent = "重命名失败：" + err.message;
      errEl.hidden = false;
      btnConfirm.disabled = false;
    }
  }
  if (modal) {
    btnCancel.onclick = close;
    btnConfirm.onclick = submit;
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") submit();
      else if (e.key === "Escape") close();
    });
    modal.addEventListener("click", (e) => { if (e.target === modal) close(); });
  }
  return { open, close };
})();

const DeleteGameModal = (() => {
  const modal = $("#delete-game-modal");
  const infoEl = $("#del-game-info");
  const btnSoft = $("#btn-del-gallery-only");
  const btnHard = $("#btn-del-disk-files");
  const btnCancel = $("#btn-del-cancel");
  let targetGame = null;
  let armed = false;
  let countdownTimer = null;
  let secondsLeft = 0;

  function resetHardButton() {
    armed = false;
    secondsLeft = 0;
    if (countdownTimer) { clearInterval(countdownTimer); countdownTimer = null; }
    btnHard.classList.remove("armed");
    btnHard.disabled = false;
    btnHard.textContent = "删除本地文件夹";
  }

  function armHardButton() {
    armed = true;
    secondsLeft = 4;
    btnHard.classList.remove("armed");
    void btnHard.offsetWidth;
    btnHard.classList.add("armed");
    btnHard.textContent = `再次点击确认彻底删除 (${secondsLeft}s)`;
    countdownTimer = setInterval(() => {
      secondsLeft -= 1;
      if (secondsLeft <= 0) resetHardButton();
      else btnHard.textContent = `再次点击确认彻底删除 (${secondsLeft}s)`;
    }, 1000);
  }

  function open(game) {
    targetGame = game;
    resetHardButton();
    btnSoft.disabled = false;
    infoEl.textContent = `${game.name}（共 ${game.count ?? 0} 张截图）`;
    modal.classList.remove("hidden");
  }

  function close() {
    resetHardButton();
    modal.classList.add("hidden");
    targetGame = null;
  }

  async function executeDelete(deleteFiles) {
    if (!targetGame) return;
    if (countdownTimer) { clearInterval(countdownTimer); countdownTimer = null; }
    btnSoft.disabled = true;
    btnHard.disabled = true;
    if (deleteFiles) btnHard.textContent = "正在删除本地文件夹…";
    try {
      await post("/api/games/delete", {
        name: targetGame.name,
        delete_files: deleteFiles,
        confirmed: deleteFiles
      });
      globalSpriteCache.clear();
      cachedGames = null;
      close();
      refreshCurrentView();
    } catch (err) {
      alert("删除失败：" + err.message);
      resetHardButton();
      btnSoft.disabled = false;
    }
  }

  if (modal) {
    btnSoft.onclick = () => executeDelete(false);
    btnHard.onclick = () => {
      if (!armed) { armHardButton(); return; }
      executeDelete(true);
    };
    btnCancel.onclick = close;
    modal.addEventListener("click", (e) => { if (e.target === modal) close(); });
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !modal.classList.contains("hidden")) close();
    });
  }
  return { open, close };
})();

/* ---------------- 退出确认（应用内深色玻璃） ---------------- */
const ExitConfirm = (() => {
  const modal = $("#exit-confirm-modal");
  const btnTray = $("#btn-exit-tray");
  const btnQuit = $("#btn-exit-quit");
  const btnCancel = $("#btn-exit-cancel");
  let busy = false;

  function close() {
    if (!modal) return;
    modal.classList.add("hidden");
    busy = false;
  }

  function open() {
    if (!modal || !modal.classList.contains("hidden")) return;
    modal.classList.remove("hidden");
    setTimeout(() => { if (btnTray) btnTray.focus(); }, 40);
  }

  async function choose(action) {
    if (busy) return;
    busy = true;
    try {
      await post("/api/app/close", { action });
      close();
    } catch (err) {
      alert("操作失败：" + err.message);
      busy = false;
    }
  }

  if (modal) {
    btnTray.onclick = () => choose("tray");
    btnQuit.onclick = () => choose("quit");
    btnCancel.onclick = () => choose("cancel");
    modal.addEventListener("click", (e) => { if (e.target === modal) choose("cancel"); });
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !modal.classList.contains("hidden")) choose("cancel");
    });
  }
  return { open };
})();
window.__showExitConfirm = () => ExitConfirm.open();

/* 全局右键分流：灯箱内退出 / 二级页返回 / 首页封面球或平铺网格命中游戏弹出管理菜单 */
document.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  if (lbState) { closeLightbox(); return; }
  if (currentRoute === "game" || (currentRoute === "home" && homeState.favOnly)) {
    exitDetailToHome();
    return;
  }
  if (currentRoute === "home" && !homeState.favOnly) {
    if (homeState.mode === "grid") {
      const card = e.target.closest(".game-card");
      if (card && cachedGames) {
        const game = cachedGames.find((g) => g.name === card.dataset.game);
        if (game) { GameContextMenu.open(e.clientX, e.clientY, game); return; }
      }
      GameContextMenu.close();
    } else if (sphereCtl && sphereCtl.pickAt) {
      const hitGame = sphereCtl.pickAt(e.clientX, e.clientY);
      if (hitGame) GameContextMenu.open(e.clientX, e.clientY, hitGame);
      else GameContextMenu.close();
    }
  }
});

/* 快捷键：平铺模式下按 / 或 Ctrl+F 聚焦搜索框，按 Esc 收起平铺模式回封面球 */
document.addEventListener("keydown", (e) => {
  if (currentRoute === "home" && !homeState.favOnly && homeState.mode === "grid") {
    const searchInput = $("#lib-search-input");
    if ((e.key === "/" || (e.ctrlKey && e.key.toLowerCase() === "f")) && searchInput && document.activeElement !== searchInput) {
      e.preventDefault();
      searchInput.focus();
      searchInput.select();
      return;
    }
    if (
      e.key === "Escape" &&
      !lbState &&
      !lbClosing &&
      !settingsClosing &&
      $("#settings").classList.contains("hidden") &&
      $("#rename-game-modal").classList.contains("hidden") &&
      $("#delete-game-modal").classList.contains("hidden") &&
      !$("#game-ctx-menu").classList.contains("show")
    ) {
      if (searchInput && document.activeElement === searchInput) {
        searchInput.blur();
      } else {
        toggleHomeViewMode();
      }
    }
  }
});

/* ---------------- 设置弹窗（灵动容器变形 + 按钮吞入回弹） ---------------- */
let clearCacheArmed = false;
let clearCacheTimer = null;
let settingsClosing = false;
let settingsAnimTimer = null;

function clearSettingsMorphProxy() {
  if (settingsAnimTimer) {
    clearTimeout(settingsAnimTimer);
    settingsAnimTimer = null;
  }
  document.querySelectorAll(".settings-morph-proxy").forEach((el) => el.remove());
}

async function openSettings() {
  if (!$("#settings").classList.contains("hidden") || settingsClosing) return;
  clearSettingsMorphProxy();
  try { settings = await api("/api/settings"); } catch (e) { /* 保留旧值 */ }
  clearCacheArmed = false;
  if (clearCacheTimer) { clearTimeout(clearCacheTimer); clearCacheTimer = null; }

  settingsEl.classList.remove("hidden", "closing", "morph-active");
  if (!REDUCED) {
    settingsEl.classList.add("morph-entering");
    settingsEl.style.opacity = "0";
    settingsEl.style.visibility = "hidden";
  }

  settingsEl.innerHTML = `<div class="dialog">
    <div class="dialog-head">
      <h3>画廊设置</h3>
      <div class="dialog-head-right">
        <span class="glow-badge">Obsidian Glass</span>
        <button type="button" class="dialog-close" id="btn-set-close" title="退出设置" aria-label="退出设置">×</button>
      </div>
    </div>

    <!-- 1. 图库概览与缓存管理 -->
    <div class="set-section">
      <div class="field-label">
        <span>图库概览与缓存</span>
        <span id="cache-state"></span>
      </div>
      <div class="stats-grid">
        <div class="stat-card">
          <div class="stat-val" id="stat-games">—</div>
          <div class="stat-lbl">收录游戏</div>
        </div>
        <div class="stat-card">
          <div class="stat-val" id="stat-shots">—</div>
          <div class="stat-lbl">截图总数</div>
        </div>
        <div class="stat-card">
          <div class="stat-val" id="stat-cache">—</div>
          <div class="stat-lbl">缩略图与封面缓存</div>
        </div>
      </div>
      <div class="tool-row">
        <button type="button" class="btn" id="btn-clean-cache" title="清理已删除原图的失效索引与孤立缩略图">清理失效索引</button>
        <button type="button" class="btn danger-outline" id="btn-clear-cache" title="删除所有缩略图与缓存封面，后续浏览时自动重新生成">清空全部缓存</button>
      </div>
    </div>

    <!-- 2. 截图根目录 -->
    <div class="set-section">
      <div class="field-label">截图根目录</div>
      <p class="hint">每个根目录下的<b>子文件夹</b>会被识别为一个游戏；根目录下的散图归属根目录名。</p>
      <div id="root-list"></div>
      <div class="add-row">
        <input type="text" id="new-root" placeholder="手动粘贴路径，或点「浏览…」选择">
        <button type="button" class="btn" id="btn-browse">浏览…</button>
        <button type="button" class="btn" id="btn-add-root">添加</button>
      </div>
      <p class="hint" id="browse-hint" hidden></p>
    </div>

    <!-- 3. 封面抓取 -->
    <div class="set-section">
      <div class="field-label">SteamGridDB API Key（可选，抓官方竖版封面）</div>
      <input type="text" id="sgdb-key" value="${esc(settings.sgdb_key)}" placeholder="留空则自动用最新截图生成封面">
      <p class="hint">免费获取：先 <a href="https://www.steamgriddb.com/login" target="_blank" rel="noopener">登录 steamgriddb.com</a>（支持 Steam 账号），再打开
        <a href="https://www.steamgriddb.com/preferences/apiv2" target="_blank" rel="noopener">Preferences → API 生成 Key</a>。
        · 也可以在游戏文件夹里放一张 <b>cover.jpg</b> 手动指定封面（优先级最高）。</p>
    </div>

    <!-- 4. 快捷工具 -->
    <div class="set-section">
      <div class="field-label">索引与收藏</div>
      <div class="tool-row">
        <button type="button" class="btn" id="btn-rescan">重新扫描</button>
        <button type="button" class="btn" id="btn-covers" title="为缺封面的游戏联网抓取官方海报">抓取封面</button>
        <button type="button" class="btn" id="btn-goto-favs">♥ 查看全部收藏</button>
        <span id="scan-state"></span>
        <span id="cover-state"></span>
      </div>
    </div>

    <!-- 5. 窗口行为 -->
    <div class="set-section" style="margin-bottom:0">
      <div class="field-label">窗口行为</div>
      <label class="switch-row">
        <span class="switch-text">关闭窗口时直接最小化到托盘</span>
        <input type="checkbox" id="tray-on-close" class="switch-input" ${settings.tray_on_close ? "checked" : ""}>
        <span class="switch-ui" aria-hidden="true"></span>
      </label>
      <p class="hint" style="margin:10px 0 0">开启后点窗口 × 会直接收进托盘（退出请用托盘菜单「退出」）；关闭则每次询问。从这里可以随时改回来。</p>
    </div>

    <div class="dialog-actions">
      <button type="button" class="btn" id="btn-set-cancel">取消</button>
      <button type="button" class="btn primary" id="btn-set-save">保存并扫描</button>
    </div>
  </div>`;

  renderRootRows();
  loadLibraryStats();

  $("#btn-clean-cache").onclick = cleanOrphanCache;
  $("#btn-clear-cache").onclick = clearAllCache;
  $("#btn-add-root").onclick = addRoot;
  $("#btn-browse").onclick = browseFolder;
  $("#btn-rescan").onclick = () => triggerScan();
  $("#btn-covers").onclick = () => triggerCovers();
  $("#btn-goto-favs").onclick = () => gotoFavs();
  $("#new-root").addEventListener("keydown", (e) => { if (e.key === "Enter") addRoot(); });
  $("#btn-set-cancel").onclick = () => closeSettings(false);
  $("#btn-set-close").onclick = () => closeSettings(false);
  $("#btn-set-save").onclick = saveSettings;
  settingsEl.onclick = (e) => { if (e.target === settingsEl) closeSettings(false); };

  if (REDUCED) {
    setTimeout(() => { if ($("#new-root")) $("#new-root").focus(); }, 40);
    return;
  }

  const gearBtn = $("#btn-gear");
  const dialog = settingsEl.querySelector(".dialog");
  const gr = gearBtn.getBoundingClientRect();
  const dr = dialog.getBoundingClientRect();

  const proxy = document.createElement("div");
  proxy.className = "settings-morph-proxy";
  proxy.style.left = `${dr.left}px`;
  proxy.style.top = `${dr.top}px`;
  proxy.style.width = `${dr.width}px`;
  proxy.style.height = `${dr.height}px`;
  proxy.style.borderRadius = "50%";
  proxy.style.opacity = "0.65";
  const sx = gr.width / Math.max(1, dr.width);
  const sy = gr.height / Math.max(1, dr.height);
  proxy.style.transform = `translate3d(${(gr.left - dr.left).toFixed(1)}px, ${(gr.top - dr.top).toFixed(1)}px, 0) scale(${sx.toFixed(4)}, ${sy.toFixed(4)})`;
  document.body.appendChild(proxy);
  void proxy.offsetWidth;

  settingsEl.style.visibility = "visible";

  requestAnimationFrame(() => {
    settingsEl.style.opacity = "1";
    proxy.style.transition =
      "transform 0.52s cubic-bezier(0.16, 1, 0.3, 1), border-radius 0.48s cubic-bezier(0.16, 1, 0.3, 1), opacity 0.24s ease";
    proxy.style.transform = "translate3d(0, 0, 0) scale(1, 1)";
    proxy.style.borderRadius = "18px";
    proxy.style.opacity = "1";

    setTimeout(() => {
      settingsEl.classList.remove("morph-entering");
      settingsEl.classList.add("morph-active");
      proxy.style.transition =
        "transform 0.52s cubic-bezier(0.16, 1, 0.3, 1), border-radius 0.48s cubic-bezier(0.16, 1, 0.3, 1), opacity 0.24s ease";
      proxy.style.opacity = "0";
    }, 240);

    settingsAnimTimer = setTimeout(() => {
      proxy.remove();
      settingsAnimTimer = null;
      if ($("#new-root")) $("#new-root").focus();
    }, 540);
  });
}

async function loadLibraryStats() {
  const gEl = $("#stat-games");
  if (!gEl) return;

  try {
    const st = await api("/api/stats");
    if ($("#stat-games")) $("#stat-games").textContent = `${st.games_count ?? 0} 款`;
    if ($("#stat-shots")) $("#stat-shots").textContent = `${st.shots_count ?? 0} 张`;
    if ($("#stat-cache")) $("#stat-cache").textContent = humanSize(st.cache_bytes);
  } catch (e) {
    const list = cachedGames || (await api("/api/games").then((d) => d.games).catch(() => []));
    const totalShots = list.reduce((sum, g) => sum + (g.count || 0), 0);
    if ($("#stat-games")) $("#stat-games").textContent = `${list.length} 款`;
    if ($("#stat-shots")) $("#stat-shots").textContent = `${totalShots} 张`;
    if ($("#stat-cache")) $("#stat-cache").textContent = "待接入后端";
  }
}

async function cleanOrphanCache() {
  const btn = $("#btn-clean-cache");
  const stateEl = $("#cache-state");
  if (!btn || btn.disabled) return;
  btn.disabled = true;
  if (stateEl) { stateEl.textContent = "正在清理失效记录…"; stateEl.classList.add("busy"); }
  try {
    const res = await post("/api/cache/clean");
    cachedGames = null;
    globalSpriteCache.clear();
    if (stateEl) {
      stateEl.classList.remove("busy");
      stateEl.textContent = `已清理 ${res.removed_shots ?? 0} 条失效记录，释放 ${humanSize(res.freed_bytes ?? 0)}`;
      setTimeout(() => { if ($("#cache-state")) $("#cache-state").textContent = ""; }, 6000);
    }
    await loadLibraryStats();
    if (currentRoute === "home") refreshCurrentView();
  } catch (err) {
    if (stateEl) { stateEl.classList.remove("busy"); stateEl.textContent = "清理失败：" + err.message; }
  } finally {
    if ($("#btn-clean-cache")) $("#btn-clean-cache").disabled = false;
  }
}

async function clearAllCache() {
  const btn = $("#btn-clear-cache");
  const stateEl = $("#cache-state");
  if (!btn || btn.disabled) return;

  if (!clearCacheArmed) {
    clearCacheArmed = true;
    btn.classList.remove("armed");
    void btn.offsetWidth;
    btn.classList.add("armed");
    btn.textContent = "再次点击确认清空全部缓存";
    clearCacheTimer = setTimeout(() => {
      clearCacheArmed = false;
      if ($("#btn-clear-cache")) {
        $("#btn-clear-cache").classList.remove("armed");
        $("#btn-clear-cache").textContent = "清空全部缓存";
      }
    }, 4000);
    return;
  }

  clearCacheArmed = false;
  if (clearCacheTimer) { clearTimeout(clearCacheTimer); clearCacheTimer = null; }
  btn.classList.remove("armed");
  btn.disabled = true;
  btn.textContent = "正在清空缓存…";
  if (stateEl) { stateEl.textContent = "正在删除本地缓存文件…"; stateEl.classList.add("busy"); }

  try {
    const res = await post("/api/cache/clear");
    globalSpriteCache.clear();
    cachedGames = null;
    if (stateEl) {
      stateEl.classList.remove("busy");
      stateEl.textContent = `已清空缓存，释放 ${humanSize(res.freed_bytes ?? 0)}`;
      setTimeout(() => { if ($("#cache-state")) $("#cache-state").textContent = ""; }, 6000);
    }
    await loadLibraryStats();
    refreshCurrentView();
  } catch (err) {
    if (stateEl) { stateEl.classList.remove("busy"); stateEl.textContent = "清空失败：" + err.message; }
  } finally {
    if ($("#btn-clear-cache")) {
      $("#btn-clear-cache").disabled = false;
      $("#btn-clear-cache").textContent = "清空全部缓存";
    }
  }
}

function renderRootRows() {
  const box = $("#root-list");
  box.innerHTML = settings.roots.map((r, i) => `
    <div class="root-row">
      <input type="text" class="root-val" value="${esc(r)}" data-i="${i}">
      <button type="button" class="btn" data-del="${i}">移除</button>
    </div>`).join("") || `<p class="hint">还没有添加目录。</p>`;
  box.querySelectorAll("[data-del]").forEach((b) => {
    b.onclick = () => { collectRoots(); settings.roots.splice(+b.dataset.del, 1); renderRootRows(); };
  });
}

function collectRoots() {
  const vals = [...$("#root-list").querySelectorAll(".root-val")].map((x) => x.value.trim());
  settings.roots = settings.roots.map((r, i) => (vals[i] !== undefined ? vals[i] : r)).filter(Boolean);
}

function addRoot() {
  const v = $("#new-root").value.trim();
  if (!v) return;
  collectRoots();
  if (!settings.roots.includes(v)) settings.roots.push(v);
  $("#new-root").value = "";
  renderRootRows();
}

async function browseFolder() {
  const btn = $("#btn-browse");
  const hint = $("#browse-hint");
  if (!btn || btn.disabled) return;
  btn.disabled = true;
  hint.hidden = false;
  try {
    await post("/api/pick-folder");
    hint.textContent = "已弹出文件夹选择窗口（若被浏览器挡住，请查看任务栏）…";
  } catch (e) {
    hint.textContent = "无法打开选择窗口（" + e.message + "），请手动粘贴路径";
    btn.disabled = false;
    return;
  }
  for (;;) {
    await new Promise((r) => setTimeout(r, 500));
    if (!$("#browse-hint")) break;
    let st;
    try { st = await api("/api/pick-folder/status"); } catch (e) { break; }
    if (st.error) { hint.textContent = "选择窗口出错：" + st.error; break; }
    if (st.running) continue;
    if (st.path) {
      collectRoots();
      if (!settings.roots.includes(st.path)) settings.roots.push(st.path);
      renderRootRows();
      hint.textContent = "已添加：" + st.path;
    } else {
      hint.textContent = "已取消选择。";
    }
    break;
  }
  const b2 = $("#btn-browse");
  if (b2) b2.disabled = false;
}

function closeSettings(rescan) {
  if (settingsClosing) return;
  clearSettingsMorphProxy();
  if (clearCacheTimer) { clearTimeout(clearCacheTimer); clearCacheTimer = null; }
  clearCacheArmed = false;

  const finish = () => {
    settingsClosing = false;
    settingsEl.classList.add("hidden");
    settingsEl.classList.remove("closing", "morph-entering", "morph-active");
    settingsEl.style.opacity = "";
    settingsEl.style.visibility = "";
    settingsEl.innerHTML = "";
    settingsEl.onclick = null;
    if (rescan) triggerScan();
  };

  const dialog = settingsEl.querySelector(".dialog");
  const gearBtn = $("#btn-gear");
  if (REDUCED || !dialog || !gearBtn) { finish(); return; }

  settingsClosing = true;
  const dr = dialog.getBoundingClientRect();
  const gr = gearBtn.getBoundingClientRect();

  const proxy = document.createElement("div");
  proxy.className = "settings-morph-proxy";
  proxy.style.left = `${dr.left}px`;
  proxy.style.top = `${dr.top}px`;
  proxy.style.width = `${dr.width}px`;
  proxy.style.height = `${dr.height}px`;
  proxy.style.borderRadius = "18px";
  proxy.style.opacity = "0.95";
  proxy.style.transform = "translate3d(0, 0, 0) scale(1, 1)";
  document.body.appendChild(proxy);

  settingsEl.classList.remove("morph-active");
  void settingsEl.offsetWidth;
  settingsEl.classList.add("closing");
  settingsEl.style.opacity = "0";

  const sx = gr.width / Math.max(1, dr.width);
  const sy = gr.height / Math.max(1, dr.height);
  const dx = gr.left - dr.left;
  const dy = gr.top - dr.top;

  requestAnimationFrame(() => {
    proxy.style.transition =
      "transform 0.44s cubic-bezier(0.32, 0, 0.2, 1), border-radius 0.42s cubic-bezier(0.32, 0, 0.2, 1), opacity 0.14s ease 0.30s";
    proxy.style.transform = `translate3d(${dx.toFixed(1)}px, ${dy.toFixed(1)}px, 0) scale(${sx.toFixed(4)}, ${sy.toFixed(4)})`;
    proxy.style.borderRadius = "50%";
    proxy.style.opacity = "0";
  });

  setTimeout(() => {
    gearBtn.classList.remove("catch-pop");
    void gearBtn.offsetWidth;
    gearBtn.classList.add("catch-pop");
  }, 370);

  settingsAnimTimer = setTimeout(() => {
    proxy.remove();
    finish();
  }, 460);
}

async function saveSettings() {
  collectRoots();
  settings.sgdb_key = $("#sgdb-key").value.trim();
  settings.tray_on_close = !!($("#tray-on-close") && $("#tray-on-close").checked);
  try {
    await post("/api/settings", {
      roots: settings.roots,
      sgdb_key: settings.sgdb_key,
      tray_on_close: settings.tray_on_close
    });
    cachedGames = null;
    globalSpriteCache.clear();
    closeSettings(true);
    if (settings.sgdb_key) triggerCovers();
  } catch (e) { alert("保存失败：" + e.message); }
}

function gotoFavs() {
  closeSettings(false);
  homeState.favOnly = true;
  if (location.hash === "#/" || location.hash === "" || location.hash === "#") renderHomePage();
  else location.hash = "#/";
}

/* ---------------- 扫描 / 封面 状态轮询 ---------------- */
function schedulePoll(fn, ms) {
  const t = setTimeout(fn, ms);
  pollTimers.push(t);
}

async function pollScan() {
  try {
    const st = await api("/api/scan/status");
    const el = $("#scan-state");
    const btn = $("#btn-rescan");
    if (st.running) {
      scanWasRunning = true;
      if (el) { el.textContent = `扫描中 ${st.done}/${st.total}`; el.classList.add("busy"); }
      if (btn) btn.disabled = true;
      schedulePoll(pollScan, 700);
    } else {
      if (el) { el.textContent = ""; el.classList.remove("busy"); }
      if (btn) btn.disabled = false;
      if (scanWasRunning) {
        scanWasRunning = false;
        cachedGames = null;
        if ($("#stat-games")) loadLibraryStats();
        if (currentRoute !== "game") refreshCurrentView();
      }
    }
  } catch (e) { /* 服务不在了，不再轮询 */ }
}

async function pollCovers() {
  try {
    const st = await api("/api/covers/status");
    const el = $("#cover-state");
    const btn = $("#btn-covers");
    if (st.running) {
      coverWasRunning = true;
      if (el) { el.textContent = `封面 ${st.done}/${st.total}`; el.classList.add("busy"); }
      if (btn) btn.disabled = true;
      schedulePoll(pollCovers, 700);
    } else {
      if (el) {
        if (coverWasRunning) {
          let msg = `封面完成：新抓 ${st.found}`;
          if (st.missed) msg += `，未匹配 ${st.missed}`;
          if (st.skipped) msg += `，跳过 ${st.skipped}`;
          if (st.last_error) msg += ` · ${st.last_error}`;
          el.textContent = msg;
        } else if (st.last_error) {
          el.textContent = st.last_error;
        } else {
          el.textContent = "";
        }
        el.classList.remove("busy");
        if (coverWasRunning) setTimeout(() => { if (el) el.textContent = ""; }, 8000);
      }
      if (btn) btn.disabled = false;
      if (coverWasRunning) {
        coverWasRunning = false;
        cachedGames = null;
        globalSpriteCache.clear();
        if ($("#stat-games")) loadLibraryStats();
        if (currentRoute !== "game") refreshCurrentView();
      }
    }
  } catch (e) { /* ignore */ }
}

async function triggerScan() {
  try {
    await post("/api/scan");
    scanWasRunning = true;
    pollScan();
  } catch (e) { console.warn(e); }
}

async function triggerCovers() {
  if (!settings.sgdb_key) {
    const el = $("#cover-state");
    if (el) {
      el.textContent = "未配置 SteamGridDB API Key（当前用截图自动生成封面）";
      setTimeout(() => { if (el) el.textContent = ""; }, 5000);
    }
    return;
  }
  try {
    await post("/api/covers/refetch");
    coverWasRunning = true;
    pollCovers();
  } catch (e) { console.warn(e); }
}

/* ---------------- 启动 ---------------- */
(async function init() {
  $("#btn-gear").addEventListener("click", openSettings);
  $("#btn-back").addEventListener("click", exitDetailToHome);
  $("#btn-view-mode").addEventListener("click", toggleHomeViewMode);
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !settingsClosing && !$("#settings").classList.contains("hidden")) {
      closeSettings(false);
    }
  });
  dotFieldCtl = window.mountDotField ? window.mountDotField({
    dotRadius: 1.25,
    dotSpacing: 15,
    pattern: "grid",
    gradientFrom: "#1b2a5e",
    gradientTo: "#8b5cf6",
    gradientAngle: 130,
    cursorRadius: 260,
    bulgeStrength: 0.55,
    glowColor: "#93c5fd",
    glowRadius: 180,
    glowIntensity: 0.45,
    baseOpacity: 0.38,
    waveAmplitude: 0,
    sparkle: false,
    speed: 0,
    interactive: true,
    holdToZoom: false,
    intro: true,
    lightMode: false,
    opacity: 0.8,
    maxDevicePixelRatio: 1.5
  }) : null;
  try { settings = await api("/api/settings"); } catch (e) { /* ignore */ }
  route();
  pollScan();
  pollCovers();
  if (!settings.roots.length) openSettings();
})();
