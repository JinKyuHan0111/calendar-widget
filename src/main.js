"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const AUTH_REQUIRED = "AUTH_REQUIRED";
const LOGIN_CANCELLED = "LOGIN_CANCELLED";
const ALL_TAB = "__all__";
const REFRESH_MS = 5 * 60 * 1000;
const MAX_PILLS_PER_DAY = 2;
const WEEKDAYS = ["일", "월", "화", "수", "목", "금", "토"];
// Google Calendar 이벤트 colorId 팔레트
const EVENT_COLORS = {
  1: "#a4bdfc", 2: "#7ae7bf", 3: "#dbadff", 4: "#ff887c", 5: "#fbd75b", 6: "#ffb878",
  7: "#46d6db", 8: "#e1e1e1", 9: "#5484ed", 10: "#51b749", 11: "#dc2127",
};
const TIME_ZONE = Intl.DateTimeFormat().resolvedOptions().timeZone;

// ---------- 유틸 ----------

const $ = (id) => document.getElementById(id);

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value == null || value === false) continue;
    if (key === "class") node.className = value;
    else if (key === "style") for (const [k, v] of Object.entries(value)) node.style.setProperty(k, v);
    else if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else node.setAttribute(key, value === true ? "" : value);
  }
  for (const child of children.flat()) {
    if (child != null && child !== false) node.append(child);
  }
  return node;
}

const pad = (n) => String(n).padStart(2, "0");
const startOfDay = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate());
const firstOfMonth = (d) => new Date(d.getFullYear(), d.getMonth(), 1);
const addDays = (d, n) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
const dayKey = (d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const fmtTime = (d) => `${pad(d.getHours())}:${pad(d.getMinutes())}`;

function parseDay(s) {
  const [y, m, d] = s.split("-").map(Number);
  return new Date(y, m - 1, d);
}

function combine(dateStr, timeStr) {
  const [h, m] = (timeStr || "00:00").split(":").map(Number);
  const d = parseDay(dateStr);
  d.setHours(h, m, 0, 0);
  return d;
}

function toRFC3339(d) {
  const off = -d.getTimezoneOffset();
  const sign = off >= 0 ? "+" : "-";
  const abs = Math.abs(off);
  return `${dayKey(d)}T${fmtTime(d)}:00${sign}${pad(Math.floor(abs / 60))}:${pad(abs % 60)}`;
}

/** 버튼 내용을 바꾼다. google이면 G 로고가 붙은 "Google로 로그인" 스타일 버튼이 된다. */
function setButton(btn, label, { google = false, baseClass = "text-btn" } = {}) {
  btn.className = google ? "google-btn" : baseClass;
  btn.replaceChildren();
  if (google) btn.append($("g-logo").content.cloneNode(true));
  btn.append(label);
}

function errorText(e) {
  return typeof e === "string" ? e : e?.message || JSON.stringify(e);
}

// ---------- 상태 ----------

const DEFAULT_SETTINGS = {
  hidden: [], // 숨긴 캘린더 (calKey 목록)
  opacity: 0.85,
  pinned: true,
  weekStart: 0,
  defaultCalendar: null, // 새 일정 기본 캘린더 (calKey)
  activeTab: null, // 계정 이메일 또는 ALL_TAB
  accountNames: {}, // 이메일 → 탭 이름
};

function loadSettings() {
  try {
    const saved = JSON.parse(localStorage.getItem("settings") || "{}");
    return { ...DEFAULT_SETTINGS, ...saved, accountNames: { ...(saved.accountNames || {}) } };
  } catch {
    return { ...DEFAULT_SETTINGS, accountNames: {} };
  }
}

const state = {
  view: firstOfMonth(new Date()),
  selected: startOfDay(new Date()),
  today: dayKey(new Date()),
  settings: loadSettings(),
  configured: false,
  accounts: [], // { email, signed_in }
  calendars: [], // calendarList 항목 + accountId
  events: [], // 모든 계정의 일정 (normalize 결과)
  error: null,
  signingIn: false,
  signInSeq: 0,
  signInHint: null,
  loading: 0,
  lastSync: null,
  fetchSeq: 0,
};

function saveSettings() {
  localStorage.setItem("settings", JSON.stringify(state.settings));
}

// 같은 캘린더(예: 공휴일)를 두 계정이 함께 구독할 수 있어서 계정과 묶어서 구분한다.
const calKey = (accountId, calendarId) => `${accountId}|${calendarId}`;
function splitKey(key) {
  const i = key.indexOf("|");
  return [key.slice(0, i), key.slice(i + 1)];
}

const accountLabel = (email) => state.settings.accountNames[email] || email.split("@")[0];
const signedInAccounts = () => state.accounts.filter((a) => a.signed_in);
const isAllTab = () => state.settings.activeTab === ALL_TAB;

/** 현재 탭에서 보여 줄 계정 이메일 목록 */
function viewAccounts() {
  if (isAllTab()) return signedInAccounts().map((a) => a.email);
  const acc = state.accounts.find((a) => a.email === state.settings.activeTab);
  return acc?.signed_in ? [acc.email] : [];
}

const findCalendar = (accountId, calendarId) =>
  state.calendars.find((c) => c.accountId === accountId && c.id === calendarId);
const isHidden = (cal) => state.settings.hidden.includes(calKey(cal.accountId, cal.id));
const canWrite = (cal) => !!cal && (cal.accessRole === "owner" || cal.accessRole === "writer");
const calendarName = (cal) => cal?.summaryOverride || cal?.summary || "";
const calendarLabel = (cal) =>
  isAllTab() ? `${accountLabel(cal.accountId)} · ${calendarName(cal)}` : calendarName(cal);

function shownEvents() {
  const accounts = new Set(viewAccounts());
  return state.events.filter((ev) => accounts.has(ev.accountId));
}

function markExpired(email) {
  const acc = state.accounts.find((a) => a.email === email);
  if (acc) acc.signed_in = false;
}

function normalize(raw) {
  const cal = findCalendar(raw.accountId, raw.calendarId);
  const allDay = !!raw.start?.date;
  const start = allDay ? parseDay(raw.start.date) : new Date(raw.start.dateTime);
  const end = allDay
    ? parseDay(raw.end?.date || raw.start.date)
    : new Date(raw.end?.dateTime || raw.start.dateTime);

  // 이벤트가 걸쳐 있는 마지막 날 (포함)
  let lastDay;
  if (allDay) {
    lastDay = addDays(end, -1);
  } else {
    lastDay = startOfDay(end);
    if (end > start && end.getTime() === lastDay.getTime()) lastDay = addDays(lastDay, -1);
  }
  const firstDay = startOfDay(start);
  if (lastDay < firstDay) lastDay = firstDay;

  return {
    raw,
    id: raw.id,
    accountId: raw.accountId,
    calendarId: raw.calendarId,
    summary: raw.summary || "(제목 없음)",
    allDay,
    start,
    end,
    firstDay,
    lastDay,
    color: EVENT_COLORS[raw.colorId] || cal?.backgroundColor || "#5b8def",
    editable: canWrite(cal),
  };
}

function compareEvents(a, b) {
  if (a.allDay !== b.allDay) return a.allDay ? -1 : 1;
  return a.start - b.start || a.summary.localeCompare(b.summary);
}

function groupByDay(events, from, to) {
  const map = new Map();
  for (const ev of events) {
    let d = ev.firstDay < from ? from : ev.firstDay;
    const last = ev.lastDay > to ? to : ev.lastDay;
    for (; d <= last; d = addDays(d, 1)) {
      const key = dayKey(d);
      if (!map.has(key)) map.set(key, []);
      map.get(key).push(ev);
    }
  }
  for (const list of map.values()) list.sort(compareEvents);
  return map;
}

function gridRange() {
  const first = state.view;
  const offset = (first.getDay() - state.settings.weekStart + 7) % 7;
  const start = addDays(first, -offset);
  return { start, end: addDays(start, 42) }; // end는 제외
}

/** 저장된 탭이 사라졌으면(계정 제거 등) 첫 계정으로 돌린다. */
function fixActiveTab() {
  const tab = state.settings.activeTab;
  const valid =
    (tab === ALL_TAB && state.accounts.length >= 2) || state.accounts.some((a) => a.email === tab);
  if (!valid) {
    state.settings.activeTab = state.accounts[0]?.email ?? null;
    saveSettings();
  }
}

// ---------- 렌더링 ----------

function render() {
  $("month-label").textContent = `${state.view.getFullYear()}년 ${state.view.getMonth() + 1}월`;
  renderTabs();
  renderWeekdays();
  renderGrid();
  renderAgenda();
  renderBanner();
  renderStatus();
}

function renderTabs() {
  const box = $("tabs");
  box.replaceChildren();
  box.classList.toggle("hidden", !state.configured || state.accounts.length === 0);

  const tabs = [];
  if (state.accounts.length >= 2) tabs.push({ id: ALL_TAB, label: "전체", title: "모든 계정" });
  for (const a of state.accounts) {
    tabs.push({ id: a.email, label: accountLabel(a.email), title: a.email, warn: !a.signed_in });
  }
  for (const t of tabs) {
    const classes = ["tab"];
    if (t.id === state.settings.activeTab) classes.push("active");
    if (t.warn) classes.push("warn");
    box.append(
      el("button", { class: classes.join(" "), title: t.title, onclick: () => switchTab(t.id) }, t.label)
    );
  }
  box.append(
    el(
      "button",
      { class: "tab add", title: "구글 계정 추가", onclick: () => signIn() },
      "＋"
    )
  );
}

function renderWeekdays() {
  const box = $("weekdays");
  box.replaceChildren();
  for (let i = 0; i < 7; i++) {
    const dow = (state.settings.weekStart + i) % 7;
    const color = dow === 0 ? "var(--sun)" : dow === 6 ? "var(--sat)" : null;
    box.append(el("div", { style: color ? { color } : {} }, WEEKDAYS[dow]));
  }
}

function renderGrid() {
  const grid = $("grid");
  const { start, end } = gridRange();
  const byDay = groupByDay(shownEvents(), start, addDays(end, -1));

  grid.replaceChildren();
  for (let i = 0; i < 42; i++) {
    const day = addDays(start, i);
    const key = dayKey(day);
    const events = byDay.get(key) || [];
    const dow = day.getDay();
    const classes = ["day"];
    if (day.getMonth() !== state.view.getMonth()) classes.push("other");
    if (key === state.today) classes.push("today");
    if (key === dayKey(state.selected)) classes.push("selected");
    if (dow === 0) classes.push("sun");
    if (dow === 6) classes.push("sat");

    // 칸마다 일정은 최대 2개만 보이고, 나머지는 날짜 옆 "+N"으로 알려 준다.
    // (칸 크기가 일정 수에 따라 바뀌지 않게 하려고 개수를 고정한다)
    const shown = events.slice(0, MAX_PILLS_PER_DAY);
    const hiddenCount = events.length - shown.length;

    grid.append(
      el(
        "div",
        {
          class: classes.join(" "),
          title: events.map((e) => e.summary).join("\n") || null,
          onclick: () => selectDay(day),
          ondblclick: () => openEditor(null, day),
        },
        el(
          "div",
          { class: "day-head" },
          el("span", { class: "num" }, String(day.getDate())),
          hiddenCount > 0
            ? el("span", { class: "more", title: `일정 ${hiddenCount}개 더 있음` }, `+${hiddenCount}`)
            : null
        ),
        shown.map((ev) =>
          ev.allDay
            ? el("span", { class: "pill", style: { background: ev.color } }, ev.summary)
            : el("span", { class: "pill timed", style: { "--dot": ev.color } }, ev.summary)
        )
      )
    );
  }
}

function agendaTime(ev, day) {
  if (ev.allDay) return "종일";
  const startsBefore = ev.firstDay < day;
  const endsAfter = ev.lastDay > day;
  if (startsBefore && endsAfter) return "종일";
  const from = startsBefore ? "" : fmtTime(ev.start);
  const to = endsAfter ? "" : fmtTime(ev.end);
  return `${from} – ${to}`.trim();
}

function renderAgenda() {
  const day = state.selected;
  const isToday = dayKey(day) === state.today;
  $("agenda-label").textContent =
    `${day.getMonth() + 1}월 ${day.getDate()}일 (${WEEKDAYS[day.getDay()]})` + (isToday ? " · 오늘" : "");

  const list = $("agenda-list");
  const events = shownEvents()
    .filter((ev) => ev.firstDay <= day && ev.lastDay >= day)
    .sort(compareEvents);

  list.replaceChildren();
  if (events.length === 0) {
    list.append(
      el(
        "li",
        { class: "agenda-empty" },
        viewAccounts().length > 0
          ? "일정이 없습니다. 날짜를 더블클릭하면 추가할 수 있어요."
          : "일정이 없습니다."
      )
    );
    return;
  }
  for (const ev of events) {
    const cal = findCalendar(ev.accountId, ev.calendarId);
    const sub = [cal ? calendarLabel(cal) : "", ev.raw.location].filter(Boolean).join(" · ");
    list.append(
      el(
        "li",
        { class: "agenda-item", onclick: () => openEditor(ev) },
        el("span", { class: "bar", style: { background: ev.color } }),
        el("span", { class: "time" }, agendaTime(ev, day)),
        el(
          "div",
          { class: "body" },
          el("div", { class: "summary" }, ev.summary),
          sub ? el("div", { class: "sub" }, sub) : null
        )
      )
    );
  }
}

function renderBanner() {
  const banner = $("banner");
  const action = $("banner-action");
  let text = null;
  let label = null;
  let handler = null;
  let isError = false;
  let google = false;

  const expired = state.accounts.filter(
    (a) => !a.signed_in && (isAllTab() || a.email === state.settings.activeTab)
  );

  if (state.signingIn) {
    text = "브라우저에서 구글 로그인을 진행하세요…";
    label = "다시 시도";
    handler = () => signIn(state.signInHint);
  } else if (!state.configured) {
    text = "구글 캘린더 연동 설정이 필요합니다.";
    label = "설정";
    handler = openSettings;
  } else if (state.accounts.length === 0) {
    text = "구글 캘린더를 연결하세요.";
    label = "Google 계정으로 로그인";
    handler = () => signIn();
    google = true;
  } else if (expired.length > 0) {
    const email = expired[0].email;
    text = `'${accountLabel(email)}' 로그인이 만료되었습니다.`;
    label = "다시 로그인";
    handler = () => signIn(email);
    google = true;
  } else if (state.error) {
    text = state.error;
    label = "다시 시도";
    handler = refreshAll;
    isError = true;
  }

  banner.classList.toggle("hidden", !text);
  banner.classList.toggle("error", isError);
  $("banner-text").textContent = text || "";
  setButton(action, label || "", { google });
  action.classList.toggle("hidden", !label);
  action.onclick = handler;
}

function renderStatus() {
  $("refresh").classList.toggle("spinning", state.loading > 0);
  $("status").textContent =
    state.loading > 0 ? "동기화 중…" : state.lastSync ? `${fmtTime(state.lastSync)} 동기화` : "";
}

// ---------- 데이터 ----------

async function withLoading(fn) {
  state.loading++;
  renderStatus();
  try {
    return await fn();
  } finally {
    state.loading--;
    renderStatus();
  }
}

async function refreshAll() {
  state.error = null;
  await withLoading(async () => {
    try {
      state.configured = !!(await invoke("get_client_config"));
      state.accounts = state.configured ? await invoke("list_accounts") : [];
    } catch (e) {
      state.error = errorText(e);
    }
    fixActiveTab();
    await loadCalendars();
  });
  await loadEvents();
}

async function loadCalendars() {
  const results = await Promise.all(
    signedInAccounts().map(async (a) => {
      try {
        const list = await invoke("list_calendars", { account: a.email });
        return list
          .filter((c) => !c.deleted)
          .map((c) => ({ ...c, accountId: a.email }))
          .sort((x, y) => (y.primary ? 1 : 0) - (x.primary ? 1 : 0));
      } catch (e) {
        const msg = errorText(e);
        if (msg === AUTH_REQUIRED) markExpired(a.email);
        else state.error = `${accountLabel(a.email)}: ${msg}`;
        // 실패하면 이전 목록 유지
        return state.calendars.filter((c) => c.accountId === a.email);
      }
    })
  );
  state.calendars = results.flat();
}

/** 로그인된 모든 계정의 일정을 받아 둔다. 탭 전환은 받은 일정을 걸러서 보여 주기만 한다. */
async function loadEvents() {
  const accounts = signedInAccounts();
  if (accounts.length === 0) {
    state.events = [];
    render();
    return;
  }
  const seq = ++state.fetchSeq;
  const { start, end } = gridRange();

  await withLoading(async () => {
    const errors = [];
    const results = await Promise.all(
      accounts.map(async (a) => {
        const calendarIds = state.calendars
          .filter((c) => c.accountId === a.email && !isHidden(c))
          .map((c) => c.id);
        try {
          const raw = await invoke("list_events", {
            account: a.email,
            calendarIds,
            timeMin: start.toISOString(),
            timeMax: end.toISOString(),
          });
          return raw
            .filter((e) => e.status !== "cancelled")
            .map((e) => normalize({ ...e, accountId: a.email }));
        } catch (e) {
          const msg = errorText(e);
          if (msg === AUTH_REQUIRED) {
            markExpired(a.email);
            return [];
          }
          errors.push(`${accountLabel(a.email)}: ${msg}`);
          return state.events.filter((ev) => ev.accountId === a.email);
        }
      })
    );
    if (seq !== state.fetchSeq) return;
    state.events = results.flat();
    state.error = errors[0] || state.error;
    if (errors.length === 0) state.lastSync = new Date();
  });
  render();
}

/**
 * 브라우저로 구글 로그인을 진행한다.
 * 진행 중에 다시 부르면 이전 시도를 취소하고 새로 시작한다. (구글이 "액세스 차단됨" 화면을 띄우면
 * 위젯으로 응답이 돌아오지 않아서, 다시 시도할 방법이 있어야 한다.)
 */
async function signIn(loginHint) {
  if (!state.configured) {
    // 클라이언트 ID가 없으면 구글에 로그인을 요청할 수 없다. 무엇이 필요한지 알려 준다.
    if (!settingsOpen()) await openSettings();
    const status = $("account-status");
    status.textContent =
      "로그인하려면 먼저 OAuth 클라이언트 ID가 필요합니다. 아래 칸에 입력하거나 README 1~2번을 따라 주세요.";
    status.classList.add("warn");
    $("client-id").focus();
    return;
  }
  const attempt = ++state.signInSeq;
  state.signingIn = true;
  state.signInHint = loginHint || null;
  renderTabs();
  renderBanner();
  updateSettingsButtons();
  try {
    const account = await invoke("sign_in", { loginHint: loginHint || null });
    if (attempt !== state.signInSeq) return;
    state.settings.activeTab = account.email;
    saveSettings();
    state.error = null;
  } catch (e) {
    // 새 시도가 시작돼 취소된 경우는 조용히 끝낸다.
    if (attempt !== state.signInSeq || errorText(e) === LOGIN_CANCELLED) return;
    state.signingIn = false;
    await refreshAll();
    state.error = `로그인 실패: ${errorText(e)}`;
    render();
    if (settingsOpen()) fillSettings();
    return;
  }
  state.signingIn = false;
  await refreshAll();
  if (settingsOpen()) fillSettings();
}

function switchTab(id) {
  if (id === state.settings.activeTab) return;
  state.settings.activeTab = id;
  saveSettings();
  render();
}

// ---------- 네비게이션 ----------

function selectDay(day) {
  state.selected = startOfDay(day);
  if (day.getMonth() !== state.view.getMonth() || day.getFullYear() !== state.view.getFullYear()) {
    state.view = firstOfMonth(day);
    render();
    loadEvents();
  } else {
    render();
  }
}

function moveMonth(delta) {
  state.view = new Date(state.view.getFullYear(), state.view.getMonth() + delta, 1);
  const dayNum = Math.min(
    state.selected.getDate(),
    new Date(state.view.getFullYear(), state.view.getMonth() + 1, 0).getDate()
  );
  state.selected = new Date(state.view.getFullYear(), state.view.getMonth(), dayNum);
  render();
  loadEvents();
}

// ---------- 일정 편집 ----------

const editor = { event: null, durationMs: 3600_000, deleteArmed: false };

function setEditorRange(start, end, allDay) {
  $("ev-allday").checked = allDay;
  $("ev-start-date").value = dayKey(start);
  $("ev-end-date").value = dayKey(end);
  $("ev-start-time").value = fmtTime(start);
  $("ev-end-time").value = fmtTime(end);
  toggleTimeInputs();
}

function readEditorRange() {
  const allDay = $("ev-allday").checked;
  const sd = $("ev-start-date").value;
  const ed = $("ev-end-date").value;
  if (!sd || !ed) return null;
  if (allDay) return { allDay, start: parseDay(sd), end: parseDay(ed) };
  return { allDay, start: combine(sd, $("ev-start-time").value), end: combine(ed, $("ev-end-time").value) };
}

function toggleTimeInputs() {
  const allDay = $("ev-allday").checked;
  document.querySelectorAll(".time-field").forEach((n) => n.classList.toggle("hidden", allDay));
}

function openEditor(ev, day) {
  const accounts = viewAccounts();
  if (!ev && accounts.length === 0) {
    if (!state.configured) openSettings();
    else renderBanner();
    return;
  }
  editor.event = ev;
  editor.deleteArmed = false;

  const select = $("ev-calendar");
  select.replaceChildren();
  const readOnly = ev ? !ev.editable : false;

  if (ev) {
    const cal = findCalendar(ev.accountId, ev.calendarId);
    select.append(
      el("option", { value: calKey(ev.accountId, ev.calendarId) }, cal ? calendarLabel(cal) : ev.calendarId)
    );
    select.disabled = true;
  } else {
    const writable = state.calendars.filter((c) => accounts.includes(c.accountId) && canWrite(c));
    if (writable.length === 0) {
      state.error = "일정을 추가할 수 있는 캘린더가 없습니다.";
      renderBanner();
      return;
    }
    for (const cal of writable) {
      select.append(el("option", { value: calKey(cal.accountId, cal.id) }, calendarLabel(cal)));
    }
    const preferred =
      writable.find((c) => calKey(c.accountId, c.id) === state.settings.defaultCalendar) ||
      writable.find((c) => c.primary);
    if (preferred) select.value = calKey(preferred.accountId, preferred.id);
    select.disabled = false;
  }

  $("event-modal-title").textContent = ev ? (readOnly ? "일정" : "일정 수정") : "새 일정";
  $("ev-title").value = ev ? ev.raw.summary || "" : "";
  $("ev-location").value = ev ? ev.raw.location || "" : "";
  $("ev-description").value = ev ? ev.raw.description || "" : "";

  if (ev) {
    setEditorRange(ev.allDay ? ev.firstDay : ev.start, ev.allDay ? ev.lastDay : ev.end, ev.allDay);
  } else {
    const base = startOfDay(day || state.selected);
    const now = new Date();
    if (dayKey(base) === dayKey(now) && now.getHours() < 23) base.setHours(now.getHours() + 1);
    else base.setHours(9);
    setEditorRange(base, new Date(base.getTime() + 3600_000), false);
  }
  const range = readEditorRange();
  editor.durationMs = Math.max(0, range.end - range.start);

  const hints = [];
  if (readOnly) hints.push("읽기 전용 캘린더라 수정할 수 없습니다.");
  else if (ev?.raw.recurringEventId) hints.push("반복 일정입니다. 이 날짜의 일정만 변경됩니다.");
  $("event-hint").textContent = hints.join(" ");
  $("event-hint").classList.toggle("hidden", hints.length === 0);

  document
    .querySelectorAll("#event-form input, #event-form textarea")
    .forEach((n) => (n.disabled = readOnly));
  $("ev-save").classList.toggle("hidden", readOnly);
  $("ev-delete").classList.toggle("hidden", !ev || readOnly);
  $("ev-delete").textContent = "삭제";
  $("ev-cancel").textContent = readOnly ? "닫기" : "취소";
  showEditorError(null);

  $("event-modal").classList.remove("hidden");
  if (!readOnly) $("ev-title").focus();
}

function closeEditor() {
  $("event-modal").classList.add("hidden");
  editor.event = null;
}

function showEditorError(msg) {
  $("ev-error").textContent = msg || "";
  $("ev-error").classList.toggle("hidden", !msg);
}

function onStartChanged() {
  const range = readEditorRange();
  if (!range) return;
  const end = new Date(range.start.getTime() + editor.durationMs);
  $("ev-end-date").value = dayKey(end);
  if (!range.allDay) $("ev-end-time").value = fmtTime(end);
}

function onEndChanged() {
  const range = readEditorRange();
  if (range && range.end >= range.start) editor.durationMs = range.end - range.start;
}

function buildEventBody(isUpdate) {
  const range = readEditorRange();
  if (!range) throw new Error("날짜를 입력하세요.");
  if (range.end < range.start) throw new Error("종료가 시작보다 빠릅니다.");

  const body = {
    summary: $("ev-title").value.trim(),
    location: $("ev-location").value.trim(),
    description: $("ev-description").value,
  };
  if (range.allDay) {
    body.start = { date: dayKey(range.start) };
    body.end = { date: dayKey(addDays(range.end, 1)) }; // 구글은 종료일을 제외로 취급
    if (isUpdate) {
      // 시간 일정 → 종일 일정으로 바꿀 때 기존 dateTime 제거
      Object.assign(body.start, { dateTime: null, timeZone: null });
      Object.assign(body.end, { dateTime: null, timeZone: null });
    }
  } else {
    body.start = { dateTime: toRFC3339(range.start), timeZone: TIME_ZONE };
    body.end = { dateTime: toRFC3339(range.end), timeZone: TIME_ZONE };
    if (isUpdate) {
      body.start.date = null;
      body.end.date = null;
    }
  }
  return body;
}

function handleEditorFailure(err, account) {
  const msg = errorText(err);
  if (msg === AUTH_REQUIRED) {
    markExpired(account);
    closeEditor();
    render();
  } else {
    showEditorError(msg);
  }
}

async function saveEvent(e) {
  e.preventDefault();
  const ev = editor.event;
  let body;
  try {
    body = buildEventBody(!!ev);
  } catch (err) {
    showEditorError(err.message);
    return;
  }

  const [account, calendarId] = ev ? [ev.accountId, ev.calendarId] : splitKey($("ev-calendar").value);
  const save = $("ev-save");
  save.disabled = true;
  try {
    if (ev) {
      await invoke("update_event", { account, calendarId, eventId: ev.id, event: body });
    } else {
      await invoke("create_event", { account, calendarId, event: body });
      state.settings.defaultCalendar = calKey(account, calendarId);
      saveSettings();
    }
    const range = readEditorRange();
    closeEditor();
    if (range) selectDay(range.start);
    await loadEvents();
  } catch (err) {
    handleEditorFailure(err, account);
  } finally {
    save.disabled = false;
  }
}

async function deleteEvent() {
  const ev = editor.event;
  if (!ev) return;
  const btn = $("ev-delete");
  if (!editor.deleteArmed) {
    editor.deleteArmed = true;
    btn.textContent = "한 번 더 누르면 삭제";
    return;
  }
  btn.disabled = true;
  try {
    await invoke("delete_event", { account: ev.accountId, calendarId: ev.calendarId, eventId: ev.id });
    closeEditor();
    await loadEvents();
  } catch (err) {
    handleEditorFailure(err, ev.accountId);
  } finally {
    btn.disabled = false;
  }
}

// ---------- 설정 ----------

const settingsOpen = () => !$("settings-modal").classList.contains("hidden");

function applyAppearance() {
  document.documentElement.style.setProperty("--bg-alpha", state.settings.opacity);
}

async function applyPinned() {
  try {
    await invoke("set_pinned", { pinned: !!state.settings.pinned });
  } catch (e) {
    console.warn("set_pinned failed", e);
  }
}

function updateSettingsButtons() {
  const btn = $("add-account");
  const label = state.signingIn
    ? "진행 중… (누르면 다시 시도)"
    : state.accounts.length > 0
      ? "다른 Google 계정 추가"
      : "Google 계정으로 로그인";
  setButton(btn, label, { google: true });
}

function renameAccount(email, name) {
  const trimmed = name.trim();
  if (trimmed) state.settings.accountNames[email] = trimmed;
  else delete state.settings.accountNames[email];
  saveSettings();
  render();
}

async function removeAccount(email, button) {
  if (button.dataset.armed !== "1") {
    button.dataset.armed = "1";
    button.textContent = "정말 제거?";
    return;
  }
  button.disabled = true;
  try {
    await invoke("sign_out", { account: email });
  } catch (e) {
    $("account-status").textContent = errorText(e);
  }
  state.events = state.events.filter((ev) => ev.accountId !== email);
  state.calendars = state.calendars.filter((c) => c.accountId !== email);
  await refreshAll();
  fillSettings();
}

async function fillSettings() {
  const cfg = await invoke("get_client_config").catch(() => null);
  state.configured = !!cfg;
  // 실행 파일에 클라이언트 ID가 들어 있으면 입력칸을 보여 줄 필요가 없다.
  $("oauth-section").classList.toggle("hidden", !!cfg?.embedded);
  $("client-id").value = cfg?.client_id || "";
  $("client-secret").value = "";
  $("client-secret").placeholder = cfg?.has_secret ? "저장됨 (바꿀 때만 입력)" : "GOCSPX-...";
  $("client-status").textContent = "";

  // 계정 목록
  $("account-status").classList.remove("warn");
  $("account-status").textContent = !cfg
    ? "먼저 아래에 OAuth 클라이언트를 저장하세요."
    : state.accounts.length === 0
      ? "연결된 계정이 없습니다."
      : `${state.accounts.length}개 계정 연결됨`;
  updateSettingsButtons();

  const accountList = $("account-list");
  accountList.replaceChildren();
  for (const a of state.accounts) {
    const removeBtn = el("button", { class: "danger-btn", title: "이 계정 연결 끊기" }, "제거");
    removeBtn.onclick = () => removeAccount(a.email, removeBtn);
    accountList.append(
      el(
        "li",
        { class: "account-item" },
        el(
          "div",
          { class: "account-main" },
          el("input", {
            type: "text",
            value: state.settings.accountNames[a.email] || "",
            placeholder: a.email.split("@")[0],
            title: "탭 이름",
            onchange: (e) => renameAccount(a.email, e.target.value),
          }),
          el(
            "span",
            { class: a.signed_in ? "email" : "email warn" },
            a.signed_in ? a.email : `${a.email} · 로그인 필요`
          )
        ),
        a.signed_in
          ? null
          : el("button", { class: "text-btn", onclick: () => signIn(a.email) }, "다시 로그인"),
        removeBtn
      )
    );
  }

  // 캘린더 목록 (계정별)
  const list = $("calendar-list");
  list.replaceChildren();
  if (state.calendars.length === 0) {
    list.append(el("li", { class: "empty" }, "로그인하면 캘린더 목록이 표시됩니다."));
  }
  for (const a of state.accounts) {
    const cals = state.calendars.filter((c) => c.accountId === a.email);
    if (cals.length === 0) continue;
    list.append(el("li", { class: "cal-group-title" }, `${accountLabel(a.email)} (${a.email})`));
    for (const cal of cals) {
      list.append(
        el(
          "li",
          {},
          el(
            "label",
            { class: "check" },
            el("input", {
              type: "checkbox",
              checked: !isHidden(cal),
              onchange: (e) => toggleCalendar(cal, e.target.checked),
            }),
            el("span", { class: "swatch", style: { background: cal.backgroundColor || "#5b8def" } }),
            el("span", { class: "name" }, calendarName(cal))
          )
        )
      );
    }
  }

  $("opacity").value = state.settings.opacity;
  $("opacity-value").textContent = `${Math.round(state.settings.opacity * 100)}%`;
  $("week-monday").checked = state.settings.weekStart === 1;
  $("pinned").checked = !!state.settings.pinned;
  $("autostart").checked = await invoke("get_autostart").catch(() => false);
}

async function openSettings() {
  await fillSettings();
  $("settings-modal").classList.remove("hidden");
}

function closeSettings() {
  $("settings-modal").classList.add("hidden");
}

function toggleCalendar(cal, visible) {
  const key = calKey(cal.accountId, cal.id);
  const hidden = new Set(state.settings.hidden);
  if (visible) hidden.delete(key);
  else hidden.add(key);
  state.settings.hidden = [...hidden];
  saveSettings();
  loadEvents();
}

async function saveClientConfig() {
  const status = $("client-status");
  try {
    await invoke("save_client_config", {
      clientId: $("client-id").value,
      clientSecret: $("client-secret").value || null,
    });
    state.configured = true;
    await fillSettings();
    status.textContent = "저장되었습니다.";
    render();
  } catch (e) {
    status.textContent = errorText(e);
  }
}

// ---------- 이벤트 연결 ----------

function bind() {
  $("prev").onclick = () => moveMonth(-1);
  $("next").onclick = () => moveMonth(1);
  $("today").onclick = () => selectDay(new Date());
  $("refresh").onclick = refreshAll;
  $("add").onclick = () => openEditor(null, state.selected);
  $("open-settings").onclick = openSettings;

  $("event-form").addEventListener("submit", saveEvent);
  $("ev-cancel").onclick = closeEditor;
  $("ev-delete").onclick = deleteEvent;
  $("ev-allday").onchange = () => {
    toggleTimeInputs();
    onEndChanged();
  };
  $("ev-start-date").onchange = onStartChanged;
  $("ev-start-time").onchange = onStartChanged;
  $("ev-end-date").onchange = onEndChanged;
  $("ev-end-time").onchange = onEndChanged;

  $("settings-close").onclick = closeSettings;
  $("settings-modal").addEventListener("click", (e) => {
    if (e.target === e.currentTarget) closeSettings();
  });
  $("save-client").onclick = saveClientConfig;
  $("add-account").onclick = () => signIn();
  $("opacity").oninput = (e) => {
    state.settings.opacity = Number(e.target.value);
    $("opacity-value").textContent = `${Math.round(state.settings.opacity * 100)}%`;
    applyAppearance();
    saveSettings();
  };
  $("week-monday").onchange = (e) => {
    state.settings.weekStart = e.target.checked ? 1 : 0;
    saveSettings();
    render();
    loadEvents();
  };
  $("pinned").onchange = (e) => {
    state.settings.pinned = e.target.checked;
    saveSettings();
    applyPinned();
  };
  $("autostart").onchange = async (e) => {
    try {
      await invoke("set_autostart", { enabled: e.target.checked });
    } catch (err) {
      e.target.checked = !e.target.checked;
      $("client-status").textContent = errorText(err);
    }
  };

  document.addEventListener("keydown", (e) => {
    const editorOpen = !$("event-modal").classList.contains("hidden");
    if (e.key === "Escape") {
      if (editorOpen) closeEditor();
      else if (settingsOpen()) closeSettings();
      return;
    }
    if (editorOpen || settingsOpen()) return;
    if (e.key === "ArrowLeft") moveMonth(-1);
    if (e.key === "ArrowRight") moveMonth(1);
  });

  let resizeFrame = 0;
  window.addEventListener("resize", () => {
    cancelAnimationFrame(resizeFrame);
    resizeFrame = requestAnimationFrame(renderGrid);
  });

  // 자정이 지나면 "오늘" 표시 갱신
  setInterval(() => {
    const key = dayKey(new Date());
    if (key !== state.today) {
      state.today = key;
      render();
    }
  }, 60_000);

  setInterval(refreshAll, REFRESH_MS);

  listen("refresh", refreshAll);
  listen("open-settings", openSettings);
}

bind();
applyAppearance();
applyPinned();
render();
refreshAll();
