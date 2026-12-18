// ==UserScript==
// @name         PianKu 影片助手
// @namespace    local.m3u8.helper
// @version      4.5
// @description  支持 Jable / MissAV：一键推送 PianKu + 跨标签批量队列 + 番号已下标记 + 自动采集双站演员档案(头像/身高/三围/生日/双站名)与详情全属性(发行日期/日文原题/类型/系列/发行商/导演/标签)
// @match        *://*.jable.tv/*
// @match        *://*.missav.ai/*
// @match        *://*.missav.ws/*
// @match        *://*.missav.live/*
// @grant        GM_setClipboard
// @grant        GM_getValue
// @grant        GM_setValue
// @grant        GM_addValueChangeListener
// @grant        GM_xmlhttpRequest
// @grant        GM_registerMenuCommand
// @grant        GM_openInTab
// @grant        GM_info
// @grant        unsafeWindow
// @connect      127.0.0.1
// @connect      localhost
// @updateURL    http://127.0.0.1:17980/m3u8-batch-helper.user.js
// @downloadURL  http://127.0.0.1:17980/m3u8-batch-helper.user.js
// @run-at       document-end
// ==/UserScript==

(function () {
  "use strict";

  const TUNNELDL_BASE = "http://127.0.0.1:17980";
  const TUNNELDL_PUSH_URL = `${TUNNELDL_BASE}/push`;
  const TUNNELDL_CODES_URL = `${TUNNELDL_BASE}/downloaded-codes`;
  const TUNNELDL_SYNC_MEDIA_URL = `${TUNNELDL_BASE}/sync-catalog-media`;
  const PIANKU_SCRIPT_URL = `${TUNNELDL_BASE}/m3u8-batch-helper.user.js`;

  function openScriptInstallPage() {
    if (typeof GM_openInTab === "function") {
      GM_openInTab(PIANKU_SCRIPT_URL, { active: true });
    } else {
      window.open(PIANKU_SCRIPT_URL, "_blank");
    }
  }

  function checkAndUpdateScript() {
    const localVer =
      (typeof GM_info !== "undefined" && GM_info?.script?.version) || "4.4";
    GM_xmlhttpRequest({
      method: "GET",
      url: PIANKU_SCRIPT_URL,
      timeout: 4000,
      onload: (res) => {
        if (res.status < 200 || res.status >= 300) {
          alert(`获取脚本失败 (HTTP ${res.status})，请确认 PianKu 已启动。`);
          return;
        }
        const m = (res.responseText || "").match(/@version\s+(\S+)/);
        const remoteVer = m ? m[1].trim() : "";
        if (remoteVer && remoteVer === localVer) {
          if (
            !confirm(
              `当前脚本已是最新版本 (v${localVer})。\n是否仍要打开安装页刷新（同步最新配对 token）？`
            )
          ) {
            return;
          }
        }
        openScriptInstallPage();
      },
      onerror: () => {
        alert(`无法连接 PianKu 本地服务 (${TUNNELDL_BASE})，请确认 PianKu 客户端已启动。`);
      },
      ontimeout: () => {
        alert(`连接 PianKu 超时 (${TUNNELDL_BASE})，请确认 PianKu 客户端已启动。`);
      },
    });
  }

  // PianKu 推送服务配对 token（从 PianKu 一键复制或通过更新 URL 获取时会自动预填，无需手动配置）。
  const DEFAULT_PIANKU_TOKEN = "";
  const PIANKU_TOKEN_KEY = "pianku_push_token_v1";
  function getPiankuToken() {
    const saved = String(GM_getValue(PIANKU_TOKEN_KEY, "") || "").trim();
    return saved || DEFAULT_PIANKU_TOKEN;
  }
  function authHeaders(extra) {
    return Object.assign({ "X-PianKu-Token": getPiankuToken() }, extra || {});
  }
  function promptPiankuToken() {
    const cur = getPiankuToken();
    const v = prompt("粘贴 PianKu「设置 → 下载」里的配对 token：", cur);
    if (v !== null) {
      GM_setValue(PIANKU_TOKEN_KEY, v.trim());
      fetchDownloadedCodes().then(() => markListPage());
    }
  }
  let warnedUnauthorized = false;
  function showAuthNotice() {
    if (document.getElementById("pianku-auth-notice")) return;
    const tip = document.createElement("button");
    tip.id = "pianku-auth-notice";
    tip.type = "button";
    tip.textContent = "⚠️ PianKu 配对 token 未配置，点此填写";
    Object.assign(tip.style, {
      position: "fixed",
      right: "14px",
      bottom: "14px",
      zIndex: "99999",
      padding: "7px 12px",
      borderRadius: "999px",
      border: "1px solid rgba(255,255,255,0.25)",
      background: "#b45309",
      color: "#fff",
      fontSize: "12px",
      fontWeight: "600",
      cursor: "pointer",
      boxShadow: "0 4px 14px rgba(0,0,0,0.35)",
    });
    tip.onclick = promptPiankuToken;
    document.body.appendChild(tip);
  }
  function clearAuthNotice() {
    warnedUnauthorized = false;
    document.getElementById("pianku-auth-notice")?.remove();
  }
  function handleUnauthorized(res) {
    if (res.status !== 401) return;
    showAuthNotice();
    if (warnedUnauthorized) return;
    warnedUnauthorized = true;
    console.warn("[PianKu] 推送 token 不正确或未设置，请用油猴菜单「设置 PianKu 配对 token」填写。");
  }

  const SITE_GROUP = /missav/i.test(location.hostname)
    ? "missav"
    : /jable/i.test(location.hostname)
    ? "jable"
    : location.hostname.replace(/^www\./, "");
  const STORE_KEY = `fm3u8_batch_queue_${SITE_GROUP}`;

  let doneCodes = new Set();
  let activeCodes = new Set();
  let hideDownloaded = false;
  const LAST_ACTRESS_KEY = "tdl_last_actress_v1";

  function getQueue() {
    const q = GM_getValue(STORE_KEY, []);
    return Array.isArray(q) ? q : [];
  }

  function setQueue(q) {
    GM_setValue(STORE_KEY, q);
  }

  function extractVideoCode(text) {
    if (!text) return null;
    const upper = String(text).toUpperCase();
    const fc2 = upper.match(/FC2[\s_-]*(?:PPV[\s_-]*)?(\d{5,8})/);
    if (fc2) return `FC2-PPV-${fc2[1]}`;
    const std = upper.match(/(?:^|[^A-Z0-9])([A-Z0-9]{2,6}-\d{2,5}[A-Z]?)(?=$|[^A-Z0-9])/);
    if (std) {
      const prefix = std[1].split("-")[0];
      const letters = (prefix.match(/[A-Z]/g) || []).length;
      if (letters >= 2) return std[1];
    }
    return null;
  }

  function fetchDownloadedCodes() {
    return new Promise((resolve) => {
      GM_xmlhttpRequest({
        method: "GET",
        url: TUNNELDL_CODES_URL,
        headers: authHeaders(),
        timeout: 3000,
        onload: (res) => {
          handleUnauthorized(res);
          if (res.status >= 200 && res.status < 300) {
            clearAuthNotice();
            try {
              const data = JSON.parse(res.responseText || "{}");
              doneCodes = new Set((data.codes || []).map((c) => String(c).toUpperCase()));
              activeCodes = new Set((data.active_codes || []).map((c) => String(c).toUpperCase()));
              resolve(true);
              return;
            } catch (_) {}
          }
          resolve(false);
        },
        onerror: () => resolve(false),
        ontimeout: () => resolve(false),
      });
    });
  }

  function isValidVideoM3u8(u) {
    return typeof u === "string" && /^https?:\/\//i.test(u) && /\.m3u8/i.test(u) && !/saawsedge\.com/i.test(u);
  }

  function findM3u8Url() {
    try {
      const hls = unsafeWindow.hls;
      if (hls && isValidVideoM3u8(hls.url)) return hls.url;
      if (hls && hls.config && isValidVideoM3u8(hls.config.url)) return hls.config.url;
    } catch (_) {}

    if (isValidVideoM3u8(unsafeWindow.hlsUrl)) {
      return unsafeWindow.hlsUrl;
    }

    for (const s of document.querySelectorAll("script")) {
      const m = s.textContent.match(/['"](https?:\/\/[^'"]+\.m3u8[^'"]*)['"]/i);
      if (m && isValidVideoM3u8(m[1])) return m[1];
    }
    return null;
  }

  function findTitleElement() {
    return (
      document.querySelector(".header-left h4") ||
      document.querySelector(".mt-4 h1.text-nord6") ||
      document.querySelector("h1.text-nord6")
    );
  }

  function safeFilename(title) {
    return (title || "video")
      .replace(/[\\/:*?"<>|\r\n\t]+/g, "_")
      .replace(/\s+/g, " ")
      .trim()
      .slice(0, 80);
  }

  function flash(btn, okText, ms = 1600) {
    const old = btn.dataset.orig || btn.textContent;
    btn.dataset.orig = old;
    btn.textContent = okText;
    clearTimeout(btn._t);
    btn._t = setTimeout(() => {
      btn.textContent = old;
    }, ms);
  }

  function toAbsUrl(u) {
    if (!u) return "";
    try {
      return new URL(u, location.href).href;
    } catch (_) {
      return "";
    }
  }

  function parseMissavDetailInfo(root = document) {
    const meta = {
      jp_title: "",
      actress_jp: "",
      release_date: "",
      genres: [],
      series: "",
      maker: "",
      director: "",
      label: "",
    };
    let actress = "";

    // Scan MissAV info rows ("发行日期:", "标题:", "女优:", "类型:", "系列:", "发行商:", "导演:", "标签:")
    const rows = root.querySelectorAll(".text-secondary, .space-y-2 > div, .mt-4 div, main div");
    for (const el of rows) {
      if (el.children.length > 12) continue;
      const raw = (el.textContent || "").replace(/\s+/g, " ").trim();
      if (!raw || raw.length > 450) continue;

      const splitColon = (prefixes) => {
        for (const p of prefixes) {
          const re = new RegExp(`^${p}\\s*[:：]\\s*(.+)$`, "i");
          const m = raw.match(re);
          if (m) return m[1].trim();
        }
        return null;
      };

      let val;
      if ((val = splitColon(["发行日期", "發行日期", "Release date"]))) {
        const m = val.match(/\d{4}-\d{2}-\d{2}/);
        if (m) meta.release_date = m[0];
      } else if ((val = splitColon(["标题", "標題", "Title"]))) {
        if (!meta.jp_title) meta.jp_title = val;
      } else if ((val = splitColon(["女优", "女優", "Actress"]))) {
        // Handle nested aliases like "滨崎里绪 (森下绘梨香、筱原绘梨香) (浜崎りお（森下えりか、篠原絵梨香）)"
        // Strip parenthesized groups when splitting multiple actresses, then take the first actress's primary name
        const topLevel = val
          .replace(/[（(][^()（）]*(?:[（(][^()（）]*[）)][^()（）]*)*[）)]/g, (grp) => {
            const inner = grp.slice(1, -1).trim();
            const innerPrimary = inner.split(/[（(]/)[0].trim();
            if (innerPrimary && !meta.actress_jp && /[\u3040-\u30FF]/.test(innerPrimary)) {
              meta.actress_jp = innerPrimary;
            }
            return " ";
          })
          .trim();
        const firstActor = topLevel.split(/[,，、]/)[0].trim();
        if (firstActor && !actress) actress = firstActor;
      } else if ((val = splitColon(["类型", "類型", "Genres"]))) {
        if (!meta.genres.length) {
          meta.genres = val
            .split(/[,，、]/)
            .map((s) => s.trim())
            .filter(Boolean);
        }
      } else if ((val = splitColon(["系列", "Series"]))) {
        if (!meta.series) meta.series = val;
      } else if ((val = splitColon(["发行商", "發行商", "Maker"]))) {
        if (!meta.maker) meta.maker = val;
      } else if ((val = splitColon(["导演", "導演", "Director"]))) {
        if (!meta.director) meta.director = val;
      } else if ((val = splitColon(["标签", "標籤", "Label"]))) {
        if (!meta.label) meta.label = val;
      }
    }
    return { actress, meta };
  }

  function findDetailMeta() {
    const cover_url = toAbsUrl(
      document.querySelector('meta[property="og:image"]')?.getAttribute("content") ||
        document.querySelector("video")?.getAttribute("poster") ||
        ""
    );
    let actress = "";
    let avatar_url = "";
    let meta = {
      jp_title: "",
      actress_jp: "",
      release_date: "",
      genres: [],
      series: "",
      maker: "",
      director: "",
      label: "",
    };

    if (SITE_GROUP === "missav") {
      const parsed = parseMissavDetailInfo();
      actress = parsed.actress;
      meta = parsed.meta;
      if (!actress) {
        // 只认影片信息区内的女优链接，排除导航栏「女优排行」等
        const missavActor = Array.from(document.querySelectorAll('a[href*="/actresses/"]')).find((a) => {
          const href = a.getAttribute("href") || "";
          const txt = (a.textContent || "").trim();
          return /\/actresses\/[^/?#]+/.test(href) && !/排行|ranking/i.test(txt + href) && !a.closest("nav, header");
        });
        if (missavActor) actress = (missavActor.textContent || "").trim();
      }
    } else {
      // Jable detail page model badge (placeholder circle has single char textContent, real name is in title/data-original-title)
      const jableModel = document.querySelector(".models a.model, .header-left .models a");
      if (jableModel) {
        const img = jableModel.querySelector("img");
        const titledEl = jableModel.querySelector("[data-original-title], [title]");
        const rawActress = (
          img?.getAttribute("data-original-title") ||
          img?.getAttribute("title") ||
          img?.getAttribute("alt") ||
          jableModel.getAttribute("data-original-title") ||
          jableModel.getAttribute("title") ||
          titledEl?.getAttribute("data-original-title") ||
          titledEl?.getAttribute("title") ||
          jableModel.textContent ||
          ""
        ).trim();
        actress = rawActress.length > 1 ? rawActress : "";
        avatar_url = toAbsUrl(img?.getAttribute("data-src") || img?.getAttribute("src") || "");
      }
    }

    // 详情页没标女优时（如 IMGN-008「喜万里」），回退到最近浏览的演员列表页
    if (!actress) {
      const ctx = GM_getValue(LAST_ACTRESS_KEY, null);
      if (ctx && ctx.name && Date.now() - (ctx.ts || 0) < 6 * 3600 * 1000) actress = ctx.name;
    }

    return {
      page_url: location.href,
      actress,
      cover_url,
      avatar_url,
      meta,
    };
  }

  function findListPageActressHeader() {
    let actress = "";
    let avatar_url = "";
    let height = "";
    let measurements = "";
    let birthday = "";
    let actress_url = "";

    if (SITE_GROUP === "jable" && /\/models\//i.test(location.pathname)) {
      actress_url = location.origin + location.pathname;
      const BAD = /^(選片|选片|女優|女优|演員|演员|分類|分类|最新|熱門|热门)$/;
      const cands = Array.from(
        document.querySelectorAll(".title-box h2, .model-info h2, .info-header h2, .models h2, h2, h1")
      )
        .map((e) => (e.textContent || "").replace(/\s+/g, " ").trim())
        .filter((t) => t && !BAD.test(t) && t.length <= 30);
      actress = cands[0] || "";
      if (!actress) {
        actress = (document.title || "").split(/[-–|]/)[0].replace(/(女優|女优|影片).*/, "").trim();
      }
      if (BAD.test(actress)) actress = "";
    } else if (SITE_GROUP === "missav" && /\/actresses\//i.test(location.pathname)) {
      actress_url = location.origin + location.pathname;
      const h = document.querySelector("h4, h1");
      if (h) {
        actress = (h.textContent || "")
          .replace(/[\r\n]+/g, " ")
          .replace(/\s*出演的\s*AV.*$/i, "")
          .trim();
      }
      // MissAV actress profile header card (avatar + height/measurements + birthday)
      const img = document.querySelector('img[class*="rounded-full"], img[src*="actress"]');
      if (img) {
        avatar_url = toAbsUrl(img.getAttribute("data-src") || img.getAttribute("src") || "");
      }
      const cardText = (
        img?.closest("div[class*='bg-']")?.textContent ||
        document.body.innerText.slice(0, 1200)
      ).replace(/\s+/g, " ");
      const hm = cardText.match(/(\d{3}\s*cm)/i);
      if (hm) height = hm[1].replace(/\s+/g, "");
      const bm = cardText.match(/(\d{2}[A-Z]+\s*-\s*\d{2}\s*-\s*\d{2})/i);
      if (bm) measurements = bm[1].replace(/\s+/g, " ");
      const dob = cardText.match(/(\d{4}-\d{2}-\d{2})/);
      if (dob) birthday = dob[1];
    }

    return { actress, avatar_url, height, measurements, birthday, actress_url };
  }

  function syncCatalogMedia(items) {
    return new Promise((resolve, reject) => {
      GM_xmlhttpRequest({
        method: "POST",
        url: TUNNELDL_SYNC_MEDIA_URL,
        headers: authHeaders({ "Content-Type": "application/json" }),
        data: JSON.stringify(items),
        timeout: 25000,
        onload: (res) => {
          if (res.status >= 200 && res.status < 300) {
            clearAuthNotice();
            try {
              resolve(JSON.parse(res.responseText || "{}"));
            } catch (_) {
              resolve({ ok: true, updated: items.length });
            }
          } else {
            reject(new Error(`HTTP ${res.status}`));
          }
        },
        onerror: () => reject(new Error("连接 PianKu 失败")),
        ontimeout: () => reject(new Error("同步超时")),
      });
    });
  }

  function toTunnelPayload(items) {
    return items.map((it) => ({
      title: it.title,
      url: it.url,
      headers: it.referer ? { Referer: it.referer } : {},
      actress: it.actress || "",
      page_url: it.page_url || "",
      cover_url: it.cover_url || "",
      avatar_url: it.avatar_url || "",
      meta: it.meta || {},
    }));
  }

  function pushToTunnelDL(items) {
    const payload = toTunnelPayload(items);
    return new Promise((resolve, reject) => {
      GM_xmlhttpRequest({
        method: "POST",
        url: TUNNELDL_PUSH_URL,
        headers: authHeaders({ "Content-Type": "application/json" }),
        data: JSON.stringify(payload),
        timeout: 5000,
        onload: (res) => {
          if (res.status === 401) {
            reject(new Error("PianKu 配对 token 不正确或未设置：请用油猴菜单「设置 PianKu 配对 token」填写"));
            return;
          }
          if (res.status >= 200 && res.status < 300) {
            clearAuthNotice();
            try {
              const data = JSON.parse(res.responseText || "{}");
              resolve(data);
            } catch (_) {
              resolve({ ok: true, added: payload.length });
            }
          } else {
            reject(new Error(`HTTP ${res.status}`));
          }
        },
        onerror: () => reject(new Error("连接失败，请确认 PianKu 客户端已启动")),
        ontimeout: () => reject(new Error("连接超时")),
      });
    });
  }

  // ==================== 列表页自动标记已下载番号 ====================
  function findListCards() {
    // Jable 列表卡片
    const jableCards = Array.from(document.querySelectorAll(".video-img-box"));
    if (jableCards.length > 0) {
      return jableCards.map((el) => ({
        card: el.closest("[class*='col-']") || el,
        thumb: el.querySelector(".img-box") || el,
        text: el.textContent + " " + (el.querySelector("a")?.getAttribute("href") || ""),
      }));
    }

    // MissAV 列表卡片 (Tailwind grid items containing .thumbnail)
    const missavThumbs = Array.from(document.querySelectorAll(".thumbnail"));
    if (missavThumbs.length > 0) {
      return missavThumbs.map((thumb) => {
        const card = thumb.parentElement || thumb;
        const href = thumb.querySelector("a")?.getAttribute("href") || card.querySelector("a")?.getAttribute("href") || "";
        return {
          card,
          thumb,
          text: (card.textContent || "") + " " + href,
        };
      });
    }

    return [];
  }

  // 列表页：静默录入（无弹窗）。演员资料 + 本页已下载影片的封面/链接，每个番号只同步一次
  const LIST_SYNCED_KEY = "tdl_list_synced_v2";
  let listSyncStarted = false;

  async function autoSyncListPage() {
    if (listSyncStarted) return;
    const cards = findListCards();
    if (cards.length === 0) return;
    listSyncStarted = true;

    const header = findListPageActressHeader();
    if (header.actress) GM_setValue(LAST_ACTRESS_KEY, { name: header.actress, ts: Date.now() });
    const synced = new Set(GM_getValue(LIST_SYNCED_KEY, []));
    const base = {
      source: SITE_GROUP,
      actress: header.actress,
      actress_jp: SITE_GROUP === "jable" ? header.actress : "",
      actress_url: header.actress_url,
      height: header.height,
      measurements: header.measurements,
      birthday: header.birthday,
      avatar_url: header.avatar_url,
      referer: location.origin + "/",
    };

    const payload = [];
    for (const { card, thumb, text } of cards) {
      const code = extractVideoCode(text);
      if (!code || !doneCodes.has(code) || synced.has(`${SITE_GROUP}:${code}`)) continue;
      const linkEl = thumb.querySelector("a") || card.querySelector("a");
      const imgEl = thumb.querySelector("img") || card.querySelector("img");
      const titleEl = card.querySelector(".title, h6, a.text-secondary");
      payload.push({
        ...base,
        code,
        title: (titleEl?.textContent || "").trim(),
        page_url: toAbsUrl(linkEl?.getAttribute("href") || ""),
        cover_url: toAbsUrl(imgEl?.getAttribute("data-src") || imgEl?.getAttribute("src") || ""),
      });
    }

    try {
      // 先同步演员资料（头像/身高三围/生日/主页链接）
      if (header.actress) {
        await syncCatalogMedia([{ ...base, code: "", page_url: "", cover_url: "" }]);
      }
      for (const item of payload) {
        await syncCatalogMedia([item]);
        synced.add(`${SITE_GROUP}:${item.code}`);
        GM_setValue(LIST_SYNCED_KEY, Array.from(synced));
      }
    } catch (_) {
      listSyncStarted = false; // TunnelDL 未启动时，下次刷新再试
    }
  }

  function markListPage() {
    const items = findListCards();
    if (items.length === 0) return;

    let doneCnt = 0;
    let activeCnt = 0;

    for (const { card, thumb, text } of items) {
      const code = extractVideoCode(text);
      const isDone = code && doneCodes.has(code);
      const isActive = code && activeCodes.has(code);

      if (isDone) doneCnt++;
      if (isActive) activeCnt++;

      const oldBadge = thumb.querySelector(".tdl-code-badge");
      if (oldBadge) oldBadge.remove();

      if (isDone || isActive) {
        if (getComputedStyle(thumb).position === "static") {
          thumb.style.position = "relative";
        }
        const badge = document.createElement("div");
        badge.className = "tdl-code-badge";
        badge.textContent = isDone ? `✓ 已下载` : `⏳ 下载中`;
        Object.assign(badge.style, {
          position: "absolute",
          top: "6px",
          right: "6px",
          zIndex: "30",
          padding: "2px 8px",
          borderRadius: "999px",
          fontSize: "11px",
          fontWeight: "700",
          color: "#fff",
          background: isDone ? "rgba(22, 163, 74, 0.92)" : "rgba(37, 99, 235, 0.92)",
          boxShadow: "0 2px 8px rgba(0,0,0,0.45)",
          pointerEvents: "none",
        });
        thumb.appendChild(badge);
      }

      if (isDone) {
        card.style.opacity = hideDownloaded ? "" : "0.42";
        card.style.display = hideDownloaded ? "none" : "";
      } else {
        card.style.opacity = "";
        card.style.display = "";
      }
    }

  }

  // ==================== 详情页标题悬浮面板 ====================
  function attachHoverPopover() {
    const titleEl = findTitleElement();
    if (!titleEl || titleEl.dataset.m3u8Bound) return;
    titleEl.dataset.m3u8Bound = "1";
    titleEl.style.cursor = "pointer";

    const pageCode = extractVideoCode(titleEl.textContent + " " + location.pathname);
    if (pageCode && (doneCodes.has(pageCode) || activeCodes.has(pageCode))) {
      const tag = document.createElement("span");
      const isDone = doneCodes.has(pageCode);
      tag.textContent = isDone ? ` ✓ 已下载 (${pageCode})` : ` ⏳ 下载中 (${pageCode})`;
      Object.assign(tag.style, {
        display: "inline-block",
        marginLeft: "8px",
        padding: "2px 8px",
        borderRadius: "999px",
        fontSize: "12px",
        fontWeight: "700",
        verticalAlign: "middle",
        color: "#fff",
        background: isDone ? "#16a34a" : "#2563eb",
      });
      titleEl.appendChild(tag);

      // Silently enrich already-downloaded video's catalog metadata (e.g. MissAV 图5 details & cover)
      if (isDone) {
        const detail = findDetailMeta();
        syncCatalogMedia([
          {
            code: pageCode,
            source: SITE_GROUP,
            title: titleEl.textContent
              .replace(/\s*[✓⏳]\s*(?:已下载|下载中)\s*\([^)]+\)\s*$/, "")
              .trim(),
            actress: detail.actress,
            actress_jp: detail.meta?.actress_jp || "",
            page_url: detail.page_url,
            cover_url: detail.cover_url,
            avatar_url: detail.avatar_url,
            referer: location.origin + "/",
            meta: detail.meta,
          },
        ]).catch(() => {});
      }
    }

    const pop = document.createElement("div");
    pop.id = "m3u8-title-popover";
    Object.assign(pop.style, {
      position: "fixed",
      zIndex: "999999",
      display: "none",
      flexDirection: "column",
      gap: "10px",
      width: "460px",
      maxWidth: "92vw",
      padding: "12px",
      borderRadius: "10px",
      background: "rgba(24, 24, 28, 0.96)",
      color: "#f4f4f5",
      border: "1px solid rgba(255,255,255,0.14)",
      boxShadow: "0 10px 30px rgba(0,0,0,0.5)",
      backdropFilter: "blur(8px)",
      fontFamily: "system-ui, -apple-system, sans-serif",
      fontSize: "13px",
      lineHeight: "1.4",
    });

    const mkBtn = (label, bg, onClick) => {
      const b = document.createElement("button");
      b.type = "button";
      b.textContent = label;
      Object.assign(b.style, {
        border: "none",
        borderRadius: "6px",
        padding: "5px 10px",
        color: "#fff",
        background: bg,
        cursor: "pointer",
        fontSize: "12px",
        fontWeight: "600",
      });
      b.onmouseenter = () => (b.style.opacity = "0.85");
      b.onmouseleave = () => (b.style.opacity = "1");
      b.onclick = (e) => {
        e.stopPropagation();
        onClick(b);
      };
      return b;
    };

    const getTitle = () =>
      titleEl.textContent.replace(/\s*[✓⏳]\s*(?:已下载|下载中)\s*\([^)]+\)\s*$/, "").trim();

    const preview = document.createElement("div");
    Object.assign(preview.style, {
      fontSize: "11px",
      color: "#a1a1aa",
      wordBreak: "break-all",
      maxHeight: "34px",
      overflow: "hidden",
      textOverflow: "ellipsis",
    });

    const topRow = document.createElement("div");
    Object.assign(topRow.style, { display: "flex", flexWrap: "wrap", gap: "6px" });

    topRow.appendChild(
      mkBtn("⚡ 推送到 PianKu", "#2563eb", async (b) => {
        const url = findM3u8Url();
        if (!url) return flash(b, "未检测到(可先点播放)");
        const meta = findDetailMeta();
        const item = {
          title: safeFilename(getTitle()),
          url,
          referer: location.origin + "/",
          ...meta,
        };
        try {
          await pushToTunnelDL([item]);
          flash(b, "已推送到 PianKu ✓");
          fetchDownloadedCodes();
        } catch (err) {
          flash(b, err.message || "推送失败", 2400);
        }
      })
    );

    topRow.appendChild(
      mkBtn("+ 加入队列", "#10b981", (b) => {
        const url = findM3u8Url();
        if (!url) return flash(b, "未检测到(可先点播放)");
        const title = safeFilename(getTitle());
        const q = getQueue();
        const exists = q.findIndex((it) => it.title === title || it.url === url);
        const meta = findDetailMeta();
        const item = { title, url, referer: location.origin + "/", ...meta };
        if (exists >= 0) {
          q[exists] = item;
          setQueue(q);
          renderQueue();
          return flash(b, "已更新链接 ✓");
        }
        q.push(item);
        setQueue(q);
        renderQueue();
        flash(b, `已加入 (${q.length}) ✓`);
      })
    );

    topRow.appendChild(
      mkBtn("仅标题", "#6366f1", (b) => {
        GM_setClipboard(getTitle());
        flash(b, "已复制 ✓");
      })
    );

    topRow.appendChild(
      mkBtn("仅链接", "#f59e0b", (b) => {
        const url = findM3u8Url();
        if (!url) return flash(b, "未检测到 m3u8");
        GM_setClipboard(url);
        flash(b, "已复制 ✓");
      })
    );

    const qBox = document.createElement("div");
    Object.assign(qBox.style, {
      borderTop: "1px solid rgba(255,255,255,0.12)",
      paddingTop: "8px",
      display: "flex",
      flexDirection: "column",
      gap: "6px",
    });

    const qHeader = document.createElement("div");
    Object.assign(qHeader.style, {
      display: "flex",
      justifyContent: "space-between",
      alignItems: "center",
      gap: "6px",
    });

    const qTitle = document.createElement("span");
    Object.assign(qTitle.style, { fontSize: "12px", color: "#d4d4d8", fontWeight: "600" });

    const qActions = document.createElement("div");
    Object.assign(qActions.style, { display: "flex", gap: "6px" });

    qActions.appendChild(
      mkBtn("🚀 批量推送", "#059669", async (b) => {
        const q = getQueue();
        if (!q.length) return flash(b, "队列为空");
        try {
          const res = await pushToTunnelDL(q);
          const cnt = typeof res.added === "number" ? res.added : q.length;
          setQueue([]);
          renderQueue();
          flash(b, `已推送 ${cnt} 条 ✓`);
          fetchDownloadedCodes();
        } catch (err) {
          flash(b, err.message || "推送失败", 2400);
        }
      })
    );

    qActions.appendChild(
      mkBtn("复制 JSON", "#475569", (b) => {
        const q = getQueue();
        if (!q.length) return flash(b, "队列为空");
        GM_setClipboard(JSON.stringify(toTunnelPayload(q), null, 2));
        flash(b, `已复制 ${q.length} 条 JSON ✓`);
      })
    );

    qActions.appendChild(
      mkBtn("清空", "#ef4444", (b) => {
        setQueue([]);
        renderQueue();
        flash(b, "已清空 ✓");
      })
    );

    qHeader.appendChild(qTitle);
    qHeader.appendChild(qActions);

    const qList = document.createElement("div");
    Object.assign(qList.style, {
      maxHeight: "180px",
      overflowY: "auto",
      display: "flex",
      flexDirection: "column",
      gap: "4px",
    });

    function renderQueue() {
      const q = getQueue();
      qTitle.textContent = `[${SITE_GROUP}] 批量队列 (${q.length})`;
      qList.innerHTML = "";
      if (!q.length) {
        const empty = document.createElement("div");
        empty.textContent = "暂无待下载项，点「+ 加入队列」可跨标签累计";
        Object.assign(empty.style, { fontSize: "12px", color: "#71717a", padding: "4px 0" });
        qList.appendChild(empty);
        return;
      }
      q.forEach((it, idx) => {
        const row = document.createElement("div");
        Object.assign(row.style, {
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          gap: "8px",
          padding: "4px 6px",
          borderRadius: "5px",
          background: "rgba(255,255,255,0.06)",
          fontSize: "12px",
        });
        const label = document.createElement("span");
        label.textContent = `${idx + 1}. ${it.title}`;
        Object.assign(label.style, {
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
          flex: "1",
        });
        label.title = `${it.title}\n${it.url}`;

        const del = document.createElement("button");
        del.type = "button";
        del.textContent = "×";
        Object.assign(del.style, {
          border: "none",
          background: "transparent",
          color: "#f87171",
          cursor: "pointer",
          fontSize: "14px",
          lineHeight: "1",
          padding: "0 4px",
        });
        del.onclick = (e) => {
          e.stopPropagation();
          const cur = getQueue();
          cur.splice(idx, 1);
          setQueue(cur);
          renderQueue();
        };

        row.appendChild(label);
        row.appendChild(del);
        qList.appendChild(row);
      });
    }

    if (typeof GM_addValueChangeListener === "function") {
      GM_addValueChangeListener(STORE_KEY, () => renderQueue());
    }

    qBox.appendChild(qHeader);
    qBox.appendChild(qList);
    pop.appendChild(preview);
    pop.appendChild(topRow);
    pop.appendChild(qBox);
    document.body.appendChild(pop);

    let hideTimer = null;
    const showPop = () => {
      clearTimeout(hideTimer);
      const url = findM3u8Url();
      preview.textContent = url ? `m3u8: ${url}` : "暂未检测到正片 m3u8（若未加载可先点一下播放）";
      renderQueue();
      const rect = titleEl.getBoundingClientRect();
      pop.style.left = `${Math.max(12, Math.min(rect.left, window.innerWidth - 480))}px`;
      pop.style.top = `${rect.bottom + 8}px`;
      pop.style.display = "flex";
    };
    const scheduleHide = () => {
      clearTimeout(hideTimer);
      hideTimer = setTimeout(() => {
        pop.style.display = "none";
      }, 220);
    };

    titleEl.addEventListener("mouseenter", showPop);
    titleEl.addEventListener("mouseleave", scheduleHide);
    pop.addEventListener("mouseenter", () => clearTimeout(hideTimer));
    pop.addEventListener("mouseleave", scheduleHide);
  }

  async function init() {
    await fetchDownloadedCodes();
    markListPage();
    attachHoverPopover();
    if (typeof GM_registerMenuCommand === "function") {
      GM_registerMenuCommand("只看未下载 / 显示全部", () => {
        hideDownloaded = !hideDownloaded;
        markListPage();
      });
      GM_registerMenuCommand("设置 PianKu 配对 token", promptPiankuToken);
      GM_registerMenuCommand("检查 / 更新脚本", checkAndUpdateScript);
    }
    setTimeout(() => {
      markListPage();
      attachHoverPopover();
      autoSyncListPage();
    }, 1200);
  }

  init();
})();
