/* 画廊 E2E（数据无关版）
 * 两种模式：
 *   1) Tauri:  node e2e.js --cdp http://127.0.0.1:9223 --data-dir <exe旁data目录> --exe <exe路径>
 *              （种子化样例数据、重启 exe、CDP 附着 WebView2）
 *   2) 浏览器: node e2e.js --base http://127.0.0.1:8787
 *              （附着已运行的 Python 版；断言全部从 /api/games 派生，收藏用增量断言）
 */
const puppeteer = require("puppeteer-core");
const fs = require("fs");
const path = require("path");
const { spawn, execSync } = require("child_process");

const CHROME = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";
const EXE_NAME = "game-shot-gallery.exe";

const args = {};
for (let i = 2; i < process.argv.length; i++) {
  if (process.argv[i].startsWith("--")) args[process.argv[i].slice(2)] = process.argv[i + 1] ?? "";
}

const SHOTS = path.join(__dirname, "shots");
fs.mkdirSync(SHOTS, { recursive: true });
const results = [];
const ok = (name, pass, detail = "") => {
  results.push(`${pass ? "PASS" : "FAIL"}  ${name}${detail ? "  -- " + detail : ""}`);
  console.log(`${pass ? "[√]" : "[×]"} ${name} ${detail}`);
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const ROOT = path.resolve(__dirname, "..");
const SAMPLE = path.join(ROOT, "_sample_shots");

async function prepareTauri() {
  // 结束已有实例
  try { execSync(`taskkill /IM ${EXE_NAME} /F`, { stdio: "ignore" }); } catch {}
  await sleep(800);
  const dataDir = args["data-dir"] || path.join(ROOT, "desktop", "src-tauri", "target", "debug", "data");
  fs.mkdirSync(dataDir, { recursive: true });
  // 种子：样例根目录 + 全新索引
  fs.writeFileSync(path.join(dataDir, "config.json"),
    JSON.stringify({ roots: [SAMPLE], sgdb_key: "" }, null, 2));
  for (const f of ["gallery.db", "gallery.db-wal", "gallery.db-shm"]) {
    try { fs.rmSync(path.join(dataDir, f)); } catch {}
  }
  const exePath = args.exe || path.join(ROOT, "desktop", "src-tauri", "target", "debug", EXE_NAME);
  if (!fs.existsSync(exePath)) throw new Error("找不到 exe：" + exePath);
  const child = spawn(exePath, [], {
    cwd: path.dirname(exePath),
    env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=9223" },
    stdio: "ignore",
    detached: true,
  });
  child.unref();
  // 等 HTTP 就绪
  for (let i = 0; i < 40; i++) {
    await sleep(500);
    try {
      const r = await fetch("http://127.0.0.1:8787/api/scan/status");
      if (r.ok) return { url: "http://127.0.0.1:8787/" };
    } catch {}
  }
  throw new Error("Tauri 应用未在 20s 内就绪");
}

async function connectPage(cdpUrl) {
  const browser = await puppeteer.connect({ browserURL: cdpUrl, defaultViewport: null });
  for (let i = 0; i < 20; i++) {
    const pages = await browser.pages();
    const pg = pages.find((p) => p.url().includes("127.0.0.1:8787"));
    if (pg) return { browser, page: pg };
    await sleep(500);
  }
  throw new Error("CDP 目标页未找到");
}

async function launchChrome(url) {
  const browser = await puppeteer.launch({
    executablePath: CHROME, headless: "new",
    args: ["--window-size=1280,760", "--disable-gpu",
      `--user-data-dir=${path.join(__dirname, ".e2e-profile")}`, "--no-first-run"],
    defaultViewport: { width: 1280, height: 720 },
  });
  const page = await browser.newPage();
  await page.goto(url, { waitUntil: "domcontentloaded" });
  return { browser, page };
}

(async () => {
  let browser, page;
  const cleanupFns = [];
  if (args.cdp) {
    const { url } = await prepareTauri();
    ({ browser, page } = await connectPage(args.cdp));
    cleanupFns.push(async () => { try { execSync(`taskkill /IM ${EXE_NAME} /F`, { stdio: "ignore" }); } catch {} });
  } else {
    const base = args.base || "http://127.0.0.1:8787/";
    ({ browser, page } = await launchChrome(base));
  }

  const api = async (u, body) => {
    const r = await fetch("http://127.0.0.1:8787" + u, body ? {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    } : undefined);
    return r.json();
  };

  // 数据基线
  await page.goto("http://127.0.0.1:8787/?e2e=1", { waitUntil: "domcontentloaded" });
  await sleep(800);
  const gamesData = (await api("/api/games")).games;
  // 等启动扫描完成（扫描结束会 refreshCurrentView 重建球体并重置交互状态，必须先等它）
  for (let i = 0; i < 60; i++) {
    const st = await api("/api/scan/status");
    if (!st.running) break;
    await sleep(500);
  }
  await sleep(800);
  const favBefore = (await api("/api/favorites")).shots.length;
  const totalGames = gamesData.length;
  console.log(`[i] 数据基线：${totalGames} 个游戏，收藏 ${favBefore} 张`);

  // 重载页面：让页面侧扫描轮询状态归零，避免扫描完成回调在测试途中重建球体
  await page.reload({ waitUntil: "domcontentloaded" });
  await sleep(1200);

  // 等球体 live（rot 出现）+ 开场结束
  await page.waitForFunction(
    () => document.getElementById("sphere-stage")?.dataset.rot !== undefined,
    { timeout: 20000, polling: 300 });
  await sleep(4500);
  // 停自转
  await page.mouse.move(600, 380); await page.mouse.down();
  await page.mouse.move(660, 380, { steps: 4 }); await page.mouse.up();
  await sleep(3000);

  // T1 球体渲染
  await page.mouse.move(640, 400, { steps: 2 }); await sleep(400);
  await page.screenshot({ path: SHOTS + "/t1_sphere.png" });
  const rectsRaw = await page.evaluate(() => document.getElementById("sphere-stage").dataset.rects || "");
  const rects = rectsRaw.split(" | ").filter(Boolean).map((s) => {
    const m = s.match(/^(.*):(\d+),(\d+),(\d+)x(\d+),z(-?[\d.]+)$/);
    return m && { name: m[1], sx: +m[2], sy: +m[3], w: +m[4], h: +m[5], z: +m[6] };
  }).filter(Boolean);
  const expectPlanes = Math.max(totalGames, 14);
  ok("T1 封面球渲染出全部游戏", rects.length === expectPlanes, `rects=${rects.length}/${expectPlanes}`);
  if (!rects.length) throw new Error("无碰撞数据");

  // T2 hover：优先选 ≥2 张且可净增 2 收藏的正面封面
  const byName = new Map(gamesData.map((g) => [g.name, g]));
  const usable = rects
    .filter((r) => r.z > 0)
    .sort((a, b) => b.z - a.z);
  const frontSel = usable.find((r) => {
    const g = byName.get(r.name);
    return g && g.count >= 2 && g.count - g.fav_count >= 2;
  }) || usable[0];
  // 自校正悬停：每轮重读最新 rects，hover 到当前正面封面中心，命中即定格
  const parseRects = (raw) => raw.split(" | ").filter(Boolean).map((s) => {
    const m = s.match(/^(.*):(\d+),(\d+),(\d+)x(\d+),z(-?[\d.]+)$/);
    return m && { name: m[1], sx: +m[2], sy: +m[3], w: +m[4], h: +m[5], z: +m[6] };
  }).filter(Boolean);
  let cap = "", hovered = null;
  for (let i = 0; i < 12; i++) {
    const rr = await page.evaluate(() => document.getElementById("sphere-stage").dataset.rects || "");
    const list = parseRects(rr).filter((r) => r.z > 0).sort((a, b) => b.z - a.z);
    const cand = list.find((r) => r.name === frontSel.name) || list[0];
    if (!cand) { await sleep(250); continue; }
    await page.mouse.move(cand.sx, cand.sy, { steps: 2 });   // 画布 top=0，无需偏移
    await sleep(220);
    cap = await page.evaluate(() => document.getElementById("sphere-cap").innerHTML);
    if (cap.includes(cand.name)) { hovered = cand; break; }
  }
  const front = hovered || frontSel;
  await page.screenshot({ path: SHOTS + "/t2_hover.png" });
  if (!cap.includes(front.name)) {
    const dbg = await page.evaluate(() => ({
      cap: document.getElementById("sphere-cap").innerHTML,
      cursor: document.getElementById("sphere-canvas").style.cursor,
      rot: document.getElementById("sphere-stage").dataset.rot,
      rectsNow: (document.getElementById("sphere-stage").dataset.rects || "").slice(0, 200),
    }));
    console.log("[T2 debug]", JSON.stringify(dbg, null, 1));
  }
  ok("T2 hover 标题条", cap.includes(front.name), `game=${front.name}`);

  // T3 点击封面 → 展开动画 → 详情页
  await page.mouse.click(front.sx, front.sy);
  await sleep(1700);
  const gameApi = byName.get(front.name);
  const detail = await page.evaluate(() => ({
    hash: location.hash,
    headline: document.querySelector(".detail-headline")?.textContent || "",
    shots: document.querySelectorAll(".shot").length,
  }));
  await page.screenshot({ path: SHOTS + "/t3_detail.png" });
  const hashName = decodeURIComponent((detail.hash || "").replace(/^#\/game\//, ""));
  if (hashName !== front.name) {
    const dbg = await page.evaluate(() => ({
      hash: location.hash,
      rot: document.getElementById("sphere-stage")?.dataset.rot,
      rectsNow: (document.getElementById("sphere-stage")?.dataset.rects || "").slice(0, 200),
      cursor: document.getElementById("sphere-canvas")?.style.cursor,
      viewHead: document.getElementById("view").innerHTML.slice(0, 120),
    }));
    console.log("[T3 debug]", JSON.stringify(dbg, null, 1));
  }
  ok("T3 点击封面进入详情页",
    hashName === front.name && detail.headline.includes(front.name) && detail.shots === gameApi.count,
    `hash=${hashName} shots=${detail.shots}/${gameApi.count}`);

  // T4 网格 ♥ 收藏 → 收藏过滤
  await page.click(".shot .heart");
  let heartOn = false;
  for (let i = 0; i < 15 && !heartOn; i++) {
    await sleep(200);
    heartOn = await page.evaluate(() => document.querySelector(".shot .heart").classList.contains("on"));
  }
  await page.click("#btn-gfavonly");
  let favFiltered = 0;
  for (let i = 0; i < 15; i++) {
    await sleep(300);
    favFiltered = await page.evaluate(() => document.querySelectorAll(".shot").length);
    const headline = await page.evaluate(() => document.querySelector(".detail-headline")?.textContent || "");
    if (favFiltered >= 1 && headline.includes("（收藏）")) break;
  }
  await page.screenshot({ path: SHOTS + "/t4_fav_filter.png" });
  if (!(heartOn && favFiltered >= 1)) {
    const dbg = await page.evaluate(() => ({
      hash: location.hash,
      headline: document.querySelector(".detail-headline")?.textContent || "",
      viewHead: document.getElementById("view").innerHTML.slice(0, 200),
      tbLeft: document.getElementById("tb-left")?.innerHTML || "",
    }));
    console.log("[T4 debug]", JSON.stringify(dbg, null, 1));
  }
  ok("T4 网格♥收藏+收藏过滤", heartOn && favFiltered >= 1,
    `heartOn=${heartOn} favShots=${favFiltered}`);
  await page.click("#btn-gfavonly");   // 关过滤
  await sleep(700);

  // T5 灯箱：信息面板 + F 收藏另一张未收藏的
  const unfavIdx = await page.evaluate(() => {
    const idx = [...document.querySelectorAll(".shot .heart")].findIndex((h) => !h.classList.contains("on"));
    return idx;
  });
  await page.click(`.shot[data-i="${unfavIdx}"]`);
  await sleep(700);
  const lb = await page.evaluate(() => ({
    visible: !document.getElementById("lightbox").classList.contains("hidden"),
    meta: document.getElementById("lb-meta")?.textContent || "",
  }));
  await page.keyboard.press("ArrowRight"); await sleep(300);
  await page.keyboard.press("f"); await sleep(400);
  const favAfter2 = (await api("/api/favorites")).shots.length;
  await page.screenshot({ path: SHOTS + "/t5_lightbox.png" });
  ok("T5 灯箱信息+F收藏", lb.visible && lb.meta.includes("×") && favAfter2 === favBefore + 2,
    `meta="${lb.meta.slice(0, 40)}" favs=${favBefore}→${favAfter2}`);
  await page.keyboard.press("Escape"); await sleep(650);   // 等 FLIP 退场（350ms）完全结束

  // T9 右键 = 返回上一视图
  await page.mouse.click(640, 300, { button: "right" });
  await sleep(1000);
  const backOk = await page.evaluate(() =>
    (location.hash === "#/" || location.hash === "") &&
    !!document.getElementById("sphere-canvas"));
  await page.screenshot({ path: SHOTS + "/t9_rightclick_back.png" });
  ok("T9 右键返回封面球", backOk, `hash=${await page.evaluate(() => location.hash)}`);

  // T6 首页收藏视图（设置 → 查看收藏）
  await page.evaluate(() => { location.hash = "#/"; }); await sleep(700);
  await page.click("#btn-gear"); await sleep(500);
  await page.click("#btn-goto-favs"); await sleep(700);
  const favView = await page.evaluate(() => ({
    title: document.querySelector(".detail-headline")?.textContent || "",
    shots: document.querySelectorAll(".shot").length,
  }));
  await page.screenshot({ path: SHOTS + "/t6_fav_home.png" });
  ok("T6 首页收藏视图", favView.title.includes("全部收藏") && favView.shots === favAfter2,
    JSON.stringify(favView));

  // T7 刷新持久
  await page.reload({ waitUntil: "domcontentloaded" }); await sleep(1000);
  await page.click("#btn-gear"); await sleep(500);
  await page.click("#btn-goto-favs"); await sleep(700);
  const persisted = await page.evaluate(() => document.querySelectorAll(".shot").length);
  if (persisted !== favAfter2) {
    console.log("[T7 debug] favAfter2 =", favAfter2, "persisted =", persisted,
      "headline =", await page.evaluate(() => document.querySelector(".detail-headline")?.textContent || ""));
  }
  ok("T7 收藏刷新后持久", persisted === favAfter2, `shots=${persisted}/${favAfter2}`);

  // T8 返回按钮 → 退场动画 230ms → 缓存秒建封面球（无“加载中”白帧）
  await page.click("#btn-back"); await sleep(320);
  const instantSphere = await page.evaluate(() =>
    !!document.getElementById("sphere-canvas") &&
    !document.querySelector(".empty .big"));   // 不应出现“加载中…”空态
  await sleep(1000);
  const backSphere = await page.evaluate(
    () => !!document.getElementById("sphere-canvas") &&
      (document.getElementById("sphere-stage").dataset.rot || "") !== "");
  await page.screenshot({ path: SHOTS + "/t8_back_sphere.png" });
  ok("T8 返回封面球直入live", backSphere && instantSphere,
    `instant=${instantSphere} live=${backSphere}`);

  fs.writeFileSync(SHOTS + "/result.txt", results.join("\n"));
  for (const fn of cleanupFns) await fn();
  await browser.close();
  const fails = results.filter((r) => r.startsWith("FAIL")).length;
  console.log(`\n${results.length - fails}/${results.length} 通过`);
  process.exit(fails ? 1 : 0);
})().catch((e) => { console.error("E2E 崩溃:", e.message); process.exit(2); });
