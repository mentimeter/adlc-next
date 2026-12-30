// ADLC dashboard: the page draws what ADLC's snapshot says and sends clicks back to it.
'use strict';
(() => {
  const TOKEN_KEY = 'adlc-dashboard-token';
  const S = {
    token: null,
    snap: null,
    view: localStorage.getItem('adlc-view') === 'board' ? 'board' : 'list',
    detail: localStorage.getItem('adlc-detail') === '1',
    runDetails: false,
    nav: 'all',
    repo: null,
    q: '',
    cur: null,
    sel: new Set(),
    exp: new Set(),
    msg: null,
    bar: null,
    drawer: null,
    sheet: null,
    chats: new Map(),
    unclamped: new Set(),
    page: 'runs',
    settingsTab: 'you',
    settingsRepo: null,
    settingsData: null,
    settingsError: null,
    settingsLoading: false,
    repoSettings: new Map(),
    sopen: new Set(),
    sdraft: new Map(),
    // Repository setting drafts, by "<repository>|<key>". Saving them is not built yet.
    rdraft: new Map(),
    // The runs of the last snapshot without older runs, and how many older runs to show.
    recentIds: new Set(),
    olderLimit: 20,
    // The Stats page: filters and the cached reply per query.
    statsDays: 7, statsScope: 'me', statsRepo: '', statsSource: 'next', statsMode: 'phases', stats: new Map(), statsBusy: new Set(), statsError: new Map(),
    rraw: new Set(),
    rreview: null,
    rrawText: new Map(),
    rprev: new Set(),
    scaret: new Map(),
    serrors: new Map(),
    sconfirm: null,
    schanged: false,
    sq: '',
    conn: 'connecting',
  };

  // ---------- small helpers ----------
  const THEME_KEY = 'adlc-theme';
  const THEMES = ['auto', 'light', 'dark'];
  const themeMode = () => {
    try {
      const mode = localStorage.getItem(THEME_KEY);
      return THEMES.includes(mode) ? mode : 'auto';
    } catch (_) {
      return 'auto';
    }
  };
  const isDark = () => {
    const mode = themeMode();
    return mode === 'dark' || (mode === 'auto' && matchMedia('(prefers-color-scheme: dark)').matches);
  };
  const $ = (sel, root = document) => root.querySelector(sel);
  const reducedMotion = () => window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  const esc = (text) => String(text ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
  // Play the entry animation of a region that the owner just opened. The class lives only in
  // the page, never in the drawn HTML, so a later redraw does not play it again.
  const animateIn = (el) => {
    if (!el) return;
    el.classList.remove('enter');
    void el.offsetWidth;
    el.classList.add('enter');
  };
  // Replace a region's HTML without stealing focus or typed text from a field inside it.
  const setHTML = (el, html) => {
    if (!el) return;
    const active = document.activeElement;
    const keep = active && el.contains(active) && active.matches && active.matches('input, textarea, select');
    const id = keep ? active.id : '';
    const field = keep ? {
      value: active.value,
      start: active.selectionStart,
      end: active.selectionEnd,
    } : null;
    const range = document.createRange();
    range.setStart(el, 0);
    el.replaceChildren(range.createContextualFragment(html));
    if (!id) return;
    const again = document.getElementById(id);
    if (!again || !el.contains(again)) return;
    if (field && again.matches('input, textarea, select')) {
      const textField = again.tagName !== 'SELECT' && !['checkbox', 'radio'].includes(again.type);
      if (textField && again.value !== field.value) {
        again.value = field.value;
        if (again.id === 'say' || again.id === 'bar-input') {
          again.dispatchEvent(new Event('input', { bubbles: true }));
        }
      }
      again.focus();
      if (field.start != null && textField && again.setSelectionRange) {
        try { again.setSelectionRange(field.start, field.end); } catch (_) { /* not a text field */ }
      }
    } else {
      again.focus();
    }
  };
  const ago = (at) => {
    if (!at) return '';
    const s = Math.max(0, Math.round((Date.now() - at) / 1000));
    if (s < 60) return 'now';
    if (s < 3600) return `${Math.floor(s / 60)}m ago`;
    if (s < 86400) return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m ago`;
    return `${Math.floor(s / 86400)}d ago`;
  };
  // A message time: "39m ago", and the local clock time on hover. An older day adds its date.
  const localTime = (at) => {
    const d = new Date(at);
    const time = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const today = new Date();
    return d.toDateString() === today.toDateString()
      ? time
      : `${d.toLocaleDateString([], { month: 'short', day: 'numeric' })} ${time}`;
  };
  const when = (at) => (at
    ? `<span class="ago" title="${esc(new Date(at).toLocaleString())}"><span class="rel">${esc(ago(at))}</span><span class="abs">${esc(localTime(at))}</span></span>`
    : '');
  // A folder for the eye: the home folder as ~, and a long hash folder name as ….
  const shortPath = (path) => {
    const text = String(path || '').replace(/^\/(?:Users|home)\/[^/]+(?=\/|$)/, '~');
    return text.split('/').map((part) => (/^[0-9a-f]{24,}$/i.test(part) ? '…' : part)).join('/');
  };
  // A request that is only an http(s) URL opens in a new tab; any other value stays plain text.
  const requestHtml = (request) => {
    const text = String(request ?? '').trim();
    try {
      const url = new URL(text);
      if (url.protocol === 'http:' || url.protocol === 'https:') {
        return `<a href="${esc(url.href)}" target="_blank" rel="noopener noreferrer">${esc(text)}</a>`;
      }
    } catch (_) { /* render the request as plain text */ }
    return esc(request);
  };
  const I = {
    plus: '<path d="M8 3v10M3 8h10"/>',
    search: '<circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5 14 14"/>',
    list: '<path d="M2.5 4h11M2.5 8h11M2.5 12h11" stroke-width="1.8"/>',
    hand: '<path d="M5 8V4.5a1 1 0 0 1 2 0V7M7 7V3.5a1 1 0 0 1 2 0V7M9 7V4.5a1 1 0 0 1 2 0V9c0 2.5-1.5 4.5-4 4.5-2 0-3-1-4-3L2 8.5a1 1 0 0 1 1.7-1L5 9"/>',
    play: '<path d="M5 3.5v9l7-4.5-7-4.5Z"/>',
    pause: '<path d="M5.5 3.5v9M10.5 3.5v9"/>',
    check: '<path d="m3 8.5 3 3 7-7"/>',
    repo: '<path d="M2.5 4.5a1 1 0 0 1 1-1h3.2l1.5 1.5h4.3a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1v-7.5Z"/>',
    user: '<circle cx="8" cy="5" r="2.5"/><path d="M2.8 13.2c.5-2.3 2.5-3.7 5.2-3.7s4.7 1.4 5.2 3.7"/>',
    stop: '<rect x="4" y="4" width="8" height="8" rx="1.5"/>',
    trash: '<path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5"/>',
    msg: '<path d="M3 3.5h10v7H7l-3 2.5v-2.5H3v-7Z"/>',
    down: '<path d="M8 3v7M5 7.5 8 10.5l3-3M3.5 13h9"/>',
    open: '<path d="M9 3h4v4M13 3 7.5 8.5M11.5 9.5V13H3V4.5h3.5"/>',
    term: '<rect x="2" y="3" width="12" height="10" rx="2"/><path d="m5 7 2 1.5L5 10M8.5 10.5H11"/>',
    chat: '<path d="M2.5 4.5a2 2 0 0 1 2-2h7a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H7l-3 3v-3h0a2 2 0 0 1-1.5-2v-4Z"/>',
    more: '<circle cx="3.5" cy="8" r=".9" fill="currentColor"/><circle cx="8" cy="8" r=".9" fill="currentColor"/><circle cx="12.5" cy="8" r=".9" fill="currentColor"/>',
    bulb: '<path d="M6 12h4M6.5 14h3M8 2a4 4 0 0 0-2.4 7.2c.5.4.9 1 .9 1.6V11h3v-.2c0-.6.4-1.2.9-1.6A4 4 0 0 0 8 2Z"/>',
    close: '<path d="M4 4l8 8M12 4l-8 8"/>',
    history: '<path d="M2.5 8a5.5 5.5 0 1 0 1.6-3.9M2.5 2.5v2.5H5M8 5v3l2 1.5"/>',
    chart: '<path d="M2.5 13.5h11M4 11V7M7 11V4M10 11V6M12.5 11V2.8" stroke-linecap="round"/>',
    board: '<rect x="2.25" y="2.25" width="4.75" height="4.75" rx="1" fill="currentColor" stroke="none"/><rect x="9" y="2.25" width="4.75" height="4.75" rx="1" fill="currentColor" stroke="none"/><rect x="2.25" y="9" width="4.75" height="4.75" rx="1" fill="currentColor" stroke="none"/><rect x="9" y="9" width="4.75" height="4.75" rx="1" fill="currentColor" stroke="none"/>',
    back: '<path d="M10 3 5 8l5 5"/>',
    info: '<circle cx="8" cy="8" r="5.5"/><path d="M8 7.2v3.6M8 5.2h.01"/>',
    clip: '<rect x="4" y="3" width="8" height="11" rx="1.5"/><path d="M6.2 3V2.2h3.6V3M6.5 7h3M6.5 9.5h3"/>',
    send: '<path d="M3 8h10M9 4l4 4-4 4"/>',
    chevron: '<path d="m4 6 4 4 4-4"/>',
    gear: '<circle cx="8" cy="8" r="2.2"/><path d="M8 1.8v1.7M8 12.5v1.7M1.8 8h1.7M12.5 8h1.7M3.6 3.6l1.2 1.2M11.2 11.2l1.2 1.2M3.6 12.4l1.2-1.2M11.2 4.8l1.2-1.2"/>',
    reset: '<path d="M3 8a5 5 0 1 0 1.5-3.6"/><path d="M3 2.5v2.8h2.8"/>',
    lock: '<rect x="3.5" y="7" width="9" height="6.5" rx="1.5"/><path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2"/>',
    sun: '<circle cx="8" cy="8" r="2.7"/><path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M12.6 3.4l-1.1 1.1M4.5 11.5l-1.1 1.1"/>',
    moon: '<path d="M13 9.5A5.5 5.5 0 0 1 6.5 3a5.5 5.5 0 1 0 6.5 6.5Z"/>',
    auto: '<circle cx="8" cy="8" r="5"/><path d="M8 3a5 5 0 0 0 0 10Z" fill="currentColor" stroke="none"/>',
  };
  const ic = (name) => `<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${I[name]}</svg>`;
  const CHECK = '<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m2.5 6.2 2.3 2.3 4.7-4.8"/></svg>';
  const LOGO = '<svg viewBox="0 0 803.87 676.39" width="30" height="25" role="img" aria-label="Mentimeter"><path d="M739.215 0V669.43H469.129C469.129 550.498 416.924 443.718 334.086 370.204V267.863H469.129V133.886H604.172V0H739.215Z" fill="#5769E7"/><path d="M469.053 669.423C469.053 447.635 287.704 267.84 64 267.84V669.423H469.053Z" fill="#FF7471"/><path d="M333.849 370.007C262.328 306.605 167.997 267.977 64.5425 267.848H64V0H199.043L334.086 267.863V370.204C334.017 370.143 333.926 370.075 333.849 370.007Z" fill="currentColor"/></svg>';
  // The ? and ! of the markers are drawn, so they sit in the middle of the circle in any font.
  const MK_ASK = '<svg viewBox="0 0 12 12" aria-hidden="true"><path d="M4.1 4.3a1.95 1.95 0 1 1 2.9 1.7c-.6.35-1 .75-1 1.45v.25" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="6" cy="9.9" r=".95" fill="currentColor"/></svg>';
  const MK_FAIL = '<svg viewBox="0 0 12 12" aria-hidden="true"><path d="M6 2.3v4.6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="6" cy="9.6" r="1" fill="currentColor"/></svg>';
  const marker = (run) => {
    switch (run.marker) {
      case 'ask': return `<span class="mk ask" role="img" aria-label="Needs you">${MK_ASK}</span>`;
      case 'fail': return `<span class="mk fail" role="img" aria-label="${esc(run.label)}">${MK_FAIL}</span>`;
      case 'work': return `<span class="mk work" aria-label="${esc(run.label)}"></span>`;
      case 'idle': return '<span class="mk idle" aria-label="Quiet"><i></i></span>';
      case 'done': return `<span class="mk done" aria-label="Done">${CHECK}</span>`;
      default: return `<span class="mk stop" aria-label="${esc(run.label)}"><i></i></span>`;
    }
  };
  // When a run that is not working last moved: an icon for how it ended, and the time ago.
  const sinceOf = (run) => {
    const t = run.times || {};
    if (run.marker === 'done' && t.finished) return { icon: 'check', word: 'Finished', at: t.finished };
    if (run.status === 'stopped' && (t.stopped || t.lastEvent)) return { icon: 'stop', word: 'Stopped', at: t.stopped || t.lastEvent };
    if (['idle', 'stalled', 'abandoned'].includes(run.state) && t.lastEvent) return { icon: 'history', word: 'Last active', at: t.lastEvent };
    return null;
  };
  // Under an hour: "7m ago". Later today: the clock time. An earlier day: a short date.
  const shortWhen = (at) => {
    if (Date.now() - at < 3600000) return ago(at);
    const d = new Date(at);
    const now = new Date();
    if (d.toDateString() === now.toDateString()) return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    return d.toLocaleDateString([], d.getFullYear() === now.getFullYear() ? { month: 'short', day: 'numeric' } : { year: 'numeric', month: 'short', day: 'numeric' });
  };
  const since = (run) => {
    const s = sinceOf(run);
    if (!s) return '';
    const text = shortWhen(s.at);
    return `<span class="since" title="${esc(`${s.word} ${text} · ${new Date(s.at).toLocaleString()}`)}">${esc(text)}</span>`;
  };
  const badge = (run) => `<span class="badge b-${esc(run.marker)}">${esc(run.label)}</span>`;
  const name = (run) => run.title || run.request || run.run;
  const phaseLine = (run) => {
    if (run.marker === 'done') return '<span class="pp">Done</span>';
    if (run.placeholder) return `<span class="pp">${esc(run.placeholder)}</span>`;
    const bits = [];
    if (run.phase) bits.push(esc(run.phase));
    if (run.percent != null) bits.push(`${run.percent}%`);
    if (!bits.length) return run.phaseName ? `<span class="pp">${esc(run.phaseName)}</span>` : '';
    // The bar turns yellow while the agent fixes a refused try, and red when the run stopped for a problem.
    const health = run.health === 'warning' || run.health === 'error' ? ` h-${run.health}` : '';
    const why = run.health === 'warning' ? ' · Fixing a problem at this step' : run.health === 'error' ? ' · A problem stopped the run or needs you' : '';
    const bar = run.percent != null ? `<span class="prog${health}"><b style="width:${Math.min(100, run.percent)}%"></b></span>` : '';
    return `<span class="pp" title="${esc((run.phaseName || '') + why)}">${bar}${bits.join(' • ')}</span>`;
  };
  const statusText = (run) => {
    if (run.marker === 'done') return `Done in ${run.runTime}`;
    // The time in this step first, then the run's total: "Working in P3 Test for 9m · 28m total".
    const inStep = run.inStep && run.inStep !== '--' && run.inStep !== 'session gone' ? ` for ${run.inStep}` : '';
    const parts = [`${run.label}${run.phaseName ? ` in ${run.phaseName}` : ''}${inStep}`, run.runTime ? `${run.runTime} total` : ''].filter(Boolean);
    if (run.session && run.session.gone) parts.push('session gone');
    return parts.join(' · ');
  };

  // ---------- groups and filters ----------
  const GROUPS = [
    { id: 'needs', name: 'Needs you', ids: ['waiting', 'stalled-failed'], icon: 'hand' },
    { id: 'active', name: 'In progress', ids: ['active'], icon: 'play' },
    { id: 'stopped', name: 'Stopped', ids: ['stopped'], icon: 'pause' },
    { id: 'done', name: 'Done', ids: ['done'], icon: 'check' },
    { id: 'abandoned', name: 'Abandoned', ids: ['abandoned'], icon: 'history' },
  ];
  const groupOf = (run) => GROUPS.find((g) => g.ids.includes(run.group)) || GROUPS[1];
  // With older runs shown, the page adds them 20 at a time, newest first, so a long history
  // does not flood it. The recent runs are those of the last snapshot without older runs.
  const OLDER_STEP = 20;
  const ENDED = new Set(['done', 'stopped', 'abandoned']);
  const movedAt = (run) => { const t = run.times || {}; return t.finished || t.stopped || t.lastEvent || 0; };
  const olderRuns = () => {
    if (!S.snap || !S.snap.all) return [];
    return (S.snap.runs || []).filter((r) => ENDED.has(r.group) && !S.recentIds.has(r.run)).sort((a, b) => movedAt(b) - movedAt(a));
  };
  const runs = () => {
    const all = (S.snap && S.snap.runs) || [];
    if (!S.snap || !S.snap.all) return all;
    const shown = new Set(olderRuns().slice(0, S.olderLimit).map((r) => r.run));
    return all.filter((r) => !ENDED.has(r.group) || S.recentIds.has(r.run) || shown.has(r.run));
  };
  const recent = () => (S.snap && S.snap.recent) || [];
  const byId = (id) => runs().find((r) => r.run === id) || recent().find((r) => r.run === id);
  const matches = (run) => S.nav === 'all' || groupOf(run).id === S.nav ? matchesAnyGroup(run) : false;
  // The repository and search filters, whatever the chosen section.
  const matchesAnyGroup = (run) => {
    if (S.repo && run.commonDir !== S.repo) return false;
    if (S.q) {
      const hay = `${run.run} ${run.repo} ${run.branch || ''} ${run.request} ${run.title || ''} ${run.phaseName || ''} ${run.label || ''} #${run.n}`.toLowerCase();
      if (!hay.includes(S.q.toLowerCase())) return false;
    }
    return true;
  };
  const visible = () => runs().filter(matches);
  const targets = () => {
    const chosen = runs().filter((r) => S.sel.has(r.run));
    if (chosen.length) return chosen;
    const cur = byId(S.cur);
    return cur ? [cur] : [];
  };

  // ---------- address: the section, repository, search and open run live in the URL ----------
  const VIEWS = ['all', 'needs', 'active', 'stopped', 'done', 'abandoned'];
  // A repository shows in the address by its name. Two repositories with the same name get a
  // short mark from their folder, such as adlc-next~k3f9.
  const mark = (text) => {
    let hash = 5381;
    for (const ch of text) hash = ((hash * 33) ^ ch.charCodeAt(0)) >>> 0;
    return hash.toString(36).slice(0, 4);
  };
  function repoKey(dir) {
    const repos = (S.snap && S.snap.repos) || [];
    const repo = repos.find((r) => r.commonDir === dir);
    if (!repo) return dir;
    const twins = repos.filter((r) => r.name === repo.name).length;
    return twins > 1 ? `${repo.name}~${mark(dir)}` : repo.name;
  }
  function repoFromKey(key) {
    const repos = (S.snap && S.snap.repos) || [];
    const match = repos.find((r) => r.commonDir === key || repoKey(r.commonDir) === key)
      || repos.find((r) => r.name === key);
    return match ? match.commonDir : null;
  }
  function urlFor(state) {
    const params = new URLSearchParams();
    if (state.page === 'stats') {
      const query = new URLSearchParams();
      if (S.statsDays === 30) query.set('days', '30');
      if (S.statsScope === 'all') query.set('scope', 'all');
      if (S.statsRepo) query.set('repo', repoKey(S.statsRepo));
      if (S.statsSource !== 'next') query.set('source', S.statsSource);
      if (S.statsMode === 'steps') query.set('mode', 'steps');
      const text = query.toString();
      return `/stats${text ? `?${text}` : ''}`;
    }
    if (state.page === 'settings') {
      if (state.changed) params.set('changed', '1');
      const text = params.toString();
      const path = state.settingsRepo ? `/settings/repository/${encodeURIComponent(repoKey(state.settingsRepo))}` : '/settings/you';
      return `${path}${text ? `?${text}` : ''}`;
    }
    if (state.nav && state.nav !== 'all') params.set('view', state.nav);
    if (state.repo) params.set('repo', repoKey(state.repo));
    if (state.run) params.set('run', state.run);
    const text = params.toString();
    return `/${text ? `?${text}` : ''}`;
  }
  const here = () => (S.page === 'stats' ? urlFor({ page: 'stats' })
    : S.page === 'settings'
    ? urlFor({ page: 'settings', settingsRepo: S.settingsTab === 'repo' ? S.settingsRepo : null, changed: S.schanged })
    : urlFor({ nav: S.nav, repo: S.repo, run: S.drawer }));
  function writeUrl(push) {
    const url = here();
    if (url === location.pathname + location.search) return;
    if (push) history.pushState(null, '', url); else history.replaceState(null, '', url);
  }
  function readUrl() {
    const params = new URLSearchParams(location.search);
    // /settings/you and /settings/repository/<name> are the settings pages.
    const parts = location.pathname.split('/').filter(Boolean);
    if (parts[0] === 'stats') {
      S.page = 'stats';
      const days = params.get('days');
      S.statsDays = days === '30' ? 30 : 7;
      S.statsScope = params.get('scope') === 'all' ? 'all' : 'me';
      S.statsRepo = params.get('repo') || '';
      S.statsSource = ['next', 'v1', 'compare'].includes(params.get('source')) ? params.get('source') : 'next';
      S.statsMode = params.get('mode') === 'steps' ? 'steps' : 'phases';
      return;
    }
    if (parts[0] === 'settings') {
      S.page = 'settings';
      S.settingsTab = parts[1] === 'repository' ? 'repo' : 'you';
      S.wantSettingsRepo = parts[1] === 'repository' && parts[2] ? decodeURIComponent(parts[2]) : null;
      S.schanged = params.get('changed') === '1';
    } else {
      S.page = 'runs';
    }
    // The search stays out of the address: it is what the owner types now, not a place to link.
    const view = params.get('view');
    S.nav = VIEWS.includes(view) ? view : 'all';
    // The name resolves to a folder once the snapshot names the repositories.
    S.wantRepo = params.get('repo') || null;
    S.repo = S.snap ? repoFromKey(S.wantRepo) : null;
    if (S.snap) S.wantRepo = null;
    S.wantRun = params.get('run') || null;
  }
  readUrl();

  // ---------- API ----------
  async function api(path, options = {}) {
    const headers = Object.assign({ Authorization: `Bearer ${S.token}` }, options.headers || {});
    if (options.body && typeof options.body !== 'string') {
      headers['Content-Type'] = 'application/json';
      options.body = JSON.stringify(options.body);
    }
    let response = await fetch(path, Object.assign({}, options, { headers }));
    if (response.status === 401) {
      // Another tab may have signed in after a restart of the server: use its token.
      const stored = localStorage.getItem(TOKEN_KEY);
      if (stored && stored !== S.token) {
        S.token = stored;
        headers.Authorization = `Bearer ${S.token}`;
        response = await fetch(path, Object.assign({}, options, { headers }));
      }
    }
    if (response.status === 401) {
      signedOut();
      throw new Error('signed out');
    }
    return response;
  }
  const apiJson = async (path, options) => (await api(path, options)).json();

  function signedOut(text) {
    // Forget only this page's own token, never a newer one that another tab stored.
    if (S.token && localStorage.getItem(TOKEN_KEY) === S.token) localStorage.removeItem(TOKEN_KEY);
    S.token = null;
    $('#app').innerHTML = `<div class="signin"><h1>Open the dashboard from its link</h1><p>${esc(text || 'This page is not signed in.')}</p><p class="muted">In the terminal that runs <code>adlc-next dashboard</code>, type <code>o</code> and Enter. That opens a new link in your browser.</p></div>`;
  }

  async function signIn() {
    const match = location.hash.match(/code=([0-9a-f]+)/);
    if (match) {
      history.replaceState(null, '', location.pathname + location.search);
      const response = await fetch('/api/session', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ code: match[1] }) });
      const body = await response.json().catch(() => ({}));
      if (response.ok && body.token) {
        localStorage.setItem(TOKEN_KEY, body.token);
      } else if (!localStorage.getItem(TOKEN_KEY)) {
        signedOut(body.error);
        return false;
      }
    }
    S.token = localStorage.getItem(TOKEN_KEY);
    if (!S.token) {
      signedOut();
      return false;
    }
    return true;
  }

  async function stream() {
    for (;;) {
      try {
        const response = await api('/api/events');
        if (!response.ok || !response.body) throw new Error('no stream');
        const wasOff = S.conn === 'off';
        S.conn = 'live';
        drawConn();
        // After a server restart, re-read settings even when settingsVersion resets to 0.
        if (wasOff && S.settingsData) loadSettings(false);
        const reader = response.body.getReader();
        const decoder = new TextDecoder();
        let buffer = '';
        for (;;) {
          const { value, done } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          let end;
          while ((end = buffer.indexOf('\n\n')) >= 0) {
            const chunk = buffer.slice(0, end);
            buffer = buffer.slice(end + 2);
            const data = chunk.split('\n').filter((l) => l.startsWith('data: ')).map((l) => l.slice(6)).join('\n');
            if (data) {
              try { setSnap(JSON.parse(data)); } catch (_) { /* a broken event waits for the next */ }
            }
          }
        }
      } catch (error) {
        if (!S.token) return;
      }
      S.conn = 'off';
      drawConn();
      await new Promise((resolve) => setTimeout(resolve, 2000));
    }
  }

  function setSnap(snap) {
    if (!snap || !snap.ok) return;
    S.snap = snap;
    if (!snap.all) { S.recentIds = new Set((snap.runs || []).map((r) => r.run)); S.olderLimit = OLDER_STEP; }
    if (S.pendingAll != null && snap.all === S.pendingAll) { S.pendingAll = null; say(null); }
    if (S.wantRepo) { S.repo = repoFromKey(S.wantRepo); S.wantRepo = null; writeUrl(false); }
    if (S.page === 'settings' && S.settingsTab === 'repo' && !S.settingsRepo) {
      const usable = (snap.repos || []).filter((r) => r.found && !r.temporary);
      S.settingsRepo = (S.wantSettingsRepo && repoFromKey(S.wantSettingsRepo)) || (usable[0] || {}).commonDir || null;
      S.wantSettingsRepo = null;
      writeUrl(false);
    }
    if (snap.settingsVersion !== S.settingsVersion) {
      const first = S.settingsVersion == null;
      S.settingsVersion = snap.settingsVersion;
      if (!first || S.page === 'settings') loadSettings(!first);
    }
    // A repository without runs sends the owner back to all runs, also from an old address.
    if (S.repo && !runs().some((r) => r.commonDir === S.repo)) { S.repo = null; writeUrl(false); }
    if (S.nav !== 'all' && !runs().some((r) => groupOf(r).id === S.nav)) { S.nav = 'all'; writeUrl(false); }
    const ids = new Set(runs().concat(recent()).map((r) => r.run));
    for (const id of [...S.sel]) if (!ids.has(id)) S.sel.delete(id);
    for (const id of [...S.exp]) if (!ids.has(id)) S.exp.delete(id);
    if (!S.cur || !ids.has(S.cur)) S.cur = (visible()[0] || runs()[0] || {}).run || null;
    if (S.drawer && !ids.has(S.drawer)) closeDrawer();
    draw();
    if (S.page === 'runs' && S.q && !S.settingsData && !S.settingsLoading && !S.settingsError) loadSettings(false);
    if (S.wantRun) {
      const id = S.wantRun;
      S.wantRun = null;
      if (ids.has(id)) openDrawer(id, true);
      else writeUrl(false);
    }
  }

  // ---------- chat ----------
  function chatOf(id) {
    if (!S.chats.has(id)) S.chats.set(id, { messages: [], older: null, loaded: 0, loading: false, error: null, olderLoading: false, olderCount: 0 });
    return S.chats.get(id);
  }
  async function loadChat(id, force) {
    const run = byId(id);
    if (!run) return;
    const chat = chatOf(id);
    if (chat.loading) return;
    const open = run.status === 'open';
    if (!force && chat.loaded && (!open || Date.now() - chat.loaded < 3500)) return;
    chat.loading = true;
    try {
      const page = await apiJson(`/api/chat?run=${encodeURIComponent(id)}&limit=30`);
      chat.error = page.error || null;
      if (!page.error) {
        // Keep the pages that the owner loaded by hand, and the newest part of what is shown:
        // replace only the suffix that the fresh page covers.
        const fresh = page.messages || [];
        const kept = chat.messages.slice(0, chat.olderCount || 0);
        const rest = chat.messages.slice(kept.length);
        let merged = fresh;
        if (rest.length && fresh.length) {
          let at = -1;
          let offset = -1;
          for (let j = 0; j < fresh.length && at < 0; j++) {
            const k = rest.findIndex((m) => m.id === fresh[j].id);
            if (k >= 0) { at = k; offset = j; }
          }
          if (at >= 0) merged = rest.slice(0, Math.max(0, at - offset)).concat(fresh);
        }
        chat.messages = kept.concat(merged);
        chat.olderCount = kept.length;
        if (!chat.olderCount) chat.older = page.older || null;
      }
      chat.loaded = Date.now();
    } catch (_) {
      chat.error = 'The chat could not load.';
    }
    chat.loading = false;
    drawChats(id);
  }
  async function loadOlder(id) {
    const chat = chatOf(id);
    if (!chat.older || chat.olderLoading) return;
    const cursor = chat.older;
    chat.olderLoading = true;
    drawThread();
    try {
      const page = await apiJson(`/api/chat?run=${encodeURIComponent(id)}&limit=30&cursor=${encodeURIComponent(cursor)}`);
      if (!page.error) {
        const known = new Set(chat.messages.map((m) => m.id));
        const added = (page.messages || []).filter((m) => !known.has(m.id));
        chat.messages = added.concat(chat.messages);
        chat.olderCount = (chat.olderCount || 0) + added.length;
        chat.older = page.messages && page.messages.length ? page.older : null;
      } else {
        chat.older = null;
      }
    } catch (_) { /* the button stays */ }
    chat.olderLoading = false;
    const thread = $('#thread');
    const before = thread ? thread.scrollHeight - thread.scrollTop : 0;
    drawChats(id);
    if (thread) thread.scrollTop = thread.scrollHeight - before;
  }

  // Only the open conversation panel shows a chat, so only it keeps polling.
  setInterval(() => {
    if (S.drawer) loadChat(S.drawer);
  }, 4000);

  // ---------- Markdown: escape first, then a fixed subset ----------
  function inline(text) {
    let out = esc(text);
    const codes = [];
    out = out.replace(/`([^`\n]+)`/g, (_, code) => { codes.push(code); return `\u0000${codes.length - 1}\u0000`; });
    out = out.replace(/\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)/g, (_, label, url) => `<a href="${url}" target="_blank" rel="noopener noreferrer">${label}</a>`);
    out = out.replace(/(^|[\s(])(https?:\/\/[^\s<)]+)/g, (_, lead, url) => `${lead}<a href="${url}" target="_blank" rel="noopener noreferrer">${url}</a>`);
    out = out.replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>');
    out = out.replace(/(^|[^*\w])\*([^*\n]+)\*(?!\w)/g, '$1<em>$2</em>');
    out = out.replace(/(^|[^_\w])_([^_\n]+)_(?!\w)/g, '$1<em>$2</em>');
    return out.replace(/\u0000(\d+)\u0000/g, (_, i) => `<code>${codes[Number(i)]}</code>`);
  }
  function markdown(text) {
    const lines = String(text || '').replace(/\r\n/g, '\n').split('\n');
    const html = [];
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      const fence = line.match(/^\s*```/);
      if (fence) {
        const code = [];
        i += 1;
        while (i < lines.length && !/^\s*```/.test(lines[i])) { code.push(lines[i]); i += 1; }
        i += 1;
        html.push(`<pre><code>${esc(code.join('\n'))}</code></pre>`);
        continue;
      }
      if (!line.trim()) { i += 1; continue; }
      const heading = line.match(/^(#{1,4})\s+(.*)$/);
      if (heading) { html.push(`<h4>${inline(heading[2])}</h4>`); i += 1; continue; }
      if (/^\s*\|.*\|\s*$/.test(line) && i + 1 < lines.length && /^\s*\|?\s*:?-{2,}/.test(lines[i + 1])) {
        const cells = (row) => row.trim().replace(/^\||\|$/g, '').split('|').map((c) => c.trim());
        const head = cells(line);
        i += 2;
        const body = [];
        while (i < lines.length && /^\s*\|.*\|\s*$/.test(lines[i])) { body.push(cells(lines[i])); i += 1; }
        html.push(`<table><tr>${head.map((c) => `<th>${inline(c)}</th>`).join('')}</tr>${body.map((r) => `<tr>${r.map((c) => `<td>${inline(c)}</td>`).join('')}</tr>`).join('')}</table>`);
        continue;
      }
      if (/^\s*>/.test(line)) {
        const quote = [];
        while (i < lines.length && /^\s*>/.test(lines[i])) { quote.push(lines[i].replace(/^\s*>\s?/, '')); i += 1; }
        html.push(`<blockquote>${inline(quote.join(' '))}</blockquote>`);
        continue;
      }
      const bullet = /^\s*[-*+]\s+/;
      const ordered = /^\s*\d+[.)]\s+/;
      if (bullet.test(line) || ordered.test(line)) {
        const kind = bullet.test(line) ? 'ul' : 'ol';
        const pattern = kind === 'ul' ? bullet : ordered;
        const items = [];
        while (i < lines.length && (pattern.test(lines[i]) || (/^\s{2,}\S/.test(lines[i]) && items.length))) {
          if (pattern.test(lines[i])) items.push(lines[i].replace(pattern, ''));
          else items[items.length - 1] += ` ${lines[i].trim()}`;
          i += 1;
        }
        html.push(`<${kind}>${items.map((it) => `<li>${inline(it)}</li>`).join('')}</${kind}>`);
        continue;
      }
      const para = [];
      while (i < lines.length && lines[i].trim() && !/^\s*```/.test(lines[i]) && !bullet.test(lines[i]) && !ordered.test(lines[i]) && !/^#{1,4}\s/.test(lines[i]) && !/^\s*>/.test(lines[i])) {
        para.push(lines[i]);
        i += 1;
      }
      html.push(`<p>${para.map(inline).join('<br>')}</p>`);
    }
    return html.join('');
  }

  // ---------- drawing ----------
  function shell() {
    $('#app').innerHTML = `
      <div class="shell">
        <aside class="side" id="side"></aside>
        <main class="main">
          <div class="top">
            <label class="search">${ic('search')}<input id="q" type="search" placeholder="Search runs, repositories and branches" autocomplete="off"></label>
            <span class="spacer"></span>
            <span class="conn" id="conn"></span>
            <button class="ib ghost theme" id="theme" type="button"></button>
          </div>
          <div class="chips" id="chips"></div>
          <div id="warnings"></div>
          <div id="bar"></div>
          <div class="msg" id="msg" role="status"></div>
          <div id="view"></div>
        </main>
      </div>
      <button class="pill pri fab" data-act="new" id="fab">${ic('plus')}New</button>
      <div id="drawer-root"></div>
      <div id="sheet-root"></div>`;
    $('#q').value = S.q;
    $('#q').addEventListener('input', (e) => {
      // The search filters only the page it is on: runs on the runs pages, settings on the settings page.
      if (S.page === 'settings') S.sq = e.target.value; else S.q = e.target.value;
      drawView();
      drawSide();
    });
  }

  function draw() {
    if (!$('#view')) shell();
    drawSide();
    drawChips();
    drawWarnings();
    drawMsg();
    drawView();
    drawDrawer();
    drawTitle();
    drawTheme();
    const fab = $('#fab');
    if (fab) { fab.disabled = !canStart(); fab.title = canStart() ? '' : NO_HARNESS; }
    drawConn();
  }

  function drawTheme() {
    const el = $('#theme');
    if (!el) return;
    const mode = themeMode();
    const label = { auto: 'Auto', light: 'Light', dark: 'Dark' }[mode];
    const next = { auto: 'light', light: 'dark', dark: 'auto' }[mode];
    el.innerHTML = ic(mode === 'light' ? 'sun' : mode === 'dark' ? 'moon' : 'auto');
    el.title = `Theme: ${label}. Switch to ${next}`;
    el.setAttribute('aria-label', el.title);
  }

  function setTheme(mode) {
    try {
      localStorage.setItem(THEME_KEY, mode);
    } catch (_) {}
    document.documentElement.dataset.theme = mode;
    drawTheme();
    drawTitle();
  }

  function drawConn() {
    const el = $('#conn');
    if (!el) return;
    el.className = `conn${S.conn === 'live' ? '' : ' off'}`;
    el.innerHTML = `<i></i>${S.conn === 'live' ? 'Live' : S.conn === 'off' ? 'Reconnecting…' : 'Connecting…'}`;
  }

  function counts() {
    const all = runs();
    const out = { all: all.length };
    for (const g of GROUPS) out[g.id] = all.filter((r) => groupOf(r).id === g.id).length;
    return out;
  }

  function drawSide() {
    const side = $('#side');
    if (!side || !S.snap) return;
    const c = counts();
    const nav = (id, icon, label) => (id !== 'all' && !c[id]
      ? `<span class="nav off" aria-disabled="true">${ic(icon)}${label}<span class="ct">0</span></span>`
      : `<a class="nav${S.page !== 'settings' && S.nav === id && !S.repo ? ' on' : ''}" data-nav="${id}" href="${esc(urlFor({ nav: id }))}">${ic(icon)}${label}<span class="ct">${c[id] ?? ''}</span></a>`);
    const logo = S.snap.logo === 'custom' ? '<img src="/logo" alt="">' : S.snap.logo === 'none' ? '' : LOGO;
    const repos = (S.snap.repos || []).filter((r) => r.found && !r.temporary);
    const hidden = S.snap.hidden || {};
    const older = (hidden.done || 0) + (hidden.stopped || 0) + (hidden.abandoned || 0);
    setHTML(side, `
      <div class="logo">${logo}<span>ADLC</span></div>
      <button class="pill pri" data-act="new" ${newAttrs()} style="align-self:flex-start;margin:0 0 16px">New request ${ic('plus')}</button>
      ${nav('all', 'list', 'All runs')}
      ${GROUPS.filter((g) => g.id !== 'abandoned' || c.abandoned).map((g) => nav(g.id, g.icon, g.name)).join('')}
      ${repos.length > 1 ? `<div class="lab">Repositories</div>${repos.map((r) => (() => {
        const count = runs().filter((x) => x.commonDir === r.commonDir).length;
        return count
          ? `<a class="nav${S.page !== 'settings' && S.repo === r.commonDir ? ' on' : ''}" data-repo="${esc(r.commonDir)}" href="${esc(urlFor({ repo: r.commonDir }))}">${ic('repo')}${esc(r.name)}<span class="ct">${count}</span></a>`
          : `<span class="nav off" aria-disabled="true">${ic('repo')}${esc(r.name)}<span class="ct">0</span></span>`;
      })()).join('')}` : ''}
      <div class="foot">
        <div class="nav" data-act="older">${ic('history')}${S.snap.all ? 'Hide older runs' : `Show older runs${older ? ` <span class="ct">${older}</span>` : ''}`}</div>
        ${S.snap.all && olderRuns().length > S.olderLimit ? `<div class="nav" data-act="older-more">${ic('plus')}Show ${Math.min(OLDER_STEP, olderRuns().length - S.olderLimit)} more<span class="ct">${olderRuns().length - S.olderLimit}</span></div>` : ''}
        <a class="nav${S.page === 'settings' ? ' on' : ''}" data-page="settings" href="/settings/you">${ic('gear')}Settings</a>
      </div>`);
  }

  function drawChips() {
    const el = $('#chips');
    if (!el || !S.snap) return;
    if (S.page === 'settings') { el.innerHTML = ''; return; }
    const c = counts();
    el.innerHTML = [['all', 'All'], ...GROUPS.filter((g) => g.id !== 'abandoned' || c.abandoned).map((g) => [g.id, g.name])]
      .map(([id, label]) => `<button data-nav="${id}" aria-pressed="${S.nav === id}" ${id !== 'all' && !c[id] ? 'disabled' : ''}>${label} ${c[id]}</button>`).join('');
  }

  function drawWarnings() {
    const el = $('#warnings');
    if (!el || !S.snap) return;
    // Each warning keeps its element by code: a new one slides open, a gone one slides shut,
    // and a changed one only changes its text, so the page below does not jump.
    const list = S.snap.warnings || [];
    const keyOf = (w) => w.code || w.message;
    const want = new Set(list.map(keyOf));
    for (const row of [...el.children]) {
      if (!want.has(row.dataset.key) && !row.dataset.leaving) {
        row.dataset.leaving = '1';
        row.classList.add('out');
        const done = () => row.remove();
        if (reducedMotion()) done(); else { row.addEventListener('transitionend', done, { once: true }); setTimeout(done, 600); }
      }
    }
    list.forEach((w) => {
      const key = keyOf(w);
      const text = `${w.message} ${w.next || ''}`.trim();
      // A row that is still opening counts as there; only a leaving row does not.
      let row = [...el.children].find((n) => n.dataset.key === key && !n.dataset.leaving);
      if (!row) {
        row = document.createElement('div');
        row.className = 'wrow out';
        row.dataset.key = key;
        row.innerHTML = '<div><div class="warn"></div></div>';
        el.appendChild(row);
        // Open on the next frame, so the closed state paints first.
        requestAnimationFrame(() => requestAnimationFrame(() => row.classList.remove('out')));
      }
      const box = row.querySelector('.warn');
      if (box.textContent !== text) box.textContent = text;
    });
  }

  // While the conversation panel is open, results and questions show in the panel, where the
  // owner looks. Otherwise they show above the list.
  function drawMsg() {
    for (const [id, extra] of [['#msg', ''], ['#dmsg', ' dside']]) {
      const el = $(id);
      if (!el) continue;
      const here = (id === '#dmsg') === !!S.drawer;
      el.className = `msg${extra}${S.msg && S.msg.err ? ' err' : ''}`;
      el.textContent = here && S.msg ? S.msg.text : '';
      if (here && S.msg && S.msg.link) {
        const a = document.createElement('a');
        a.className = 'pill sm msg-link';
        a.href = S.msg.link.href;
        a.innerHTML = `${ic('open')}${esc(S.msg.link.label)}`;
        el.append(' ', a);
      }
    }
  }
  function say(text, err, link) {
    S.msg = text ? { text, err: !!err, link: link || null } : null;
    drawMsg();
  }

  function actionButtons(list, opts = {}) {
    const n = (count) => (opts.counts && count ? ` ${count}` : '');
    const msg = list.filter((r) => r.canMessage).length;
    const stop = list.filter((r) => r.canStop).length;
    const resume = list.length === 1 && list[0].canResume;
    const del = list.filter((r) => r.canDelete).length;
    const exp = list.filter((r) => r.canExport).length;
    const label = (text) => (opts.icons ? '' : text);
    // Stop and Resume share one place: a run that can resume shows Resume, any other shows Stop.
    const stopOrResume = resume && !stop
      ? `<button class="pill sm" data-act="resume" title="Resume">${ic('play')}${label('Resume')}</button>`
      : `<button class="pill sm" data-act="stop" ${stop ? '' : 'disabled'} title="Stop">${ic('stop')}${label('Stop')}${n(stop)}</button>`;
    return [
      // The conversation panel has its own message field, so it leaves the button out.
      opts.noMessage ? '' : `<button class="pill sm" data-act="message" ${msg ? '' : 'disabled'} title="Message">${label('Message')}${n(msg)}</button>`,
      stopOrResume,
      `<button class="pill sm" data-act="export" ${exp ? '' : 'disabled'} title="Export JSON">${ic('down')}${label('Export')}${n(exp)}</button>`,
      `<button class="pill sm${opts.dark ? '' : ' neg'}" data-act="delete" ${del ? '' : 'disabled'} title="Delete">${ic('trash')}${label('Delete')}${n(del)}</button>`,
    ].join('');
  }

  // ---------- Stats: deterministic numbers from the committed run records ----------
  const fmtDur = (ms) => {
    if (ms == null) return '–';
    if (ms < 60000) return `${Math.max(1, Math.round(ms / 1000))}s`;
    const minutes = Math.round(ms / 60000);
    if (minutes < 60) return `${minutes}m`;
    const hours = Math.floor(minutes / 60);
    return minutes % 60 ? `${hours}h ${minutes % 60}m` : `${hours}h`;
  };
  const statsKey = () => `${S.statsDays}|${S.statsScope}|${S.statsRepo}`;
  function statsQuery() {
    const query = new URLSearchParams({ days: String(S.statsDays), scope: S.statsScope });
    if (S.statsRepo) query.set('repo', S.statsRepo);
    return query.toString();
  }
  async function loadStats(force) {
    const key = statsKey();
    if (!force && (S.stats.has(key) || S.statsBusy.has(key))) return;
    S.statsBusy.add(key);
    S.statsError.delete(key);
    drawView();
    try {
      const reply = await apiJson(`/api/stats?${statsQuery()}`);
      if (reply && reply.ok) S.stats.set(key, reply); else S.statsError.set(key, 'The numbers could not be read.');
    } catch (_) {
      S.statsError.set(key, 'The numbers could not be read.');
    }
    S.statsBusy.delete(key);
    drawView();
  }
  function drawStats(el) {
    const key = statsKey();
    if (!S.stats.has(key) && !S.statsBusy.has(key) && !S.statsError.has(key)) loadStats(false);
    const data = S.stats.get(key);
    const repos = (S.snap.repos || []).filter((r) => r.found && !r.temporary);
    const pressed = (a, b) => a === b ? 'true' : 'false';
    let html = `<div class="st-hd"><h1 class="title">Stats</h1><div class="sub">From the committed run records and v1 manifests, read from this computer. Nothing leaves it.</div></div>
      <div class="st-ctl">
        <div class="seg" role="group" aria-label="Source"><button data-stats-source="next" aria-pressed="${pressed(S.statsSource, 'next')}">Next</button><button data-stats-source="v1" aria-pressed="${pressed(S.statsSource, 'v1')}">v1</button><button data-stats-source="compare" aria-pressed="${pressed(S.statsSource, 'compare')}">Compare</button></div>
        <div class="seg" role="group" aria-label="Time window"><button data-stats-days="7" aria-pressed="${pressed(S.statsDays, 7)}">7 days</button><button data-stats-days="30" aria-pressed="${pressed(S.statsDays, 30)}">30 days</button></div>
        <div class="seg" role="group" aria-label="Whose runs"><button data-stats-scope="me" aria-pressed="${pressed(S.statsScope, 'me')}">Me</button><button data-stats-scope="all" aria-pressed="${pressed(S.statsScope, 'all')}">Everyone</button></div>
        <div class="seg" role="group" aria-label="Repository"><button data-stats-repo="" aria-pressed="${pressed(S.statsRepo, '')}">All repositories</button>${repos.map((r) => `<button data-stats-repo="${esc(r.commonDir)}" aria-pressed="${pressed(S.statsRepo, r.commonDir)}">${esc(r.name)}</button>`).join('')}</div>
      </div>`;
    if (!data) {
      html += S.statsError.has(key) ? `<div class="empty">${esc(S.statsError.get(key))}</div>` : '<div class="empty"><span class="mk work"></span> Reading the run records…</div>';
      if (html !== S.lastView) { S.lastView = html; setHTML(el, html); }
      return;
    }
    const next = data.next, old = data.v1;
    const src = S.statsSource;
    const show = (v) => v == null ? '–' : esc(String(v));
    if (src === 'v1' && !old.runs) {
      html += '<div class="empty">No v1 manifest runs in this repository selection.</div>';
      if (html !== S.lastView) { S.lastView = html; setHTML(el, html); }
      return;
    }
    if (src !== 'v1' && !next.runs && !(src === 'compare' && old.runs)) {
      html += `<div class="empty">No run record in the last ${S.statsDays} days${S.statsScope === 'me' ? ' for you in these repositories. Try Everyone or 30 days.' : '.'}</div>`;
      if (html !== S.lastView) { S.lastView = html; setHTML(el, html); }
      return;
    }
    const change = (a, b, invert = false) => {
      if (a == null || b == null) return '';
      if (b === 0) return '';
      const ratio = (a - b) / b;
      const pct = Math.abs(Math.round(ratio * 100));
      if (pct === 0) return '<span class="st-same">same</span>';
      const better = invert ? ratio > 0 : ratio < 0;
      const arrow = ratio < 0 ? '▼' : '▲';
      return `<span style="color:${better ? 'var(--m-done)' : 'var(--m-fail)'}">${arrow} ${pct}%</span>`;
    };
    const points = (a, b) => {
      if (a == null || b == null) return '';
      const d = a - b;
      if (!d) return '<span class="st-same">same</span>';
      return `<span style="color:${d > 0 ? 'var(--m-done)' : 'var(--m-fail)'}">${d > 0 ? '▲' : '▼'} ${Math.abs(d)} pts</span>`;
    };
    const tile = (label, value, sub, tone = '') => `<div class="st-tile"><div class="st-tl">${label}</div><div class="st-tv">${esc(value)}</div><div class="st-td ${tone}">${sub || ''}</div></div>`;
    const compareTile = (label, value, oldValue, delta) => `<div class="st-tile"><div class="st-tl">${label}</div><div class="st-tv">${esc(value)}</div><div class="st-td">v1 ${esc(oldValue)} · ${delta}</div></div>`;
    if (src === 'next') {
      html += `<div class="st-tiles">
        ${tile('Runs', String(next.runs), `${next.timed} with step times`)}
        ${tile('Stopped', String(next.stopped), 'stopped by a person or a limit', next.stopped ? 'warn' : '')}
        ${tile('Median run', fmtDur(next.medianWallMs), next.timed ? `from ${plural(next.timed, 'run', 'runs')}` : 'no timed run')}
        ${tile('Grew in size', String(next.grew), next.grew ? 'planned size went up' : 'no run grew', next.grew ? 'warn' : '')}
      </div>`;
    } else if (src === 'v1') {
      html += `<div class="st-tiles">
        ${tile('Runs', String(old.runs), `v1 baseline ${fmtDay(data.v1From)} – ${fmtDay(data.v1To)}`)}
        ${tile('Finished', `${old.finishedShare ?? '–'}%`, `${old.finished} of ${plural(old.runs, 'run', 'runs')}`)}
        ${tile('Median run', fmtDur(old.medianWallMs), old.timed ? `from ${plural(old.timed, 'run', 'runs')}` : 'no timed run')}
        ${tile('Waited for you', fmtDur(old.medianWaitMs), 'median per run')}
      </div>`;
    } else {
      const weeks = S.statsDays / 7;
      const nextPerWeek = next.runs / weeks;
      const oldPerWeek = old.runs / 4;
      html += `<div class="st-tiles">
        ${compareTile('Runs per week', nextPerWeek.toFixed(1), oldPerWeek.toFixed(1), change(nextPerWeek, oldPerWeek, true))}
        ${compareTile('Finished', `${next.finishedShare ?? '–'}%`, `${old.finishedShare ?? '–'}%`, points(next.finishedShare, old.finishedShare))}
        ${compareTile('Median run', fmtDur(next.medianWallMs), fmtDur(old.medianWallMs), change(next.medianWallMs, old.medianWallMs))}
        ${compareTile('Waited for you', fmtDur(next.medianWaitMs), fmtDur(old.medianWaitMs), change(next.medianWaitMs, old.medianWaitMs))}
      </div>`;
    }
    let chart = '';
    if (S.statsMode === 'phases') {
      const nextPhases = next.phases || [];
      const oldPhases = old.phases || [];
      const byKey = new Map();
      for (const p of nextPhases) byKey.set(p.key, { key: p.key, name: p.name, next: p });
      for (const p of oldPhases) {
        if (!byKey.has(p.key)) byKey.set(p.key, { key: p.key, name: p.name });
        byKey.get(p.key).old = p;
      }
      const rows = [...byKey.values()].sort((a, b) => a.key.localeCompare(b.key));
      const max = Math.max(...rows.flatMap((r) => [work(r.next), work(r.old)]), 1);
      // Waiting for you is left out of the bars: it is not work, and it reads in Your time instead.
      const work = (p) => (p ? p.agentMs + p.adlcMs : 0);
      const bar = (p, color) => {
        if (!p) return '';
        return `<span class="st-pb"><i style="width:${p.agentMs / max * 100}%;background:${color}"></i><i style="width:${p.adlcMs / max * 100}%;background:var(--weaker)"></i></span>`;
      };
      const legend = src === 'compare'
        ? `<span class="st-lg"><i style="background:var(--st-v1)"></i>v1 <i style="background:var(--brand)"></i>Next agent <i style="background:var(--weaker)"></i>checks</span>`
        : src === 'v1'
          ? `<span class="st-lg"><i style="background:var(--st-v1)"></i>v1 agent</span>`
          : `<span class="st-lg"><i style="background:var(--brand)"></i>agent <i style="background:var(--weaker)"></i>ADLC checks</span>`;
      const list = rows.map((r) => {
        const label = `${r.key} ${r.name}`.trim();
        if (src === 'compare') {
          const title = `${label}: v1 ${fmtDur(work(r.old))} → Next ${fmtDur(work(r.next))}`;
          return `<div class="st-prow" title="${esc(title)}"><span class="st-sl">${esc(label)}</span><div class="st-pbars">${bar(r.old, 'var(--st-v1)')}${bar(r.next, 'var(--brand)')}</div><span class="st-sm">${fmtDur(work(r.old))} → ${fmtDur(work(r.next))}</span></div>`;
        }
        const p = src === 'v1' ? r.old : r.next;
        const color = src === 'v1' ? 'var(--st-v1)' : 'var(--brand)';
        const title = `${label}: agent ${fmtDur(p?.agentMs)} · checks ${fmtDur(p?.adlcMs)}`;
        return `<div class="st-prow" title="${esc(title)}"><span class="st-sl">${esc(label)}</span><div class="st-pbars">${bar(p, color)}</div><span class="st-sm">${fmtDur(work(p))}</span></div>`;
      }).join('');
      chart = `<div class="st-card"><div class="st-ch"><span>Where time goes, per phase ${src === 'compare' ? '<span class="st-lg">v1 baseline vs Next</span>' : ''}</span>${legend}</div>${list || '<div class="muted">No time data in this window.</div>'}</div>`;
    } else {
      const steps = next.steps || [];
      const stepWork = (x) => x.agentMs + x.adlcMs;
      const maxStep = Math.max(...steps.map(stepWork), 1);
      const stepHtml = steps.filter((x) => stepWork(x) > 0).sort((a, b) => stepWork(a) - stepWork(b)).map((x) => {
        const pct = (v) => `${Math.max(0, v) / maxStep * 100}%`;
        const label = x.step.replace(/-/g, ' ');
        return `<div class="st-step" title="${esc(`${label}: agent ${fmtDur(x.agentMs)} · checks ${fmtDur(x.adlcMs)} · median of ${plural(x.runs, 'run', 'runs')}`)}"><span class="st-sl">${esc(label)}</span><span class="st-bar"><i style="width:${pct(x.agentMs)};background:var(--brand)"></i><i style="width:${pct(x.adlcMs)};background:var(--weaker)"></i></span><span class="st-sm">${esc(fmtDur(stepWork(x)))}</span></div>`;
      }).join('');
      chart = `<div class="st-card"><div class="st-ch">Where time goes, per step <span class="st-lg"><i style="background:var(--brand)"></i>agent <i style="background:var(--weaker)"></i>ADLC checks</span></div>
        ${stepHtml ? `<div class="st-steps">${stepHtml}</div>` : '<div class="muted">No run in this window has step times in its record.</div>'}</div>`;
    }
    const modeToggle = src === 'next' || src === 'v1'
      ? `<div class="seg st-mode" role="group" aria-label="Group by"><button data-stats-mode="phases" aria-pressed="${pressed(S.statsMode, 'phases')}">Phases</button>${src === 'next' ? `<button data-stats-mode="steps" aria-pressed="${pressed(S.statsMode, 'steps')}">Steps</button>` : ''}</div>`
      : '';
    html += (modeToggle ? `<div class="st-sub">${modeToggle}</div>` : '');
    html += chart;
    if (src === 'v1' || S.statsMode === 'phases') {
      if (src === 'compare') {
        html += `<div class="st-card"><div class="st-ch">Questions and approvals</div><div class="st-dec"><span class="st-kv">Next <b>${next.decisions.questions}</b> questions, <b>${next.decisions.approvals}</b> approvals, median answer <b>${fmtDur(next.decisions.medianAnswerMs)}</b></span><span class="st-kv">v1 <b>${old.decisions.questions}</b> questions, <b>${old.decisions.approvals}</b> approvals</span></div></div>`;
      } else if (src === 'next') {
        const d = next.decisions;
        html += `<div class="st-card"><div class="st-ch">Your time</div>
          <div class="st-dec"><span class="st-kv"><b>${d.questions}</b> planning questions</span><span class="st-kv"><b>${d.approvals}</b> approvals</span><span class="st-kv">median answer <b>${esc(fmtDur(d.medianAnswerMs))}</b></span><span class="st-kv">answered by you <b>${d.owner}</b>${d.other ? ` · by the agent or a rule <b>${d.other}</b>` : ''}</span></div></div>`;
      } else {
        html += `<div class="st-card"><div class="st-ch">Questions and approvals</div><div class="st-dec"><span class="st-kv"><b>${old.decisions.questions}</b> questions</span><span class="st-kv"><b>${old.decisions.approvals}</b> approvals</span></div></div>`;
      }
    }
    if (src === 'next') {
      const struggles = next.struggles || [];
      const maxRef = Math.max(...struggles.map((x) => x.refusals), 1);
      const struggleHtml = struggles.length
        ? struggles.map((x) => {
          const reasons = (x.reasons || []).map((r) => `${r.reason} ×${r.count}`).join(', ');
          return `<div class="st-step" title="${esc(`${x.step}: ${x.refusals} refused tries${reasons ? ` (${reasons})` : ''}`)}"><span class="st-sl">${esc(x.step.replace(/-/g, ' '))}</span><span class="st-bar"><i style="width:${x.refusals / maxRef * 100}%;background:var(--m-fail)"></i></span><span class="st-sm">${x.refusals}${x.rounds ? ` · ${plural(x.rounds, 'round', 'rounds')}` : ''}</span></div>`;
        }).join('')
        : '<div class="muted">No refused attempt in this window.</div>';
      html += `<div class="st-card"><div class="st-ch">Where runs struggle <span class="st-lg">refused attempts and repeated rounds</span></div>${struggleHtml}</div>`;
    }
    const baselineNote = src === 'v1' || src === 'compare' ? ` · v1 baseline ${fmtDay(data.v1From)} – ${fmtDay(data.v1To)}` : '';
    html += `<div class="st-foot">Computed ${esc(new Date(data.computedAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }))}${baselineNote} · cached locally</div>`;
    if (html !== S.lastView) { S.lastView = html; setHTML(el, html); }
  }
  const fmtDay = (ms) => ms == null ? '–' : new Date(ms).toLocaleDateString([], { month: 'short', day: 'numeric' });

  function drawView() {
    const el = $('#view');
    if (!el || !S.snap) return;
    const q = $('#q');
    if (q) {
      q.placeholder = S.page === 'settings' ? 'Search settings, like diagram or approval' : 'Search runs, repositories and branches';
      if (S.page === 'stats' && q.value && document.activeElement !== q) q.value = '';
      if (S.page === 'stats') { $('#q').closest('label').style.display = 'none'; }
      else { $('#q').closest('label').style.display = ''; }
      const want = S.page === 'settings' ? S.sq : S.q;
      if (q.value !== want && document.activeElement !== q) q.value = want;
    }
    drawRepoBar();
    if (S.page === 'stats') {
      drawStats(el);
      return;
    }
    if (S.page === 'settings') {
      const html = settingsView();
      if (html !== S.lastView) {
        S.lastView = html;
        setHTML(el, html);
      }
      return;
    }
    const list = visible();
    const navName = S.repo ? ((S.snap.repos || []).find((r) => r.commonDir === S.repo) || {}).name : S.nav === 'all' ? 'Runs' : (GROUPS.find((g) => g.id === S.nav) || {}).name;
    const selected = runs().filter((r) => S.sel.has(r.run));
    let html = `<div class="hd"><div class="grow"><h1 class="title">${esc(navName || 'Runs')}</h1><div class="sub">${list.length === runs().length ? plural(list.length, 'run', 'runs') : `${list.length} of ${runs().length} runs`}</div></div>
      <div class="seg" role="group" aria-label="View"><button data-viewmode="board" aria-pressed="${S.view === 'board'}">${ic('board')}Board</button><button data-viewmode="list" aria-pressed="${S.view === 'list'}">${ic('list')}List</button></div></div>`;
    if (selected.length) {
      html += `<div class="selbar">${selected.length} selected<span class="spacer"></span>${actionButtons(selected, { counts: true, dark: true })}<button class="pill sm" data-act="clear" title="Clear">${ic('close')}</button></div>`;
    }
    if (!list.length) {
      html += runs().length || S.q || S.repo || S.nav !== 'all' ? '<div class="empty">No run matches.</div>' : quiet();
    } else if (S.view === 'board') {
      html += board(list);
    } else {
      html += listView(list);
    }
    if (html === S.lastView) return;
    // A redraw keeps where the owner scrolled: the board sideways, and each column.
    const shown = el.querySelector('.board');
    const left = shown ? shown.scrollLeft : 0;
    const cols = [...el.querySelectorAll('.col')].map((col) => col.scrollTop);
    S.lastView = html;
    setHTML(el, html);
    const fresh = el.querySelector('.board');
    if (fresh) fresh.scrollLeft = left;
    el.querySelectorAll('.col').forEach((col, i) => { if (cols[i]) col.scrollTop = cols[i]; });
    fixClamps(el);
  }

  // Nothing is recent: say so, and show the newest older runs so the page is never blank.
  function quiet() {
    const hidden = S.snap.hidden || {};
    const older = (hidden.done || 0) + (hidden.stopped || 0) + (hidden.abandoned || 0);
    const when = (run) => (run.times && (run.times.finished || run.times.stopped || run.times.lastEvent)) || 0;
    const what = (run) => (run.marker === 'done' ? `done in ${run.runTime}` : `${run.label.toLowerCase()}${run.phaseName ? ` in ${run.phaseName}` : ''}`);
    const rows = recent().map((run) => `<div class="qrow" data-card="${esc(run.run)}">${marker(run)}<span class="nm"><b>${esc(name(run))}</b><small>${esc(run.repo)} · ${esc(what(run))}</small></span><span class="sub">${esc(ago(when(run)))}</span></div>`).join('');
    return `<div class="quiet">
      <div class="qh">All quiet</div>
      <div class="qd">No run is working or waiting for you.${rows ? ' Your latest runs:' : ''}</div>
      ${rows ? `<div class="qrows">${rows}</div>` : ''}
      <div class="qacts"><button class="pill pri" data-act="new" ${newAttrs()}>${ic('plus')}New request</button>${older ? `<button class="more" data-act="older">Show older runs (${older})</button>` : ''}</div>
    </div>`;
  }

  function listView(list) {
    let html = '';
    for (const g of GROUPS) {
      const rows = list.filter((r) => groupOf(r).id === g.id);
      if (!rows.length) continue;
      html += `<div class="grp"><h2 class="group">${g.name}</h2><span class="sub">${rows.length}</span></div>
        <div class="th"><span></span><span>Name</span><span class="st">Status</span><span class="ph">Phase</span><span>Time</span></div>`;
      for (const run of rows) {
        const open = S.exp.has(run.run);
        html += `<div class="tr${run.run === S.cur ? ' cur' : ''}${S.sel.has(run.run) ? ' chk' : ''}" data-row="${esc(run.run)}">
          <span class="cb">${marker(run)}<input type="checkbox" data-check="${esc(run.run)}" ${S.sel.has(run.run) ? 'checked' : ''} aria-label="Select run ${run.n}"></span>
          <span class="nm${sinceOf(run) ? ' has-since' : ''}"><b>${esc(name(run))}</b><small>${esc(run.repo)}${run.branch ? ` · ${esc(run.branch)}` : ''}${run.n ? ` · #${run.n}` : ''}</small>${since(run)}</span>
          <span class="st">${badge(run)}</span>
          <span class="ph">${phaseLine(run)}</span>
          <span class="num">${esc(run.runTime)}</span>
        </div>`;
        if (open) html += `<div class="det" id="det-${esc(run.run)}">${details(run)}</div>`;
      }
    }
    return html;
  }

  function previewMessages(run) {
    const chat = chatOf(run.run);
    if (!chat.loaded) return '<span class="muted">Loading the chat…</span>';
    if (chat.error) return `<span class="muted">${esc(chat.error)}</span>`;
    const last = chat.messages.slice(-6);
    if (!last.length) return '<span class="muted">No messages yet.</span>';
    return `<div class="pv">${last.map((m) => `
      <div class="pm"><span class="who ${m.speaker}">${m.speaker === 'you' ? 'You' : 'Agent'}<span class="when">${when(m.at)}</span></span>
        <div><div class="md${S.unclamped.has(m.id) ? '' : ' clamp'}" data-clamp="${esc(m.id)}">${markdown(m.text) || (m.summary ? '' : '<span class="muted">Working…</span>')}</div>
        <button class="more" data-more ${S.unclamped.has(m.id) ? '' : 'hidden'}>${S.unclamped.has(m.id) ? 'Show less' : 'Show more'}</button>
        ${m.summary ? `<div class="did${/failed/.test(m.summary) ? ' bad' : ''}">${esc(m.summary)}</div>` : ''}</div></div>`).join('')}</div>`;
  }

  function openButtons(run) {
    let html = '';
    if (run.openchamber) html += `<a class="pill sm" href="${esc(run.openchamber)}">${ic('open')}OpenChamber</a>`;
    if (run.opencodeApp) html += `<a class="pill sm" href="${esc(run.opencodeApp)}">${ic('open')}OpenCode</a>`;
    // With OpenChamber, the session opens there; the terminal button is only for the other cases.
    if (run.openWith && !run.openchamber) html += `<button class="pill sm out" data-act="open" data-run="${esc(run.run)}" title="Open a terminal window that runs ${run.openWith === 'Claude' ? 'claude --resume' : 'opencode --session'} in the run's folder">${ic('term')}${esc(run.openWith)}</button>`;
    return html;
  }

  function details(run) {
    return `${detailList(run)}
    <div class="acts"><button class="pill sm pri" data-act="conversation" data-run="${esc(run.run)}">${ic('chat')}Open conversation</button>${openButtons(run)}${actionButtons([run])}</div>`;
  }
  // A thought, rendered as Markdown.
  const thoughtHtml = (text) => markdown(String(text).replace(/^\s+/, ''));
  // The facts of a run: the expanded list row and the conversation panel both show them.
  // In the conversation panel the chat below shows the questions in full, so the list leaves them out.
  function detailList(run, inPanel = false) {
    const asks = inPanel ? '' : (run.questions || []).map((q) => `<div>${esc(askPreview(q.text, 200))}</div>`).join('');
    return `<dl class="dl">
      <dt>Request</dt><dd>${requestHtml(run.request)}</dd>
      <dt>Status</dt><dd>${esc(statusText(run))}</dd>
      ${asks ? `<dt>Asks</dt><dd>${asks}</dd>` : ''}
      <dt>Session</dt><dd>${run.session && run.session.open ? `<code>${esc(run.session.open)}</code>` : '<span class="muted">none</span>'}</dd>
      ${run.branch ? `<dt>Branch</dt><dd>${run.branchUrl ? `<a href="${esc(run.branchUrl)}" target="_blank" rel="noopener noreferrer">${esc(run.branch)}</a>` : esc(run.branch)}${run.repo ? ` · ${esc(run.repo)}` : ''}</dd>` : run.repo ? `<dt>Repository</dt><dd>${esc(run.repo)}</dd>` : ''}
      ${run.folder ? `<dt>Folder</dt><dd><button class="copypath" data-copy="${esc(run.folder)}" title="${esc(run.folder)} · Click to copy"><code>${esc(shortPath(run.folder))}</code><span class="copy-note" role="status" aria-live="polite">${ic('clip')}</span></button></dd>` : ''}
    </dl>`;
  }

  function board(list) {
    const columns = GROUPS
      .filter((g) => g.id !== 'abandoned' || list.some((r) => groupOf(r).id === 'abandoned'))
      .map((g) => ({ g, rows: list.filter((r) => groupOf(r).id === g.id) }));
    const cols = columns.filter((c) => c.rows.length)
      .map(({ g, rows }) => `<div class="col"><h3>${g.name}<span>${rows.length}</span></h3>${rows.map(card).join('')}</div>`).join('');
    // A column hides when it is empty, or when the chosen section leaves it out. Its count
    // ignores the section, so a column that the section hides shows its real runs and opens them.
    const hidden = columns.filter((c) => !c.rows.length);
    const others = runs().filter(matchesAnyGroup);
    const hcol = (g) => {
      const count = others.filter((r) => groupOf(r).id === g.id).length;
      const inner = `<span class="hico">${ic(g.icon)}</span><span class="hname">${g.name}</span><span class="hcount">${count}</span>`;
      return count
        ? `<a class="hcol go" data-nav="${g.id}" data-keeprepo="1" href="${esc(urlFor({ nav: g.id, repo: S.repo }))}">${inner}</a>`
        : `<div class="hcol">${inner}</div>`;
    };
    const hiddenPanel = hidden.length
      ? `<aside class="hidden-cols"><details open><summary>Hidden columns</summary>${hidden.map(({ g }) => hcol(g)).join('')}</details></aside>`
      : '';
    return `<div class="board-row"><div class="board">${cols}</div>${hiddenPanel}</div>`;
  }

  // A short plain-text preview of a question for a card: no Markdown marks or code blocks.
  // The card shows its first lines; the run's panel shows the whole text.
  const askPreview = (text, max = 400) => {
    const plain = String(text || '')
      .replace(/```[\s\S]*?(```|$)/g, ' ')
      .replace(/\*\*|__|`/g, '')
      .replace(/\s+/g, ' ')
      .trim();
    if (plain.length <= max) return plain;
    // Cut at the last space before the limit, so no word is cut in half.
    const head = plain.slice(0, max - 1);
    const space = head.lastIndexOf(' ');
    return `${(space > max / 2 ? head.slice(0, space) : head).trimEnd()}…`;
  };
  function card(run) {
    const ask = (run.questions || [])[0];
    return `<div class="card${run.run === S.cur ? ' cur' : ''}${S.sel.has(run.run) ? ' chk' : ''}" data-card="${esc(run.run)}">
      <div class="row1">${marker(run)}<span class="repo">${esc(run.repo)}</span>${since(run)}<input type="checkbox" data-check="${esc(run.run)}" ${S.sel.has(run.run) ? 'checked' : ''} aria-label="Select run ${run.n}"></div>
      <div class="t">${esc(name(run))}</div>
      ${ask ? `<div class="ask"><span>${esc(askPreview(ask.text))}</span></div>` : ''}
      <div class="row3">${phaseLine(run) || '<span></span>'}<span class="num">${esc(run.runTime)}</span></div>
    </div>`;
  }

  function fixClamps(root) {
    if (!root) return;
    for (const box of root.querySelectorAll('[data-clamp].clamp')) {
      const more = box.nextElementSibling;
      if (more && more.matches('[data-more]')) more.hidden = box.scrollHeight <= box.clientHeight + 2;
    }
  }

  function drawChats(id) {
    const preview = document.querySelector(`.chat-preview[data-chat="${CSS.escape(id)}"]`);
    const run = byId(id);
    if (preview && run) {
      setHTML(preview, previewMessages(run));
      fixClamps(preview);
    }
    if (S.drawer === id) drawThread();
  }

  // ---------- conversation panel ----------
  function openDrawer(id, fromUrl) {
    S.drawer = id;
    S.cur = id;
    if (!fromUrl) writeUrl(true);
    const root = $('#drawer-root');
    root.innerHTML = `<div class="scrim" data-act="close-drawer"></div>
      <section class="drawer${S.detail ? '' : ' hide-detail'}" id="drawer" role="dialog" aria-label="Conversation">
        <div class="dh" id="dh"></div>
        <div class="dside" id="dbar"></div>
        <div class="msg dside" id="dmsg" role="status"></div>
        <div class="thread" id="thread"></div>
        <div id="composer"></div>
      </section>`;
    drawDrawer();
    if (S.bar) setBar(S.bar);
    drawMsg();
    loadChat(id, true);
    drawView();
  }
  function closeDrawer(fromUrl) {
    S.drawer = null;
    S.runDetails = false;
    if (!fromUrl) writeUrl(true);
    const root = $('#drawer-root');
    if (root) root.innerHTML = '';
    if (S.bar) setBar(null);
    drawMsg();
  }

  function models(chat) {
    const seen = new Map();
    for (const m of chat.messages) if (m.speaker === 'agent' && m.model) seen.set(`${m.agent || 'agent'}|${m.model}`, m);
    return [...seen.values()].map((m) => `<span class="mb"><b>${esc(cap(m.agent || 'Agent'))}</b> ${esc(m.model)}</span>`).join('');
  }
  const cap = (text) => String(text).charAt(0).toUpperCase() + String(text).slice(1);

  function drawDrawer() {
    if (!S.drawer) return;
    const run = byId(S.drawer);
    const head = $('#dh');
    if (!run || !head) return;
    const chat = chatOf(run.run);
    const narrow = matchMedia('(max-width: 760px)').matches;
    setHTML(head, `<div class="r">
        ${narrow ? `<button class="ib ghost" data-act="close-drawer" aria-label="Back">${ic('back')}</button>` : ''}
        <div style="flex:1;min-width:0">${badge(run)}<h2>${esc(name(run))}</h2></div>
        <button class="ib ghost" data-act="detail" aria-pressed="${S.detail}" title="${S.detail ? 'Hide' : 'Show'} thinking and models">${ic('bulb')}</button>
        ${narrow ? `<button class="ib ghost" data-act="sheet" aria-label="Actions">${ic('more')}</button>` : `<button class="ib" data-act="close-drawer" aria-label="Close">${ic('close')}</button>`}
      </div>
      <div class="models">${models(chat)}</div>
      <div class="acts"><span class="dpop"><button class="pill sm" data-act="run-details" aria-expanded="${S.runDetails}" aria-pressed="${S.runDetails}" title="The request, status, session, branch and folder">${ic('info')}Details</button>${S.runDetails ? `<div class="dcard" role="dialog" aria-label="Run details">${detailList(run, true)}</div>` : ''}</span>${narrow ? '' : `${openButtons(run)}${actionButtons([run], { noMessage: true })}`}</div>`);
    const composer = $('#composer');
    if (composer && composer.dataset.run !== run.run + String(run.canMessage)) {
      composer.dataset.run = run.run + String(run.canMessage);
      setHTML(composer, run.canMessage
        ? `<div class="comp"><textarea id="say" rows="1" placeholder="Message the agent"></textarea><button class="pill pri" data-act="send" disabled>${ic('send')}Send</button></div><div class="foot-note">Enter sends · Shift+Enter adds a line</div>`
        : run.messageSkip ? `<div class="foot-note" style="padding-top:10px">${esc(cap(run.messageSkip.replace(/^#\d+ /, 'This run ')))}.</div>` : '');
    }
    drawThread();
  }

  document.addEventListener('input', (event) => {
    if (event.target.id === 'say') {
      const go = document.querySelector('[data-act="send"]');
      if (go) go.disabled = !event.target.value.trim();
      event.target.style.height = 'auto';
      event.target.style.height = `${Math.min(event.target.scrollHeight, 160)}px`;
    }
  });

  function drawThread() {
    const thread = $('#thread');
    const run = byId(S.drawer);
    if (!thread || !run) return;
    const chat = chatOf(run.run);
    const atBottom = thread.scrollHeight - thread.scrollTop - thread.clientHeight < 60;
    const first = !thread.dataset.drawn;
    let html = '';
    if (chat.olderLoading) html += `<span class="older"><span class="mk work"></span>Loading earlier messages…</span>`;
    else if (chat.older) html += `<button class="older" data-act="older-chat">Load earlier messages</button>`;
    if (!chat.loaded) html += '<div class="muted">Loading the chat…</div>';
    else if (chat.error) html += `<div class="muted">${esc(chat.error)}</div>`;
    else if (!chat.messages.length) html += '<div class="muted">No messages yet.</div>';
    for (const m of chat.messages) {
      if (m.speaker === 'you') {
        html += `<div class="m you"><div class="av you">You</div><div class="bub"><div class="meta">${when(m.at)}</div><div class="body md">${markdown(m.text)}</div></div></div>`;
      } else {
        const thinking = (m.thinking || []).filter((t) => t.text && t.text.trim()).map((t) => `<div class="think md"><small>${t.ms != null ? `Thought for ${Math.max(1, Math.round(t.ms / 1000))}s` : 'Thinking'}</small>${thoughtHtml(t.text)}</div>`).join('');
        html += `<div class="m agent"><div class="av agent">AI</div><div class="bub">
          <div class="meta"><span class="role">${esc(cap(m.agent || 'Agent'))}</span>${m.model ? `<span class="model">${esc(m.model)}</span>` : ''}<span>· ${when(m.at)}</span></div>
          ${thinking}
          ${m.text && m.text.trim() ? `<div class="body md">${markdown(m.text)}</div>` : ''}
          ${m.summary ? `<div class="did${/failed/.test(m.summary) ? ' bad' : ''}">${esc(m.summary)}</div>` : ''}
        </div></div>`;
      }
    }
    const last = chat.messages[chat.messages.length - 1];
    if (run.marker === 'work' && (!last || last.speaker === 'you' || last.working)) html += '<div class="typing"><span class="mk work"></span>Agent is working</div>';
    setHTML(thread, html);
    thread.dataset.drawn = '1';
    if (first || atBottom) thread.scrollTop = thread.scrollHeight;
  }

  // ---------- bottom sheet (narrow screens) ----------
  function openSheet() {
    const run = byId(S.drawer || S.cur);
    if (!run) return;
    const act = (name, icon, label, on, cls = '') => `<button class="act ${cls}" data-act="${name}" ${on ? '' : 'disabled'}>${ic(icon)}${label}</button>`;
    $('#sheet-root').innerHTML = `<div class="sheet-scrim" data-act="close-sheet"></div><div class="sheet"><div class="grab"></div>
      <div style="font-weight:600;margin:0 10px">${esc(name(run))}</div><div class="sub" style="margin:0 10px 8px">#${run.n} · ${esc(run.repo)}${run.branch ? ` · ${esc(run.branch)}` : ''}</div>
      ${run.openchamber ? `<a class="act" href="${esc(run.openchamber)}">${ic('open')}Open in OpenChamber</a>` : ''}
      ${run.opencodeApp ? `<a class="act" href="${esc(run.opencodeApp)}">${ic('open')}Open in OpenCode</a>` : ''}
      ${act('message', 'msg', 'Message', run.canMessage)}
      ${run.canResume && !run.canStop ? act('resume', 'play', 'Resume', true) : act('stop', 'stop', 'Stop', run.canStop)}
      ${act('export', 'down', 'Export JSON', run.canExport)}
      ${act('delete', 'trash', 'Delete', run.canDelete, 'neg')}
    </div>`;
  }
  const closeSheet = () => { $('#sheet-root').innerHTML = ''; };

  // ---------- the request field's hint: 120 lines, two a day ----------
  // Each half day (until 12:00 and until midnight, local time) shows one line. The order is a
  // shuffle that a 60-day cycle seeds, so every tab agrees and no line repeats for 60 days.
  const HINTS = [
    "What should change?",
    "Add a dark mode toggle",
    "Fix the flaky login test",
    "Show a spinner while loading",
    "Export the report to CSV",
    "Fix the typo in the welcome email",
    "Rename a confusing function",
    "Test the date parser",
    "Let people undo a delete",
    "Remember the last search",
    "Add a search shortcut",
    "Improve the empty state",
    "Make errors say what to do",
    "Speed up the dashboard",
    "Remove a stale feature flag",
    "Add alt text to images",
    "Sort the table by date",
    "Warn when config is missing",
    "Replace a deprecated library",
    "Retry failed payments",
    "Split the big settings file",
    "Show times in local time",
    "Paginate the activity feed",
    "Close the menu after a tap",
    "Confirm before deleting",
    "Translate onboarding to Spanish",
    'Say "Copied" on copy',
    "Add a health check",
    "Cache avatar images",
    "Keep form values after errors",
    "Document how to run tests",
    "Show who edited last",
    "Cap uploads at 10 MB",
    "Show focus outlines",
    "Fix charts in dark mode",
    'Add "last updated" to pages',
    "Remove unused CSS",
    "Start weeks on Monday",
    "Rate-limit signups",
    "Badge unread notifications",
    "Open comment links in new tabs",
    "Test the empty cart",
    "Return 404 for missing items",
    'Add "copy link" to sharing',
    "Wrap long names",
    "Add a dry-run flag",
    "Show import progress",
    "Make logout easier to find",
    "Validate the invite form",
    "Keep toasts longer",
    "Index the orders query",
    "Show the app version",
    "Make the sidebar collapsible",
    "Update the changelog",
    "Run tests in parallel",
    'Add "resend code" to login',
    "Remove stray console logs",
    "Stick the table header",
    "Filter archived items",
    "Brand the 500 page",
    "Time out slow webhooks",
    "Preview before publishing",
    "Let people skip onboarding",
    "Test the leap year bug",
    "Show the right currency",
    "Paste a GitHub issue link",
    "Paste a Linear key, like ABC-12",
    "Fix what bugged you today",
    "Make the flaky test behave",
    "Rename the squinty function",
    "Describe the bug to a friend",
    "Make Friday easier",
    "Turn a TODO into a PR",
    "Delete some code",
    "Make an error less scary",
    "Pay off a little tech debt",
    "Make a slow page snappier",
    "Fix the bug you work around",
    "Make onboarding feel welcoming",
    "Make a lying test honest",
    "What did users ask for twice?",
    "Make a button say what it does",
    "Tidy the file nobody opens",
    "Make the happy path happier",
    "Teach the app a new shortcut",
    "Make empty states less lonely",
    "Fix the warning we all ignore",
    "Make something delightfully fast",
    "Write the test you wish existed",
    "Make the logs useful",
    "Remove a step from a workflow",
    "Make dark mode darker",
    "Fix that one edge case",
    "Make the error page kinder",
    "One free afternoon: fix what?",
    "Make the README true again",
    "Shave a second off the build",
    "Name that magic number",
    "Make loading worth the wait",
    "Leave it nicer than you found it",
    "Paste a pull request link",
    "Add an offline banner",
    "Debounce the search input",
    "Lazy-load heavy images",
    "Show a password strength meter",
    "Add a print style for invoices",
    "Trim whitespace in form fields",
    "Log slow database queries",
    "Add a 'mark all as read' button",
    "Make tables work on phones",
    "Retry the flaky upload",
    "Fix the tab order in forms",
    "Make the 404 page helpful",
    "Unbreak the build on Windows",
    "Make the docs search find things",
    "Hug a legacy module gently",
    "Make the cache forget stale data",
    "Give the CLI a --help that helps",
    "Make the first run feel magic",
    "Ship the tiny fix you postponed",
  ];
  function hintNow(date = new Date()) {
    const day = Math.floor(Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / 86400000);
    const slot = day * 2 + (date.getHours() >= 12 ? 1 : 0);
    const cycle = Math.floor(slot / HINTS.length);
    let seed = (cycle * 2654435761) >>> 0;
    const random = () => {
      seed = (seed + 0x6d2b79f5) >>> 0;
      let t = seed;
      t = Math.imul(t ^ (t >>> 15), t | 1);
      t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
    const order = HINTS.map((_, i) => i);
    for (let i = order.length - 1; i > 0; i -= 1) {
      const j = Math.floor(random() * (i + 1));
      [order[i], order[j]] = [order[j], order[i]];
    }
    return HINTS[order[slot % HINTS.length]];
  }

  // ---------- confirmation and input bars ----------
  function setBar(bar) {
    const active = document.activeElement;
    const typed = active && active.id === 'bar-input'
      ? { value: active.value, start: active.selectionStart, end: active.selectionEnd }
      : null;
    S.bar = bar;
    for (const id of ['#bar', '#dbar']) { const other = $(id); if (other) other.innerHTML = ''; }
    const el = S.drawer && $('#dbar') ? $('#dbar') : $('#bar');
    if (!el) return;
    if (!bar) return;
    // A new question replaces the result of the last action.
    say(null);
    const ids = bar.runs.map((r) => `#${r.n}`).join(', ');
    const one = bar.runs.length === 1 ? bar.runs[0] : null;
    const warnBar = (text, buttons) => {
      const box = document.createElement('div');
      box.className = 'bar warnbar';
      const label = document.createElement('span');
      label.className = 'text';
      label.textContent = text;
      box.append(label);
      for (const [name, cls, act] of buttons) {
        const button = document.createElement('button');
        button.className = cls;
        button.dataset.act = act;
        button.textContent = name;
        box.append(button);
      }
      return box;
    };
    if (bar.kind === 'delete') {
      const text = `Delete ${one ? `#${one.n} in ${one.repo}${one.branch ? ` on ${one.branch}` : ''}` : `${bar.runs.length} runs (${ids})`}? This removes ${one ? 'its worktree, branch and run folder' : 'their worktrees, branches and run folders'}.`;
      el.replaceChildren(warnBar(text, [['Delete', 'pill sm negf', 'yes'], ['Keep', 'pill sm', 'no']]));
    } else if (bar.kind === 'stop') {
      const text = `Stop ${one ? `#${one.n}${one.branch ? ` on ${one.branch}` : ''}` : `${bar.runs.length} runs (${ids})`}? You can resume later.`;
      el.replaceChildren(warnBar(text, [['Stop', 'pill sm pri', 'yes'], ['Keep running', 'pill sm', 'no']]));
    } else if (bar.kind === 'resume') {
      const text = `Resume #${one.n}${one.branch ? ` on ${one.branch}` : ''}? The step it stopped at opens again, and its checks run again in full.`;
      el.replaceChildren(warnBar(text, [['Resume', 'pill sm pri', 'yes'], ['Cancel', 'pill sm', 'no']]));
    } else if (bar.kind === 'message') {
      el.innerHTML = `<div class="bar"><label class="prefixed"><textarea id="bar-input" rows="1" placeholder="Message ${esc(ids)}…" aria-label="Message"></textarea></label><button class="pill sm pri" data-act="yes" disabled>Send</button><button class="pill sm" data-act="no">Cancel</button></div>`;
    } else if (bar.kind === 'new') {
      const repos = (S.snap.repos || []).filter((r) => r.found && !r.temporary);
      el.innerHTML = `<div class="bar"><span class="selwrap"><select class="sel" id="bar-repo" aria-label="Repository">${repos.map((r) => `<option value="${esc(r.commonDir)}" ${r.commonDir === bar.repo ? 'selected' : ''}>${esc(r.name)}</option>`).join('')}</select>${ic('chevron')}</span>${harnessPicker()}<label class="prefixed" title="Starts a fresh session in main, fast-forwarding main to the latest origin default branch when it can, then receives /adlc-next followed by your text"><span class="prefix">/adlc-next</span><textarea id="bar-input" rows="1" placeholder="${esc(hintNow())}" aria-label="Request for /adlc-next"></textarea></label><button class="pill sm pri" data-act="yes" disabled>Start</button><button class="pill sm" data-act="no">Cancel</button></div>`;
    }
    const input = $('#bar-input');
    if (input) {
      // Send and Start stay off until there is text to send.
      const go = el.querySelector('[data-act="yes"]');
      // The field grows with its text: Shift+Enter adds a line, Enter sends.
      const grow = () => { input.style.height = 'auto'; input.style.height = `${Math.min(input.scrollHeight, 240)}px`; };
      input.addEventListener('input', () => { go.disabled = !input.value.trim(); grow(); });
      if (typed) {
        input.value = typed.value;
        go.disabled = !input.value.trim();
        grow();
        input.focus();
        try { input.setSelectionRange(typed.start, typed.end); } catch (_) { /* not a text field */ }
      } else input.focus();
    }
    else el.querySelector('[data-act="yes"]')?.focus();
  }

  // New requests need a harness on this computer. Without one, the buttons stay off.
  const NO_HARNESS = 'Install OpenChamber, OpenCode or Claude Code to start requests from here.';
  const canStart = () => !!(S.snap && (S.snap.harnesses || []).length);
  const newAttrs = () => (canStart() ? '' : `disabled title="${esc(NO_HARNESS)}"`);

  // The harness that starts a new request. The choice stays in this browser. The native select
  // keeps its text-only options; the closed field overlays the selected harness icon as a mask.
  function harnessPicker() {
    const list = S.snap.harnesses || [];
    if (!list.length) return '';
    const saved = localStorage.getItem('adlc-harness');
    const chosen = list.some((h) => h.id === saved) ? saved : list[0].id;
    return `<span class="selwrap harness" data-harness="${esc(chosen)}"><select class="sel" id="bar-harness" aria-label="Start in">${list.map((h) => `<option value="${esc(h.id)}" ${h.id === chosen ? 'selected' : ''}>${esc(h.label)}</option>`).join('')}</select><span class="harness-icon" aria-hidden="true"></span>${ic('chevron')}</span>`;
  }
  document.addEventListener('change', (event) => {
    if (event.target.id === 'bar-harness') {
      localStorage.setItem('adlc-harness', event.target.value);
      const wrap = event.target.closest('.selwrap');
      if (wrap) wrap.dataset.harness = event.target.value;
    }
  });

  async function post(body) {
    try {
      const reply = await apiJson('/api/action', { method: 'POST', body });
      const app = reply.open ? (reply.open.startsWith('openchamber:') ? 'OpenChamber' : reply.open.startsWith('claude') ? 'Claude Code' : 'OpenCode') : null;
      say(reply.message, !reply.ok, reply.open ? { href: reply.open, label: `Open in ${app}` } : null);
      // Open the new session in its app. A browser that wants a click for it keeps the button.
      if (reply.ok && reply.open) {
        const a = document.createElement('a');
        a.href = reply.open;
        document.body.appendChild(a);
        a.click();
        a.remove();
      }
      return reply.ok;
    } catch (_) {
      say('The action did not reach the dashboard. Check that adlc-next dashboard still runs.', true);
      return false;
    }
  }

  async function confirmBar() {
    const bar = S.bar;
    if (!bar) return;
    const text = ($('#bar-input') || {}).value || '';
    const runIds = bar.runs.map((r) => r.run);
    if ((bar.kind === 'message' || bar.kind === 'new') && !text.trim()) { $('#bar-input').focus(); return; }
    setBar(null);
    say(bar.kind === 'new' ? 'Starting the request…' : bar.kind === 'message' ? 'Sending…' : 'Working…');
    const body = { action: bar.kind, runs: runIds, text };
    if (bar.kind === 'new') {
      body.repo = ($('#bar-repo') || {}).value || bar.repo;
      body.harness = ($('#bar-harness') || {}).value || 'opencode';
    }
    const ok = await post(body);
    if (ok && (bar.kind === 'stop' || bar.kind === 'delete')) for (const id of runIds) S.sel.delete(id);
    if (ok && bar.kind === 'message') for (const id of runIds) loadChat(id, true);
    drawView();
  }

  async function exportRuns(list) {
    const chosen = list.filter((r) => r.canExport);
    if (!chosen.length) { say('Nothing to export: the run has no session.', true); return; }
    say(`Exporting ${plural(chosen.length, 'run', 'runs')}…`);
    let saved = 0;
    for (const run of chosen) {
      try {
        const response = await api(`/api/export?run=${encodeURIComponent(run.run)}`);
        if (!response.ok) {
          const body = await response.json().catch(() => ({}));
          say(`#${run.n}: ${body.error || 'The export failed.'}`, true);
          continue;
        }
        const disposition = response.headers.get('Content-Disposition') || '';
        const file = (disposition.match(/filename="([^"]+)"/) || [])[1] || `adlc-${run.run}.json`;
        const url = URL.createObjectURL(await response.blob());
        const a = document.createElement('a');
        a.href = url;
        a.download = file;
        document.body.appendChild(a);
        a.click();
        a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 5000);
        saved += 1;
      } catch (_) { /* reported below */ }
    }
    if (saved) say(`Downloaded ${plural(saved, 'JSON export', 'JSON exports')}.`);
  }

  function act(kind, list) {
    list = list || targets();
    if (kind === 'new') {
      if (!canStart()) { say(NO_HARNESS, true); return; }
      const cur = byId(S.cur);
      const usable = (S.snap.repos || []).filter((r) => r.found && !r.temporary);
      const pick = [S.repo, cur && cur.commonDir].find((dir) => dir && usable.some((r) => r.commonDir === dir));
      setBar({ kind: 'new', runs: [], repo: pick || (usable[0] || {}).commonDir });
      return;
    }
    if (!list.length) { say('Choose a run first.', true); return; }
    if (kind === 'export') { exportRuns(list); return; }
    if (kind === 'open') { post({ action: 'open', runs: [list[0].run] }); return; }
    if (kind === 'conversation') { openDrawer(list[0].run); return; }
    const fit = {
      message: (r) => r.canMessage,
      stop: (r) => r.canStop,
      delete: (r) => r.canDelete,
      resume: (r) => r.canResume,
    }[kind];
    const chosen = list.filter(fit);
    if (kind === 'resume' && chosen.length !== 1) { say('Choose one stopped run to resume.', true); return; }
    if (!chosen.length) {
      const why = {
        message: list.length === 1 && list[0].messageSkip ? `No message to send: ${list[0].messageSkip}.` : 'No chosen run takes a message.',
        stop: 'No chosen run is open, so there is nothing to stop.',
        delete: 'No saved run to delete.',
      }[kind];
      say(why, true);
      return;
    }
    if (kind === 'message' && S.drawer && chosen.length === 1 && chosen[0].run === S.drawer && $('#say')) { $('#say').focus(); return; }
    setBar({ kind, runs: chosen });
  }

  // ---------- title and icon ----------
  function drawTitle() {
    const all = runs();
    const asks = all.filter((r) => r.marker === 'ask').length;
    const fails = all.filter((r) => r.marker === 'fail').length;
    document.title = asks ? `${asks} need${asks === 1 ? 's' : ''} you · ADLC` : fails ? `${fails} failed · ADLC` : 'ADLC';
    const dark = isDark();
    const [fill, glyph, char] = asks ? ['#FFD56A', dark ? '#120D0A' : '#101010', '?'] : fails ? [dark ? '#D86A69' : '#C74E4C', dark ? '#120D0A' : '#FFFFFF', '!'] : [null];
    const svg = fill
      ? `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><circle cx="16" cy="16" r="15" fill="${fill}"/><text x="16" y="22.5" text-anchor="middle" font-family="Arial,sans-serif" font-weight="700" font-size="19" fill="${glyph}">${char}</text></svg>`
      : `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 803.87 676.39"><path d="M739.215 0V669.43H469.129C469.129 550.498 416.924 443.718 334.086 370.204V267.863H469.129V133.886H604.172V0H739.215Z" fill="#5769E7"/><path d="M469.053 669.423C469.053 447.635 287.704 267.84 64 267.84V669.423H469.053Z" fill="#FF7471"/><path d="M333.849 370.007C262.328 306.605 167.997 267.977 64.5425 267.848H64V0H199.043L334.086 267.863V370.204C334.017 370.143 333.926 370.075 333.849 370.007Z" fill="${dark ? '#F3F0EC' : '#000000'}"/></svg>`;
    const link = $('#favicon');
    const href = `data:image/svg+xml,${encodeURIComponent(svg)}`;
    if (link && link.getAttribute('href') !== href) link.setAttribute('href', href);
  }

  // ---------- settings: your choices and, read-only, the repository's ----------
  // Cards open in place; no setting has a page of its own. ADLC gives each setting its
  // group, hidden search words and examples, and it saves every change.
  // The line under a value keeps its place when it says nothing, so values never move.
  const SDEF_GAP = '<span class="sdef-gap" aria-hidden="true"></span>';
  const sameValue = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  const splitTitle = (title) => {
    const at = String(title).indexOf(' ');
    const first = at > 0 ? title.slice(0, at) : '';
    return /[A-Za-z0-9]/.test(first) ? ['', title] : [first, title.slice(at + 1)];
  };
  async function loadSettings(fromElsewhere) {
    if (S.settingsLoading) return;
    S.settingsLoading = true;
    const before = S.settingsData;
    try {
      const data = await apiJson('/api/settings');
      if (data && data.ok) { S.settingsData = data; S.settingsError = null; }
      else if (data && data.refusal) S.settingsError = `${data.refusal.message} ${data.refusal.next || ''}`.trim();
      else if (!S.settingsData) S.settingsError = 'Cannot load your settings.';
    } catch (_) {
      S.settingsLoading = false;
      if (!S.settingsData) S.settingsError = 'Cannot load your settings. Check that adlc-next dashboard still runs.';
      drawView();
      return;
    }
    S.settingsLoading = false;
    if (S.settingsTab === 'repo' && S.settingsRepo) loadRepoSettings(S.settingsRepo);
    // A change that came from outside the page, for a card that is open, gets a short note.
    if (fromElsewhere && before && S.page === 'settings') {
      const changed = (S.settingsData.settings || []).filter((x) => {
        const old = (before.settings || []).find((y) => y.key === x.key);
        return old && !sameValue(old.current, x.current) && S.sopen.has(x.key) && S.justSet !== x.key;
      });
      if (changed.length) say(`Changed elsewhere, updated: ${changed.map((x) => splitTitle(x.title)[1]).join(', ')}.`);
    }
    S.justSet = null;
    drawView();
  }
  async function loadRepoSettings(dir) {
    try {
      const data = await apiJson(`/api/settings/repository?repo=${encodeURIComponent(dir)}`);
      S.repoSettings.set(dir, data);
    } catch (_) { /* the page keeps the last view */ }
    drawView();
  }
  async function saveSetting(key, value) {
    S.justSet = key;
    const isText = ((S.settingsData || {}).settings || []).some((y) => y.key === key && !(y.options || []).length);
    try {
      const reply = await apiJson('/api/settings', { method: 'POST', body: { key, value } });
      if (reply.settings && reply.settings.ok) S.settingsData = reply.settings;
      if (reply.ok) { S.sdraft.delete(key); S.serrors.delete(key); say(null); }
      else if (isText) S.serrors.set(key, `${reply.result.message} ${reply.result.next || ''}`.trim());
      else say(`${reply.result.message} ${reply.result.next || ''}`, true);
    } catch (_) {
      const message = 'The setting did not reach the dashboard. Check that adlc-next dashboard still runs.';
      if (isText) S.serrors.set(key, message); else say(message, true);
    }
    drawView();
  }
  function saveText(key) {
    const box = document.getElementById(`stext-${key}`);
    if (!box || box.disabled) return;
    const x = ((S.settingsData || {}).settings || []).find((y) => y.key === key);
    if (x && isTemplateSetting(x) && templateProblem(x, box.value)) return;
    if (x && box.value === x.current) return;
    // An empty box unsets the key, so the default applies again.
    saveSetting(key, box.value.trim() === '' ? null : box.value);
  }
  function settingMatches(x, groupTitle, query = S.sq) {
    if (!query) return true;
    const hay = `${x.title} ${x.meaning} ${x.summary || ''} ${x.key} ${(x.tags || []).join(' ')} ${groupTitle}${x.experimental ? ' experimental beta' : ''}${x.phase ? ` ${x.phase.short} ${x.phase.label}` : ''}`.toLowerCase();
    return query.toLowerCase().split(/\s+/).filter(Boolean).every((word) => hay.includes(word));
  }
  const settingGroupTitle = (data, x) => {
    const short = x.phase && x.phase.short;
    const group = short && phaseGroupsFor(data).find((g) => g.match === short);
    return (group && group.title) || (x.phase && x.phase.label) || '';
  };
  // An experimental setting works, but its options and effect may change in a later version.
  const expBadge = (x) => (x.experimental ? ' <span class="badge b-exp" title="Experimental: it may change in a later version">Experimental</span>' : '');
  // Mutation testing says why it is experimental: it is slow. Others show only the badge.
  const expNote = (x) => (x.key === 'mutation.mode'
    ? '<div class="sexp">🐢 <span><b>Experimental.</b> This is currently slower than it should be.</span></div>'
    : '');
  // A template setting has placeholders ADLC gives. A click inserts one at the cursor.
  const placeholdersOf = (x) => x.placeholders || [];
  const isTemplateSetting = (x) => placeholdersOf(x).length > 0;
  const PREVIEW_SAMPLES = {
    '{repo}': 'widgets',
    '{git-username}': 'rebelliard',
    '{whoami}': 'rafael',
    '{ticket-id}': 'REB-1234',
    '{type}': 'feat',
    '{scope}': 'dashboard',
    '{emoji}': '✨',
  };
  // The moments of a run that a title preview shows, with the value of each title part.
  const TITLE_MOMENTS = [
    { name: 'Planning', parts: { '{phase-value}': 'Plan', '{phase-key}': 'P1', '{status}': '', '{flag}': '', '{pr}': '' } },
    { name: 'Waiting for you', parts: { '{phase-value}': 'Test', '{phase-key}': 'P3', '{status}': 'Waiting for you', '{flag}': '⏳', '{pr}': '' } },
    { name: 'A check runs', parts: { '{phase-value}': 'Build', '{phase-key}': 'P4', '{status}': 'Running tests 3/12', '{flag}': '', '{pr}': '', checking: true } },
    { name: 'A reopened step', parts: { '{phase-value}': 'Build', '{phase-key}': 'P4', '{status}': 'Round 2', '{flag}': '', '{pr}': '#470' } },
    { name: 'Done', parts: { '{phase-value}': 'Review', '{phase-key}': 'P5', '{status}': '', '{flag}': '☑️', '{pr}': '#470' } },
    { name: 'Stopped', parts: { '{phase-value}': 'Test', '{phase-key}': 'P3', '{status}': '', '{flag}': '⚠️', '{pr}': '' } },
  ];

  const TITLE_SEPARATORS = ['·', '•', '|', '-', '–', '—', '/'];
  // A session or task title rule at one moment, filled as ADLC fills it: empty parts drop
  // their separators, and only the title is shortened to 80 characters.
  function titlePreview(rule, moment) {
    const parts = Object.assign({ '{ticket-id}': 'REB-1234', '{repo}': 'widgets', '{id}': 'T-01ABC' }, moment.parts);
    const plan = 'Export rows';
    parts['{title}'] = moment.parts.checking ? '' : plan;
    let out = rule.replace(/\}\{/g, '} {');
    for (const [token, sample] of Object.entries(parts)) if (token.startsWith('{')) out = out.split(token).join(sample);
    out = out.replace(/\[\s*\]|\(\s*\)/g, '').replace(/[ \t]+/g, ' ').trim();
    const words = [];
    for (const word of out.split(' ').filter(Boolean)) {
      const sep = TITLE_SEPARATORS.includes(word);
      if (sep && (!words.length || TITLE_SEPARATORS.includes(words[words.length - 1]) || (words.length === 1 && ['⏳', '☑️', '⚠️'].includes(words[0])))) continue;
      words.push(word);
    }
    while (words.length && TITLE_SEPARATORS.includes(words[words.length - 1])) words.pop();
    return words.join(' ');
  }
  // The title at each moment, as rows for an open title card.
  const titleMoments = (rule) => TITLE_MOMENTS.map((m) => `<div class="smom"><span>${esc(m.name)}</span><b>${esc(titlePreview(rule, m) || '(empty)')}</b></div>`).join('');
  const isTitleRule = (x) => x.key === 'session.titleRule' || x.key === 'task.nameRule';
  // Title parts that are empty at some moments; their chips are dashed.
  const SOMETIMES_EMPTY = new Set(['{flag}', '{ticket-id}', '{status}', '{pr}', '{title}']);
  function previewValue(x, value) {
    const title = 'add a filter for closed runs on the dashboard page and remember the chosen status across reloads in the runs panel';
    const branch = x.key === 'branch.nameRule';
    // The agent devises a title that fits the cap; it does not cut a word in half.
    // Branch names use lowercase kebab-case.
    const capped = (n) => {
      let out = '';
      const sep = branch ? '-' : ' ';
      for (const word of title.split(' ')) {
        const next = out ? `${out}${sep}${word}` : word;
        if (next.length > n) break;
        out = next;
      }
      return out || title.slice(0, n);
    };
    let out = value.replace(/\{title-(\d+)\}/g, (_, n) => capped(Number(n)));
    if (branch) {
      // The rule's own text stays as written; only {title-N} becomes a kebab-case title.
      for (const [token, sample] of Object.entries(PREVIEW_SAMPLES)) out = out.split(token).join(sample);
      return out.replace(/\s+/g, '-');
    }
    if (x.key === 'session.titleRule' || x.key === 'task.nameRule') return titlePreview(value, TITLE_MOMENTS[1]);
    for (const [token, sample] of Object.entries(PREVIEW_SAMPLES)) out = out.split(token).join(sample);
    return out;
  }
  function templateProblem(x, value) {
    const allowed = placeholdersOf(x).map((p) => p.token);
    const titleAllowed = allowed.some((token) => token.startsWith('{title-'));
    let rest = value;
    for (;;) {
      const at = rest.search(/[{}]/);
      if (at < 0) return '';
      const end = rest.indexOf('}', at);
      if (end < 0) return `Unclosed placeholder ${rest.slice(at)}.`;
      const token = rest.slice(at, end + 1);
      const title = titleAllowed && /^\{title-\d+\}$/.test(token) && (() => {
        const n = Number(token.slice(7, -1));
        return n >= 1 && n <= 200;
      })();
      if (!allowed.includes(token) && !title) return `Unknown placeholder ${token}.`;
      rest = rest.slice(end + 1);
    }
  }
  function personalCard(x) {
    const [emoji, title] = splitTitle(x.title);
    const isText = !(x.options || []).length;
    const set = x.source === 'personal';
    const locked = !!x.lockedBy;
    const isDefault = sameValue(x.current, x.default);
    const optionOf = (value) => (x.options || []).find((o) => sameValue(o.value, value));
    const currentOption = optionOf(x.current) || {};
    const shown = isText ? (x.current === '' ? '(empty)' : x.current) : meterRight(currentOption.label) || String(x.current);
    const badge = locked ? `<span class="badge b-lock">${ic('lock')}Locked by policy</span>`
      : !set || isDefault ? '<span class="badge b-def">Default</span>'
        : '';
    const defaultText = isText ? (x.default === '' ? '(empty)' : x.default) : meterRight((optionOf(x.default) || {}).label);
    const reset = set && !locked
      ? `<button class="ib sreset" data-sreset="${esc(x.key)}" title="${isDefault ? 'Clear: it is the default anyway' : `Reset to default (${esc(defaultText)})`}" aria-label="Reset ${esc(title)} to its default">${ic('reset')}</button>`
      : '<span class="sreset-gap"></span>';
    const open = S.sopen.has(x.key);
    // A closed template card shows what its saved value looks like; the open card shows it live.
    const saved = x.current === '' ? '' : (x.current || x.default || '');
    const closedPreview = isText && isTemplateSetting(x) && !open
      ? `<small class="sprevc">Looks like <b>${esc((saved && previewValue(x, saved)) || '(off)')}</b></small>`
      : '';
    let body = '';
    if (isText) {
      const draft = S.sdraft.has(x.key) ? S.sdraft.get(x.key) : x.current;
      const template = isTemplateSetting(x);
      const problem = template && !locked ? templateProblem(x, draft) : '';
      const error = locked ? '' : (problem || S.serrors.get(x.key) || '');
      const preview = template ? previewValue(x, draft || x.default || '') : '';
      body = `<div class="serr" id="serr-${esc(x.key)}" role="alert" title="${esc(error)}">${esc(error)}</div>
        <div class="stextrow"><label class="stextbox${error ? ' bad' : ''}">${x.agentic ? '<span class="spark" aria-hidden="true">✨</span>' : ''}<input class="inp" id="stext-${esc(x.key)}" data-sdraft="${esc(x.key)}" value="${esc(draft)}" placeholder="${esc(x.default ? `Default: ${x.default}` : 'Type a rule, or pick an example')}" aria-invalid="${error ? 'true' : 'false'}" ${locked ? 'disabled' : ''}></label><button class="pill sm" data-scancel="${esc(x.key)}" ${locked || draft === x.current ? 'disabled' : ''}>Cancel</button><button class="pill sm pri" data-ssave="${esc(x.key)}" ${locked || draft === x.current || !!problem ? 'disabled' : ''}>Save</button></div>
        ${template && isTitleRule(x) ? `<div class="sprev smoments">${titleMoments(draft || x.default || '')}</div>` : template ? `<div class="sprev">Looks like <b>${esc(preview || '(empty)')}</b></div>` : ''}
        ${(x.examples || []).length ? `<div class="sex"><span>Presets</span>${x.examples.map((e) => `<button data-sex="${esc(x.key)}" data-text="${esc(e)}" ${locked ? 'disabled' : ''}>${esc(e)}</button>`).join('')}</div>` : ''}
        ${template ? `<div class="sph"><span>Placeholders</span>${placeholdersOf(x).map((p) => `<button data-sph="${esc(x.key)}" data-text="${esc(p.token)}" class="${isTitleRule(x) && SOMETIMES_EMPTY.has(p.token) ? 'maybe' : ''}" title="${esc(p.hint)}${isTitleRule(x) && SOMETIMES_EMPTY.has(p.token) ? '. Sometimes empty: its separator then goes too.' : ''}" ${locked ? 'disabled' : ''}>${esc(p.token)}</button>`).join('')}</div>` : ''}`;
    } else {
      // The default option has a slightly different colour instead of a label; its tooltip and
      // its accessible name still say "default".
      body = `<div class="tiles">${x.options.map((o) => {
        const isDef = sameValue(o.value, x.default);
        const tip = !set && sameValue(o.value, x.current) ? 'The default. It applies because nothing is set; pick it to set it yourself.' : isDef ? 'The default' : '';
        // A leading dot meter (●○○) shows strength; keep the words left and the dots right.
        const meter = o.label.match(/^([●○]+)\s*(.*)$/);
        const dots = meter ? `<span class="ldots" aria-hidden="true">${esc(meter[1])}</span>` : '';
        const name = meter ? meter[2] : o.label;
        return `<button class="tile${set ? '' : ' implied'}${isDef ? ' def' : ''}" title="${tip}" data-sset="${esc(x.key)}" data-sval="${esc(JSON.stringify(o.value))}" aria-pressed="${sameValue(o.value, x.current)}" ${locked ? 'disabled' : ''}><b><span class="tname">${esc(name)}${isDef ? '<span class="vh"> (default)</span>' : ''}</span>${dots}</b><small>${esc(o.description || '')}</small></button>`;
      }).join('')}</div>`;
    }
    const note = x.note ? `<div class="snote">${esc(x.note)}</div>` : locked && x.lockedBy.file ? `<div class="snote">Locked by the organisation policy at <code>${esc(x.lockedBy.file)}</code>.</div>` : '';
    return `<div class="scard${open ? ' open' : ''}${locked ? ' locked' : ''}">
      <div class="stop" data-sopen="${esc(x.key)}">
        <span class="sem">${esc(emoji)}</span>
        <span class="stxt"><b>${esc(title)}${expBadge(x)}</b><small>${esc(x.summary || x.meaning)}</small>${closedPreview}</span>
        <span class="sval${isText ? ' code' : ''}"><b>${esc(shown)}</b>${badge || SDEF_GAP}</span>
        ${reset}
        <span class="car">›</span>
      </div>
      <div class="sbody">${x.experimental ? expNote(x) : ''}${body}${note}</div>
    </div>`;
  }
  // A leading dot meter (●○○) reads as a meter after the option name in a card header.
  const meterRight = (label) => {
    const m = String(label || '').match(/^([●○]+)\s*(.*)$/);
    return m ? `${m[2]} ${m[1]}` : (label || '');
  };
  // ---------- repository settings: editable, saving comes later ----------
  // Each setting keeps one draft value, of the same shape as its JSON. ADLC's control
  // describes how to edit it: options, text, number, list, fields, items, map, or auto (the
  // value's own shape). Inputs edit the draft at a path; saving is not built yet.
  const repoDraftKey = (x) => `${S.settingsRepo}|${x.key}`;
  const clone = (v) => (v === undefined ? undefined : JSON.parse(JSON.stringify(v)));
  const same = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
  const repoSaved = (x) => (x.source === 'repository' ? x.value : null);
  const repoHasDraft = (x) => S.rdraft.has(repoDraftKey(x));
  const repoWorking = (x) => (repoHasDraft(x) ? S.rdraft.get(repoDraftKey(x)) : clone(repoSaved(x)));
  const repoChanged = (x) => repoHasDraft(x) && !same(S.rdraft.get(repoDraftKey(x)), repoSaved(x));
  const STRUCTURED = ['fields', 'items', 'map', 'auto'];
  const isStructured = (c) => STRUCTURED.includes((c || {}).type);
  function repoSetting(key) {
    const data = S.settingsRepo && S.repoSettings.get(S.settingsRepo);
    return ((data && data.settings) || []).find((y) => y.key === key) || null;
  }
  // The control of a value without a hint, from the value's own shape.
  function autoControl(value) {
    if (Array.isArray(value)) {
      if (value.length && value.every((v) => v && typeof v === 'object' && !Array.isArray(v))) return { type: 'items', item: { type: 'auto' }, add: 'Add an entry' };
      return { type: 'list' };
    }
    if (value && typeof value === 'object') return { type: 'map', key: 'Key', value: { type: 'auto' }, add: 'Add a key' };
    if (typeof value === 'number') return { type: 'number' };
    if (typeof value === 'boolean') return { type: 'options', options: [{ value: false, label: 'Off' }, { value: true, label: 'On' }] };
    return { type: 'text' };
  }
  // A value whose shape does not fit its control, such as an object where a text was expected,
  // gets the control of its own shape, so nothing shows as [object Object].
  const resolve = (c, value) => {
    if (!c || c.type === 'auto') return autoControl(value);
    const shaped = value !== null && typeof value === 'object';
    if (shaped && ['text', 'number', 'options'].includes(c.type)) return autoControl(value);
    return c;
  };
  const STRENGTHS = ['cheap', 'mid', 'frontier'];
  // A model role: a strength or a model id, with an optional effort and, for a reviewer, a
  // fallback. It is written as a plain text when it has neither.
  function roleParts(value) {
    if (typeof value === 'string') return STRENGTHS.includes(value) ? { choice: value } : { choice: value };
    const v = value && typeof value === 'object' ? value : {};
    return {
      choice: v.strength || v.model || '',
      effort: v.effort || '',
      fallback: v.fallback === undefined ? '' : String(v.fallback),
    };
  }
  function roleValue(choice, effort, fallback) {
    choice = choice.trim(); effort = effort.trim(); fallback = fallback.trim();
    if (!choice && !effort && !fallback) return undefined;
    if (!effort && !fallback) return choice;
    const out = STRENGTHS.includes(choice) ? { strength: choice } : { model: choice };
    if (effort) out.effort = effort;
    if (fallback) out.fallback = fallback === 'true' ? true : fallback === 'false' ? false : fallback;
    return out;
  }
  // An empty value leaves its key out of the JSON.
  const isEmpty = (v) => v === undefined || v === null || v === '' || (Array.isArray(v) && !v.length);
  function getAt(root, path) {
    return path.reduce((v, k) => (v == null ? undefined : v[k]), root);
  }
  function setAt(root, path, value) {
    if (!path.length) return isEmpty(value) ? null : value;
    const top = root && typeof root === 'object' ? root : (typeof path[0] === 'number' ? [] : {});
    let node = top;
    for (let i = 0; i < path.length - 1; i++) {
      const k = path[i];
      if (node[k] == null || typeof node[k] !== 'object') node[k] = typeof path[i + 1] === 'number' ? [] : {};
      node = node[k];
    }
    const last = path[path.length - 1];
    if (isEmpty(value) && !Array.isArray(node)) delete node[last];
    else node[last] = value;
    return top;
  }
  function editDraft(x, fn) {
    const next = fn(clone(repoWorking(x)));
    if (same(next, repoSaved(x))) S.rdraft.delete(repoDraftKey(x)); else S.rdraft.set(repoDraftKey(x), next);
  }
  // A page id for the field at `path` of setting `key`, so a redraw keeps focus there.
  const fieldId = (key, path) => `r-${encodeURIComponent(`${key}.${path.join('.')}`).replace(/[^A-Za-z0-9_-]/g, '_')}`;
  const dataAt = (x, path) => `data-rn="${esc(x.key)}" data-rp="${esc(JSON.stringify(path))}"`;
  // The JSON of a setting at its place in .adlc/config.json.
  // JSON text as HTML with each token coloured: keys, strings, numbers, true, false and null.
  function jsonHtml(text) {
    return esc(text).replace(/(&quot;(?:[^&]|&(?!quot;))*?&quot;)(\s*:)?|\b(true|false|null)\b|-?\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\b/g, (m, str, colon, word) => {
      if (str) return colon ? `<span class="jk">${str}</span>${colon}` : `<span class="js">${str}</span>`;
      if (word) return `<span class="${word === 'null' ? 'jn' : 'jb'}">${m}</span>`;
      return `<span class="jd">${m}</span>`;
    });
  }
  // The request text, with its JSON code block coloured like the other JSON views.
  function patchRequestHtml(text) {
    const match = /^([\s\S]*?```json\n)([\s\S]*?)(\n```[\s\S]*)$/.exec(text);
    return match ? `${esc(match[1])}${jsonHtml(match[2])}${esc(match[3])}` : esc(text);
  }
  function repoPreview(x) {
    const value = repoWorking(x);
    if (value === null || value === undefined) return '(left out: the default applies)';
    const nested = x.key.split('.').reverse().reduce((v, k) => ({ [k]: v }), value);
    return JSON.stringify(nested, null, 2);
  }
  function numberProblem(c, text) {
    if (!String(text).trim()) return '';
    const n = Number(text);
    if (!Number.isFinite(n)) return 'Type a number.';
    if (c.min != null && n < c.min) return `Use ${c.min} or more.`;
    if (c.max != null && n > c.max) return `Use ${c.max} or less.`;
    return '';
  }
  function repoNode(x, control, value, path, implied) {
    const c = resolve(control, value);
    const id = fieldId(x.key, path);
    if (c.type === 'options') {
      const chosen = value === undefined || value === null ? (c.optional ? null : c.default) : value;
      return `<div class="tiles${path.length ? ' small' : ''}">${(c.options || []).map((o) => {
        const meter = String(o.label).match(/^([●○]+)\s*(.*)$/);
        const dots = meter ? `<span class="ldots" aria-hidden="true">${esc(meter[1])}</span>` : '';
        const isDef = c.default !== undefined && same(o.value, c.default);
        const pressed = same(o.value, chosen);
        const dashed = pressed && (value === undefined || value === null) && implied;
        return `<button class="tile${dashed ? ' implied' : ''}${isDef ? ' def' : ''}" ${dataAt(x, path)} data-rv="${esc(JSON.stringify(o.value))}" aria-pressed="${pressed}"><b><span class="tname">${esc(meter ? meter[2] : o.label)}${isDef ? '<span class="vh"> (default)</span>' : ''}</span>${dots}</b>${o.description ? `<small>${esc(o.description)}</small>` : ''}</button>`;
      }).join('')}</div>`;
    }
    if (c.type === 'fields') {
      return `<div class="rfields">${(c.fields || []).map((f) => `<div class="rfield"><div class="rflabel"><b>${esc(f.title)}</b>${f.meaning ? `<small>${esc(f.meaning)}</small>` : ''}</div>${repoNode(x, f.control, value && typeof value === 'object' ? value[f.key] : undefined, [...path, f.key], implied)}</div>`).join('')}</div>`;
    }
    if (c.type === 'items') {
      const list = Array.isArray(value) ? value : [];
      const titleOf = (item, i) => {
        const t = item && c.title ? item[c.title] : null;
        if (Array.isArray(t)) return t.join(', ');
        return t ? String(t) : `Entry ${i + 1}`;
      };
      return `<div class="ritems">${list.map((item, i) => `<div class="ritem"><div class="ritemh"><b>${esc(titleOf(item, i))}</b><button class="ib ghost rdel" ${dataAt(x, [...path, i])} data-rdel="1" title="Remove" aria-label="Remove ${esc(titleOf(item, i))}">${ic('close')}</button></div>${repoNode(x, c.item, item, [...path, i], false)}</div>`).join('')}
        <button class="ghostbtn radd" ${dataAt(x, path)} data-radd="items">${ic('plus')}${esc(c.add || 'Add')}</button></div>`;
    }
    if (c.type === 'map') {
      const object = value && typeof value === 'object' && !Array.isArray(value) ? value : {};
      const listId = `${id}-keys`;
      const suggest = (c.suggest || []).filter((k) => !(k in object));
      // Role rows label their columns once, in a header, so every row lines up.
      const roles = c.value && c.value.type === 'role';
      const head = roles && Object.keys(object).length ? '<div class="rrow rhead" aria-hidden="true"><span>Role</span><div class="rrole"><span>Model or strength</span><span>Effort</span><span>Fallback, reviewers only</span></div><span></span></div>' : '';
      return `<div class="rmap${roles ? ' roles' : ''}">${head}${Object.keys(object).map((k) => `<div class="rrow"><input class="inp rkey mono" id="${fieldId(x.key, [...path, '#', k])}" ${dataAt(x, [...path, k])} data-rk="key" value="${esc(k)}" placeholder="${esc(c.key || 'Key')}" list="${esc(listId)}" spellcheck="false"><div class="rval">${repoNode(x, c.value, object[k], [...path, k], false)}</div><button class="ib ghost rdel" ${dataAt(x, [...path, k])} data-rdel="1" title="Remove" aria-label="Remove ${esc(k)}">${ic('close')}</button></div>`).join('')}
        <datalist id="${esc(listId)}">${suggest.map((k) => `<option value="${esc(k)}"></option>`).join('')}</datalist>
        <button class="ghostbtn radd" ${dataAt(x, path)} data-radd="map">${ic('plus')}${esc(c.add || 'Add')}</button></div>`;
    }
    if (c.type === 'role') {
      const parts = roleParts(value);
      const role = String(path[path.length - 1] || '');
      const reviewer = role === 'reviewer' || role === 'second-opinion' || role.startsWith('reviewer.');
      const input = (part, label, placeholder) => `<label class="rpart"><span>${label}</span><input class="inp mono" id="${fieldId(x.key, [...path, part])}" ${dataAt(x, path)} data-rk="role" data-rpart="${part}" value="${esc(parts[part] || '')}" placeholder="${esc(placeholder)}" spellcheck="false"></label>`;
      return `<div class="rrole">${input('choice', 'Model or strength', 'mid or vendor/model')}${input('effort', 'Effort', 'high')}${reviewer ? input('fallback', 'Fallback', 'vendor/model') : ''}</div>`;
    }
    if (c.type === 'list') {
      const lines = Array.isArray(value) ? value.map(String) : value == null ? [] : [String(value)];
      const text = lines.join('\n');
      return `<textarea class="inp rarea mono" id="${id}" ${dataAt(x, path)} data-rk="list" rows="${Math.min(10, Math.max(2, lines.length + 1))}" placeholder="${esc(`One per line${c.placeholder ? `, such as ${c.placeholder}` : ''}`)}" spellcheck="false">${esc(text)}</textarea>`;
    }
    const text = value === undefined || value === null ? '' : String(value);
    const problem = c.type === 'number' ? numberProblem(c, text) : '';
    const placeholder = c.placeholder || (!path.length && x.default ? `Default: ${x.default}` : '');
    return `<div class="serr" data-rerr="${esc(id)}" role="alert">${esc(problem)}</div><label class="stextbox${problem ? ' bad' : ''}"><input class="inp${c.mono ? ' mono' : ''}" id="${id}" ${dataAt(x, path)} data-rk="${c.type === 'number' ? 'number' : 'text'}" ${c.type === 'number' ? `type="number" ${c.min != null ? `min="${c.min}"` : ''} ${c.max != null ? `max="${c.max}"` : ''}` : ''} value="${esc(text)}" placeholder="${esc(placeholder)}" spellcheck="false"></label>`;
  }
  function repoValue(x) {
    const c = resolve(x.control, x.value);
    const saved = repoSaved(x);
    const label = (control, value) => {
      const o = (control.options || []).find((option) => same(option.value, value ?? control.default));
      return o ? `<b>${esc(meterRight(o.label))}</b>` : '';
    };
    if (c.type === 'options') return label(c, saved) || `<span class="sval-text">${esc(x.default)}</span>`;
    if (c.type === 'fields') {
      const level = (c.fields || []).find((f) => f.key === 'level' && f.control.type === 'options');
      if (level) return label(level.control, saved && saved.level);
    }
    if (x.source === 'default') return `<span class="sval-text">${esc(x.default)}</span>`;
    const v = saved;
    if (v === null || v === undefined) return '<span class="muted">(empty)</span>';
    if (typeof v !== 'object') return `<code>${esc(String(v))}</code>`;
    if (Array.isArray(v) && v.every((item) => typeof item !== 'object')) {
      // Two entries at most, so the summary stays on one line.
      if (v.length <= 2) return v.map((item) => `<code>${esc(String(item))}</code>`).join(' ');
      return `<code>${esc(String(v[0]))}</code> <span class="muted">and ${v.length - 1} more</span>`;
    }
    return `<span class="muted">${Array.isArray(v) ? plural(v.length, 'entry', 'entries') : plural(Object.keys(v).length, 'key', 'keys')}</span>`;
  }
  function repoControl(x) {
    const c = x.control || {};
    const dk = repoDraftKey(x);
    if (isStructured(c) && S.rraw.has(dk)) {
      const text = S.rrawText.has(dk) ? S.rrawText.get(dk) : JSON.stringify(repoWorking(x) ?? {}, null, 2);
      let problem = '';
      try { if (text.trim()) JSON.parse(text); } catch (_) { problem = 'This is not valid JSON. Fix it to go back to the form.'; }
      return `<div class="serr" data-rerr="${esc(fieldId(x.key, ['raw']))}" role="alert">${esc(problem)}</div><textarea class="inp rarea mono" id="${fieldId(x.key, ['raw'])}" ${dataAt(x, [])} data-rk="raw" rows="${Math.min(16, Math.max(4, text.split('\n').length + 1))}" spellcheck="false">${esc(text)}</textarea>`;
    }
    return repoNode(x, c, repoWorking(x), [], x.source === 'default' && !repoHasDraft(x));
  }
  // A key that adlc-next does not read: the card shows its value and offers only to remove it.
  function unknownBody(x) {
    const dk = repoDraftKey(x);
    const removing = repoHasDraft(x) && S.rdraft.get(dk) === null;
    const value = JSON.stringify(x.key.split('.').reverse().reduce((v, k) => ({ [k]: v }), repoSaved(x)), null, 2);
    return `<pre class="sjson">${jsonHtml(value)}</pre>
      <div class="racts">${removing
    ? `<span class="rgone">🗑️ The request removes this key.</span><span class="spacer"></span><button class="pill sm" data-rcancel="${esc(x.key)}">Keep it</button>`
    : `<span class="spacer"></span><button class="pill sm" data-rreset="${esc(x.key)}">${ic('close')}Remove the key</button>`}</div>`;
  }
  function repoCard(x) {
    const [emoji, title] = splitTitle(x.title);
    const open = S.sopen.has(`repo:${x.key}`);
    const unknown = !x.phase || x.phase.short === 'Other';
    const badge = x.source === 'default' ? '<span class="badge b-def">Default</span>' : '';
    const changed = repoChanged(x);
    const dk = repoDraftKey(x);
    const structured = isStructured(x.control);
    // Reset puts the key back to its default: the request then removes it from the file.
    const resettable = x.source === 'repository' && !(repoHasDraft(x) && S.rdraft.get(dk) === null);
    const tools = structured
      ? `<div class="rtools">${S.rraw.has(dk) ? '<span></span>' : `<details class="rprev"${S.rprev.has(dk) ? ' open' : ''} data-rprevtoggle="${esc(x.key)}"><summary>JSON preview</summary><pre class="sjson" data-rprev="${esc(x.key)}">${jsonHtml(repoPreview(x))}</pre></details>`}<button class="more rrawbtn" data-rraw="${esc(x.key)}">${S.rraw.has(dk) ? 'Edit as a form' : 'Edit as JSON'}</button></div>`
      : '';
    return `<div class="scard${open ? ' open' : ''}" data-rcard="${esc(x.key)}">
      <div class="stop" data-sopen="repo:${esc(x.key)}">
        <span class="sem">${esc(emoji)}</span>
        <span class="stxt"><b>${esc(title)}${expBadge(x)}</b><small>${esc(x.meaning)}</small></span>
        <span class="sval">${repoValue(x)}${badge || SDEF_GAP}</span>
        <span class="sreset-gap"></span>
        <span class="car">›</span>
      </div>
      <div class="sbody">${unknown ? unknownBody(x) : `${(x.control || {}).personal ? '<div class="snote rpers">👤 Each person can also set this in their personal settings, and their choice wins.</div>' : ''}${repoControl(x)}
        ${tools}
        <div class="racts">${resettable ? `<button class="ghostbtn" data-rreset="${esc(x.key)}">${ic('reset')}Reset to default</button><span class="spacer"></span>` : ''}<button class="pill sm" data-rcancel="${esc(x.key)}" ${changed || S.rraw.has(dk) && S.rrawText.has(dk) ? '' : 'disabled'}>Cancel</button></div>`}
      </div>
    </div>`;
  }
  // After an edit that keeps the page as it is: refresh the card's preview and buttons.
  function repoAfterEdit(x, card) {
    if (!card) return;
    const changed = repoChanged(x);
    card.querySelector('[data-rcancel]')?.toggleAttribute('disabled', !(changed || S.rrawText.has(repoDraftKey(x))));
    const prev = card.querySelector('[data-rprev]');
    if (prev) prev.innerHTML = jsonHtml(repoPreview(x));
    drawRepoBar();
    if (S.page === 'settings') S.lastView = settingsView();
  }
  // ---------- the repository change request ----------
  // The JSON merge patch from `a` to `b`: changed keys only, null for a removed key.
  function diffPatch(a, b) {
    const plain = (v) => v && typeof v === 'object' && !Array.isArray(v);
    if (!plain(a) || !plain(b)) return b === undefined ? null : b;
    const out = {};
    for (const k of Object.keys(a)) if (!(k in b)) out[k] = null;
    for (const k of Object.keys(b)) if (!same(a[k], b[k])) out[k] = diffPatch(a[k], b[k]);
    return out;
  }
  const repoChangedSettings = () => {
    const data = S.settingsRepo && S.repoSettings.get(S.settingsRepo);
    return ((data && data.settings) || []).filter(repoChanged);
  };
  // The change of the open repository, nested by each setting's dotted key.
  function repoPatch() {
    const patch = {};
    for (const x of repoChangedSettings()) {
      const parts = x.key.split('.');
      let node = patch;
      for (const part of parts.slice(0, -1)) node = node[part] = node[part] || {};
      const draft = S.rdraft.get(repoDraftKey(x));
      node[parts[parts.length - 1]] = draft === null || draft === undefined ? null : diffPatch(repoSaved(x), draft);
    }
    return patch;
  }
  function repoBarHtml() {
    const n = repoChangedSettings().length;
    if (!n || S.page !== 'settings' || S.settingsTab !== 'repo') return '';
    const data = S.repoSettings.get(S.settingsRepo) || {};
    return `<div class="rbar" role="region" aria-label="Repository changes"><b>${plural(n, 'change', 'changes')}</b><span class="sub">to ${esc(data.name || 'this repository')}</span><span class="spacer"></span><button class="pill sm" data-rdiscard="1">Discard</button><button class="pill sm pri" data-rreview="1">Review and request…</button></div>`;
  }
  // The bar lives outside the view, so typing never redraws the cards.
  function drawRepoBar() {
    let el = $('#rbar-root');
    if (!el) {
      el = document.createElement('div');
      el.id = 'rbar-root';
      document.body.appendChild(el);
    }
    const html = repoBarHtml();
    if (el.innerHTML !== html) el.innerHTML = html;
    document.body.classList.toggle('has-rbar', !!html);
  }
  async function openReview() {
    const patch = repoPatch();
    S.rreview = { loading: true, patch };
    drawReview();
    try {
      const data = await apiJson('/api/settings/repository/preview', { method: 'POST', body: { repo: S.settingsRepo, patch } });
      S.rreview = { patch, data };
    } catch (_) {
      S.rreview = { patch, error: 'The preview did not reach the dashboard. Check that adlc-next dashboard still runs.' };
    }
    drawReview();
  }
  function closeReview() {
    S.rreview = null;
    drawReview();
  }
  function drawReview() {
    let el = $('#review-root');
    if (!el) {
      el = document.createElement('div');
      el.id = 'review-root';
      document.body.appendChild(el);
    }
    const r = S.rreview;
    if (!r) { el.innerHTML = ''; return; }
    const repo = S.repoSettings.get(S.settingsRepo) || {};
    let body;
    if (r.loading) body = '<div class="rv-sec muted">Checking the change against origin…</div>';
    else if (r.error) body = `<div class="rv-sec"><div class="rv-bad">${esc(r.error)}</div></div>`;
    else {
      const d = r.data || {};
      const base = d.base || {};
      const problems = (d.problems || []).map((p) => `<li>${esc(p)}</li>`).join('');
      const changes = (d.changes || []).map((c) => {
        const [emoji, title] = splitTitle(c.title);
        return `<div class="rv-ch"><span>${esc(emoji)}</span><div><div class="t">${esc(title)}</div><div class="v${c.removed ? ' del' : ''}">${esc(c.from)} → ${c.removed ? 'removed, the default applies' : `<b>${esc(c.to)}</b>`}</div></div></div>`;
      }).join('');
      const diff = (d.diff || []).map((line) => {
        const cls = line.op === '+' ? 'add' : line.op === '-' ? 'rem' : '';
        return `<span class="${cls}">${esc(`${line.op} ${line.text}`)}</span>`;
      }).join('\n');
      body = `
        <div class="rv-hd"><h2>Request these repository changes</h2><div class="sub">${esc(repo.name || '')}${base.short ? ` · compared with ${esc(String(base.ref || '').replace('refs/remotes/', ''))} at <code>${esc(base.short)}</code>` : ''}</div></div>
        ${problems ? `<div class="rv-sec"><div class="rv-bad"><b>Fix these before you send the request:</b><ul>${problems}</ul></div></div>` : ''}
        <div class="rv-sec"><div class="rv-lab">Changes</div>${changes || '<div class="muted">No setting changes.</div>'}</div>
        <div class="rv-sec">
          <div class="rv-warn">⚠️ This changes <code>.adlc/config.json</code>, a trust root. The request changes only this file, so the run takes the minimal path and a person reviews the pull request.</div>
          <div class="rv-info">ℹ️ The new values apply to runs after the pull request merges and each clone fetches it. Open runs pick them up at their next step.</div>
          ${d.worktreeDiffers ? '<div class="rv-info">ℹ️ Your checkout\'s .adlc/config.json differs from origin. The request changes the file on origin\'s default branch.</div>' : ''}
        </div>
        <div class="rv-sec"><div class="rv-lab">Diff object sent</div><pre class="sjson">${jsonHtml(JSON.stringify(r.patch, null, 2))}</pre>
          <details><summary>.adlc/config.json after the change</summary><pre class="sjson rv-diff">${diff}</pre></details></div>
        <div class="rv-sec"><div class="rv-lab">Request</div><pre class="rv-req">${patchRequestHtml(`/adlc-next ${d.request || ''}`)}</pre></div>`;
    }
    const can = !!(r.data && r.data.ok);
    const had = el.contains(document.activeElement);
    el.innerHTML = `<div class="rv-scrim" data-rvclose="1"></div><div class="rv-dlg" role="dialog" aria-modal="true" aria-label="Request these repository changes" tabindex="-1">${body}
      <div class="rv-ft">${harnessPicker()}<span class="spacer"></span><button class="pill sm" data-rvclose="1">Back to editing</button><button class="pill sm pri" data-rvstart="1" ${can ? '' : 'disabled'}>Start request</button></div></div>`;
    // Focus moves into the dialog: Start when it can, else Back to editing.
    if (!had || !r.loading) (el.querySelector('[data-rvstart]:not([disabled])') || el.querySelector('.rv-ft [data-rvclose]') || el.querySelector('.rv-dlg')).focus();
  }
  // While the dialog is open, Tab stays inside it.
  document.addEventListener('keydown', (event) => {
    if (!S.rreview || event.key !== 'Tab') return;
    const dlg = $('.rv-dlg');
    if (!dlg) return;
    const items = [...dlg.querySelectorAll('button:not([disabled]), select, summary, [href], input, textarea')].filter((n) => n.offsetParent !== null);
    if (!items.length) return;
    const first = items[0];
    const last = items[items.length - 1];
    if (!dlg.contains(document.activeElement)) { event.preventDefault(); first.focus(); return; }
    if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last.focus(); }
    else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
  }, true);
  async function startReview() {
    const r = S.rreview;
    if (!r || !r.data || !r.data.ok) return;
    const repoDir = S.settingsRepo;
    const harness = ($('#bar-harness') || {}).value || 'opencode';
    const button = $('[data-rvstart]');
    if (button) button.disabled = true;
    const ok = await post({ action: 'new', runs: [], text: r.data.request, repo: repoDir, harness });
    if (!ok) { if (button) button.disabled = false; return; }
    for (const k of [...S.rdraft.keys()]) if (k.startsWith(`${repoDir}|`)) S.rdraft.delete(k);
    closeReview();
    drawView();
    drawRepoBar();
  }
  // A group heading: its emoji, or for pull requests the GitHub mark.
  const GITHUB_MARK = '<svg class="gicon" viewBox="0 0 16 16" aria-hidden="true"><path fill="currentColor" d="M8 0c4.42 0 8 3.58 8 8a8.013 8.013 0 0 1-5.45 7.59c-.4.08-.55-.17-.55-.38 0-.27.01-1.13.01-2.2 0-.75-.25-1.23-.54-1.48 1.78-.2 3.65-.88 3.65-3.95 0-.88-.31-1.59-.82-2.15.08-.2.36-1.02-.08-2.12 0 0-.67-.22-2.2.82-.64-.18-1.32-.27-2-.27-.68 0-1.36.09-2 .27-1.53-1.03-2.2-.82-2.2-.82-.44 1.1-.16 1.92-.08 2.12-.51.56-.82 1.28-.82 2.15 0 3.06 1.86 3.75 3.64 3.95-.23.2-.44.55-.51 1.07-.46.21-1.61.55-2.33-.66-.15-.24-.6-.83-1.23-.82-.67.01-.27.38.01.53.34.19.73.9.82 1.13.16.45.68 1.31 2.69.94 0 .67.01 1.3.01 1.49 0 .21-.15.45-.55.38A7.995 7.995 0 0 1 0 8c0-4.42 3.58-8 8-8Z"/></svg>';
  const groupTitle = (g) => (g.id === 'pullRequests' ? `${GITHUB_MARK}${esc(splitTitle(g.title)[1])}` : esc(g.title));
  // The settings that a reset changes: the ones you set, which policy does not lock.
  const resettable = (list) => list.filter((x) => x.source === 'personal' && !x.lockedBy);
  function resetBar(list, what) {
    if (!list.length) return '';
    const names = list.map((x) => splitTitle(x.title)[1]);
    return `<div class="bar warnbar sconfirm"><span class="text">Reset ${esc(what)} to the defaults? This changes ${list.length === 1 ? esc(names[0]) : `${list.length} settings: ${esc(names.join(', '))}`}.</span><button class="pill sm negf" data-sresetyes="1">Reset</button><button class="pill sm" data-sresetno="1">Keep</button></div>`;
  }
  async function resetMany(keys) {
    S.sconfirm = null;
    S.justSet = keys[keys.length - 1];
    let failed = null;
    for (const key of keys) {
      try {
        const reply = await apiJson('/api/settings', { method: 'POST', body: { key, value: null } });
        if (reply.settings && reply.settings.ok) S.settingsData = reply.settings;
        if (!reply.ok && !failed) failed = `${reply.result.message} ${reply.result.next || ''}`;
      } catch (_) {
        failed = failed || 'The reset did not reach the dashboard. Check that adlc-next dashboard still runs.';
      }
    }
    say(failed, !!failed);
    drawView();
  }
  // The switch that shows only the values that differ from the defaults. Both tabs share it.
  const changedByYou = (x) => x.source === 'personal' && !sameValue(x.current, x.default);
  const changedSwitch = () => `<button class="sswitch" role="switch" aria-checked="${S.schanged}" data-schanged="1"><span class="knob"></span>Only changed</button>`;
  const noneText = (otherwise) => (S.sq ? `No setting matches “${esc(S.sq)}”${S.schanged ? ' among the changed ones' : ''}.` : S.schanged ? otherwise : 'No settings.');
  // Phase groups, in the order a run passes through them. This is the only grouping of the You page.
  const PHASE_GROUPS = [
    { id: 'phase:Any', match: 'Any', title: '✨ Any phase' },
    { id: 'phase:UI', match: 'UI', title: '🖥️ App & UI', keys: ['session.titleRule', 'task.nameRule', 'notify.waiting'] },
    { id: 'phase:P0', match: 'P0', title: '🏁 P0 • Start', keys: ['worktree.mode', 'branch.nameRule', 'commit.subjectRule', 'update.auto'] },
    { id: 'phase:P1', match: 'P1', title: '🗺️ P1 • Plan', keys: ['questions.level', 'approval.express', 'questions.agentAnswers', 'owner.away', 'planReview.showSpec', 'planReview.diagram', 'humanGates.level', 'planReview.team'] },
    { id: 'phase:P3', match: 'P3', title: '🧪 P3 • Test' },
    { id: 'phase:P4', match: 'P4', title: '🔨 P4 • Build' },
    { id: 'phase:P5', match: 'P5', title: '🚀 P5 • Review', keys: ['review.autofix', 'pullRequest.hold', 'pullRequest.draft', 'pullRequest.artifacts', 'pullRequest.description', 'pullRequest.titleRule', 'pullRequest.descriptionRule', 'pullRequest.issueComment'] },
  ];
  const inScope = (list, scope) => (scope === 'all' ? list
    : scope.startsWith('phase:') ? list.filter((x) => x.phase && x.phase.short === scope.slice(6))
      : list.filter((x) => x.group === scope));
  // Repository settings that show first in their phase: the essential ones, then the ones that
  // teams change most. The others keep ADLC's order.
  const REPO_ORDER = [
    'models', 'signing', 'rounds.perCause', 'rounds.perRun', 'rounds.maxCostUsd', 'publication.pushRunBranch',
    'commit.subjectPattern', 'harnessOwned', 'links.publicHosts', 'policy', 'publication.branchMirror',
    'signals', 'gate.allowExpress', 'planReview.diagram', 'humanGates', 'planReview.team', 'links.allowedHosts', 'planReview.reviewers',
    'test.broadTests', 'test.ciChecks', 'staticChecks', 'repositoryChecks', 'packs.use', 'mutation.mode', 'mutation.workers', 'mutation.runawayMinutes',
    'gate.mode', 'review.autofix', 'pullRequest.earlyDraft', 'pullRequest.titleRule', 'pullRequest.titlePattern', 'pullRequest.artifacts',
    'review.reviewers', 'pullRequest.feedbackRounds', 'gate.exemptPaths', 'gate.botAccounts', 'screenshots.comment', 'pullRequest.skipTokens',
    'learn.gate', 'review.rounds',
  ];
  function phaseGroupsFor(data) {
    const keys = (data.groups || []).flatMap((g) => g.keys || []);
    const known = new Set(PHASE_GROUPS.map((g) => g.match));
    const extras = [];
    for (const x of data.settings || []) {
      const short = x.phase && x.phase.short;
      if (short && !known.has(short)) {
        known.add(short);
        extras.push({ id: `phase:${short}`, match: short, title: `🔹 ${x.phase.label || short}` });
      }
    }
    return [...PHASE_GROUPS, ...extras].map((g) => ({ ...g, keys: g.keys ? [...g.keys, ...keys] : keys }));
  }
  function settingsView() {
    const tab = S.settingsTab === 'repo' ? 'repo' : 'you';
    let html = `<div class="hd"><div class="grow"><h1 class="title">${tab === 'you' ? 'Personal settings' : 'Repository settings'}</h1><div class="sub">${tab === 'you' ? 'Your personal choices. They apply to every run you start.' : 'Changed through a pull request.'}</div></div>
      <div class="seg" role="group" aria-label="Settings" data-stab="toggle"><button data-stab="you" aria-pressed="${tab === 'you'}">${ic('user')}You</button><button data-stab="repo" aria-pressed="${tab === 'repo'}">${ic('repo')}Repository</button></div></div>`;
    if (tab === 'you') {
      const data = S.settingsData;
      if (!data) return `${html}<div class="empty">${esc(S.settingsError || 'Loading your settings…')}</div>`;
      const all = resettable(data.settings || []);
      html += `<div class="stools">${changedSwitch()}</div>`;
      let any = false;
      const groups = phaseGroupsFor(data);
      for (const g of groups) {
        const order = (x) => { const at = (g.keys || []).indexOf(x.key); return at < 0 ? 1e9 : at; };
        const base = inScope(data.settings || [], g.id);
        const list = base.filter((x) => settingMatches(x, g.title) && (!S.schanged || changedByYou(x)))
          .sort((a, b) => order(a) - order(b));
        if (!list.length) continue;
        any = true;
        const mine = resettable(base);
        html += `<div class="grp"><h2 class="group">${groupTitle(g)}</h2><span class="spacer"></span>${mine.length ? `<button class="ghostbtn" data-sresetall="${esc(g.id)}" title="Reset this section to the defaults">${ic('reset')}Reset</button>` : ''}</div>`;
        if (S.sconfirm && S.sconfirm.scope === g.id) html += resetBar(mine, `the ${splitTitle(g.title)[1]} section`);
        html += list.map(personalCard).join('');
      }
      if (!any) html += `<div class="empty">${noneText('Every setting has its default.')}</div>`;
      // Where the settings live, and the reset of everything, close the page.
      if (S.sconfirm && S.sconfirm.scope === 'all') html += resetBar(all, 'all your settings');
      html += `<div class="stools sfoot">${data.file ? `<span class="sub">Saved in <code>${esc(data.file)}</code></span>` : ''}<span class="spacer"></span>${all.length ? `<button class="pill sm" data-sresetall="all">${ic('reset')}Reset all</button>` : ''}</div>`;
      return html;
    }
    const repos = (S.snap.repos || []).filter((r) => r.found && !r.temporary);
    html += `<div class="stools"><span class="selwrap"><select class="sel" id="srepo" aria-label="Repository">${repos.map((r) => `<option value="${esc(r.commonDir)}" ${r.commonDir === S.settingsRepo ? 'selected' : ''}>${esc(r.name)}</option>`).join('')}</select>${ic('chevron')}</span>${changedSwitch()}</div>`;
    const data = S.settingsRepo && S.repoSettings.get(S.settingsRepo);
    if (!data) {
      if (S.settingsRepo) loadRepoSettings(S.settingsRepo);
      return `${html}<div class="empty">Loading the repository settings…</div>`;
    }
    if (data.problem) html += `<div class="warn">${esc(data.problem)}</div>`;
    // The values come from what runs read: the tip of origin's default branch.
    if (data.base) {
      html += `<div class="sub rbase">Values from <code>${esc(data.base.label)}</code> at <code>${esc(data.base.short)}</code>, which runs read.</div>`;
      if (data.worktreeDiffers) html += '<div class="rinfo">ℹ️ Your checkout\'s .adlc/config.json differs from origin. This page and its requests use origin\'s values.</div>';
    }
    let any = false;
    // The same phase groups as the personal page, then the keys that adlc-next does not read.
    const repoGroups = [...PHASE_GROUPS, { id: 'phase:Other', match: 'Other', title: '🗃️ Not used by adlc-next' }];
    const rank = (x) => { const i = REPO_ORDER.indexOf(x.key); return i < 0 ? REPO_ORDER.length : i; };
    for (const g of repoGroups) {
      const list = (data.settings || []).filter((x) => ((x.phase && x.phase.short) || 'Other') === g.match && settingMatches(x, g.title) && (!S.schanged || x.source === 'repository' || repoHasDraft(x)))
        .map((x, i) => [x, i]).sort((a, b) => rank(a[0]) - rank(b[0]) || a[1] - b[1]).map(([x]) => x);
      if (!list.length) continue;
      any = true;
      html += `<div class="grp"><h2 class="group">${groupTitle(g)}</h2></div>${list.map(repoCard).join('')}`;
    }
    if (!any) html += `<div class="empty">${noneText('The repository sets none of these. Every value is a default.')}</div>`;
    return html;
  }
  function openSettings(tab) {
    S.page = 'settings';
    S.settingsTab = tab || S.settingsTab || 'you';
    if (S.settingsTab === 'repo' && !S.settingsRepo) {
      const usable = (S.snap.repos || []).filter((r) => r.found && !r.temporary);
      S.settingsRepo = (usable.find((r) => r.commonDir === S.repo) || usable[0] || {}).commonDir || null;
    }
    if (S.drawer) closeDrawer(true);
    if (S.bar) setBar(null);
    say(null);
    writeUrl(true);
    if (!S.settingsData) loadSettings(false);
    draw();
  }
  const rememberCaret = (event) => {
    const target = event.target;
    if (!target || !target.dataset || !target.dataset.sdraft) return;
    const key = target.dataset.sdraft;
    const len = target.value.length;
    S.scaret.set(key, [target.selectionStart ?? len, target.selectionEnd ?? len]);
  };
  document.addEventListener('keyup', rememberCaret);
  document.addEventListener('select', rememberCaret);
  // A renamed key takes effect when the field is left, so a half-typed name never merges with
  // another key.
  document.addEventListener('change', (event) => {
    const t = event.target;
    if (!t.dataset || t.dataset.rk !== 'key') return;
    const x = repoSetting(t.dataset.rn);
    if (!x) return;
    const path = JSON.parse(t.dataset.rp || '[]');
    const parentPath = path.slice(0, -1);
    const old = path[path.length - 1];
    const name = t.value.trim();
    if (!name || name === old) { t.value = old; return; }
    editDraft(x, (root) => {
      const parent = getAt(root, parentPath) || {};
      if (name in parent) return root;
      const renamed = {};
      for (const [k, v] of Object.entries(parent)) renamed[k === old ? name : k] = v;
      return setAt(root, parentPath, renamed);
    });
    drawView();
  });
  // The JSON preview stays open or closed across redraws.
  document.addEventListener('toggle', (event) => {
    const t = event.target;
    if (!t.dataset || !t.dataset.rprevtoggle) return;
    const x = repoSetting(t.dataset.rprevtoggle);
    if (!x) return;
    if (t.open) S.rprev.add(repoDraftKey(x)); else S.rprev.delete(repoDraftKey(x));
    if (S.page === 'settings') S.lastView = settingsView();
  }, true);
  // Typing in a repository setting edits its draft without a redraw, so the cursor stays.
  document.addEventListener('input', (event) => {
    const t = event.target;
    const kind = t.dataset && t.dataset.rk;
    if (!kind || kind === 'key') return;
    const x = repoSetting(t.dataset.rn);
    if (!x) return;
    const path = JSON.parse(t.dataset.rp || '[]');
    const card = t.closest('.scard');
    const dk = repoDraftKey(x);
    if (kind === 'raw') {
      S.rrawText.set(dk, t.value);
      let problem = '';
      try {
        const parsed = t.value.trim() ? JSON.parse(t.value) : null;
        editDraft(x, () => parsed);
      } catch (_) { problem = 'This is not valid JSON. Fix it to go back to the form.'; }
      const err = card?.querySelector(`[data-rerr="${CSS.escape(t.id)}"]`);
      if (err) err.textContent = problem;
      repoAfterEdit(x, card);
      return;
    }
    let value;
    if (kind === 'role') {
      const box = t.closest('.rrole');
      const part = (name) => (box?.querySelector(`[data-rpart="${name}"]`) || {}).value || '';
      value = roleValue(part('choice'), part('effort'), part('fallback'));
    } else if (kind === 'list') {
      value = t.value.split('\n').map((line) => line.trim()).filter(Boolean);
      // A value the file holds as one text stays one text while it has one entry.
      if (value.length === 1 && typeof getAt(repoSaved(x), path) === 'string') value = value[0];
    }
    else if (kind === 'number') {
      const problem = numberProblem({ min: t.min === '' ? null : Number(t.min), max: t.max === '' ? null : Number(t.max) }, t.value);
      const err = card?.querySelector(`[data-rerr="${CSS.escape(t.id)}"]`);
      if (err) err.textContent = problem;
      t.closest('.stextbox')?.classList.toggle('bad', !!problem);
      value = t.value.trim() === '' ? undefined : Number(t.value);
    } else value = t.value;
    editDraft(x, (root) => setAt(root, path, value));
    repoAfterEdit(x, card);
  });
  document.addEventListener('input', (event) => {
    const key = event.target.dataset && event.target.dataset.sdraft;
    if (!key) return;
    rememberCaret(event);
    S.sdraft.set(key, event.target.value);
    S.serrors.delete(key);
    const save = document.querySelector(`[data-ssave="${CSS.escape(key)}"]`);
    const cancel = document.querySelector(`[data-scancel="${CSS.escape(key)}"]`);
    const x = ((S.settingsData || {}).settings || []).find((y) => y.key === key);
    const problem = x && isTemplateSetting(x) ? templateProblem(x, event.target.value) : '';
    if (save && x) save.disabled = event.target.value === x.current || !!problem;
    if (cancel && x) cancel.disabled = event.target.value === x.current;
    const err = document.getElementById(`serr-${key}`);
    if (err) { err.textContent = problem; err.title = problem; }
    event.target.closest('.stextbox')?.classList.toggle('bad', !!problem);
    event.target.setAttribute('aria-invalid', problem ? 'true' : 'false');
    const moments = event.target.closest('.sbody')?.querySelector('.smoments');
    const prev = event.target.closest('.sbody')?.querySelector('.sprev b');
    if (moments && x) moments.innerHTML = titleMoments(event.target.value || x.default || '');
    else if (prev && x) prev.textContent = previewValue(x, event.target.value || x.default || '') || '(empty)';
    // The DOM now matches the draft; keep the cached view in step so the next refresh does not re-render it.
    if (S.page === 'settings') S.lastView = settingsView();
  });
  document.addEventListener('change', (event) => {
    if (event.target.id === 'srepo') {
      S.settingsRepo = event.target.value;
      writeUrl(true);
      drawView();
    }
  });
  document.addEventListener('click', (event) => {
    if (event.target.dataset && event.target.dataset.sdraft) rememberCaret(event);
    const el = event.target.closest('[data-page],[data-stab],[data-sopen],[data-sset],[data-sreset],[data-sex],[data-sph],[data-ssave],[data-scancel],[data-sresetall],[data-sresetyes],[data-sresetno],[data-schanged],[data-gosettings],[data-rv],[data-radd],[data-rdel],[data-rcancel],[data-rraw],[data-rreset],[data-rdiscard],[data-rreview],[data-rvclose],[data-rvstart],[data-stats-days],[data-stats-scope],[data-stats-repo],[data-stats-source],[data-stats-mode]');
    if (!el) return;
    if (el.dataset.page) {
      if (event.metaKey || event.ctrlKey || event.shiftKey || event.button === 1) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      openSettings('you');
      return;
    }
    event.stopImmediatePropagation();
    // A mouse click leaves no focus ring on the button it pressed; the keyboard keeps focus.
    if (event.detail > 0 && el.matches('button')) el.blur();
    if (el.dataset.stab) { openSettings(S.settingsTab === 'repo' ? 'you' : 'repo'); return; }
    if (el.dataset.rdiscard) {
      for (const k of [...S.rdraft.keys()]) if (k.startsWith(`${S.settingsRepo}|`)) S.rdraft.delete(k);
      S.rrawText.clear();
      drawView();
      return;
    }
    if (el.dataset.rreview) { openReview(); return; }
    if (el.dataset.rvclose) { closeReview(); return; }
    if (el.dataset.rvstart) { startReview(); return; }
    if (el.dataset.rreset) {
      const x = repoSetting(el.dataset.rreset);
      if (!x) return;
      S.rdraft.set(repoDraftKey(x), null);
      drawView();
      return;
    }
    if (el.dataset.rn || el.dataset.rcancel || el.dataset.rraw) {
      const x = repoSetting(el.dataset.rn || el.dataset.rcancel || el.dataset.rraw);
      if (!x) return;
      const dk = repoDraftKey(x);
      const path = JSON.parse(el.dataset.rp || '[]');
      if (el.dataset.rv !== undefined) {
        const value = JSON.parse(el.dataset.rv);
        editDraft(x, (root) => setAt(root, path, value));
      } else if (el.dataset.radd) {
        editDraft(x, (root) => {
          const here = getAt(root, path);
          if (el.dataset.radd === 'items') return setAt(root, path, [...(Array.isArray(here) ? here : []), {}]);
          const object = here && typeof here === 'object' && !Array.isArray(here) ? { ...here } : {};
          let name = 'new-key';
          for (let n = 2; name in object; n++) name = `new-key-${n}`;
          object[name] = '';
          return setAt(root, path, object);
        });
      } else if (el.dataset.rdel) {
        editDraft(x, (root) => {
          const parentPath = path.slice(0, -1);
          const last = path[path.length - 1];
          const parent = clone(getAt(root, parentPath));
          if (Array.isArray(parent)) parent.splice(last, 1); else if (parent) delete parent[last];
          return setAt(root, parentPath, parent);
        });
      } else if (el.dataset.rraw) {
        if (S.rraw.has(dk)) {
          const text = S.rrawText.get(dk);
          let ok = true;
          try { if (text !== undefined && text.trim()) JSON.parse(text); } catch (_) { ok = false; }
          if (!ok) {
            // Stay in the JSON editor and point at the problem.
            const area = document.getElementById(fieldId(x.key, ['raw']));
            area?.scrollIntoView({ block: 'nearest', behavior: reducedMotion() ? 'auto' : 'smooth' });
            area?.focus();
            return;
          }
          S.rraw.delete(dk);
          S.rrawText.delete(dk);
        } else {
          S.rraw.add(dk);
          drawView();
          // The editor opens at the top of the card: bring it into view and put the cursor in it.
          const area = document.getElementById(fieldId(x.key, ['raw']));
          area?.scrollIntoView({ block: 'nearest', behavior: reducedMotion() ? 'auto' : 'smooth' });
          area?.focus({ preventScroll: true });
          return;
        }
      } else if (el.dataset.rcancel) {
        S.rdraft.delete(dk);
        S.rrawText.delete(dk);
      }
      drawView();
      return;
    }
    if (el.dataset.gosettings) {
      S.sopen.add(el.dataset.gosettings);
      S.settingsTab = 'you';
      openSettings('you');
      return;
    }
    if (el.dataset.sreset) { saveSetting(el.dataset.sreset, null); return; }
    if (el.dataset.statsDays || el.dataset.statsScope || el.dataset.statsRepo !== undefined || el.dataset.statsSource || el.dataset.statsMode) {
      if (el.dataset.statsDays) S.statsDays = el.dataset.statsDays === '30' ? 30 : 7;
      if (el.dataset.statsScope) S.statsScope = el.dataset.statsScope;
      if (el.dataset.statsRepo !== undefined) S.statsRepo = el.dataset.statsRepo;
      if (el.dataset.statsSource) { S.statsSource = el.dataset.statsSource; if (S.statsSource === 'v1') S.statsMode = 'phases'; }
      if (el.dataset.statsMode) S.statsMode = el.dataset.statsMode;
      writeUrl(true);
      drawView();
      return;
    }
    if (el.dataset.schanged) { S.schanged = !S.schanged; writeUrl(false); drawView(); return; }
    if (el.dataset.sresetall) { S.sconfirm = { scope: el.dataset.sresetall }; drawView(); animateIn($('.sconfirm')); return; }
    if (el.dataset.sresetno) { S.sconfirm = null; drawView(); return; }
    if (el.dataset.sresetyes && S.sconfirm) {
      const scope = S.sconfirm.scope;
      const list = resettable(inScope((S.settingsData || {}).settings || [], scope));
      resetMany(list.map((x) => x.key));
      return;
    }
    if (el.dataset.sset) { saveSetting(el.dataset.sset, JSON.parse(el.dataset.sval)); return; }
    if (el.dataset.sex) {
      const key = el.dataset.sex;
      S.sdraft.set(key, el.dataset.text);
      S.serrors.delete(key);
      drawView();
      const box = document.getElementById(`stext-${key}`);
      if (box) {
        const end = box.value.length;
        box.focus();
        box.setSelectionRange(end, end);
        S.scaret.set(key, [end, end]);
      }
      return;
    }
    if (el.dataset.sph) {
      const key = el.dataset.sph;
      const box = document.getElementById(`stext-${key}`);
      if (!box || box.disabled) return;
      const len = box.value.length;
      const [start, end] = S.scaret.get(key) || [len, len];
      const token = el.dataset.text;
      box.value = box.value.slice(0, start) + token + box.value.slice(end);
      const at = start + token.length;
      box.focus();
      box.setSelectionRange(at, at);
      S.scaret.set(key, [at, at]);
      box.dispatchEvent(new Event('input', { bubbles: true }));
      return;
    }
    if (el.dataset.scancel) {
      const key = el.dataset.scancel;
      S.sdraft.delete(key);
      S.serrors.delete(key);
      S.scaret.delete(key);
      drawView();
      return;
    }
    if (el.dataset.ssave) { saveText(el.dataset.ssave); return; }
    if (el.dataset.sopen) {
      const key = el.dataset.sopen;
      if (S.sopen.has(key)) S.sopen.delete(key); else S.sopen.add(key);
      drawView();
      if (S.sopen.has(key)) animateIn(document.querySelector(`[data-sopen="${CSS.escape(key)}"]`)?.closest('.scard')?.querySelector('.sbody'));
    }
  }, true);

  // ---------- events ----------
  // The run details card floats over the chat. A click outside it closes it; a click inside works.
  document.addEventListener('click', (event) => {
    if (!S.runDetails || event.target.closest('.dpop')) return;
    S.runDetails = false;
    drawDrawer();
  }, true);
  // A copy shows a check mark next to the path, or a warning mark when the browser refuses.
  // The clipboard mark turns into a check after a copy, or a warning mark when the browser
  // refuses, then turns back.
  function showCopyNote(control, text, err) {
    const note = control.querySelector('.copy-note');
    if (!note) return;
    note.innerHTML = err ? '<span aria-hidden="true">!</span>' : CHECK;
    note.title = text;
    note.setAttribute('aria-label', text);
    note.classList.toggle('err', !!err);
    note.classList.toggle('ok', !err);
    clearTimeout(note.clearer);
    note.clearer = setTimeout(() => {
      note.innerHTML = ic('clip');
      note.removeAttribute('title');
      note.removeAttribute('aria-label');
      note.classList.remove('ok', 'err');
    }, 1800);
  }
  document.addEventListener('click', (event) => {
    const t = event.target;
    if (t.closest('#theme')) {
      setTheme({ auto: 'light', light: 'dark', dark: 'auto' }[themeMode()]);
      return;
    }
    const copy = t.closest('[data-copy]');
    if (copy) {
      event.stopPropagation();
      const text = copy.dataset.copy;
      const done = () => showCopyNote(copy, 'Copied the folder path.');
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(done, () => showCopyNote(copy, 'Cannot copy here. Select the path in the tooltip instead.', true));
      } else {
        const area = document.createElement('textarea');
        area.value = text;
        document.body.appendChild(area);
        area.select();
        try { document.execCommand('copy'); done(); } catch (_) { showCopyNote(copy, 'Cannot copy here.', true); }
        area.remove();
      }
      return;
    }
    const check = t.closest('[data-check]');
    if (check) {
      event.stopPropagation();
      const id = check.dataset.check;
      if (S.sel.has(id)) S.sel.delete(id); else S.sel.add(id);
      drawView();
      return;
    }
    const more = t.closest('[data-more]');
    if (more) {
      const box = more.previousElementSibling;
      const clamped = box.classList.toggle('clamp');
      if (clamped) S.unclamped.delete(box.dataset.clamp); else S.unclamped.add(box.dataset.clamp);
      more.textContent = clamped ? 'Show more' : 'Show less';
      return;
    }
    const el = t.closest('[data-act],[data-nav],[data-repo],[data-viewmode],[data-row],[data-card]');
    if (!el) return;
    if ((el.dataset.nav || el.dataset.repo) && (event.metaKey || event.ctrlKey || event.shiftKey || event.button === 1)) return;
    if (el.dataset.nav) { event.preventDefault(); S.page = 'runs'; S.nav = el.dataset.nav; if (!el.dataset.keeprepo) S.repo = null; writeUrl(true); draw(); return; }
    if (el.dataset.repo) {
      event.preventDefault();
      if (S.page === 'settings' || S.page === 'stats') { S.page = 'runs'; S.repo = null; }
      S.repo = S.repo === el.dataset.repo ? null : el.dataset.repo;
      S.nav = 'all';
      writeUrl(true);
      draw();
      // An empty new request follows the repository that the owner picks in the sidebar.
      const picker = $('#bar-repo');
      if (S.repo && S.bar && S.bar.kind === 'new' && picker && !($('#bar-input') || {}).value) {
        picker.value = S.repo;
        S.bar.repo = S.repo;
      }
      return;
    }
    if (el.dataset.viewmode) { S.view = el.dataset.viewmode; localStorage.setItem('adlc-view', S.view); drawView(); return; }
    if (el.dataset.row) {
      if (t.closest('a,button')) return;
      const id = el.dataset.row;
      if (matchMedia('(max-width: 760px)').matches) { openDrawer(id); return; }
      if (S.cur === id && S.exp.has(id)) S.exp.delete(id);
      else { S.exp.add(id); loadChat(id); }
      S.cur = id;
      drawView();
      if (S.exp.has(id)) animateIn(document.getElementById(`det-${id}`));
      fixClamps($('#view'));
      return;
    }
    if (el.dataset.card) { if (!t.closest('a,button')) openDrawer(el.dataset.card); return; }
    const a = el.dataset.act;
    const run = el.dataset.run ? byId(el.dataset.run) : null;
    const scope = run ? [run] : S.drawer && el.closest('#drawer, .sheet') ? [byId(S.drawer)] : null;
    switch (a) {
      case 'new': act('new'); break;
      case 'older-more': S.olderLimit += OLDER_STEP; drawSide(); drawView(); break;
      case 'older': S.pendingAll = !S.snap.all; apiJson('/api/prefs', { method: 'POST', body: { all: S.pendingAll } }).catch(() => {}); say(S.snap.all ? 'Hiding older runs…' : 'Showing older runs…'); break;
      case 'clear': S.sel.clear(); drawView(); break;
      case 'yes': confirmBar(); break;
      case 'no': setBar(null); say(null); break;
      case 'close-drawer': closeDrawer(); break;
      case 'detail':
        S.detail = !S.detail;
        localStorage.setItem('adlc-detail', S.detail ? '1' : '0');
        $('#drawer')?.classList.toggle('hide-detail', !S.detail);
        drawDrawer();
        break;
      case 'run-details':
        S.runDetails = !S.runDetails;
        drawDrawer();
        if (S.runDetails) animateIn($('.dpop .dcard'));
        break;
      case 'older-chat': loadOlder(S.drawer); break;
      case 'send': sendFromComposer(); break;
      case 'sheet': openSheet(); break;
      case 'close-sheet': closeSheet(); break;
      default:
        closeSheet();
        act(a, scope || undefined);
    }
  });

  async function sendFromComposer() {
    const box = $('#say');
    const run = byId(S.drawer);
    if (!box || !run || !box.value.trim()) return;
    const text = box.value;
    box.value = '';
    const go = document.querySelector('[data-act="send"]');
    if (go) go.disabled = true;
    say('Sending…');
    if (await post({ action: 'message', runs: [run.run], text })) loadChat(run.run, true);
  }

  document.addEventListener('keydown', (event) => {
    const t = event.target;
    if (t.id === 'say' && event.key === 'Enter' && !event.shiftKey) { event.preventDefault(); sendFromComposer(); return; }
    if (t.id === 'bar-input' && event.key === 'Enter' && !event.shiftKey) { event.preventDefault(); confirmBar(); return; }
    // Escape in a setting's text box does what its Cancel button does.
    // Cmd+F or Ctrl+F goes to the page's search. Pressed again in the search, or with a panel
    // open, it opens the browser's find.
    if ((event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === 'f') {
      const q = $('#q');
      // With a panel or dialog open, the browser's find searches it instead.
      const overlay = S.drawer || S.rreview || S.bar || ($('#sheet-root') && $('#sheet-root').innerHTML);
      if (!overlay && q && q.offsetParent !== null && document.activeElement !== q) {
        event.preventDefault();
        q.focus();
        q.select();
        return;
      }
    }
    if (event.key === 'Escape' && t.dataset && t.dataset.sdraft) {
      event.preventDefault();
      document.querySelector(`[data-scancel="${CSS.escape(t.dataset.sdraft)}"]`)?.click();
      return;
    }
    if (event.key === 'Escape') {
      if ($('#sheet-root').innerHTML) { closeSheet(); return; }
      if (S.bar) { setBar(null); say(null); return; }
      if (S.rreview) { closeReview(); return; }
      if (S.runDetails) { S.runDetails = false; drawDrawer(); return; }
      if (S.sconfirm) { S.sconfirm = null; drawView(); return; }
      if (S.drawer) { closeDrawer(); return; }
      if (t.matches('input,textarea,select')) { t.blur(); return; }
      if (S.sel.size) { S.sel.clear(); drawView(); return; }
      if (S.q || S.sq) { S.q = ''; S.sq = ''; $('#q').value = ''; writeUrl(false); drawView(); }
      return;
    }
    if (t.id && t.id.startsWith('stext-') && event.key === 'Enter') { event.preventDefault(); saveText(t.id.slice(6)); return; }
    if (t.matches('input,textarea,select') || event.metaKey || event.ctrlKey || event.altKey) return;
    // The page has no single-key shortcuts: the terminal view's keys stay there.
  });

  window.addEventListener('popstate', () => {
    readUrl();
    if ($('#q')) $('#q').value = S.page === 'settings' ? S.sq : S.q;
    const want = S.wantRun;
    S.wantRun = null;
    if (want && byId(want)) { if (S.drawer !== want) openDrawer(want, true); }
    else if (S.drawer) closeDrawer(true);
    draw();
  });
  setInterval(() => { if (S.drawer) drawThread(); }, 30000);
  matchMedia('(prefers-color-scheme: dark)').addEventListener?.('change', drawTitle);

  // ---------- start ----------
  document.documentElement.dataset.theme = themeMode();
  (async () => {
    if (!(await signIn())) return;
    try {
      const response = await api('/api/snapshot');
      setSnap(await response.json());
    } catch (_) {
      if (!S.token) return;
    }
    if (!S.snap) shell();
    stream();
  })();
})();
