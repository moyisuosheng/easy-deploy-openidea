/* Easy Deploy web panel. Plain ES2017+, no external dependencies.
 * Talks to the Rust side with JSON messages: {op, rid, ...} -> {op:'reply', id, ok, data|error}
 * and receives pushed events: job / job-lines / job-done / op-log. */
(function () {
  'use strict';

  var api = window.openidea || {};
  var HAS_API = typeof api.postMessage === 'function';

  // ---------------------------------------------------------------------
  // Utilities
  // ---------------------------------------------------------------------

  function $(sel, root) { return (root || document).querySelector(sel); }
  function $$(sel, root) { return Array.prototype.slice.call((root || document).querySelectorAll(sel)); }

  function esc(s) {
    return String(s === undefined || s === null ? '' : s).replace(/[&<>"']/g, function (c) {
      return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c];
    });
  }

  function nowSec() { return Math.floor(Date.now() / 1000); }

  // Timestamps follow the plugin's default timezone setting: the backend
  // resolves it (manual setting overrides the machine timezone) and reports
  // the effective offset in minutes east of UTC, or null when unknown.
  function effectiveTzOffset() {
    var off = S.state && S.state.effectiveTzOffset;
    return (typeof off === 'number' && isFinite(off)) ? off : null;
  }

  function timeParts(ts) {
    var off = effectiveTzOffset();
    if (off === null) {
      var d = new Date(ts * 1000);
      return [d.getFullYear(), d.getMonth() + 1, d.getDate(), d.getHours(), d.getMinutes(), d.getSeconds()];
    }
    var u = new Date((ts + off * 60) * 1000);
    return [u.getUTCFullYear(), u.getUTCMonth() + 1, u.getUTCDate(), u.getUTCHours(), u.getUTCMinutes(), u.getUTCSeconds()];
  }

  function fmtTime(ts) {
    if (!ts) return '';
    var p = timeParts(ts);
    function z(n) { return n < 10 ? '0' + n : '' + n; }
    return z(p[3]) + ':' + z(p[4]) + ':' + z(p[5]);
  }

  function fmtDateTime(ts) {
    if (!ts) return '—';
    var p = timeParts(ts);
    function z(n) { return n < 10 ? '0' + n : '' + n; }
    return p[0] + '-' + z(p[1]) + '-' + z(p[2]) + ' ' + z(p[3]) + ':' + z(p[4]) + ':' + z(p[5]);
  }

  function fmtSize(n) {
    if (n === undefined || n === null) return '';
    if (n < 1024) return n + ' B';
    if (n < 1024 * 1024) return (n / 1024).toFixed(1) + ' KB';
    if (n < 1024 * 1024 * 1024) return (n / 1024 / 1024).toFixed(1) + ' MB';
    return (n / 1024 / 1024 / 1024).toFixed(2) + ' GB';
  }

  function b64ToBytes(b64) {
    var bin = atob(b64);
    var out = new Uint8Array(bin.length);
    for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  function bytesToB64(bytes) {
    var s = '';
    var chunk = 0x8000;
    for (var i = 0; i < bytes.length; i += chunk) {
      s += String.fromCharCode.apply(null, bytes.subarray(i, Math.min(i + chunk, bytes.length)));
    }
    return btoa(s);
  }

  function joinRemote(dir, name) {
    if (!name) return dir || '';
    if (name.charAt(0) === '/') return name;
    var d = String(dir || '').replace(/\/+$/, '');
    if (!d) return name;
    return d + '/' + name;
  }

  var STATUS_TEXT = { pending: '等待', running: '运行中', success: '成功', failed: '失败', cancelled: '已取消', skipped: '已跳过' };

  function statusBadge(st) {
    var cls = st === 'success' ? 'ok' : st === 'failed' ? 'err' : st === 'cancelled' ? 'warn' : st === 'running' ? 'run' : '';
    return '<span class="badge ' + cls + '">' + esc(STATUS_TEXT[st] || st) + '</span>';
  }

  // ---------------------------------------------------------------------
  // State
  // ---------------------------------------------------------------------

  var S = {
    state: null,
    tab: 'hosts',
    jobs: new Map(),
    jobOrder: [],
    selectedJob: null,
    selectedTarget: null,
    logs: new Map(),
    opLog: [],
    pending: new Map(),
    seq: 0,
    sftp: {
      hostId: null,
      connected: false,
      lastRemote: {},
      historyInit: false,
      remoteHistory: [],
      localHistory: [],
      // Remote pane's share of the SFTP split (0..1); null = default 50/50.
      // Set by dragging or using the keyboard on the single divider between the
      // panes, cleared by double-clicking it, persisted as sftpSplitRatio.
      splitInit: false,
      splitRatio: null,
      // Host bar split: host-selector share (0..1) vs the tag area;
      // null = 85/15 (selector 85%, tag area 15%).
      // The Connect/Disconnect button is fixed and not part of the split.
      hostRatioInit: false,
      hostRatio: null,
      // Manual height (px) of the bottom task console; null = default.
      consoleInit: false,
      consoleH: null,
      remote: { path: '', parent: undefined, entries: [], selected: new Set(), loading: false, error: '', loaded: false, expanded: new Set(), children: {}, index: {} },
      local: { path: '', parent: undefined, entries: [], roots: [], selected: new Set(), loading: false, error: '', loaded: false, isRoots: false, expanded: new Set(), children: {}, index: {} }
    },
    hot: { hostId: null, env: null, loading: false, busy: '', selectedPid: null, selectedPort: null, classes: [], classesFor: '', selectedClass: null, log: [] },
    hostFilter: { tag: '', search: '' },
    consoleCollapsed: false,
    importData: null,
    ui: { busy: '' }
  };

  function hostById(id) {
    if (!S.state) return null;
    return (S.state.config.sshServers || []).find(function (h) { return h.id === id; }) || null;
  }

  // UI language: the panel mostly uses Chinese copy, but the virtual
  // "untagged" label (and a few strings around it) follows the IDE language:
  // 无标签 for zh-*, Untagged otherwise.
  function isZhUi() {
    var l = (S.state && S.state.locale) || 'zh-CN';
    return /^zh(?:$|[-_])/i.test(String(l));
  }
  function L(zh, en) { return isZhUi() ? zh : en; }
  function untaggedLabel() { return L('无标签', 'Untagged'); }
  function isReservedTagName(tag) {
    var t = String(tag || '').trim();
    return t === '无标签' || t.toLowerCase() === 'untagged';
  }

  // Tag colors: stored per tag in config.tagColors (#rrggbb); tags without a
  // stored color fall back to a deterministic palette by their position in
  // serverTags.
  var TAG_PALETTE = ['#3574f0', '#16a34a', '#d97706', '#dc2626', '#7c3aed', '#0891b2', '#db2777', '#65a30d', '#ea580c', '#4f46e5', '#0d9488', '#9333ea'];
  var UNTAGGED_COLOR = '#8b95a5';
  var UNTAGGED_FILTER = '__untagged__';
  function hostTagsOf(h) {
    return Array.isArray(h && h.tags) ? h.tags.filter(function (t) { return !!t; }) : [];
  }
  function hostTagText(h) {
    var ts = hostTagsOf(h);
    return ts.length ? ts.join(', ') : untaggedLabel();
  }
  function tagDisplayName(tag) { return tag ? tag : untaggedLabel(); }
  function tagColorOf(tag, colors) {
    var t = tag || '';
    if (!t) return UNTAGGED_COLOR;
    var map = colors || (S.state && S.state.config && S.state.config.tagColors) || {};
    var c = map && map[t];
    if (typeof c === 'string' && /^#[0-9a-fA-F]{6}$/.test(c)) return c.toLowerCase();
    var list = (S.state && S.state.config && S.state.config.serverTags) || [];
    var idx = list.indexOf(t);
    if (idx < 0) idx = 0;
    return TAG_PALETTE[idx % TAG_PALETTE.length];
  }
  function tagBadgeStyle(tag, colors) {
    var c = tagColorOf(tag, colors);
    return 'color:' + c + ';background:color-mix(in srgb, ' + c + ' 15%, transparent);border-color:color-mix(in srgb, ' + c + ' 38%, transparent)';
  }
  function tagBadgeHtml(tag, extraClass, colors, tip) {
    var t = tag || '';
    return '<span class="badge tag' + (t ? '' : ' untagged') + (extraClass ? ' ' + extraClass : '') + '" style="' + tagBadgeStyle(t, colors) + '"' +
      (tip ? ' title="' + esc(t || untaggedLabel()) + '"' : '') + '>' + esc(tagDisplayName(t)) + '</span>';
  }
  // Colored badges for a host's tags. Every tag is rendered (the "+N" counter
  // starts hidden) and a layout pass then folds whichever don't fit into the
  // available width — there is no fixed maximum. Hovering the stack opens a
  // bubble with every tag. A host without tags shows the gray 无标签/Untagged.
  function tagBadgesHtml(tags, extraClass, colors) {
    var list = (tags || []).filter(function (t) { return !!t; });
    var all = list.length ? list : [''];
    var label = list.length
      ? L('标签：', 'Labels: ') + list.join(L('、', ', '))
      : untaggedLabel();
    var inner = list.length
      ? list.map(function (t) { return tagBadgeHtml(t, extraClass, colors); }).join('')
      : tagBadgeHtml('', extraClass, colors);
    inner += '<span class="badge tag tag-more tag-hidden' + (extraClass ? ' ' + extraClass : '') + '" aria-hidden="true"></span>';
    return '<span class="tag-badges" data-tags="' + esc(JSON.stringify(all)) + '"' +
      (colors ? ' data-colors="' + esc(JSON.stringify(colors)) + '"' : '') +
      ' aria-label="' + esc(label) + '">' + inner + '</span>';
  }

  // ---- Dynamic tag folding (no fixed maximum) --------------------------
  // Each .tag-badges starts with every badge visible; this pass hides whichever
  // don't fit and shows a stacked "+N" counter. It runs after every render and
  // on window resize (and after dragging the SFTP host-bar splitter).
  function tagStackWidths(stack) {
    stack.classList.remove('stacked');
    var badges = Array.prototype.slice.call(stack.querySelectorAll(':scope > .badge.tag:not(.tag-more)'));
    var moreEl = stack.querySelector(':scope > .badge.tag.tag-more');
    badges.forEach(function (b) { b.classList.remove('tag-hidden'); });
    var widths = badges.map(function (b) { return b.getBoundingClientRect().width; });
    var moreW = 0;
    if (moreEl) {
      var total = badges.length;
      moreEl.textContent = '+' + total;
      moreEl.classList.remove('tag-hidden');
      moreW = moreEl.getBoundingClientRect().width;
      moreEl.classList.add('tag-hidden');
    }
    return { badges: badges, widths: widths, moreEl: moreEl, moreW: moreW, total: badges.length };
  }
  function sumTagWidths(arr, n) { var s = 0; for (var i = 0; i < n; i++) s += arr[i]; return s; }
  function layoutTagStack(stack) {
    if (!stack || !stack.isConnected) return;
    var info = tagStackWidths(stack);
    var avail = stack.clientWidth;
    if (!(avail > 0)) return; // hidden tab / zero width: keep everything visible
    if (info.total <= 1) {
      if (info.moreEl) info.moreEl.classList.add('tag-hidden');
      stack.classList.remove('stacked');
      return;
    }
    var full = sumTagWidths(info.widths, info.total) + 3 * (info.total - 1);
    if (full <= avail + 0.5) {
      if (info.moreEl) info.moreEl.classList.add('tag-hidden');
      stack.classList.remove('stacked');
      return;
    }
    // Fold: show the first k badges plus "+N" (normal spacing, no overlap).
    // Required width for k>0: sum(widths[0..k-1]) + 3*k (gaps) + moreW.
    var k = info.total - 1;
    for (; k >= 0; k--) {
      var need = (k === 0) ? info.moreW : (sumTagWidths(info.widths, k) + 3 * k + info.moreW);
      if (need <= avail + 0.5) break;
    }
    if (k < 0) k = 0;
    info.badges.forEach(function (b, idx) { b.classList.toggle('tag-hidden', idx >= k); });
    if (info.moreEl) {
      if (k < info.total) {
        info.moreEl.textContent = '+' + (info.total - k);
        info.moreEl.classList.remove('tag-hidden');
      } else {
        info.moreEl.classList.add('tag-hidden');
      }
    }
    stack.classList.toggle('stacked', k >= 1);
  }
  function layoutTagStacks(root) {
    var stacks = (root || document).querySelectorAll('.tag-badges[data-tags]');
    for (var i = 0; i < stacks.length; i++) layoutTagStack(stacks[i]);
  }
  var tagLayoutTimer = 0;
  function scheduleTagLayout() {
    if (tagLayoutTimer) return;
    tagLayoutTimer = setTimeout(function () {
      tagLayoutTimer = 0;
      layoutTagStacks(document);
      layoutHostEditorChips();
      syncHostPickerTitles(document);
    }, 20);
  }

  // Host editor: single-line tag field. Selected tags stay on one line with an
  // ellipsis; whichever chips don't fit (keeping room for the inline input)
  // collapse into a "+N" chip. The full text is shown in the hover bubble and
  // in the selector panel below the field.
  function layoutHostEditorChips(body) {
    body = body || (topModal() && topModal().body);
    if (!body) return;
    var box = $('#he-tag-box', body);
    var chips = $('#he-tag-chips', body);
    if (!box || !chips) return;
    var items = Array.prototype.slice.call(chips.querySelectorAll(':scope > .tag-chip'));
    var more = chips.querySelector(':scope > .tag-chip-more');
    items.forEach(function (c) { c.classList.remove('tag-hidden'); });
    var widths = items.map(function (c) { return c.getBoundingClientRect().width; });
    var avail = box.clientWidth;
    if (!(avail > 0)) return;
    // clientWidth excludes borders: content = clientWidth - padding (4 left,
    // 26 right for the chevron button). Reserve room for the inline input and
    // the gap before it.
    var content = avail - 4 - 26;
    var availChips = Math.max(0, content - 62 - 3);
    var total = items.length;
    if (more) {
      more.textContent = '+' + total;
      more.classList.remove('tag-hidden');
      var moreW = more.getBoundingClientRect().width;
      more.classList.add('tag-hidden');
      var full = 0;
      for (var i = 0; i < total; i++) full += widths[i];
      if (total) full += 3 * (total - 1);
      if (full <= availChips + 0.5) return;
      var k = total - 1;
      for (; k >= 0; k--) {
        var need;
        if (k === 0) need = moreW;
        else {
          var s = 0;
          for (var j = 0; j < k; j++) s += widths[j];
          need = s + 3 * (k - 1) + 3 + moreW;
        }
        if (need <= availChips + 0.5) break;
      }
      if (k < 0) k = 0;
      items.forEach(function (c, idx) { c.classList.toggle('tag-hidden', idx >= k); });
      if (k < total) {
        more.textContent = '+' + (total - k);
        more.classList.remove('tag-hidden');
      }
    }
  }

  // Hover bubble listing every tag of a host (stacks only show the first few).
  // One fixed-position element shared by the whole panel.
  var tagTipEl = null;
  var tagTipFor = null;
  function tagTipEnsure() {
    if (!tagTipEl) {
      tagTipEl = document.createElement('div');
      tagTipEl.id = 'tag-tip';
      tagTipEl.className = 'tag-tip hidden';
      tagTipEl.setAttribute('role', 'tooltip');
      document.body.appendChild(tagTipEl);
    }
    return tagTipEl;
  }
  function tagTipHide() {
    tagTipFor = null;
    if (tagTipEl) tagTipEl.classList.add('hidden');
  }
  function tagTipShow(hostEl) {
    var raw = hostEl && hostEl.getAttribute('data-tags');
    if (!raw) return;
    var list;
    try { list = JSON.parse(raw); } catch (e) { return; }
    if (!Array.isArray(list)) return;
    if (tagTipFor === hostEl && tagTipEl && !tagTipEl.classList.contains('hidden')) return;
    tagTipFor = hostEl;
    var colors = null;
    try { colors = JSON.parse(hostEl.getAttribute('data-colors') || 'null'); } catch (e2) { colors = null; }
    var tags = list.filter(function (t) { return !!t; });
    var tip = tagTipEnsure();
    var selectedTip = hostEl.id === 'he-tag-chips';
    var title = tags.length
      ? ((selectedTip ? L('已选标签（', 'Selected labels (') : L('主机标签（', 'Host labels (')) + tags.length + L('）', ')'))
      : untaggedLabel();
    var badges = tags.length
      ? tags.map(function (t) { return tagBadgeHtml(t, '', colors); }).join('')
      : tagBadgeHtml('', '', colors);
    tip.innerHTML = '<div class="tag-tip-title">' + esc(title) + '</div><div class="tag-tip-badges">' + badges + '</div>';
    tip.classList.remove('hidden');
    var r = hostEl.getBoundingClientRect();
    var tr = tip.getBoundingClientRect();
    var left = Math.min(Math.max(6, r.left), Math.max(6, window.innerWidth - tr.width - 6));
    var top = r.bottom + 6;
    if (top + tr.height > window.innerHeight - 6) top = Math.max(6, r.top - tr.height - 6);
    tip.style.left = Math.round(left) + 'px';
    tip.style.top = Math.round(top) + 'px';
  }
  function commandById(id) {
    if (!S.state) return null;
    return (S.state.config.commands || []).find(function (c) { return c.id === id; }) || null;
  }
  function profileById(id) {
    if (!S.state) return null;
    return (S.state.config.uploadProfiles || []).find(function (p) { return p.id === id; }) || null;
  }
  function groupById(id) {
    if (!S.state) return null;
    return (S.state.config.deployGroups || []).find(function (g) { return g.id === id; }) || null;
  }
  function hostLabel(id) {
    var h = hostById(id);
    return h ? (h.username + '@' + h.ip + ':' + h.port) : ('主机 #' + id);
  }
  function hostTitle(h) {
    if (!h) return '（未知主机）';
    var base = h.username + '@' + h.ip + ':' + h.port;
    return h.description ? (base + ' (' + h.description + ')') : base;
  }
  function profilesOfHost(hostId) {
    return (S.state.config.uploadProfiles || []).filter(function (p) { return p.sshId === hostId; });
  }

  // ---------------------------------------------------------------------
  // RPC + incoming events
  // ---------------------------------------------------------------------

  function rpc(op, payload, timeoutMs) {
    return new Promise(function (resolve, reject) {
      if (!HAS_API) { reject({ message: '当前环境缺少 OpenIDEA 桥接接口（window.openidea）。', code: 'bridge' }); return; }
      var rid = ++S.seq;
      var timer = setTimeout(function () {
        if (S.pending.delete(rid)) reject({ message: '操作超时（' + op + '），请检查网络或重试。', code: 'timeout' });
      }, timeoutMs || 45000);
      S.pending.set(rid, {
        resolve: function (d) { clearTimeout(timer); resolve(d); },
        reject: function (e) { clearTimeout(timer); reject(e); }
      });
      try {
        api.postMessage(JSON.stringify(Object.assign({ op: op, rid: rid }, payload || {})));
      } catch (e) {
        clearTimeout(timer);
        S.pending.delete(rid);
        reject({ message: String(e), code: 'bridge' });
      }
    });
  }

  if (api.onMessage) {
    api.onMessage(function (text) {
      var msg;
      try { msg = JSON.parse(text); } catch (e) { return; }
      switch (msg.op) {
        case 'reply': {
          var p = S.pending.get(msg.id);
          if (!p) return;
          S.pending.delete(msg.id);
          if (msg.ok) p.resolve(msg.data);
          else p.reject(msg.error || { message: '未知错误', code: 'unknown' });
          break;
        }
        case 'job': onJobUpdate(msg.job); break;
        case 'job-lines': onJobLines(msg.jobId, msg.targetId, msg.lines || []); break;
        case 'job-done': onJobDone(msg); break;
        case 'run-configs': {
          if (S.state) {
            S.state.runConfigs = msg.runConfigs || [];
            if (S.tab === 'deploy') renderDeploy();
          }
          break;
        }
        case 'op-log': pushOpLog(msg.line); break;
        case 'settings-changed': {
          if (S.state) {
            if (msg.settings) S.state.settings = msg.settings;
            if ('effectiveTzOffset' in msg) S.state.effectiveTzOffset = msg.effectiveTzOffset;
            renderConsole();
            if (S.tab === 'sftp') renderSftp();
            else if (S.tab === 'deploy') renderDeploy();
          }
          break;
        }
        default: break;
      }
    });
  }

  function pushOpLog(line) {
    if (!line) return;
    S.opLog.push(line);
    if (S.opLog.length > 400) S.opLog.splice(0, S.opLog.length - 400);
    if (S.selectedJob === 0) renderConsoleLog(false);
  }

  // ---------------------------------------------------------------------
  // Toasts, modals, prompts
  // ---------------------------------------------------------------------

  function toast(text, kind, ms) {
    var box = $('#toasts');
    var t = document.createElement('div');
    t.className = 'toast ' + (kind || '');
    t.textContent = text;
    box.appendChild(t);
    while (box.children.length > 5) box.removeChild(box.firstChild);
    setTimeout(function () { if (t.parentNode) t.parentNode.removeChild(t); }, ms || (kind === 'error' ? 5200 : 3200));
  }

  var modalStack = [];
  function topModal() { return modalStack.length ? modalStack[modalStack.length - 1] : null; }

  function openModal(opts, modalKey) {
    var overlay = document.createElement('div');
    overlay.className = 'overlay';
    var box = document.createElement('div');
    box.className = 'modal ' + (opts.size || '');
    var head = document.createElement('div');
    head.className = 'modal-head';
    var titleEl = document.createElement('div');
    titleEl.className = 'm-title';
    titleEl.textContent = opts.title || '';
    var closeBtn = document.createElement('button');
    closeBtn.className = 'btn ghost icon small';
    closeBtn.textContent = '✕';
    closeBtn.title = '关闭';
    head.appendChild(titleEl);
    head.appendChild(closeBtn);
    var body = document.createElement('div');
    body.className = 'modal-body';
    var foot = document.createElement('div');
    foot.className = 'modal-foot';
    box.appendChild(head); box.appendChild(body); box.appendChild(foot);
    overlay.appendChild(box);
    var modal = {
      key: modalKey || opts.key || null,
      opts: opts,
      overlay: overlay, box: box, body: body, foot: foot, titleEl: titleEl,
      closed: false,
      rerender: null,
      close: function (result) {
        if (modal.closed) return;
        modal.closed = true;
        var idx = modalStack.indexOf(modal);
        if (idx >= 0) modalStack.splice(idx, 1);
        if (overlay.parentNode) overlay.parentNode.removeChild(overlay);
        if (opts.onClose) { try { opts.onClose(result); } catch (e) { /* ignore */ } }
      },
      setTitle: function (t) { titleEl.textContent = t; }
    };
    closeBtn.onclick = function () { modal.close(); };
    if (!opts.sticky) {
      overlay.addEventListener('mousedown', function (e) { if (e.target === overlay) modal.close(); });
    }
    modalStack.push(modal);
    $('#modal-root').appendChild(overlay);
    opts.render && opts.render(body, modal);
    if (opts.footer) opts.footer(foot, modal);
    else foot.classList.add('hidden');
    if (opts.focus !== false) {
      setTimeout(function () {
        if (modal.closed) return;
        var fi = body.querySelector('input:not([type=checkbox]):not([type=radio]):not([type=hidden]), textarea, select');
        if (fi) { try { fi.focus(); } catch (e) { /* ignore */ } }
      }, 30);
    }
    return modal;
  }

  function showOrUpdateModal(key, opts) {
    var existing = modalStack.find(function (m) { return m.key === key; });
    if (existing) {
      existing.body.innerHTML = '';
      existing.foot.innerHTML = '';
      existing.foot.classList.add('hidden');
      existing.opts = Object.assign({}, existing.opts, opts);
      if (opts.title) existing.titleEl.textContent = opts.title;
      opts.render && opts.render(existing.body, existing);
      if (opts.footer) { existing.foot.classList.remove('hidden'); opts.footer(existing.foot, existing); }
      return existing;
    }
    return openModal(opts, key);
  }

  document.addEventListener('keydown', function (e) {
    if (e.key === 'Escape' && !e.defaultPrevented && modalStack.length) {
      var m = modalStack[modalStack.length - 1];
      if (!m.opts.sticky) { e.preventDefault(); m.close(); }
    }
  });

  function confirmModal(title, message, okLabel, danger) {
    return new Promise(function (resolve) {
      var done = false;
      var m = openModal({
        title: title, size: 'narrow', focus: false,
        onClose: function () { if (!done) resolve(false); },
        render: function (body) {
          body.innerHTML = '<div class="confirm-text">' + esc(message) + '</div>';
        },
        footer: function (foot, mm) {
          var cancel = document.createElement('button');
          cancel.className = 'btn';
          cancel.textContent = '取消';
          cancel.onclick = function () { mm.close(); };
          var ok = document.createElement('button');
          ok.className = 'btn ' + (danger ? 'danger' : 'primary');
          ok.textContent = okLabel || '确定';
          ok.onclick = function () { done = true; resolve(true); mm.close(); };
          foot.appendChild(cancel); foot.appendChild(ok);
          setTimeout(function () { try { ok.focus(); } catch (e) { /* ignore */ } }, 30);
        }
      });
      return m;
    });
  }

  function promptModal(title, label, value, opts) {
    opts = opts || {};
    return new Promise(function (resolve) {
      var done = false;
      var inputEl = null;
      openModal({
        title: title, size: opts.size || 'narrow',
        onClose: function () { if (!done) resolve(null); },
        render: function (body) {
          var html = '';
          if (label) html += '<div class="field"><span class="lbl">' + esc(label) + '</span>';
          if (opts.multiline) {
            html += '<textarea id="prompt-input" rows="' + (opts.rows || 5) + '" placeholder="' + esc(opts.placeholder || '') + '">' + esc(value || '') + '</textarea>';
          } else {
            html += '<input id="prompt-input" type="' + (opts.inputType || 'text') + '" value="' + esc(value || '') + '" placeholder="' + esc(opts.placeholder || '') + '"' + (opts.min !== undefined ? ' min="' + opts.min + '"' : '') + (opts.max !== undefined ? ' max="' + opts.max + '"' : '') + '>';
          }
          if (label) html += '</div>';
          if (opts.hint) html += '<div class="hint">' + esc(opts.hint) + '</div>';
          if (opts.extraHtml) html += opts.extraHtml;
          body.innerHTML = html;
          inputEl = body.querySelector('#prompt-input');
          if (inputEl) {
            inputEl.addEventListener('keydown', function (e) {
              if (e.key === 'Enter' && !opts.multiline) { e.preventDefault(); submit(); }
            });
          }
        },
        footer: function (foot, mm) {
          var cancel = document.createElement('button');
          cancel.className = 'btn';
          cancel.textContent = '取消';
          cancel.onclick = function () { mm.close(); };
          var ok = document.createElement('button');
          ok.className = 'btn ' + (opts.danger ? 'danger' : 'primary');
          ok.textContent = opts.okLabel || '确定';
          ok.onclick = submit;
          foot.appendChild(cancel); foot.appendChild(ok);
          function submit() {
            if (!inputEl) { done = true; resolve(''); mm.close(); return; }
            var v = inputEl.value;
            if (opts.validate) {
              var problem = opts.validate(v);
              if (problem) { toast(problem, 'warn'); return; }
            }
            done = true;
            resolve(v);
            mm.close();
          }
          setTimeout(function () { try { ok.focus(); } catch (e) { /* ignore */ } }, 30);
        }
      });
    });
  }

  // ---------------------------------------------------------------------
  // Errors + authentication prompts
  // ---------------------------------------------------------------------

  async function promptAuth(auth, message) {
    var host = hostById(auth.hostId);
    if (auth.kind === 'password') {
      var pw = await promptModal('输入会话密码', (auth.host || hostLabel(auth.hostId)) + ' — SSH 密码', '', {
        inputType: 'password', okLabel: '使用此密码',
        hint: message + ' 密码只保存在本次会话的内存中，不会写入磁盘。' + (S.state.savePasswordSupported ? '如需长期保存，请在编辑主机时勾选“记住密码”（DPAPI 加密保存）。' : ''),
        validate: function (v) { return v ? '' : '请输入密码。'; }
      });
      if (pw === null) return false;
      await rpc('set-secret', { hostId: auth.hostId, password: pw });
      return true;
    }
    if (auth.kind === 'key') {
      var edit = await confirmModal('私钥路径未配置', message + '\n\n是否现在编辑主机并填写私钥路径？', '编辑主机', false);
      if (edit) {
        var h = hostById(auth.hostId);
        if (h) openHostEditor(h);
      }
      return false;
    }
    if (auth.kind === 'sshpass' || auth.kind === 'multiple_passwords') {
      var open = await confirmModal('需要交互式输入密码', message + '\n\n是否改为打开交互式终端，在终端中手动输入密码？', '打开终端', false);
      if (open) {
        try {
          await rpc('terminal', { hostId: auth.hostId });
          toast('已打开终端，请在终端中输入密码', 'success');
        } catch (e) { showError(e); }
      }
      return false;
    }
    return false;
  }

  function showError(err) {
    if (!err) return;
    if (err.cancelled) return;
    if (err.code === 'auth' && err.auth) {
      promptAuth(err.auth, err.message).catch(function () { toast(err.message, 'error'); });
      return;
    }
    if (err.code === 'denied') {
      var m = openModal({
        title: '缺少权限', size: 'narrow', focus: false,
        render: function (body) {
          body.innerHTML = '<div class="hint-box warn">' + esc(err.message) + '</div>' +
            (err.missingCapability ? '<div class="small muted">缺少的能力：<span class="mono">' + esc(err.missingCapability) + '</span></div>' : '');
        },
        footer: function (foot, mm) {
          var close = document.createElement('button');
          close.className = 'btn'; close.textContent = '关闭'; close.onclick = function () { mm.close(); };
          var openBtn = document.createElement('button');
          openBtn.className = 'btn primary'; openBtn.textContent = '打开权限设置';
          openBtn.onclick = function () { rpc('open-permissions', {}).catch(function () {}); mm.close(); };
          foot.appendChild(close); foot.appendChild(openBtn);
        }
      });
      return m;
    }
    toast(err.message || ('操作失败（' + (err.code || 'unknown') + '）'), 'error');
  }

  // Runs an operation; when it fails with an auth prompt, asks for the
  // credential once and retries.
  async function withAuth(run) {
    try {
      return await run();
    } catch (err) {
      if (err && err.code === 'auth' && err.auth) {
        var ok = false;
        try { ok = await promptAuth(err.auth, err.message); } catch (e) { ok = false; }
        if (ok) return await run();
        var cancelled = { cancelled: true, message: '已取消', code: 'cancelled' };
        throw cancelled;
      }
      throw err;
    }
  }

  async function safe(op, payload, timeoutMs) {
    try {
      return await rpc(op, payload, timeoutMs);
    } catch (err) {
      showError(err);
      return undefined;
    }
  }

  // Mutating call: applies the returned state snapshot automatically.
  async function mutate(op, payload, timeoutMs) {
    var data = await rpc(op, payload, timeoutMs);
    if (data && data.state && data.state.config) applyState(data.state);
    else if (data && data.config) applyState(data);
    return data;
  }

  // ---------------------------------------------------------------------
  // State application, tabs, pending actions
  // ---------------------------------------------------------------------

  function applyState(st) {
    if (!st) return;
    S.state = st;
    if (Array.isArray(st.opLog)) S.opLog = st.opLog.slice();
    if (!S.sftp.historyInit) {
      S.sftp.historyInit = true;
      S.sftp.remoteHistory = Array.isArray(st.ui && st.ui.remoteHistory) ? st.ui.remoteHistory.slice() : [];
      S.sftp.localHistory = Array.isArray(st.ui && st.ui.localHistory) ? st.ui.localHistory.slice() : [];
    }
    if (!S.sftp.splitInit && st.ui) {
      S.sftp.splitInit = true;
      var sr = st.ui.sftpSplitRatio;
      S.sftp.splitRatio = (typeof sr === 'number' && isFinite(sr)) ? Math.max(0.15, Math.min(0.85, sr)) : null;
    }
    if (!S.sftp.hostRatioInit && st.ui) {
      S.sftp.hostRatioInit = true;
      var hr = st.ui.sftpHostRatio;
      S.sftp.hostRatio = (typeof hr === 'number' && isFinite(hr)) ? Math.max(0.15, Math.min(0.85, hr)) : null;
    }
    if (!S.sftp.consoleInit && st.ui) {
      S.sftp.consoleInit = true;
      var ch = st.ui.consoleHeight;
      S.sftp.consoleH = (typeof ch === 'number' && isFinite(ch) && ch > 0) ? consoleClampHeight(ch) : null;
    }
    if (Array.isArray(st.jobs)) {
      st.jobs.forEach(function (j) {
        if (!S.jobs.has(j.id)) S.jobOrder.unshift(j.id);
        S.jobs.set(j.id, Object.assign({}, S.jobs.get(j.id) || {}, j));
      });
    }
    var ver = $('#version');
    if (ver) ver.textContent = 'v' + (st.version || '');
    var badge = $('#sshpass-badge');
    if (badge) {
      if (st.sshpass) { badge.textContent = 'sshpass 可用'; badge.className = 'badge ok'; badge.title = '密码/口令通过 sshpass 自动输入'; }
      else if (st.askpass) { badge.textContent = 'askpass 可用'; badge.className = 'badge ok'; badge.title = '密码/口令通过 Windows OpenSSH 内置 askpass 自动输入（含打开终端时），无需 sshpass'; }
      else { badge.textContent = '未检测到 sshpass'; badge.className = 'badge warn'; badge.title = '密码主机无法自动执行：请使用私钥认证，或打开交互式终端手动输入密码'; }
    }
    updateTabCounts();
    renderCurrentTab();
    renderConsole();
  }

  function updateTabCounts() {
    if (!S.state) return;
    var cfg = S.state.config;
    var ch = $('#count-hosts'); if (ch) ch.textContent = '(' + (cfg.sshServers || []).length + ')';
    var cg = $('#count-groups'); if (cg) cg.textContent = '(' + (cfg.deployGroups || []).length + ')';
  }

  function historyLimit() {
    var n = S.state && S.state.settings ? S.state.settings.historyPathSize : 10;
    n = parseInt(n, 10);
    return isNaN(n) ? 10 : Math.max(0, Math.min(100, n));
  }

  function rememberPath(kind, path) {
    path = (path || '').trim();
    var limit = historyLimit();
    var key = kind === 'remote' ? 'remoteHistory' : 'localHistory';
    var list = (S.sftp[key] || []).filter(function (p) { return p !== path; });
    if (path && limit > 0) list.unshift(path);
    S.sftp[key] = list.slice(0, limit);
  }

  function persistUi(partial) {
    if (!S.state) return;
    var next = Object.assign({}, S.state.ui || {}, partial);
    next.remoteHistory = S.sftp.remoteHistory.slice();
    next.localHistory = S.sftp.localHistory.slice();
    S.state.ui = next;
    rpc('save-ui', { prefs: next }).catch(function () {});
  }

  function setTab(tab, silent) {
    if (!tab) tab = 'hosts';
    S.tab = tab;
    $$('#tabs .tab').forEach(function (b) { b.classList.toggle('active', b.getAttribute('data-tab') === tab); });
    $$('#main .tab-panel').forEach(function (p) { p.classList.toggle('hidden', p.id !== 'tab-' + tab); });
    renderCurrentTab();
    // Entering the SFTP tab loads the local pane only (no remote connection
    // until the user clicks "连接").
    if (tab === 'sftp' && S.state && S.sftp.local && !S.sftp.local.loaded && !S.sftp.local.loading) {
      sftpLocalLoad((S.state.ui && S.state.ui.localDir) || S.state.projectRoot || '');
    }
    if (!silent) persistUi({ tab: tab });
  }

  function renderCurrentTab() {
    if (!S.state) return;
    switch (S.tab) {
      case 'hosts': renderHosts(); break;
      case 'deploy': renderDeploy(); break;
      case 'sftp': renderSftp(); break;
      case 'hot': renderHot(); break;
      default: break;
    }
  }

  async function handlePending(pending) {
    if (!pending) return;
    await rpc('consume-pending', {}).catch(function () {});
    if (pending === 'new-host') openHostEditor(null);
    else if (pending === 'import') openImportModal();
    else if (pending === 'export') openExportModal();
    else if (pending === 'clean') openCleanModal();
  }

  // ---------------------------------------------------------------------
  // Hosts tab
  // ---------------------------------------------------------------------

  function hostRowHtml(h) {
    var selected = S.state.ui && S.state.ui.selectedHost === h.id;
    var proxy = h.proxy ? hostById(h.proxy) : null;
    return '<div class="card host-row clickable' + (selected ? ' selected' : '') + '" data-act="select-host" data-id="' + h.id + '" data-dbl="host">' +
      // Row 1: address + proxy + auth badge pinned to the right (never competes
      // with tags, so its position and the card height stay consistent).
      '<div class="card-head host-head">' +
        '<span class="mono card-title host-addr">' + esc(h.username + '@' + h.ip + ':' + h.port) + '</span>' +
        (proxy ? '<span class="badge host-proxy" title="通过 ' + esc(proxy.username + '@' + proxy.ip) + ' 代理">⇢ ' + esc(proxy.ip) + '</span>' : '') +
        (h.authType === 2 ? '<span class="badge host-auth" title="私钥认证">🔑 密钥</span>' : '<span class="badge host-auth" title="密码认证">密码</span>') +
      '</div>' +
      // Row 2: tags own the full width of their own line (overflow folds to +N).
      '<div class="host-tag-row">' + tagBadgesHtml(h.tags) + '</div>' +
      '<div class="card-sub">' + esc(h.description || '（无描述）') + '</div>' +
      '<div class="card-actions">' +
        '<button class="btn small primary" data-act="upload-picker" data-id="' + h.id + '" title="选择上传配置并上传">上传</button>' +
        '<button class="btn small" data-act="command-picker" data-id="' + h.id + '" title="查看并执行命令">命令</button>' +
        '<button class="btn small" data-act="terminal" data-id="' + h.id + '" title="打开交互式终端">终端</button>' +
        '<button class="btn small" data-act="open-sftp" data-id="' + h.id + '" title="打开 SFTP">SFTP</button>' +
        '<button class="btn small" data-act="host-menu" data-id="' + h.id + '" title="更多操作">⋯</button>' +
      '</div>' +
    '</div>';
  }

  function renderHosts() {
    tagTipHide();
    var root = $('#tab-hosts');
    if (!root) return;
    var cfg = S.state.config;
    var tags = cfg.serverTags || [];
    var hosts = cfg.sshServers || [];
    var f = S.hostFilter;
    if (f.tag && f.tag !== UNTAGGED_FILTER && tags.indexOf(f.tag) < 0) f.tag = '';
    var q = (f.search || '').trim().toLowerCase();
    var list = hosts.filter(function (h) {
      var hts = hostTagsOf(h);
      if (f.tag === UNTAGGED_FILTER) { if (hts.length) return false; }
      else if (f.tag && hts.indexOf(f.tag) < 0) return false;
      if (!q) return true;
      return (h.ip + ' ' + h.username + ' ' + (h.description || '') + ' ' + hts.join(' ') + ' ' + (hts.length ? '' : untaggedLabel())).toLowerCase().indexOf(q) >= 0;
    });
    var untaggedCount = hosts.filter(function (h) { return !hostTagsOf(h).length; }).length;
    // Tag filter: fixed-width trigger + bounded, scrollable panel (a native
    // <select> would grow as wide as the longest tag name and overflow the panel).
    var tagCounts = {};
    tags.forEach(function (t) {
      tagCounts[t] = hosts.filter(function (h) { return hostTagsOf(h).indexOf(t) >= 0; }).length;
    });
    function filterItemHtml(val, label, count, color) {
      var on = (f.tag || '') === val;
      return '<button type="button" class="tag-filter-item' + (on ? ' selected' : '') + '" role="option" aria-selected="' + (on ? 'true' : 'false') + '" data-act="host-tag-filter-pick" data-tag="' + esc(val) + '">' +
        '<span class="tag-filter-check"></span>' +
        '<span class="tag-dot" style="background:' + color + '"></span>' +
        '<span class="tag-filter-name">' + esc(label) + '</span>' +
        '<span class="tag-filter-count">(' + count + ')</span></button>';
    }
    var curVal = f.tag || '';
    var curLabel = L('全部标签', 'All labels');
    var curColor = 'var(--fg-faint)';
    var curCount = hosts.length;
    if (curVal === UNTAGGED_FILTER) {
      curLabel = untaggedLabel(); curColor = UNTAGGED_COLOR; curCount = untaggedCount;
    } else if (curVal) {
      curLabel = curVal; curColor = tagColorOf(curVal); curCount = tagCounts[curVal] || 0;
    }
    var filterMenuHtml = filterItemHtml('', L('全部标签', 'All labels'), hosts.length, 'var(--fg-faint)') +
      tags.map(function (t) {
        return filterItemHtml(t, t, tagCounts[t] || 0, tagColorOf(t));
      }).join('') +
      filterItemHtml(UNTAGGED_FILTER, untaggedLabel(), untaggedCount, UNTAGGED_COLOR);
    var html = '<div class="toolbar">' +
      '<div class="tag-filter" id="host-tag-filter">' +
        '<button type="button" class="tag-filter-btn" data-act="host-tag-filter-toggle" aria-haspopup="listbox" aria-expanded="false" title="按标签筛选">' +
          '<span class="tag-dot" style="background:' + curColor + '"></span>' +
          '<span class="tag-filter-text">' + esc(curLabel) + '</span>' +
          '<span class="tag-filter-count">(' + curCount + ')</span>' +
          '<span class="tag-filter-caret">' + SFTP_SVGS.chevronDown + '</span>' +
        '</button>' +
        '<div class="tag-filter-menu hidden" role="listbox" aria-label="按标签筛选">' + filterMenuHtml + '</div>' +
      '</div>' +
      '<input type="search" class="grow" data-input="host-search" placeholder="搜索 IP / 用户名 / 描述" value="' + esc(f.search) + '">' +
      '<button class="btn small" data-act="tags-manage" title="管理标签">标签…</button>' +
      '<button class="btn small primary" data-act="new-host">＋ 主机</button>' +
    '</div>';
    if (!hosts.length) {
      html += '<div class="empty"><div class="big">🖥️</div><div>还没有配置任何主机</div>' +
        '<p>添加一台 SSH 主机后，就可以创建命令、上传配置并部署到服务器。</p>' +
        '<button class="btn primary" data-act="new-host">＋ 添加主机</button>' +
        ' <button class="btn" data-act="import-open">导入配置</button></div>';
    } else if (!list.length) {
      html += '<div class="empty">没有符合筛选条件的主机。<br><button class="btn small mt8" data-act="host-filter-clear">清除筛选</button></div>';
    } else {
      html += list.map(hostRowHtml).join('');
    }
    root.innerHTML = html;
    layoutTagStacks(root);
    var fwrap = $('#host-tag-filter', root);
    if (fwrap) {
      var fbtn = fwrap.querySelector('.tag-filter-btn');
      var fmenu = fwrap.querySelector('.tag-filter-menu');
      var filterItems = function () { return $$('.tag-filter-item', fmenu); };
      var closeFilter = function (refocus) {
        fmenu.classList.add('hidden');
        fbtn.setAttribute('aria-expanded', 'false');
        if (refocus) { try { fbtn.focus(); } catch (e) { /* ignore */ } }
      };
      var openFilter = function (focusItem) {
        fmenu.classList.remove('hidden');
        fbtn.setAttribute('aria-expanded', 'true');
        if (focusItem) {
          var sel = fmenu.querySelector('.tag-filter-item.selected') || fmenu.querySelector('.tag-filter-item');
          if (sel) {
            try { sel.focus(); } catch (e) { /* ignore */ }
            if (sel.scrollIntoView) sel.scrollIntoView({ block: 'nearest' });
          }
        }
      };
      fbtn.addEventListener('keydown', function (ev) {
        if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
          ev.preventDefault();
          openFilter(true);
        } else if (ev.key === 'Escape') {
          closeFilter(false);
        }
      });
      fmenu.addEventListener('keydown', function (ev) {
        var items = filterItems();
        var idx = items.indexOf(document.activeElement);
        if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
          ev.preventDefault();
          if (!items.length) return;
          var next = ev.key === 'ArrowDown'
            ? (idx < 0 ? 0 : (idx + 1) % items.length)
            : (idx <= 0 ? items.length - 1 : idx - 1);
          items[next].focus();
          if (items[next].scrollIntoView) items[next].scrollIntoView({ block: 'nearest' });
        } else if (ev.key === 'Escape') {
          ev.preventDefault();
          closeFilter(true);
        }
      });
    }
  }

  function openHostMenu(hostId) {
    var h = hostById(hostId);
    if (!h) return;
    var pwdCached = (S.state.passwordHosts || []).indexOf(h.id) >= 0;
    var ppCached = (S.state.passphraseHosts || []).indexOf(h.id) >= 0;
    var pwdSaved = (S.state.savedPasswordHosts || []).indexOf(h.id) >= 0;
    var ppSaved = (S.state.savedPassphraseHosts || []).indexOf(h.id) >= 0;
    var hasSecret = pwdCached || ppCached || pwdSaved || ppSaved;
    showOrUpdateModal('host-menu', {
      title: '主机操作 — ' + h.username + '@' + h.ip,
      size: 'narrow', focus: false,
      render: function (body) {
        body.innerHTML = '<div class="action-list">' +
          '<button class="btn" data-act="host-edit" data-id="' + h.id + '">✎ 编辑主机属性</button>' +
          '<button class="btn" data-act="command-picker" data-id="' + h.id + '">≡ 管理 / 执行命令</button>' +
          '<button class="btn" data-act="upload-picker" data-id="' + h.id + '">⇧ 上传配置</button>' +
          '<button class="btn" data-act="open-sftp" data-id="' + h.id + '">🗂 打开 SFTP</button>' +
          '<button class="btn" data-act="terminal" data-id="' + h.id + '">▶ 打开终端</button>' +
          '<button class="btn" data-act="hot-open-host" data-id="' + h.id + '">♨ 打开热更新</button>' +
          '<button class="btn" data-act="host-test" data-id="' + h.id + '">⟲ 测试连接</button>' +
          (hasSecret ? '<button class="btn" data-act="host-clear-secret" data-id="' + h.id + '">⌫ 清除密码 / 口令（会话与已保存）</button>' : '') +
          '<button class="btn danger" data-act="host-delete" data-id="' + h.id + '">🗑 删除主机</button>' +
        '</div><div class="hint mt8 small muted">删除主机会同时删除它的命令和上传配置，并从部署分组中移除相关条目。</div>';
      }
    });
  }

  // Tags selected in the open host editor (GitHub Labels style: multiple
  // tags per host, none = 无标签 / Untagged). A new host starts untagged.
  var hostEditorTags = [];

  function hostEditorTagRefresh(focusInput) {
    var body = topModal() && topModal().body;
    if (!body) return;
    var chips = $('#he-tag-chips', body);
    var input = $('#he-tag', body);
    var menu = $('#he-tag-menu', body);
    if (!chips || !input || !menu) return;
    var colors = (S.state.config && S.state.config.tagColors) || {};
    chips.classList.toggle('empty', hostEditorTags.length === 0);
    chips.innerHTML = hostEditorTags.map(function (t) {
      return '<span class="badge tag tag-chip" style="' + tagBadgeStyle(t) + '" title="' + esc(t) + '">' +
        '<span class="tag-chip-text">' + esc(t) + '</span>' +
        '<button type="button" class="tag-chip-x" data-act="he-tag-unpick" data-tag="' + esc(t) + '" title="移除标签" aria-label="移除标签 ' + esc(t) + '">×</button></span>';
    }).join('') +
      '<button type="button" class="badge tag tag-chip-more tag-hidden" data-act="he-tag-toggle" title="' +
        esc(L('查看全部已选标签', 'Show all selected labels')) + '" aria-label="' +
        esc(L('还有更多已选标签', 'More selected labels')) + '">+0</button>';
    if (hostEditorTags.length) {
      chips.setAttribute('data-tags', JSON.stringify(hostEditorTags));
      chips.setAttribute('data-colors', JSON.stringify(colors));
    } else {
      chips.removeAttribute('data-tags');
      chips.removeAttribute('data-colors');
    }
    input.placeholder = hostEditorTags.length ? '添加标签…' : untaggedLabel();
    var filter = input.value.trim();
    var all = (S.state.config.serverTags || []).slice();
    hostEditorTags.forEach(function (t) { if (all.indexOf(t) < 0) all.push(t); });
    var html = '';
    var lower = filter.toLowerCase();
    var matches = all.filter(function (t) { return !filter || t.toLowerCase().indexOf(lower) >= 0; });
    matches.forEach(function (t) {
      var on = hostEditorTags.indexOf(t) >= 0;
      html += '<button type="button" class="tag-combo-item' + (on ? ' selected' : '') + '" role="option" aria-selected="' + (on ? 'true' : 'false') + '" data-act="he-tag-pick" data-tag="' + esc(t) + '" title="' + esc(t) + '">' +
        '<span class="tag-dot" style="background:' + tagColorOf(t) + '"></span><span class="tag-option-name">' + esc(t) + '</span></button>';
    });
    if (!filter && !all.length) {
      html += '<div class="tag-combo-empty small muted">' + esc(L('还没有标签，输入名称后按回车创建', 'No labels yet — type a name and press Enter to create')) + '</div>';
    }
    if (filter && all.indexOf(filter) < 0) {
      if (isReservedTagName(filter)) {
        html += '<div class="tag-combo-empty small muted">“' + esc(filter) + '”' + L('是系统保留名称', 'is a reserved name') + '</div>';
      } else {
        html += '<button type="button" class="tag-combo-item create" role="option" aria-selected="false" data-act="he-tag-create" data-tag="' + esc(filter) + '" title="' + L('创建标签 ', 'Create label ') + esc(filter) + '"><span class="tag-option-name">' + L('创建标签“', 'Create label “') + esc(filter) + '”</span></button>';
      }
    }
    menu.innerHTML = html;
    layoutHostEditorChips(body);
    if (focusInput) { try { input.focus(); } catch (e) { /* ignore */ } }
  }

  function hostEditorToggleTag(tag) {
    tag = tag || '';
    if (!tag) {
      hostEditorTags = [];
    } else {
      var i = hostEditorTags.indexOf(tag);
      if (i >= 0) hostEditorTags.splice(i, 1); else hostEditorTags.push(tag);
    }
    var input = $('#he-tag');
    if (input) input.value = '';
    hostEditorTagRefresh(true);
  }

  function hostEditorCreateTag(tag) {
    tag = String(tag || '').trim();
    if (!tag || isReservedTagName(tag)) return false;
    if (hostEditorTags.indexOf(tag) < 0) hostEditorTags.push(tag);
    var input = $('#he-tag');
    if (input) input.value = '';
    hostEditorTagRefresh(true);
    return true;
  }

  // Proxy host picker in the host editor: address + a single-line tag badge
  // group (overflow folds into +N, hover bubble shows every tag). Native
  // <select> options cannot render colored badges, so this uses a custom
  // combobox backed by the hidden #he-proxy input (value = host id or '').
  function hostPickerFaceHtml(hostId) {
    var host = hostId ? hostById(hostId) : null;
    if (!host) {
      return '<span class="host-picker-addr">' + esc(L('（直接连接）', '(Direct connection)')) + '</span>';
    }
    return '<span class="mono host-picker-addr" data-full="' + esc(hostTitle(host)) + '">' + esc(host.username + '@' + host.ip + ':' + host.port) + '</span>' +
      '<span class="host-picker-tags">' + tagBadgesHtml(host.tags) + '</span>';
  }
  function hostPickerMenuHtml(hosts, curId) {
    var html = '<button type="button" class="host-picker-item' + (!curId ? ' selected' : '') + '" role="option" aria-selected="' + (!curId ? 'true' : 'false') + '" data-act="he-proxy-pick" data-id="0">' +
      '<span class="host-picker-check"></span>' +
      '<span class="host-picker-addr">' + esc(L('（直接连接）', '(Direct connection)')) + '</span></button>';
    hosts.forEach(function (s) {
      var on = curId === s.id;
      html += '<button type="button" class="host-picker-item' + (on ? ' selected' : '') + '" role="option" aria-selected="' + (on ? 'true' : 'false') + '" data-act="he-proxy-pick" data-id="' + s.id + '">' +
        '<span class="host-picker-check"></span>' +
        '<span class="mono host-picker-addr" data-full="' + esc(hostTitle(s)) + '">' + esc(s.username + '@' + s.ip + ':' + s.port) + '</span>' +
        '<span class="host-picker-tags">' + tagBadgesHtml(s.tags) + '</span></button>';
    });
    if (!hosts.length) html += '<div class="tag-combo-empty small muted">' + esc(L('没有其他主机可作代理', 'No other hosts available as proxy')) + '</div>';
    return html;
  }
  // Only show the native tooltip on an address when it is actually truncated,
  // so hovering an option never spawns a browser-black tooltip with the full
  // tag list (tags use the themed #tag-tip bubble instead).
  function syncHostPickerTitles(root) {
    var list = (root || document).querySelectorAll('.host-picker-addr[data-full]');
    for (var i = 0; i < list.length; i++) {
      var el = list[i];
      if (el.scrollWidth > el.clientWidth + 0.5) el.setAttribute('title', el.getAttribute('data-full'));
      else el.removeAttribute('title');
    }
  }

  function openHostEditor(host) {
    var isNew = !host;
    var cfg = S.state.config;
    var h = host ? JSON.parse(JSON.stringify(host)) : {
      id: 0, uid: '', ip: '', port: 22, username: '', tags: [],
      description: '', proxy: null, authType: 1, pemPrivateKey: '', successCommandExitCode: 0
    };
    hostEditorTags = hostTagsOf(h).slice();
    var pwdCached = !isNew && (S.state.passwordHosts || []).indexOf(h.id) >= 0;
    var ppCached = !isNew && (S.state.passphraseHosts || []).indexOf(h.id) >= 0;
    var pwdSaved = !isNew && (S.state.savedPasswordHosts || []).indexOf(h.id) >= 0;
    var ppSaved = !isNew && (S.state.savedPassphraseHosts || []).indexOf(h.id) >= 0;
    var canRemember = !!S.state.savePasswordSupported;
    var rememberDefault = canRemember && (pwdSaved || ppSaved);
    var pwdPlaceholder = pwdSaved ? '已保存密码（DPAPI 加密，留空保持不变）' : (pwdCached ? '已缓存会话密码（留空则保持不变）' : '输入密码');
    var ppPlaceholder = ppSaved ? '已保存口令（DPAPI 加密，留空保持不变）' : (ppCached ? '已缓存口令（留空则保持不变）' : '如果私钥有口令，可在此输入');
    var autoHint = S.state.askpass
      ? '自动执行与打开终端都通过 OpenSSH 内置 askpass 自动输入密码（需已输入或记住密码），无需 sshpass。'
      : '自动执行需要本机安装 sshpass 并授予 process:sshpass 权限；否则可改用私钥，或在终端里手动输入密码。';
    var saveHint = canRemember
      ? '密码不会明文写入配置：默认只在本次会话内存中；勾选下方“记住密码”后使用 Windows DPAPI 加密保存在本机（仅当前 Windows 用户可解密）。'
      : '密码不会保存到磁盘，仅保存在本次会话内存中（当前环境不支持“记住密码”，如需免密请使用私钥认证）。';
    showOrUpdateModal('host-editor', {
      title: isNew ? '新增主机' : ('编辑主机 — ' + h.username + '@' + h.ip),
      size: '',
      render: function (body) {
        var proxyHosts = (cfg.sshServers || []).filter(function (s) { return s.id !== h.id; });
        var initialProxyId = (h.proxy && proxyHosts.some(function (s) { return s.id === h.proxy; })) ? h.proxy : 0;
        body.innerHTML =
          '<div class="field"><span class="lbl">描述 / 名称</span><input id="he-desc" type="text" value="' + esc(h.description) + '" placeholder="例如：生产环境订单服务"></div>' +
          '<div class="grid2">' +
            '<div class="field"><span class="lbl">地址（IP 或域名）*</span><input id="he-ip" type="text" value="' + esc(h.ip) + '" placeholder="192.168.1.10 或 prod.example.com"></div>' +
            '<div class="field"><span class="lbl">端口</span><input id="he-port" type="number" min="1" max="65535" value="' + esc(h.port || 22) + '"></div>' +
          '</div>' +
          '<div class="grid2">' +
            '<div class="field"><span class="lbl">用户名 *</span><input id="he-user" type="text" value="' + esc(h.username) + '" placeholder="root"></div>' +
            '<div class="field"><span class="lbl">标签</span><div class="tag-combo tag-multi" id="he-tag-combo">' +
              '<div class="tag-multi-box" id="he-tag-box">' +
                '<span class="tag-multi-chips" id="he-tag-chips"></span>' +
                '<input id="he-tag" type="text" autocomplete="off" role="combobox" aria-expanded="false" aria-controls="he-tag-menu" aria-autocomplete="list" placeholder="' + esc(untaggedLabel()) + '">' +
                '<button type="button" class="tag-combo-btn" data-act="he-tag-toggle" tabindex="-1" title="选择标签" aria-label="选择标签">' + SFTP_SVGS.chevronDown + '</button>' +
              '</div>' +
              '<div class="tag-combo-menu hidden" id="he-tag-menu" role="listbox" aria-multiselectable="true" aria-label="标签列表"></div>' +
            '</div></div>' +
          '</div>' +
          '<div class="field"><span class="lbl">认证方式</span>' +
            '<div class="row wrap">' +
              '<label class="check-line"><input type="radio" name="he-auth" value="1"' + (h.authType !== 2 ? ' checked' : '') + '> 密码</label>' +
              '<label class="check-line"><input type="radio" name="he-auth" value="2"' + (h.authType === 2 ? ' checked' : '') + '> 私钥</label>' +
            '</div>' +
          '</div>' +
          '<div id="he-password-box" class="' + (h.authType === 2 ? 'hidden' : '') + '">' +
            '<div class="field"><span class="lbl">SSH 密码</span><div class="field-row">' +
              '<input id="he-password" type="password" autocomplete="off" placeholder="' + pwdPlaceholder + '">' +
              ((pwdCached || pwdSaved) ? '<button class="btn small" data-act="host-clear-secret" data-id="' + h.id + '">清除</button>' : '') +
            '</div><span class="hint">' + saveHint + ' ' + autoHint + '</span></div>' +
          '</div>' +
          '<div id="he-key-box" class="' + (h.authType === 2 ? '' : 'hidden') + '">' +
            '<div class="field"><span class="lbl">私钥文件路径 *</span><div class="field-row">' +
              '<input id="he-key" type="text" value="' + esc(h.pemPrivateKey) + '" placeholder="~/.ssh/id_rsa 或 C:\\Users\\me\\.ssh\\id_rsa">' +
              '<button class="btn small" data-act="he-browse-key">浏览…</button>' +
            '</div><span class="hint">使用 ssh-agent 中已加载的密钥时，路径可以留空（仅在改为私钥认证且不需要 -i 参数时）。</span></div>' +
            '<div class="field"><span class="lbl">私钥口令（可选）</span><div class="field-row">' +
              '<input id="he-passphrase" type="password" autocomplete="off" placeholder="' + ppPlaceholder + '">' +
              ((ppCached || ppSaved) ? '<button class="btn small" data-act="host-clear-secret" data-id="' + h.id + '">清除</button>' : '') +
            '</div><span class="hint">' + (canRemember ? '口令默认只在本次会话内存中；勾选下方“记住密码”后同样使用 DPAPI 加密保存。' : '口令仅保存在本次会话内存中。') + ' ' + autoHint + '</span></div>' +
          '</div>' +
          (canRemember ? '<div class="field"><label class="check-line"><input type="checkbox" id="he-remember"' + (rememberDefault ? ' checked' : '') + '> 记住密码 / 私钥口令（Windows DPAPI 加密保存）</label><span class="hint">勾选后凭据加密保存在本机，仅当前 Windows 用户可解密，不会随配置导出；取消勾选并保存会清除本机已保存的凭据。</span></div>' : '') +
          '<div class="grid2">' +
            '<div class="field"><span class="lbl">代理主机（Proxy）</span>' +
              '<div class="tag-combo host-picker" id="he-proxy-combo">' +
                '<input type="hidden" id="he-proxy" value="' + (initialProxyId ? String(initialProxyId) : '') + '">' +
                '<button type="button" class="host-picker-btn" id="he-proxy-btn" data-act="he-proxy-toggle" aria-haspopup="listbox" aria-expanded="false" title="选择代理主机">' +
                  '<span class="host-picker-face" id="he-proxy-face">' + hostPickerFaceHtml(initialProxyId) + '</span>' +
                  '<span class="host-picker-caret" aria-hidden="true">' + SFTP_SVGS.chevronDown + '</span>' +
                '</button>' +
                '<div class="tag-combo-menu host-picker-menu hidden" id="he-proxy-menu" role="listbox" aria-label="选择代理主机">' + hostPickerMenuHtml(proxyHosts, initialProxyId) + '</div>' +
              '</div>' +
              '<span class="hint">通过另一台已配置的主机作为跳板连接。</span></div>' +
            '<div class="field"><span class="lbl">命令成功退出码</span><input id="he-exit" type="number" value="' + esc(h.successCommandExitCode === undefined || h.successCommandExitCode === null ? 0 : h.successCommandExitCode) + '"><span class="hint">退出码等于该值才算成功：默认 0（即退出码 0 视为成功）；填写其他值时，只有等于该值的退出码视为成功，其余均视为失败。</span></div>' +
          '</div>';
        $$('input[name="he-auth"]', body).forEach(function (r) {
          r.addEventListener('change', function () {
            var isKey = body.querySelector('input[name="he-auth"]:checked').value === '2';
            $('#he-password-box', body).classList.toggle('hidden', isKey);
            $('#he-key-box', body).classList.toggle('hidden', !isKey);
          });
        });
        // Multi-tag combobox (GitHub Labels style): selected tags are shown as
        // colored chips, the menu lists every configured tag with a checkmark
        // (plus 无标签 to clear all) and lets the user create a new tag by
        // typing a name and pressing Enter.
        var tagInput = $('#he-tag', body);
        var tagMenu = $('#he-tag-menu', body);
        function setTagMenuOpen(open) {
          if (!tagMenu || !tagInput) return;
          if (open) hostEditorTagRefresh();
          tagMenu.classList.toggle('hidden', !open);
          tagInput.setAttribute('aria-expanded', open ? 'true' : 'false');
        }
        if (tagInput && tagMenu) {
          hostEditorTagRefresh();
          var tagBox = $('#he-tag-box', body);
          if (tagBox) tagBox.addEventListener('click', function (ev) {
            if (ev.target === tagBox || ev.target.id === 'he-tag-chips') {
              setTagMenuOpen(true);
              try { tagInput.focus(); } catch (e) { /* ignore */ }
            }
          });
          tagInput.addEventListener('focus', function () { setTagMenuOpen(true); });
          tagInput.addEventListener('click', function () { setTagMenuOpen(true); });
          tagInput.addEventListener('input', function () { setTagMenuOpen(true); });
          tagInput.addEventListener('keydown', function (ev) {
            if (ev.key === 'Escape') {
              if (!tagMenu.classList.contains('hidden')) { ev.preventDefault(); setTagMenuOpen(false); }
              return;
            }
            if (ev.key === 'Backspace' && !tagInput.value && hostEditorTags.length) {
              hostEditorTags.pop();
              hostEditorTagRefresh(true);
              return;
            }
            if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
              ev.preventDefault();
              if (tagMenu.classList.contains('hidden')) setTagMenuOpen(true);
              var items = $$('.tag-combo-item', tagMenu);
              if (!items.length) return;
              var idx = -1;
              items.forEach(function (it, i) { if (it.classList.contains('active')) idx = i; });
              var next = ev.key === 'ArrowDown'
                ? (idx < 0 ? 0 : (idx + 1) % items.length)
                : (idx <= 0 ? items.length - 1 : idx - 1);
              items.forEach(function (it, i) { it.classList.toggle('active', i === next); });
              var activeEl = items[next];
              if (activeEl && activeEl.scrollIntoView) activeEl.scrollIntoView({ block: 'nearest' });
              return;
            }
            if (ev.key === 'Enter') {
              ev.preventDefault();
              if (!tagMenu.classList.contains('hidden')) {
                var active = tagMenu.querySelector('.tag-combo-item.active');
                if (active) {
                  var act = active.getAttribute('data-act');
                  if (act === 'he-tag-pick') { hostEditorToggleTag(active.getAttribute('data-tag') || ''); return; }
                  if (act === 'he-tag-create') { hostEditorCreateTag(active.getAttribute('data-tag') || ''); return; }
                }
              }
              var typed = tagInput.value.trim();
              if (typed) {
                if (isReservedTagName(typed)) { toast('“无标签 / Untagged”是系统保留名称，不能用作标签名。', 'warn'); return; }
                hostEditorCreateTag(typed);
              }
            }
          });
        }
        // Proxy host picker: keyboard navigation (ArrowDown/Up open & move,
        // Escape closes and returns focus to the trigger).
        var pbtn = $('#he-proxy-btn', body);
        var pmenu = $('#he-proxy-menu', body);
        if (pbtn && pmenu) {
          pbtn.addEventListener('keydown', function (ev) {
            if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
              ev.preventDefault();
              if (pmenu.classList.contains('hidden')) ACTIONS['he-proxy-toggle']();
              var cur = pmenu.querySelector('.host-picker-item.selected') || pmenu.querySelector('.host-picker-item');
              if (cur) {
                try { cur.focus(); } catch (e) { /* ignore */ }
                if (cur.scrollIntoView) cur.scrollIntoView({ block: 'nearest' });
              }
            } else if (ev.key === 'Escape' && !pmenu.classList.contains('hidden')) {
              ev.preventDefault();
              pmenu.classList.add('hidden');
              pbtn.setAttribute('aria-expanded', 'false');
            }
          });
          pmenu.addEventListener('keydown', function (ev) {
            var items = $$('.host-picker-item', pmenu);
            var idx = items.indexOf(document.activeElement);
            if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
              ev.preventDefault();
              if (!items.length) return;
              var next = ev.key === 'ArrowDown'
                ? (idx < 0 ? 0 : (idx + 1) % items.length)
                : (idx <= 0 ? items.length - 1 : idx - 1);
              items[next].focus();
              if (items[next].scrollIntoView) items[next].scrollIntoView({ block: 'nearest' });
            } else if (ev.key === 'Escape') {
              ev.preventDefault();
              pmenu.classList.add('hidden');
              pbtn.setAttribute('aria-expanded', 'false');
              try { pbtn.focus(); } catch (e) { /* ignore */ }
            }
          });
          layoutTagStacks(body);
          syncHostPickerTitles(body);
        }
      },
      footer: function (foot, modal) {
        foot.innerHTML = '<button class="btn" data-act="he-test">测试连接</button><button class="btn" data-act="modal-close">取消</button><button class="btn primary" data-act="he-save">' + (isNew ? '添加主机' : '保存') + '</button>';
        void modal;
      }
    });
  }

  async function saveHostEditor() {
    var body = topModal().body;
    var ip = $('#he-ip', body).value.trim();
    var username = $('#he-user', body).value.trim();
    var port = parseInt($('#he-port', body).value, 10);
    var authRadio = body.querySelector('input[name="he-auth"]:checked');
    var authType = authRadio && authRadio.value === '2' ? 2 : 1;
    var key = $('#he-key', body) ? $('#he-key', body).value.trim() : '';
    var proxyVal = $('#he-proxy', body).value;
    var exitCode = parseInt($('#he-exit', body).value, 10);
    if (!ip) { toast('请填写主机地址（IP 或域名）。', 'warn'); return; }
    if (!username) { toast('请填写用户名。', 'warn'); return; }
    if (!port || port < 1 || port > 65535) { toast('端口必须在 1–65535 之间。', 'warn'); return; }
    if (authType === 2 && !key) { toast('私钥认证需要填写私钥文件路径（或改用密码 / ssh-agent）。', 'warn'); return; }
    if (hostEditorTags.some(isReservedTagName)) { toast('“无标签 / Untagged”是系统保留名称，不能用作标签名。', 'warn'); return; }
    var existing = currentEditingHost;
    var server = {
      id: existing ? existing.id : 0,
      uid: existing ? existing.uid : '',
      ip: ip, port: port, username: username,
      tags: hostEditorTags.slice(),
      description: $('#he-desc', body).value.trim(),
      proxy: proxyVal ? parseInt(proxyVal, 10) : null,
      authType: authType,
      pemPrivateKey: key,
      successCommandExitCode: isNaN(exitCode) ? 0 : exitCode
    };
    try {
      // Read secret inputs before any state refresh re-renders the modal.
      var pwEl = $('#he-password', body);
      var ppEl = $('#he-passphrase', body);
      var rememberEl = $('#he-remember', body);
      var pwVal = pwEl ? pwEl.value : '';
      var ppVal = ppEl ? ppEl.value : '';
      var remember = rememberEl ? rememberEl.checked : false;
      var data = await mutate('save-host', { server: server });
      void data;
      var savedId = S.state.ui.selectedHost;
      var hadSaved = (S.state.savedPasswordHosts || []).indexOf(savedId) >= 0 || (S.state.savedPassphraseHosts || []).indexOf(savedId) >= 0;
      if (!remember && hadSaved) {
        await mutate('clear-secret', { hostId: savedId });
      }
      if (pwVal) {
        await mutate('set-secret', { hostId: savedId, password: pwVal, save: remember });
      }
      if (ppVal) {
        await mutate('set-secret', { hostId: savedId, passphrase: ppVal, save: remember });
      }
      topModal().close();
      toast(remember && (pwVal || ppVal || hadSaved) ? '主机已保存，密码/口令已加密保存' : '主机已保存', 'success');
    } catch (e) { showError(e); }
  }

  var currentEditingHost = null;

  var tagsModalColor = '#3574f0';
  // Tag currently being renamed inline in the Manage Tags dialog (null = none).
  var tagsModalEditing = null;

  async function commitTagRename(oldTag) {
    var inp = $('#tag-rename-input');
    if (!inp || !oldTag) { tagsModalEditing = null; openTagsModal(); return; }
    var next = inp.value.trim();
    if (!next) { toast('请输入标签名。', 'warn'); try { inp.focus(); } catch (e) {} return; }
    if (isReservedTagName(next)) {
      toast('“无标签 / Untagged”是系统保留名称，不能用作标签名。', 'warn');
      try { inp.focus(); } catch (e) {}
      return;
    }
    if (next === oldTag) { tagsModalEditing = null; openTagsModal(); return; }
    if ((S.state.config.serverTags || []).indexOf(next) >= 0) {
      toast('标签“' + next + '”已存在。', 'warn');
      try { inp.focus(); } catch (e) {}
      return;
    }
    try {
      await mutate('rename-tag', { tag: oldTag, newTag: next });
      tagsModalEditing = null;
      openTagsModal();
    } catch (e) { showError(e); }
  }

  function openTagsModal() {
    var cfg = S.state.config;
    var tags = cfg.serverTags || [];
    if (tagsModalEditing && tags.indexOf(tagsModalEditing) < 0) tagsModalEditing = null;
    showOrUpdateModal('tags', {
      title: '管理标签', size: 'narrow',
      render: function (body) {
        var untagged = (cfg.sshServers || []).filter(function (h) { return !hostTagsOf(h).length; }).length;
        var rows = tags.map(function (t) {
          var n = (cfg.sshServers || []).filter(function (h) { return hostTagsOf(h).indexOf(t) >= 0; }).length;
          var color = tagColorOf(t);
          if (tagsModalEditing === t) {
            return '<div class="tag-manage-row editing" data-tag-row="' + esc(t) + '">' +
              '<span class="tag-dot" style="background:' + color + '"></span>' +
              '<input id="tag-rename-input" class="tag-rename-input" type="text" value="' + esc(t) + '" data-tag="' + esc(t) + '" aria-label="重命名标签" autocomplete="off">' +
              '<span class="spacer"></span>' +
              '<button class="btn tiny primary" data-act="tag-rename-save" data-tag="' + esc(t) + '" title="保存重命名" aria-label="保存重命名">✓</button>' +
              '<button class="btn tiny" data-act="tag-rename-cancel" title="取消重命名" aria-label="取消重命名">✕</button>' +
            '</div>';
          }
          return '<div class="tag-manage-row" data-tag-row="' + esc(t) + '">' +
            tagBadgeHtml(t, '', null, true) +
            '<span class="muted small">' + n + ' 台主机</span><span class="spacer"></span>' +
            '<button class="btn tiny" data-act="tag-rename-start" data-tag="' + esc(t) + '" title="重命名标签" aria-label="重命名标签 ' + esc(t) + '">✎</button>' +
            '<label class="tag-color-btn" title="设置标签颜色（点击打开取色器）">' +
              '<input type="color" class="tag-color-input" data-change="tag-color-change" data-tag="' + esc(t) + '" value="' + esc(color) + '" aria-label="设置标签 ' + esc(t) + ' 的颜色">' +
            '</label>' +
            '<button class="btn tiny danger" data-act="tag-remove" data-tag="' + esc(t) + '" title="删除标签（该标签会从使用它的主机上移除）">删除</button>' +
          '</div>';
        }).join('');
        if (untagged) {
          rows += '<div class="tag-manage-row" data-tag-row="">' +
            tagBadgeHtml('') +
            '<span class="muted small">' + untagged + ' 台主机</span><span class="spacer"></span>' +
            '<span class="small muted">' + L('未设置标签', 'No label set') + '</span>' +
          '</div>';
        }
        if (!rows) rows = '<div class="hint-box">还没有标签。在下方输入名称并选择颜色即可新增；没有标签的主机显示为“' + esc(untaggedLabel()) + '”。</div>';
        body.innerHTML = '<div class="tag-manage-list">' + rows + '</div>' +
          '<div class="field mt8"><span class="lbl">新增标签</span>' +
            '<div class="field-row">' +
              '<input id="tag-new" type="text" placeholder="例如：生产 / 测试 / 预发">' +
              '<label class="tag-color-btn" title="选择新标签的颜色（点击打开取色器）">' +
                '<input type="color" id="tag-new-color" class="tag-color-input" value="' + esc(tagsModalColor) + '" aria-label="新标签颜色">' +
              '</label>' +
              '<button class="btn small primary" data-act="tag-add">添加</button>' +
            '</div>' +
            '<div class="tag-palette" id="tag-new-palette">' + TAG_PALETTE.map(function (c) {
              return '<button type="button" class="tag-palette-swatch' + (c.toLowerCase() === String(tagsModalColor).toLowerCase() ? ' active' : '') + '" data-act="tag-color-preset" data-color="' + c + '" style="background:' + c + '" title="' + c + '" aria-label="选择颜色 ' + c + '"></button>';
            }).join('') + '</div>' +
          '</div>' +
          '<div class="hint small muted">点击色块选择颜色，或点右侧取色器自定义颜色；标签颜色会用在主机列表、主机编辑、任务列表与运行配置等位置。一台主机可以有多个标签；删除标签后，该标签会从主机上移除；没有标签的主机显示为“' + esc(untaggedLabel()) + '”。所有标签都可以删除。</div>';
        var renameInput = $('#tag-rename-input', body);
        if (renameInput) {
          try { renameInput.focus(); renameInput.select(); } catch (e) { /* ignore */ }
          renameInput.addEventListener('keydown', function (ev) {
            if (ev.key === 'Enter') { ev.preventDefault(); commitTagRename(tagsModalEditing); }
            else if (ev.key === 'Escape') { ev.preventDefault(); ev.stopPropagation(); tagsModalEditing = null; openTagsModal(); }
          });
        }
      }
    });
  }

  // ---------------------------------------------------------------------
  // Upload picker + profile editor
  // ---------------------------------------------------------------------

  async function openUploadPicker(hostId) {
    var h = hostById(hostId);
    if (!h) return;
    await refreshUploadPicker(hostId, h);
  }

  async function refreshUploadPicker(hostId, h) {
    h = h || hostById(hostId);
    var list = profilesOfHost(hostId);
    showOrUpdateModal('upload-picker', {
      title: '上传 — ' + hostTitle(h),
      render: function (body) {
        var html = '';
        if (!list.length) {
          html += '<div class="empty"><div>该主机还没有上传配置</div><p>上传配置包含要上传的本地文件/目录、远端目录以及前置/后置命令。</p>' +
            '<button class="btn primary" data-act="profile-new" data-host="' + hostId + '">＋ 新建上传配置</button></div>';
        } else {
          list.forEach(function (p) {
            var files = (p.file || '').split('\n').filter(function (l) { return l.trim(); });
            var sw = profileSwitches(p);
            html += '<div class="card">' +
              '<div class="row wrap gap4"><span class="card-title">' + esc(p.name) + '</span>' +
                (p.isSelected ? '<span class="badge tag">常用</span>' : '') +
                (sw.pre ? '<span class="badge" title="前置命令使用本次上传的远端目录作为工作目录">前置：上传目录</span>' : '') +
                (sw.post ? '<span class="badge" title="后置命令使用本次上传的远端目录作为工作目录">后置：上传目录</span>' : '') +
              '</div>' +
              '<div class="card-sub">远端目录：<span class="mono">' + esc(p.location) + '</span> · ' + files.length + ' 个条目' +
                (p.exclude ? ' · 排除：<span class="mono">' + esc(p.exclude) + '</span>' : '') + '</div>' +
              '<div class="card-sub mono">' + files.slice(0, 3).map(esc).join('<br>') + (files.length > 3 ? '<br>…' : '') + '</div>' +
              '<div class="card-actions">' +
                '<button class="btn small primary" data-act="upload-run" data-host="' + hostId + '" data-id="' + p.id + '">▶ 上传</button>' +
                '<button class="btn small" data-act="profile-edit" data-id="' + p.id + '">编辑</button>' +
                '<button class="btn small" data-act="profile-duplicate" data-id="' + p.id + '">复制</button>' +
                '<button class="btn small danger" data-act="profile-delete" data-id="' + p.id + '">删除</button>' +
              '</div></div>';
          });
        }
        body.innerHTML = html;
      },
      footer: function (foot) {
        foot.innerHTML = '<div class="left"><button class="btn" data-act="profile-new" data-host="' + hostId + '">＋ 新建上传配置</button></div><button class="btn" data-act="modal-close">关闭</button>';
      }
    });
  }

  // Working copy of the profile being edited (the list editor mutates it).
  var profileDraft = null;

  function profilePostId(p) {
    if (!p) return null;
    if ((p.preCommandId === null || p.preCommandId === undefined) &&
        (p.postCommandId === null || p.postCommandId === undefined)) {
      return p.commandId || null;
    }
    return p.postCommandId || null;
  }

  // Effective "use the upload directory as working directory" flag for a hook.
  // Explicit preUseUploadPath / postUseUploadPath win; otherwise the legacy
  // profile switch (<=1.2 / easy-deploy) and command switch (1.3–1.4) apply.
  function profileUsesUploadPath(p, which, cmdId) {
    if (!p) return false;
    var explicit = which === 'pre' ? p.preUseUploadPath : p.postUseUploadPath;
    if (explicit === true || explicit === false) return explicit;
    var c = cmdId ? commandById(cmdId) : null;
    return !!(p.useUploadPath || (c && c.useUploadPath));
  }

  function profileHasLegacySwitch(p, which, cmdId) {
    if (!p) return false;
    var explicit = which === 'pre' ? p.preUseUploadPath : p.postUseUploadPath;
    if (explicit === true || explicit === false) return false;
    var c = cmdId ? commandById(cmdId) : null;
    return !!(p.useUploadPath || (c && c.useUploadPath));
  }

  function profileSwitches(p) {
    if (!p) return { pre: false, post: false, legacy: false };
    var preId = p.preCommandId || null;
    var postId = profilePostId(p);
    return {
      pre: profileUsesUploadPath(p, 'pre', preId),
      post: profileUsesUploadPath(p, 'post', postId),
      legacy: profileHasLegacySwitch(p, 'pre', preId) || profileHasLegacySwitch(p, 'post', postId)
    };
  }

  function parseFileEntries(file) {
    var out = [];
    String(file || '').split('\n').forEach(function (raw) {
      var line = raw.trim();
      if (!line) return;
      var idx = line.indexOf('::');
      var p = idx >= 0 ? line.slice(0, idx).trim() : line;
      var flag = idx >= 0 ? line.slice(idx + 2).trim() : '';
      if (p) out.push({ path: p, useRegex: flag === '1' });
    });
    return out;
  }

  function openProfileEditor(profile, hostId) {
    var isNew = !profile;
    var p = profile ? JSON.parse(JSON.stringify(profile)) : {
      id: 0, uid: '', name: '', sshId: hostId, file: '', exclude: '', location: '',
      commandId: null, preCommandId: null, postCommandId: null, useUploadPath: false,
      preUseUploadPath: null, postUseUploadPath: null, isSelected: false
    };
    if (isNew) p.sshId = hostId;
    var preId = p.preCommandId || null;
    var postId = profilePostId(p);
    profileDraft = {
      base: p,
      hostId: p.sshId,
      entries: parseFileEntries(p.file),
      pre: preId,
      post: postId,
      preUse: profileUsesUploadPath(p, 'pre', preId),
      postUse: profileUsesUploadPath(p, 'post', postId)
    };
    showOrUpdateModal('profile-editor', {
      title: isNew ? '新建上传配置' : ('编辑上传配置 — ' + p.name),
      size: 'wide',
      render: function (body) { renderProfileEditorBody(body); },
      footer: function (foot) {
        foot.innerHTML = '<button class="btn" data-act="modal-close">取消</button><button class="btn primary" data-act="profile-save">保存上传配置</button>';
      }
    });
  }

  function renderProfileEditorBody(body) {
    var d = profileDraft;
    var p = d.base;
    var host = hostById(d.hostId);
    var cmds = S.state.config.commands || [];
    function cmdOptions(selected) {
      return '<option value="">（无）</option>' + cmds.map(function (c) {
        var owner = c.sshId === d.hostId ? '' : (' — ' + hostLabel(c.sshId) + (c.sharable ? ' [共享]' : ''));
        return '<option value="' + c.id + '"' + (selected === c.id ? ' selected' : '') + '>' + esc(c.title + owner) + '</option>';
      }).join('');
    }
    var entriesHtml = d.entries.map(function (e, i) {
      return '<div class="entry-editor"><div class="row">' +
        '<input class="path" type="text" data-model="pe-path" data-index="' + i + '" value="' + esc(e.path) + '" placeholder="本地文件或目录的绝对路径（支持 ~/ 开头）">' +
        '<label class="check-line" title="把路径的最后一段当作正则表达式，上传父目录中文件名匹配的文件"><input type="checkbox" data-model="pe-regex" data-index="' + i + '"' + (e.useRegex ? ' checked' : '') + '> 正则</label>' +
        '<button class="btn tiny danger" data-act="pe-remove" data-index="' + i + '" title="移除该条目">✕</button>' +
      '</div></div>';
    }).join('');
    body.innerHTML =
      '<div class="hint-box">主机：<b>' + esc(host ? hostTitle(host) : ('#' + d.hostId)) + '</b> · 远端目录：<span class="mono">' + esc(p.location || '（未设置）') + '</span>' +
        (host ? ' · 上传协议：' + (S.state.settings.transferMode === 'scp' ? 'SCP' : 'SFTP') : '') + '</div>' +
      '<div class="grid2">' +
        '<div class="field"><span class="lbl">配置名称 *</span><input id="pe-name" type="text" value="' + esc(p.name) + '" placeholder="例如：订单服务-生产"></div>' +
        '<div class="field"><span class="lbl">远端目录（Location）*</span><input id="pe-location" type="text" value="' + esc(p.location) + '" placeholder="/opt/app/order-service"></div>' +
      '</div>' +
      '<div class="field"><span class="lbl">要上传的本地文件 / 目录 *</span>' +
        (entriesHtml || '<div class="hint-box">还没有条目。点击下方按钮添加文件、目录或正则条目；也可以点击“粘贴路径”一次输入多行。</div>') +
        '<div class="row wrap mt4">' +
          '<button class="btn small" data-act="pe-add-empty">＋ 添加条目</button>' +
          '<button class="btn small" data-act="pe-add-file">选择文件…</button>' +
          '<button class="btn small" data-act="pe-add-dir">选择目录…</button>' +
          '<button class="btn small" data-act="pe-paste">粘贴多行路径…</button>' +
          '<button class="btn small" data-act="pe-add-from-project">使用当前项目…</button>' +
        '</div>' +
        '<span class="hint">目录会连同子目录一起上传到 <span class="mono">远端目录/目录名</span>；正则条目（如 <span class="mono">/path/lib/*.jar::1</span>）匹配父目录下的文件名并保持相对路径，且不会自动创建远端目录。</span>' +
      '</div>' +
      '<div class="field"><span class="lbl">排除的文件后缀（用 ; 分隔）</span><input id="pe-exclude" type="text" value="' + esc(p.exclude) + '" placeholder="*.log;*.iml;*.tmp"></div>' +
      '<div class="grid2">' +
        '<div class="field"><span class="lbl">前置命令（上传前同步执行，失败则中止）</span><select id="pe-pre" data-change="pe-cmd">' + cmdOptions(d.pre) + '</select>' +
          '<label class="check-line mt4" title="勾选后，前置命令忽略自身工作目录，改用本配置的远端目录（Location）"><input type="checkbox" id="pe-pre-usepath"' + (d.preUse ? ' checked' : '') + (d.pre ? '' : ' disabled') + '> 使用本次上传的远端目录作为工作目录</label></div>' +
        '<div class="field"><span class="lbl">后置命令（上传成功后执行）</span><select id="pe-post" data-change="pe-cmd">' + cmdOptions(d.post) + '</select>' +
          '<label class="check-line mt4" title="勾选后，后置命令忽略自身工作目录，改用本配置的远端目录（Location）"><input type="checkbox" id="pe-post-usepath"' + (d.postUse ? ' checked' : '') + (d.post ? '' : ' disabled') + '> 使用本次上传的远端目录作为工作目录</label></div>' +
      '</div>' +
      '<span class="hint">两个开关分别控制前置命令、后置命令的工作目录：勾选后按 <span class="mono">cd 远端目录; 命令内容</span> 执行，忽略命令自身配置的工作目录；未勾选时使用命令自己的工作目录。未选择对应命令时开关不可用。</span>' +
      '<div class="row wrap mt4">' +
        (profileHasLegacySwitch(p, 'pre', d.pre) || profileHasLegacySwitch(p, 'post', d.post)
          ? '<span class="hint-box" style="margin:0">此配置来自旧版（useUploadPath）：上方开关已按旧值预填，保存后会迁移为前置 / 后置两个独立开关。</span>' : '') +
        '<label class="check-line"><input type="checkbox" id="pe-selected"' + (p.isSelected ? ' checked' : '') + '> 标记为常用配置</label>' +
      '</div>';
  }

  function syncProfileDraftFromDom() {
    var m = topModal();
    if (!m || !profileDraft) return;
    var body = m.body;
    var d = profileDraft;
    var nameEl = $('#pe-name', body);
    if (!nameEl) return; // editor not visible
    d.base.name = nameEl.value.trim();
    d.base.location = $('#pe-location', body).value.trim();
    d.base.exclude = $('#pe-exclude', body).value.trim();
    d.base.isSelected = $('#pe-selected', body).checked;
    var preV = $('#pe-pre', body).value;
    var postV = $('#pe-post', body).value;
    d.pre = preV ? parseInt(preV, 10) : null;
    d.post = postV ? parseInt(postV, 10) : null;
    var preUseEl = $('#pe-pre-usepath', body);
    var postUseEl = $('#pe-post-usepath', body);
    d.preUse = d.pre ? !!(preUseEl && preUseEl.checked) : false;
    d.postUse = d.post ? !!(postUseEl && postUseEl.checked) : false;
    $$('[data-model="pe-path"]', body).forEach(function (inp) {
      var i = parseInt(inp.getAttribute('data-index'), 10);
      if (d.entries[i]) d.entries[i].path = inp.value.trim();
    });
    $$('[data-model="pe-regex"]', body).forEach(function (inp) {
      var i = parseInt(inp.getAttribute('data-index'), 10);
      if (d.entries[i]) d.entries[i].useRegex = inp.checked;
    });
  }

  function refreshProfileEditor() {
    var m = modalStack.find(function (x) { return x.key === 'profile-editor'; });
    if (!m) return;
    m.body.innerHTML = '';
    renderProfileEditorBody(m.body);
  }

  async function saveProfileEditor() {
    syncProfileDraftFromDom();
    var d = profileDraft;
    var entries = d.entries.filter(function (e) { return e.path.trim(); });
    if (!d.base.name) { toast('请填写配置名称。', 'warn'); return; }
    if (!d.base.location) { toast('请填写远端目录（Location）。', 'warn'); return; }
    if (!entries.length) { toast('至少需要一个本地文件或目录。', 'warn'); return; }
    var profile = {
      id: d.base.id || 0,
      uid: d.base.uid || '',
      name: d.base.name,
      sshId: d.hostId,
      file: entries.map(function (e) { return e.useRegex ? (e.path + '::1') : e.path; }).join('\n'),
      exclude: d.base.exclude,
      location: d.base.location,
      commandId: null,
      preCommandId: d.pre,
      postCommandId: d.post,
      // One switch per hook lives on the upload profile; clear the legacy field.
      useUploadPath: false,
      preUseUploadPath: d.pre ? !!d.preUse : false,
      postUseUploadPath: d.post ? !!d.postUse : false,
      isSelected: !!d.base.isSelected
    };
    try {
      await mutate('save-profile', { profile: profile });
      var m = topModal();
      if (m) m.close();
      toast('上传配置已保存', 'success');
      if (modalStack.some(function (x) { return x.key === 'upload-picker'; })) await refreshUploadPicker(d.hostId);
    } catch (e) { showError(e); }
  }

  // ---------------------------------------------------------------------
  // Command picker + command editor
  // ---------------------------------------------------------------------

  function openCommandPicker(hostId) {
    var h = hostById(hostId);
    if (!h) return;
    var own = (S.state.config.commands || []).filter(function (c) { return c.sshId === hostId; });
    var shared = (S.state.config.commands || []).filter(function (c) { return c.sshId !== hostId && c.sharable; });
    showOrUpdateModal('command-picker', {
      title: '命令 — ' + hostTitle(h),
      size: 'wide',
      render: function (body) {
        function cmdCard(c, isShared) {
          var owner = isShared ? ('<span class="badge" title="共享自其他主机">共享自 ' + esc(hostLabel(c.sshId)) + '</span>') : '';
          return '<div class="card">' +
            '<div class="row wrap gap4"><span class="card-title">' + esc(c.title) + '</span>' + owner +
              (c.sharable && !isShared ? '<span class="badge ok">共享</span>' : '') + '</div>' +
            '<div class="card-sub">工作目录：<span class="mono">' + esc(c.dir) + '</span></div>' +
            '<div class="card-sub mono">' + esc(c.content) + '</div>' +
            '<div class="card-actions">' +
              '<button class="btn small primary" data-act="cmd-run" data-host="' + hostId + '" data-id="' + c.id + '">▶ 执行</button>' +
              (!isShared ? '<button class="btn small" data-act="cmd-edit" data-host="' + hostId + '" data-id="' + c.id + '">编辑</button>' +
                '<button class="btn small" data-act="cmd-duplicate" data-host="' + hostId + '" data-id="' + c.id + '">复制</button>' +
                '<button class="btn small danger" data-act="cmd-delete" data-host="' + hostId + '" data-id="' + c.id + '">删除</button>' : '') +
              '<button class="btn small" data-act="cmd-copy-line" data-id="' + c.id + '" title="复制完整命令行到剪贴板">复制命令行</button>' +
            '</div></div>';
        }
        var html = '';
        if (!own.length && !shared.length) {
          html += '<div class="empty"><div>该主机还没有命令</div><p>命令由工作目录和 Shell 内容组成，会以 <span class="mono">cd 目录; 内容</span> 的方式在远程主机执行。</p>' +
            '<button class="btn primary" data-act="cmd-new" data-host="' + hostId + '">＋ 新建命令</button></div>';
        } else {
          if (own.length) {
            html += '<div class="section-title">本机命令 <span class="muted small">(' + own.length + ')</span></div>' + own.map(function (c) { return cmdCard(c, false); }).join('');
          }
          if (shared.length) {
            html += '<div class="section-title">共享命令 <span class="muted small">(' + shared.length + ')</span></div>' + shared.map(function (c) { return cmdCard(c, true); }).join('');
          }
        }
        body.innerHTML = html;
      },
      footer: function (foot) {
        foot.innerHTML = '<div class="left"><button class="btn" data-act="cmd-new" data-host="' + hostId + '">＋ 新建命令</button></div><button class="btn" data-act="modal-close">关闭</button>';
      }
    });
  }

  var commandDraftHost = null;

  function openCommandEditor(cmd, hostId) {
    var isNew = !cmd;
    var c = cmd ? JSON.parse(JSON.stringify(cmd)) : { id: 0, uid: '', sshId: hostId, title: '', dir: '', content: '', sharable: false, useUploadPath: false };
    c.sshId = hostId;
    commandDraftHost = hostId;
    var host = hostById(hostId);
    showOrUpdateModal('command-editor', {
      title: isNew ? '新建命令' : ('编辑命令 — ' + c.title),
      render: function (body) {
        body.innerHTML =
          '<div class="hint-box">主机：<b>' + esc(host ? hostTitle(host) : ('#' + hostId)) + '</b> · 命令会以 <span class="mono">cd 工作目录; 内容</span> 的形式执行，成功退出码取自主机设置的“命令成功退出码”（当前 ' + esc(host ? host.successCommandExitCode : 0) + '）。</div>' +
          '<div class="field"><span class="lbl">标题 *</span><input id="ce-title" type="text" value="' + esc(c.title) + '" placeholder="例如：重启服务"></div>' +
          '<div class="field"><span class="lbl">工作目录 *</span><input id="ce-dir" type="text" value="' + esc(c.dir) + '" placeholder="/opt/app/order-service"></div>' +
          '<div class="field"><span class="lbl">Shell 内容 *</span><textarea id="ce-content" rows="4" placeholder="sh restart.sh">' + esc(c.content) + '</textarea></div>' +
          '<label class="check-line"><input type="checkbox" id="ce-sharable"' + (c.sharable ? ' checked' : '') + '> 共享给其他主机（其他主机也可以执行这条命令）</label>' +
          '<span class="hint">命令始终在主机上按“工作目录 + Shell 内容”执行。如果希望某条命令作为上传配置的前置 / 后置命令时改用本次上传的远端目录作为工作目录，请在“上传配置”编辑弹窗里勾选对应的开关。</span>';
      },
      footer: function (foot) {
        foot.innerHTML = '<button class="btn" data-act="modal-close">取消</button><button class="btn primary" data-act="cmd-save">保存命令</button>';
      }
    });
  }

  async function saveCommandEditor() {
    var m = topModal();
    var body = m.body;
    var existing = commandEditingId ? commandById(commandEditingId) : null;
    var cmd = {
      id: existing ? existing.id : 0,
      uid: existing ? existing.uid : '',
      sshId: commandDraftHost,
      title: $('#ce-title', body).value.trim(),
      dir: $('#ce-dir', body).value.trim(),
      content: $('#ce-content', body).value,
      sharable: $('#ce-sharable', body).checked,
      // Hidden legacy field: keep an existing command's value so old profiles
      // that still rely on it keep working; new commands start with false.
      useUploadPath: existing ? !!existing.useUploadPath : false
    };
    if (!cmd.title) { toast('请填写命令标题。', 'warn'); return; }
    if (!cmd.dir) { toast('请填写工作目录。', 'warn'); return; }
    if (!cmd.content.trim()) { toast('请填写 Shell 内容。', 'warn'); return; }
    try {
      await mutate('save-command', { command: cmd });
      m.close();
      toast('命令已保存', 'success');
      openCommandPicker(commandDraftHost);
    } catch (e) { showError(e); }
  }

  var commandEditingId = null;

  // ---------------------------------------------------------------------
  // Deploy tab + group editor
  // ---------------------------------------------------------------------

  function groupCardHtml(g) {
    var entriesHtml = (g.entries || []).map(function (e) {
      var p = profileById(e.profileId);
      var h = hostById(e.sshId);
      return '<div class="card-sub' + (e.active ? '' : ' muted') + '">' + (e.active ? '● ' : '○ ') + esc(p ? p.name : ('上传配置 #' + e.profileId)) +
        ' → ' + esc(h ? (h.username + '@' + h.ip) : ('主机 #' + e.sshId)) + (h ? ' ' + tagBadgesHtml(h.tags) : '') + (e.active ? '' : '（未启用）') + '</div>';
    }).join('');
    var isDefault = !!g.active;
    return '<div class="card">' +
      '<div class="row wrap gap4"><span class="card-title">' + esc(g.name) + '</span>' +
        (isDefault ? '<span class="badge tag">默认分组</span>' : '') +
        (g.parallel ? '<span class="badge ok">并行 ×' + (S.state.settings.parallelism || 4) + '</span>' : '<span class="badge">串行</span>') +
        '<span class="badge">' + (g.entries || []).length + ' 个条目</span>' +
        (g.preTasks && g.preTasks.length ? '<span class="badge" title="部署前在本机执行的命令">启动前 ×' + g.preTasks.length + '</span>' : '') +
      '</div>' + (entriesHtml || '<div class="card-sub">（没有条目）</div>') +
      '<div class="card-actions">' +
        '<button class="btn small primary" data-act="group-run" data-id="' + g.id + '">▶ 部署</button>' +
        '<button class="btn small" data-act="group-edit" data-id="' + g.id + '">编辑</button>' +
        '<button class="btn small" data-act="group-runconfig" data-id="' + g.id + '" title="把该分组保存为 IDE 的运行配置（Easy Deploy 类型），可在 Before launch 中添加 Maven 等任务">存为运行配置</button>' +
        (isDefault ? '' : '<button class="btn small" data-act="group-default" data-id="' + g.id + '">设为默认</button>') +
        '<button class="btn small danger" data-act="group-delete" data-id="' + g.id + '">删除</button>' +
      '</div></div>';
  }

  // Card for an Easy Deploy run configuration registered by the plugin (via
  // "存为运行配置" or observed when run in the IDE). The IDE has no API to list
  // saved run configurations, so this reflects the plugin's own registry.
  function runConfigCardHtml(rc) {
    var entriesHtml = (rc.entries || []).map(function (e) {
      var p = profileById(e.profileId);
      var h = hostById(e.sshId);
      return '<div class="card-sub' + (e.active ? '' : ' muted') + '">' + (e.active ? '● ' : '○ ') + esc(p ? p.name : ('上传配置 #' + e.profileId)) +
        ' → ' + esc(h ? (h.username + '@' + h.ip) : ('主机 #' + e.sshId)) + (h ? ' ' + tagBadgesHtml(h.tags) : '') + (e.active ? '' : '（未启用）') + '</div>';
    }).join('');
    var idAttr = esc(rc.id || '');
    var sourceBadge = rc.origin === 'panel'
      ? '<span class="badge" title="通过分组卡片「存为运行配置」创建，可在 IDE 中打开">由分组创建</span>'
      : '<span class="badge" title="在 IDE 中运行过，插件按运行配置快照同步">最近运行同步</span>';
    return '<div class="card">' +
      '<div class="row wrap gap4"><span class="card-title">' + esc(rc.name) + '</span>' +
        '<span class="badge tag">Easy Deploy 运行配置</span>' +
        (rc.parallel ? '<span class="badge ok">并行 ×' + (S.state.settings.parallelism || 4) + '</span>' : '<span class="badge">串行</span>') +
        '<span class="badge">' + (rc.entries || []).length + ' 个条目</span>' +
        sourceBadge +
      '</div>' + (entriesHtml || '<div class="card-sub muted">还没有同步到部署项：在 IDE 中编辑保存并运行一次后会自动同步。</div>') +
      '<div class="card-actions">' +
        '<button class="btn small primary" data-act="runconfig-open" data-id="' + idAttr + '" title="' + (rc.id ? '打开 IDE 的「运行/调试配置」并定位到该配置，在左下角点运行（会先执行 Before launch）' : '打开 IDE 的「运行/调试配置」对话框（该记录来自运行快照）') + '">在 IDE 中打开…</button>' +
        '<button class="btn small danger" data-act="runconfig-forget" data-id="' + idAttr + '" data-name="' + esc(rc.name) + '" title="仅从本列表移除记录，不会删除 IDE 中的运行配置">移除记录</button>' +
      '</div></div>';
  }

  function renderDeploy() {
    tagTipHide();
    var root = $('#tab-deploy');
    if (!root) return;
    var runConfigs = (S.state && S.state.runConfigs) || [];
    var html = '<div class="hint-box">部署页只展示 Easy Deploy 运行配置（easy-deploy-run）：它们就是 IDE「运行/调试配置」里的配置，可直接使用 IDE 原生的「启动前（Before launch）」任务（例如运行 Maven 目标 clean package）、并行上传，并把日志与退出码输出到 Run 控制台。插件无法读取 IDE 中全部已保存的运行配置，因此这里显示的是登记过的配置：通过「＋ 新建运行配置」创建，或在 IDE 中运行一次后自动同步。</div>';
    html += '<div class="toolbar"><button class="btn small primary" data-act="new-runconfig" title="在 IDE 中新建一个空的 Easy Deploy 运行配置并打开编辑对话框">＋ 新建运行配置</button>' +
      '<button class="btn small" data-act="open-run-configs" title="打开 IDE 的「运行/调试配置」对话框，在左侧选择或新增 Easy Deploy 配置">运行配置…</button><span class="spacer"></span>' +
      '<span class="small muted">已登记 ' + runConfigs.length + ' 个运行配置</span></div>';
    if (!runConfigs.length) {
      html += '<div class="empty"><div class="big">🚀</div><div>还没有 Easy Deploy 运行配置</div>' +
        '<p>点「＋ 新建运行配置」创建并编辑，或点「运行配置…」在 IDE 的「运行/调试配置」中新增/运行；在 IDE 中运行过一次的配置会自动登记到这里。</p>' +
        '<button class="btn primary" data-act="new-runconfig">＋ 新建运行配置</button> ' +
        '<button class="btn" data-act="open-run-configs">运行配置…</button></div>';
    } else {
      html += '<div class="section-title">运行配置 <span class="muted small">（easy-deploy-run · 已登记 ' + runConfigs.length + ' 个）</span></div>' +
        runConfigs.map(runConfigCardHtml).join('');
    }
    html += '<div class="hint small muted mt8">说明：在 IDE 中手动新建且从未运行过的运行配置不会自动出现在这里（SDK 未提供枚举已保存运行配置的接口），在 IDE 里运行一次即可按快照同步；运行配置由 IDE 的「运行/调试配置」编辑与执行，卡片上的「在 IDE 中打开」会定位到该配置。原「部署分组」为旧版配置，仍保存在配置中并可通过 deploy-default 等命令/快捷键使用，但不再在部署页展示。</div>';
    root.innerHTML = html;
    layoutTagStacks(root);
  }

  var groupDraft = null;

  function openGroupEditor(group) {
    var isNew = !group;
    var g = group ? JSON.parse(JSON.stringify(group)) : { id: 0, name: '', entries: [], parallel: false, active: false, preTasks: [] };
    if (!g.entries) g.entries = [];
    if (!Array.isArray(g.preTasks)) g.preTasks = [];
    groupDraft = g;
    showOrUpdateModal('group-editor', {
      title: isNew ? '新建部署分组' : ('编辑部署分组 — ' + g.name),
      size: 'wide',
      render: function (body) { renderGroupEditorBody(body); },
      footer: function (foot) {
        foot.innerHTML = '<button class="btn" data-act="modal-close">取消</button><button class="btn primary" data-act="group-save">保存分组</button>';
      }
    });
  }

  function renderGroupEditorBody(body) {
    var g = groupDraft;
    var hosts = S.state.config.sshServers || [];
    var profiles = S.state.config.uploadProfiles || [];
    if (!hosts.length) {
      body.innerHTML = '<div class="empty">还没有主机和上传配置。请先在“主机”页添加主机并创建上传配置。</div>';
      return;
    }
    var rows = g.entries.map(function (e, i) {
      var hostOpts = hosts.map(function (h) {
        return '<option value="' + h.id + '"' + (h.id === e.sshId ? ' selected' : '') + '>' + esc(h.username + '@' + h.ip + ':' + h.port + ' [' + hostTagText(h) + ']') + '</option>';
      }).join('');
      var hostProfiles = profiles.filter(function (p) { return p.sshId === e.sshId; });
      var profOpts = hostProfiles.length ? hostProfiles.map(function (p) {
        return '<option value="' + p.id + '"' + (p.id === e.profileId ? ' selected' : '') + '>' + esc(p.name) + '</option>';
      }).join('') : '<option value="">（该主机没有上传配置）</option>';
      return '<div class="entry-editor"><div class="row">' +
        '<label class="check-line" title="是否参与部署"><input type="checkbox" data-model="ge-active" data-index="' + i + '"' + (e.active ? ' checked' : '') + '> 启用</label>' +
        '<select data-change="ge-host" data-index="' + i + '" title="主机">' + hostOpts + '</select>' +
        '<select data-model="ge-profile" data-index="' + i + '" title="上传配置" style="flex:1 1 120px;min-width:0">' + profOpts + '</select>' +
        '<button class="btn tiny danger" data-act="ge-remove" data-index="' + i + '" title="移除该条目">✕</button>' +
      '</div></div>';
    }).join('');
    body.innerHTML =
      '<div class="field"><span class="lbl">分组名称 *</span><input id="ge-name" type="text" value="' + esc(g.name) + '" placeholder="例如：生产环境-订单服务"></div>' +
      '<div class="row wrap mb8">' +
        '<label class="check-line"><input type="checkbox" id="ge-parallel"' + (g.parallel ? ' checked' : '') + '> 允许并行上传（Allow parallel upload）</label>' +
        '<label class="check-line"><input type="checkbox" id="ge-active"' + (g.active ? ' checked' : '') + '> 设为默认分组</label>' +
      '</div>' +
      '<div class="section-title">部署目标 <span class="muted small">(' + g.entries.length + ')</span></div>' +
      (rows || '<div class="hint-box">还没有部署目标。点击下方“添加目标”，为分组选择主机和该主机上的上传配置。</div>') +
      '<button class="btn small mt4" data-act="ge-add">＋ 添加目标</button>' +
      '<div class="hint small muted mt8">串行部署时，某个目标失败后，其后的目标会标记为“已跳过”；并行部署时各目标互不影响。</div>' +
      '<div class="section-title mt8">启动前任务 <span class="muted small">（部署前在本机按顺序执行）</span></div>' +
      '<textarea id="ge-pre-tasks" rows="3" placeholder="每行一条本机命令，例如：&#10;mvn clean package">' + esc((g.preTasks || []).join('\n')) + '</textarea>' +
      '<div class="hint small muted mt8">每行一条命令，按顺序在本机执行（Windows 用 PowerShell，其他系统用 sh）；任一命令失败会中止本次部署并跳过全部目标；留空表示没有启动前任务。</div>';
  }

  function syncGroupDraft() {
    var m = modalStack.find(function (x) { return x.key === 'group-editor'; });
    if (!m || !groupDraft) return;
    var body = m.body;
    var nameEl = $('#ge-name', body);
    if (!nameEl) return;
    groupDraft.name = nameEl.value.trim();
    groupDraft.parallel = $('#ge-parallel', body).checked;
    groupDraft.active = $('#ge-active', body).checked;
    var preEl = $('#ge-pre-tasks', body);
    if (preEl) {
      groupDraft.preTasks = preEl.value.split('\n').map(function (s) { return s.trim(); }).filter(function (s) { return !!s; });
    }
    $$('[data-model="ge-active"]', body).forEach(function (inp) {
      var i = parseInt(inp.getAttribute('data-index'), 10);
      if (groupDraft.entries[i]) groupDraft.entries[i].active = inp.checked;
    });
    $$('[data-model="ge-profile"]', body).forEach(function (sel) {
      var i = parseInt(sel.getAttribute('data-index'), 10);
      if (groupDraft.entries[i] && sel.value) groupDraft.entries[i].profileId = parseInt(sel.value, 10);
    });
  }

  function refreshGroupEditor() {
    var m = modalStack.find(function (x) { return x.key === 'group-editor'; });
    if (!m) return;
    m.body.innerHTML = '';
    renderGroupEditorBody(m.body);
  }

  async function saveGroupEditor() {
    syncGroupDraft();
    var g = groupDraft;
    if (!g.name) { toast('请填写分组名称。', 'warn'); return; }
    if (!g.entries.length) { toast('至少添加一个部署目标。', 'warn'); return; }
    if (g.entries.some(function (e) { return !e.profileId; })) { toast('有部署目标没有选择上传配置。', 'warn'); return; }
    try {
      await mutate('save-group', { group: g });
      topModal().close();
      toast('部署分组已保存', 'success');
    } catch (e) { showError(e); }
  }

  async function runDeploy(groupId) {
    try {
      var res = await withAuth(function () { return rpc('deploy', { groupId: groupId }, 60000); });
      toast('部署任务 #' + res.jobId + ' 已开始', 'success');
    } catch (e) { if (!e.cancelled) showError(e); }
  }

  // ---------------------------------------------------------------------
  // Console (jobs)
  // ---------------------------------------------------------------------

  function onJobUpdate(job) {
    if (!job) return;
    var isNew = !S.jobs.has(job.id);
    var prev = S.jobs.get(job.id) || {};
    S.jobs.set(job.id, Object.assign({}, prev, job));
    if (isNew) {
      S.jobOrder.unshift(job.id);
      S.selectedJob = job.id;
      S.selectedTarget = null;
      S.consoleCollapsed = false;
    }
    if (S.selectedJob === job.id) ensureTargetSelected();
    renderConsole();
  }

  function onJobLines(jobId, targetId, lines) {
    var key = jobId + ':' + targetId;
    var arr = S.logs.get(key) || [];
    lines.forEach(function (l) { if (!arr.length || arr[arr.length - 1].seq < l.seq) arr.push(l); else arr.push(l); });
    S.logs.set(key, arr);
    if (S.selectedJob === jobId) {
      ensureTargetSelected();
      if (S.selectedTarget === targetId) appendLogLines(lines, false);
    }
  }

  function onJobDone(msg) {
    if (msg && msg.job) {
      var prev = S.jobs.get(msg.jobId) || {};
      S.jobs.set(msg.jobId, Object.assign({}, prev, msg.job));
    }
    renderConsole();
    var job = S.jobs.get(msg.jobId);
    if (job) {
      if (msg.status === 'success') toast('任务完成：' + job.title, 'success');
      else if (msg.status === 'failed') {
        var failed = (job.targets || []).filter(function (t) { return t.status === 'failed'; })[0];
        toast('任务失败：' + job.title + (failed && failed.error ? ' — ' + failed.error : ''), 'error', 6000);
      } else if (msg.status === 'cancelled') toast('任务已取消：' + job.title, 'warn');
    }
    if (job && job.kind === 'sftp-upload' && S.tab === 'sftp' && S.sftp.hostId) {
      var t0 = (job.targets || [])[0];
      if (t0 && t0.hostId === S.sftp.hostId) sftpRemoteLoad(S.sftp.remote.path);
    }
  }

  function ensureTargetSelected() {
    var job = S.jobs.get(S.selectedJob);
    if (!job) { S.selectedTarget = null; return; }
    var targets = job.targets || [];
    if (!targets.length) { S.selectedTarget = null; return; }
    if (!targets.some(function (t) { return t.id === S.selectedTarget; })) S.selectedTarget = targets[0].id;
  }

  // Applies an authoritative job list returned by close-job / clear-jobs.
  // Removed jobs also lose their cached log lines; if the selected job was
  // closed, switch to the nearest remaining task tab, or the operation log.
  function applyJobsSnapshot(res) {
    var list = (res && Array.isArray(res.jobs)) ? res.jobs : [];
    var keep = new Set(list.map(function (j) { return j.id; }));
    var oldOrder = S.jobOrder.slice();
    var prevSelected = S.selectedJob;
    var removed = {};
    oldOrder.forEach(function (id) { if (!keep.has(id)) removed[id] = true; });
    Array.from(S.jobs.keys()).forEach(function (id) { if (!keep.has(id)) removed[id] = true; });
    Object.keys(removed).forEach(function (k) {
      var id = parseInt(k, 10);
      S.jobs.delete(id);
      var prefix = k + ':';
      Array.from(S.logs.keys()).forEach(function (key) { if (key.indexOf(prefix) === 0) S.logs.delete(key); });
    });
    S.jobOrder = oldOrder.filter(function (id) { return keep.has(id); });
    list.forEach(function (j) {
      if (S.jobOrder.indexOf(j.id) < 0) S.jobOrder.push(j.id);
      S.jobs.set(j.id, Object.assign({}, S.jobs.get(j.id) || {}, j));
    });
    if (prevSelected !== null && prevSelected !== 0 && !keep.has(prevSelected)) {
      var idx = oldOrder.indexOf(prevSelected);
      var next = null;
      for (var i = idx + 1; i < oldOrder.length && next === null; i++) {
        if (keep.has(oldOrder[i])) next = oldOrder[i];
      }
      for (var k = idx - 1; k >= 0 && next === null; k--) {
        if (keep.has(oldOrder[k])) next = oldOrder[k];
      }
      S.selectedJob = next === null ? 0 : next;
      S.selectedTarget = null;
      if (S.selectedJob > 0) ensureTargetSelected();
    }
    renderConsole();
  }

  async function selectJob(id) {
    S.selectedJob = id;
    S.consoleCollapsed = false;
    if (id > 0) {
      ensureTargetSelected();
      renderConsole();
      loadJobDetail(id);
    } else {
      renderConsole();
    }
  }

  async function loadJobDetail(id) {
    try {
      var d = await rpc('job-detail', { jobId: id });
      var targets = d.targetLogs || [];
      targets.forEach(function (t) {
        var key = id + ':' + t.id;
        var existing = S.logs.get(key) || [];
        var bySeq = new Map();
        existing.forEach(function (l) { bySeq.set(l.seq, l); });
        (t.logs || []).forEach(function (l) { bySeq.set(l.seq, l); });
        var merged = Array.from(bySeq.values()).sort(function (a, b) { return a.seq - b.seq; });
        S.logs.set(key, merged);
      });
      var summary = Object.assign({}, d);
      delete summary.targetLogs;
      if (S.jobs.has(id)) S.jobs.set(id, Object.assign({}, S.jobs.get(id), summary, { targets: summary.targets }));
      if (S.selectedJob === id) renderConsole();
    } catch (e) { /* job may have been evicted */ }
  }

  var CONSOLE_MIN_H = 120;

  function consoleMaxHeight() {
    return Math.max(CONSOLE_MIN_H + 80, Math.min(window.innerHeight - 200, 900));
  }

  function consoleClampHeight(h) {
    var n = Math.round(Number(h));
    if (!isFinite(n)) return null;
    return Math.max(CONSOLE_MIN_H, Math.min(consoleMaxHeight(), n));
  }

  // Applies the manual task-console height (null = content-driven default).
  function applyConsoleHeight() {
    var el = $('#console');
    if (!el) return;
    if (S.sftp.consoleH == null) {
      el.classList.remove('manual');
      el.style.height = '';
    } else {
      var h = consoleClampHeight(S.sftp.consoleH);
      S.sftp.consoleH = h;
      el.classList.add('manual');
      el.style.height = h + 'px';
    }
    var rz = $('#console-resizer');
    if (rz) {
      rz.setAttribute('aria-valuemin', String(CONSOLE_MIN_H));
      rz.setAttribute('aria-valuemax', String(consoleMaxHeight()));
      rz.setAttribute('aria-valuenow', String(Math.round(el.getBoundingClientRect().height)));
    }
  }

  function renderConsole() {
    tagTipHide();
    var consoleEl = $('#console');
    if (!consoleEl) return;
    consoleEl.classList.toggle('collapsed', !!S.consoleCollapsed);
    applyConsoleHeight();
    var toggle = $('#console-toggle');
    if (toggle) toggle.textContent = (S.consoleCollapsed ? '▸' : '▾') + ' 任务';
    var running = 0;
    S.jobOrder.forEach(function (id) { var j = S.jobs.get(id); if (j && j.status === 'running') running++; });
    if (toggle && running > 0) toggle.textContent = (S.consoleCollapsed ? '▸' : '▾') + ' 任务 (' + running + ' 运行中)';

    // job chips: each finished job gets a close button that removes the job
    // tab and releases its cached logs.
    var chips = '';
    S.jobOrder.forEach(function (id) {
      var j = S.jobs.get(id);
      if (!j) return;
      var finished = j.status !== 'running' && j.status !== 'pending';
      chips += '<span class="job-chip' + (S.selectedJob === id ? ' active' : '') + '">' +
        '<button type="button" class="job-chip-main" data-act="job-select" data-id="' + id + '" title="' + esc(j.title) + '">' +
          '<span class="dot ' + j.status + '"></span><span class="chip-title">' + esc(j.title) + '</span>' +
        '</button>' +
        (finished ? '<button type="button" class="job-chip-close" data-act="job-close" data-id="' + id + '" title="关闭任务并释放日志" aria-label="关闭任务：' + esc(j.title) + '">×</button>' : '') +
        '</span>';
    });
    chips += '<span class="job-chip' + (S.selectedJob === 0 ? ' active' : '') + '">' +
      '<button type="button" class="job-chip-main" data-act="job-select" data-id="0" title="面板操作日志（上传 / 下载 / 删除 / 终端等面板操作记录）">' +
        '<span class="dot"></span><span class="chip-title">操作日志</span>' +
      '</button></span>';
    var chipsEl = $('#job-chips');
    if (chipsEl) chipsEl.innerHTML = chips;

    var targetsEl = $('#console-targets');
    if (!targetsEl) return;
    if (S.selectedJob === 0 || S.selectedJob === null) {
      targetsEl.innerHTML = '';
      renderConsoleLog(true);
      return;
    }
    var job = S.jobs.get(S.selectedJob);
    if (!job) { targetsEl.innerHTML = '<div class="pane-msg">任务不存在</div>'; $('#console-log').innerHTML = ''; return; }
    var targets = job.targets || [];
    if (!targets.some(function (t) { return t.id === S.selectedTarget; })) S.selectedTarget = targets.length ? targets[0].id : null;
    var html = '<div class="job-bar"><span class="dot ' + job.status + '"></span><span class="job-title">' + esc(job.title) + '</span>' + statusBadge(job.status);
    if (job.status === 'running') html += '<button class="btn tiny danger" data-act="job-cancel" data-id="' + job.id + '">取消</button>';
    html += '<button class="btn tiny" data-act="job-detail" data-id="' + job.id + '">详情</button></div>';
    targets.forEach(function (t) {
      var label = STATUS_TEXT[t.status] || t.status;
      var extra = t.status === 'running' && t.activeLabel ? ' · ' + t.activeLabel : (t.error ? ' · ' + t.error : '');
      var hostTags = Array.isArray(t.hostTags) ? t.hostTags : [];
      var hostDisp = t.host || '';
      if (hostTags.length) {
        var suf = ' [' + hostTags.join(', ') + ']';
        if (hostDisp.indexOf(suf) >= 0) hostDisp = hostDisp.replace(suf, '');
      }
      html += '<div class="target-row' + (S.selectedTarget === t.id ? ' active' : '') + '" data-act="target-select" data-id="' + t.id + '" title="' + esc((t.error || '')) + '">' +
        '<span class="dot ' + t.status + '"></span>' +
        '<span class="t-name">' + esc(t.name) + '</span>' +
        '<span class="t-host">' + '<span class="t-host-name">' + esc(hostDisp) + '</span>' + (hostTags.length ? '<span class="t-host-tags">' + tagBadgesHtml(hostTags) + '</span>' : '') + '</span>' +
        '<span class="progress ' + t.status + '"><i style="width:' + (t.percent || 0) + '%"></i></span>' +
        '<span class="t-status st-' + t.status + '">' + esc(label + (t.totalSteps ? ' ' + t.doneSteps + '/' + t.totalSteps : '')) + '</span>' +
      '</div>';
      if (extra && S.selectedTarget === t.id) {
        html += '<div class="small muted" style="padding:0 4px 3px 16px;word-break:break-word">' + esc(t.status === 'running' ? ('正在执行：' + (t.activeLabel || '')) : extra.replace(/^ · /, '')) + '</div>';
      }
    });
    targetsEl.innerHTML = html;
    layoutTagStacks(targetsEl);
    renderConsoleLog(true);
  }

  function logLineHtml(l) {
    return '<div class="ln ' + esc(l.level || 'info') + '"><span class="ts">' + esc(fmtTime(l.ts)) + '</span><span class="tx">' + esc(l.text) + '</span></div>';
  }

  function currentLogLines() {
    if (S.selectedJob === 0 || S.selectedJob === null) return S.opLog || [];
    if (S.selectedTarget === null) return [];
    return S.logs.get(S.selectedJob + ':' + S.selectedTarget) || [];
  }

  function nearBottom(el) {
    return el.scrollHeight - el.scrollTop - el.clientHeight < 40;
  }

  function renderConsoleLog(forceScroll) {
    var logEl = $('#console-log');
    if (!logEl) return;
    var stick = forceScroll === true ? true : nearBottom(logEl);
    var lines = currentLogLines();
    if (!lines.length) {
      logEl.innerHTML = '<div class="empty-log">暂无日志。选择一个任务查看执行日志；点击上方“操作日志”查看面板操作记录。</div>';
      return;
    }
    logEl.innerHTML = lines.map(logLineHtml).join('');
    if (stick) logEl.scrollTop = logEl.scrollHeight;
  }

  function appendLogLines(lines, forceScroll) {
    var logEl = $('#console-log');
    if (!logEl || !lines || !lines.length) return;
    var stick = forceScroll === true ? true : nearBottom(logEl);
    var placeholder = logEl.querySelector('.empty-log');
    if (placeholder) { logEl.innerHTML = ''; }
    logEl.insertAdjacentHTML('beforeend', lines.map(logLineHtml).join(''));
    if (stick) logEl.scrollTop = logEl.scrollHeight;
  }

  function openJobDetail(jobId) {
    var job = S.jobs.get(jobId);
    if (!job) return;
    loadJobDetail(jobId).then(function () {
      showOrUpdateModal('job-detail', {
        title: '任务详情 — ' + job.title, size: 'wide', focus: false,
        render: function (body) {
          var j = S.jobs.get(jobId) || job;
          var html = '<div class="kv mb8">' +
            '<span class="k">状态</span><span class="v">' + statusBadge(j.status) + '</span>' +
            '<span class="k">创建时间</span><span class="v">' + esc(fmtDateTime(j.createdAt)) + '</span>' +
            '<span class="k">开始时间</span><span class="v">' + esc(fmtDateTime(j.startedAt)) + '</span>' +
            '<span class="k">结束时间</span><span class="v">' + esc(fmtDateTime(j.finishedAt)) + '</span>' +
            '<span class="k">并行</span><span class="v">' + (j.parallel ? '是' : '否') + '</span>' +
          '</div>';
          (j.targets || []).forEach(function (t) {
            var lines = S.logs.get(jobId + ':' + t.id) || [];
            html += '<div class="section-title"><span class="step-no">' + t.id + '</span>' + esc(t.name) + ' → ' + esc(t.host) + ' ' + statusBadge(t.status) +
              '<span class="spacer"></span><button class="btn tiny" data-act="job-copy-log" data-job="' + jobId + '" data-target="' + t.id + '">复制日志</button></div>';
            if (t.error) html += '<div class="hint-box err">' + esc(t.error) + '</div>';
            html += '<div class="log" style="max-height:220px;margin:0 0 10px">' + (lines.length ? lines.map(logLineHtml).join('') : '<div class="empty-log">（无日志）</div>') + '</div>';
          });
          body.innerHTML = html;
        },
        footer: function (foot) { foot.innerHTML = '<button class="btn" data-act="modal-close">关闭</button>'; }
      });
    });
  }

  // ---------------------------------------------------------------------
  // SFTP tab
  // ---------------------------------------------------------------------

  var SFTP_SPLIT_MIN_PANE = 120; // px each pane keeps when dragging the splitter

  // Remote pane's share of the SFTP height (0..1); default 50/50.
  function sftpSplitRatio() {
    return (typeof S.sftp.splitRatio === 'number' && isFinite(S.sftp.splitRatio)) ? S.sftp.splitRatio : 0.5;
  }

  // Minimum remote share that still leaves both panes at least
  // SFTP_SPLIT_MIN_PANE pixels tall.
  function sftpMinSplitRatio() {
    var box = $('.sftp-panes');
    if (!box) return 0.15;
    var avail = Math.max(1, box.clientHeight - 10);
    return Math.min(0.45, SFTP_SPLIT_MIN_PANE / avail);
  }

  function sftpClampSplitRatio(r) {
    var minR = sftpMinSplitRatio();
    return Math.max(minR, Math.min(1 - minR, r));
  }

  // Applies the current ratio to both panes (flex-grow weights with flex-basis
  // 0 keep them filling the area proportionally at any container size).
  function sftpApplySplitRatio(save) {
    var ratio = sftpSplitRatio();
    var rp = $('.pane-remote'), lp = $('.pane-local');
    if (rp) rp.style.flexGrow = String(ratio);
    if (lp) lp.style.flexGrow = String(1 - ratio);
    var sp = $('.sftp-splitter');
    if (sp) sp.setAttribute('aria-valuenow', String(Math.round(ratio * 100)));
    if (save) {
      var saved = (S.sftp.splitRatio == null) ? null : Math.round(S.sftp.splitRatio * 1000) / 1000;
      S.sftp.splitRatio = saved;
      persistUi({ sftpSplitRatio: saved });
    }
  }

  var SFTP_HOST_MIN_W = 90; // px kept for the host selector / tag area when dragging
  // Default host-bar split: 85% selector / 15% tag area (null = default).
  var SFTP_HOST_DEFAULT_RATIO = 0.85;

  // Host bar split: share of the host selector (0..1) vs the tag area; the
  // Connect/Disconnect button is fixed and not part of the split.
  // Default 85/15 (selector 85%, tag area 15%).
  function sftpHostRatio() {
    return (typeof S.sftp.hostRatio === 'number' && isFinite(S.sftp.hostRatio)) ? S.sftp.hostRatio : SFTP_HOST_DEFAULT_RATIO;
  }
  function sftpHostBarAvail() {
    var bar = $('#sftp-hostbar');
    if (!bar) return 0;
    var sp = $('#sftp-host-splitter');
    var btn = bar.querySelector('[data-act="sftp-connect"]');
    return Math.max(0, bar.clientWidth - (sp ? sp.offsetWidth : 0) - (btn ? btn.offsetWidth : 0) - 8);
  }
  function sftpClampHostRatio(r) {
    var avail = sftpHostBarAvail();
    if (!(avail > 0)) return Math.max(0.05, Math.min(0.95, r));
    var minR = Math.min(0.5, SFTP_HOST_MIN_W / avail);
    return Math.max(minR, Math.min(1 - minR, r));
  }
  function sftpApplyHostRatio(save) {
    var ratio = sftpHostRatio();
    var sel = $('#sftp-host-sel'), tags = $('#sftp-host-tags');
    if (sel) sel.style.flexGrow = String(ratio);
    if (tags) tags.style.flexGrow = String(1 - ratio);
    var sp = $('#sftp-host-splitter');
    if (sp) sp.setAttribute('aria-valuenow', String(Math.round(ratio * 100)));
    if (save) {
      var saved = (S.sftp.hostRatio == null) ? null : Math.round(S.sftp.hostRatio * 1000) / 1000;
      S.sftp.hostRatio = saved;
      persistUi({ sftpHostRatio: saved });
    }
    if (tags) layoutTagStack(tags.querySelector('.tag-badges'));
  }

  function sftpStateOf(pane) {
    return pane === 'remote' ? S.sftp.remote : S.sftp.local;
  }

  function sftpPaneListEl(pane) {
    return $(pane === 'remote' ? '#sftp-remote-list' : '#sftp-local-list');
  }

  // Prefix used to find descendants of `path` for the collapse cascade.
  function sftpChildPrefix(path, pane) {
    var p = String(path || '');
    if (/[\\/]$/.test(p)) return p;
    var sep = pane === 'remote' ? '/' : ((p.indexOf('\\') >= 0 || /^[A-Za-z]:/.test(p)) ? '\\' : '/');
    return p + sep;
  }

  // Parent path of an entry (for keyboard Left on a collapsed/leaf row).
  function sftpEntryParent(path, pane) {
    var p = String(path || '');
    if (pane === 'remote') return p.replace(/\/[^\/]+$/, '') || '/';
    var m = p.match(/^([A-Za-z]:[\\/])(.+)$/);
    if (m) {
      var rest = m[2].replace(/[\\/]+$/, '');
      if (rest.indexOf('\\') < 0 && rest.indexOf('/') < 0) return m[1];
      return p.replace(/[\\/][^\\/]+$/, '');
    }
    var up = p.replace(/[\\/][^\\/]+$/, '');
    if (up === p) return '';
    return up || '/';
  }

  function sftpVisibleEntries(pane) {
    var st = sftpStateOf(pane);
    var out = [];
    function walk(entries) {
      (entries || []).forEach(function (e) {
        out.push(e);
        if (e.isDir && st.expanded.has(e.path)) {
          var c = st.children[e.path];
          if (c && c.loaded) walk(c.entries);
        }
      });
    }
    walk(pane === 'local' && st.isRoots ? st.roots : st.entries);
    return out;
  }

  // Keeps the selected row inside the visible part of a pane list when moving
  // the selection from the keyboard.
  function sftpScrollSelectedIntoView(pane) {
    var list = sftpPaneListEl(pane);
    if (!list) return;
    var row = list.querySelector('.tree-row.selected');
    if (!row) return;
    var lr = list.getBoundingClientRect(), rr = row.getBoundingClientRect();
    if (rr.top < lr.top) list.scrollTop -= (lr.top - rr.top);
    else if (rr.bottom > lr.bottom) list.scrollTop += (rr.bottom - lr.bottom);
  }

  function sftpActiveHostId() {
    var hosts = S.state.config.sshServers || [];
    if (S.sftp.hostId && hosts.some(function (h) { return h.id === S.sftp.hostId; })) return S.sftp.hostId;
    if (S.state.ui.selectedHost && hosts.some(function (h) { return h.id === S.state.ui.selectedHost; })) return S.state.ui.selectedHost;
    return hosts.length ? hosts[0].id : null;
  }

  function sftpEnsureConnected() {
    if (!S.sftp.connected) { toast('请先点击“连接”按钮连接主机。', 'warn'); return false; }
    return true;
  }

  function sftpDisconnect() {
    S.sftp.connected = false;
    S.sftp.remote = { path: '', parent: undefined, entries: [], selected: new Set(), loading: false, error: '', loaded: false, expanded: new Set(), children: {}, index: {} };
    renderSftp();
  }

  async function sftpConnect(hostId) {
    hostId = hostId || sftpActiveHostId();
    if (!hostId) return;
    S.sftp.hostId = hostId;
    S.sftp.connected = true;
    var localInit = S.sftp.local.loaded && !S.sftp.local.isRoots ? S.sftp.local.path : ((S.state.ui && S.state.ui.localDir) || S.state.projectRoot || '');
    var jobs = [sftpRemoteLoad(S.sftp.lastRemote[hostId] !== undefined ? S.sftp.lastRemote[hostId] : '')];
    if (!S.sftp.local.loaded) jobs.push(sftpLocalLoad(localInit));
    renderSftp();
    await Promise.all(jobs);
  }

  function sftpSortEntries(entries) {
    return (entries || []).slice().sort(function (a, b) {
      if (!!a.isDir !== !!b.isDir) return a.isDir ? -1 : 1;
      return String(a.name || '').localeCompare(String(b.name || ''), undefined, { numeric: true, sensitivity: 'base' });
    });
  }

  function sftpIndexEntries(entries, idx) {
    (entries || []).forEach(function (e) { idx[e.path] = e; });
    return idx;
  }

  async function sftpRemoteLoad(path) {
    var hostId = S.sftp.hostId;
    if (!hostId || !S.sftp.connected) return;
    var r = S.sftp.remote;
    r.loading = true; r.error = '';
    renderSftp();
    try {
      var res = await withAuth(function () { return rpc('list-remote', { hostId: hostId, path: path || '' }, 60000); });
      if (S.sftp.hostId !== hostId) return;
      var rootEntries = sftpSortEntries(res.entries || []);
      var idx = sftpIndexEntries(rootEntries, {});
      S.sftp.remote = {
        path: res.path, parent: res.parent, entries: rootEntries, selected: new Set(),
        loading: false, error: '', loaded: true, expanded: new Set(), children: {}, index: idx
      };
      S.sftp.lastRemote[hostId] = res.path;
      if (res.path) { rememberPath('remote', res.path); persistUi({}); }
    } catch (e) {
      if (S.sftp.hostId !== hostId) return;
      S.sftp.remote.loading = false;
      S.sftp.remote.loaded = true;
      S.sftp.remote.entries = [];
      S.sftp.remote.selected = new Set();
      S.sftp.remote.error = e && e.cancelled ? '已取消' : ((e && e.message) || '读取远程目录失败');
      if (e && e.code === 'auth') showError(e); else if (!e.cancelled) showError(e);
    }
    renderSftp();
  }

  async function sftpRemoteToggle(path) {
    var hostId = S.sftp.hostId;
    if (!hostId || !S.sftp.connected) return;
    var r = S.sftp.remote;
    if (r.expanded.has(path)) {
      // Collapsing a node also collapses every expanded descendant, matching the IDE tree.
      r.expanded.delete(path);
      var prefix = path.replace(/\/+$/, '') + '/';
      Array.from(r.expanded).forEach(function (p) {
        if (p.indexOf(prefix) === 0) r.expanded.delete(p);
      });
      var hadDescendant = Array.from(r.selected).some(function (p) { return p.indexOf(prefix) === 0; });
      if (hadDescendant) {
        r.selected = new Set([path]);
        r.lead = path;
        r.anchor = path;
      }
      renderSftp();
      return;
    }
    r.expanded.add(path);
    var cached = r.children[path];
    if (cached && cached.loaded) { renderSftp(); return; }
    var rootPath = r.path;
    r.children[path] = { entries: [], loading: true, error: '', loaded: false };
    renderSftp();
    try {
      var res = await withAuth(function () { return rpc('list-remote', { hostId: hostId, path: path }, 60000); });
      if (S.sftp.hostId !== hostId || S.sftp.remote.path !== rootPath) return;
      var entries = sftpSortEntries(res.entries || []);
      S.sftp.remote.children[path] = { entries: entries, loading: false, error: '', loaded: true };
      sftpIndexEntries(entries, S.sftp.remote.index);
    } catch (e) {
      if (S.sftp.hostId !== hostId || S.sftp.remote.path !== rootPath) return;
      S.sftp.remote.children[path] = {
        entries: [],
        loading: false,
        error: e && e.cancelled ? '已取消' : ((e && e.message) || '读取远程目录失败'),
        loaded: true
      };
      if (e && e.code === 'auth') showError(e); else if (e && !e.cancelled) showError(e);
    }
    renderSftp();
  }

  // Refreshes the root and every currently expanded folder, keeping the expanded
  // nodes and still-existing selections (IDE's "Refresh" behaviour).
  async function sftpRemoteRefreshAll() {
    var hostId = S.sftp.hostId;
    if (!hostId || !S.sftp.connected) return;
    var prev = S.sftp.remote;
    if (!prev.loaded) { sftpRemoteLoad(prev.path || ''); return; }
    var rootPath = prev.path || '';
    var expanded = Array.from(prev.expanded);
    var selected = new Set(prev.selected);
    var paths = [rootPath].concat(expanded.filter(function (p) { return p !== rootPath; }));
    var results = [];
    for (var i = 0; i < paths.length; i++) {
      try {
        var res = await withAuth(function () { return rpc('list-remote', { hostId: hostId, path: paths[i] }, 60000); });
        if (S.sftp.hostId !== hostId || S.sftp.remote.path !== rootPath) return;
        results.push({ ok: true, path: paths[i], res: res });
      } catch (e) {
        if (e && e.code === 'auth') showError(e); else if (e && !e.cancelled) showError(e);
        results.push({ ok: false, path: paths[i], error: e && e.cancelled ? '已取消' : ((e && e.message) || '读取远程目录失败') });
      }
    }
    if (S.sftp.hostId !== hostId || S.sftp.remote.path !== rootPath) return;
    var rootResult = results[0];
    if (!rootResult || !rootResult.ok) {
      S.sftp.remote.error = rootResult ? rootResult.error : '读取远程目录失败';
      S.sftp.remote.loading = false;
      S.sftp.remote.loaded = true;
      renderSftp();
      return;
    }
    var rootEntries = sftpSortEntries(rootResult.res.entries || []);
    var idx = sftpIndexEntries(rootEntries, {});
    var children = {};
    var nextExpanded = new Set();
    results.slice(1).forEach(function (item) {
      if (item.ok) {
        var entries = sftpSortEntries(item.res.entries || []);
        children[item.path] = { entries: entries, loading: false, error: '', loaded: true };
        sftpIndexEntries(entries, idx);
        nextExpanded.add(item.path);
      } else {
        children[item.path] = { entries: [], loading: false, error: item.error, loaded: true };
        nextExpanded.add(item.path);
      }
    });
    var nextSelected = new Set();
    selected.forEach(function (p) { if (idx[p]) nextSelected.add(p); });
    S.sftp.remote = {
      path: rootResult.res.path, parent: rootResult.res.parent, entries: rootEntries,
      selected: nextSelected, loading: false, error: '', loaded: true,
      expanded: nextExpanded, children: children, index: idx
    };
    S.sftp.lastRemote[hostId] = rootResult.res.path;
    renderSftp();
  }

  async function sftpLocalLoad(path) {
    var prev = S.sftp.local;
    var epoch = (prev.epoch || 0) + 1;
    S.sftp.local = Object.assign({}, prev, { loading: true, error: '', epoch: epoch });
    renderSftp();
    try {
      var res = await rpc('list-local', { path: path || '' });
      if (S.sftp.local.epoch !== epoch) return;
      var entries = sftpSortEntries(res.entries || []);
      var roots = res.roots || [];
      S.sftp.local = {
        path: res.isRoots ? '' : (res.path || ''), parent: res.parent, entries: entries, roots: roots,
        selected: new Set(), loading: false, error: '', loaded: true, isRoots: !!res.isRoots,
        expanded: new Set(), children: {}, index: sftpIndexEntries(entries.concat(roots), {}), epoch: epoch
      };
      if (!res.isRoots) { rememberPath('local', res.path); persistUi({ localDir: res.path }); }
    } catch (e) {
      if (S.sftp.local.epoch !== epoch) return;
      S.sftp.local = Object.assign({}, S.sftp.local, {
        loading: false, loaded: true, error: (e && e.message) || '读取本地目录失败',
        entries: [], roots: [], selected: new Set(), isRoots: false,
        expanded: new Set(), children: {}, index: {}
      });
    }
    renderSftp();
  }

  // Lazily expands a local folder inline (same model as the remote tree).
  // In the drive-roots view a "folder" is a drive: toggling enters that drive.
  async function sftpLocalToggle(path) {
    var l = S.sftp.local;
    if (l.isRoots) { sftpLocalLoad(path); return; }
    if (l.expanded.has(path)) {
      l.expanded.delete(path);
      var prefix = sftpChildPrefix(path, 'local');
      Array.from(l.expanded).forEach(function (p) { if (p.indexOf(prefix) === 0) l.expanded.delete(p); });
      var hadDescendant = Array.from(l.selected).some(function (p) { return p.indexOf(prefix) === 0; });
      if (hadDescendant) {
        l.selected = new Set([path]);
        l.lead = path;
        l.anchor = path;
      }
      renderSftp();
      return;
    }
    l.expanded.add(path);
    var cached = l.children[path];
    if (cached && cached.loaded) { renderSftp(); return; }
    var epoch = l.epoch || 0;
    var rootPath = l.path;
    l.children[path] = { entries: [], loading: true, error: '', loaded: false };
    renderSftp();
    try {
      var res = await rpc('list-local', { path: path });
      if (S.sftp.local.epoch !== epoch || S.sftp.local.isRoots || S.sftp.local.path !== rootPath) return;
      var entries = sftpSortEntries(res.entries || []);
      S.sftp.local.children[path] = { entries: entries, loading: false, error: '', loaded: true };
      sftpIndexEntries(entries, S.sftp.local.index);
    } catch (e) {
      if (S.sftp.local.epoch !== epoch || S.sftp.local.isRoots || S.sftp.local.path !== rootPath) return;
      S.sftp.local.children[path] = {
        entries: [], loading: false,
        error: (e && e.message) || '读取本地目录失败', loaded: true
      };
    }
    renderSftp();
  }

  // Reloads the local root and every expanded folder, keeping expanded state
  // and still-existing selections (mirrors the remote pane refresh).
  async function sftpLocalRefreshAll() {
    var prev = S.sftp.local;
    if (!prev.loaded || prev.isRoots) { sftpLocalLoad(prev.isRoots ? '' : (prev.path || '')); return; }
    var epoch = prev.epoch || 0;
    var rootPath = prev.path || '';
    var expanded = Array.from(prev.expanded);
    var selected = new Set(prev.selected);
    var paths = [rootPath].concat(expanded.filter(function (p) { return p !== rootPath; }));
    var results = [];
    for (var i = 0; i < paths.length; i++) {
      try {
        var res = await rpc('list-local', { path: paths[i] });
        if (S.sftp.local.epoch !== epoch || S.sftp.local.path !== rootPath) return;
        results.push({ ok: true, path: paths[i], res: res });
      } catch (e) {
        results.push({ ok: false, path: paths[i], error: (e && e.message) || '读取本地目录失败' });
      }
    }
    if (S.sftp.local.epoch !== epoch || S.sftp.local.path !== rootPath) return;
    var rootResult = results[0];
    if (!rootResult || !rootResult.ok) {
      S.sftp.local.error = rootResult ? rootResult.error : '读取本地目录失败';
      S.sftp.local.loading = false;
      S.sftp.local.loaded = true;
      renderSftp();
      return;
    }
    var rootEntries = sftpSortEntries(rootResult.res.entries || []);
    var idx = sftpIndexEntries(rootEntries, {});
    var children = {};
    var nextExpanded = new Set();
    results.slice(1).forEach(function (item) {
      if (item.ok) {
        var entries = sftpSortEntries(item.res.entries || []);
        children[item.path] = { entries: entries, loading: false, error: '', loaded: true };
        sftpIndexEntries(entries, idx);
        nextExpanded.add(item.path);
      } else {
        children[item.path] = { entries: [], loading: false, error: item.error, loaded: true };
        nextExpanded.add(item.path);
      }
    });
    var nextSelected = new Set();
    selected.forEach(function (p) { if (idx[p]) nextSelected.add(p); });
    S.sftp.local = Object.assign({}, S.sftp.local, {
      entries: rootEntries, selected: nextSelected, loading: false, error: '', loaded: true,
      expanded: nextExpanded, children: children, index: idx
    });
    renderSftp();
  }

  var SFTP_SVGS = {
    chevronRight: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M6 3.6 10.4 8 6 12.4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    chevronDown: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M3.6 6 8 10.4 12.4 6" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    folder: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M1.5 3.3h4.3l1.4 1.5h7.3v7.9h-13z" fill="currentColor" opacity=".16"/><path d="M1.5 3.3h4.3l1.4 1.5h7.3v7.9h-13z" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round"/></svg>',
    file: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M3.5 1.8h5.8l3.2 3.2v9.2h-9z" fill="currentColor" opacity=".08"/><path d="M3.5 1.8h5.8l3.2 3.2v9.2h-9z" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round"/><path d="M9.3 1.8v3.2h3.2" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round"/></svg>',
    text: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M3.5 1.8h5.8l3.2 3.2v9.2h-9z" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round"/><path d="M9.3 1.8v3.2h3.2M5.5 7.6h5M5.5 9.8h5M5.5 12h3.2" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    cfg: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M2.2 4.6h11.6M2.2 8h11.6M2.2 11.4h11.6" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/><circle cx="5.2" cy="4.6" r="1.5" fill="var(--bg,#fff)" stroke="currentColor" stroke-width="1.2"/><circle cx="10.4" cy="8" r="1.5" fill="var(--bg,#fff)" stroke="currentColor" stroke-width="1.2"/><circle cx="6.2" cy="11.4" r="1.5" fill="var(--bg,#fff)" stroke="currentColor" stroke-width="1.2"/></svg>',
    script: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><rect x="1.6" y="2.5" width="12.8" height="11" rx="1.4" fill="currentColor" opacity=".1"/><rect x="1.6" y="2.5" width="12.8" height="11" rx="1.4" fill="none" stroke="currentColor" stroke-width="1.1"/><path d="M4.2 5.8 6.6 8l-2.4 2.2M7.8 10.3h4" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    archive: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><rect x="2.2" y="3.2" width="11.6" height="9.6" rx="1.2" fill="currentColor" opacity=".12"/><rect x="2.2" y="3.2" width="11.6" height="9.6" rx="1.2" fill="none" stroke="currentColor" stroke-width="1.1"/><path d="M8 3.2v2.1M8 6.5v1.8M8 9.5v1.7" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linecap="round"/></svg>',
    code: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M7.2 4.4 4.4 8l2.8 3.6M8.8 4.4 11.6 8l-2.8 3.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    json: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M6 3.4c-1.8 0-1.6 1.4-1.6 2.3 0 1.2-.5 1.7-1.5 2.3 1 .6 1.5 1.1 1.5 2.3 0 .9-.2 2.3 1.6 2.3M10 3.4c1.8 0 1.6 1.4 1.6 2.3 0 1.2.5 1.7 1.5 2.3-1 .6-1.5 1.1-1.5 2.3 0 .9.2 2.3-1.6 2.3" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/></svg>',
    java: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M4.3 6h7.2v3.6a3.2 3.2 0 0 1-3.2 3.2H7.5a3.2 3.2 0 0 1-3.2-3.2z" fill="currentColor" opacity=".14"/><path d="M4.3 6h7.2v3.6a3.2 3.2 0 0 1-3.2 3.2H7.5a3.2 3.2 0 0 1-3.2-3.2zM11.5 6.7h1.2a1.8 1.8 0 0 1 0 3.6h-1.2M6 2.8c-.8.8.8 1.2 0 2M8.4 2.4c-.8.8.8 1.2 0 2" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    image: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><rect x="2" y="3" width="12" height="10" rx="1.3" fill="currentColor" opacity=".1"/><rect x="2" y="3" width="12" height="10" rx="1.3" fill="none" stroke="currentColor" stroke-width="1.1"/><circle cx="5.8" cy="6.2" r="1.1" fill="currentColor"/><path d="M2.8 11.6 6.2 8.4l2 1.9 2.3-2.3 2.8 3.6" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    link: '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M6.6 9.4a2.8 2.8 0 0 1 0-4l1.6-1.6a2.8 2.8 0 0 1 4 4l-.9.9M9.4 6.6a2.8 2.8 0 0 1 0 4l-1.6 1.6a2.8 2.8 0 0 1-4-4l.9-.9" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/></svg>'
  };

  function sftpFileIconKind(name) {
    var n = String(name || '').toLowerCase();
    var base = n;
    var ext = n.indexOf('.') >= 0 ? n.slice(n.lastIndexOf('.')) : '';
    if (base === '.bashrc' || base === '.bash_profile' || base === '.profile' || base === '.zshrc') return 'script';
    if (/^(\.toml|\.ya?ml|\.ini|\.conf|\.cfg|\.properties|\.env)$/.test(ext)) return 'cfg';
    if (ext === '.json') return 'json';
    if (ext === '.xml' || ext === '.html' || ext === '.htm' || ext === '.css' || ext === '.scss') return 'code';
    if (/^(\.sh|\.bash|\.zsh|\.bat|\.cmd|\.ps1)$/.test(ext)) return 'script';
    if (/^(\.txt|\.md|\.log|\.rst)$/.test(ext)) return 'text';
    if (/^(\.zip|\.tar|\.gz|\.tgz|\.7z|\.rar)$/.test(ext)) return 'archive';
    if (/^(\.jar|\.war)$/.test(ext)) return 'archive';
    if (/^(\.java|\.kt|\.kts|\.class)$/.test(ext)) return 'java';
    if (/^(\.png|\.jpe?g|\.gif|\.bmp|\.webp|\.svg|\.ico)$/.test(ext)) return 'image';
    if (/^(\.js|\.mjs|\.cjs|\.ts|\.tsx|\.jsx|\.py|\.go|\.rs|\.c|\.h|\.cpp|\.cs|\.rb|\.php|\.vue)$/.test(ext)) return 'code';
    if (ext) return 'file';
    return 'text';
  }

  function sftpIconHtml(kind, extraClass) {
    return '<span class="tree-icon ' + esc(kind) + (extraClass ? ' ' + extraClass : '') + '">' + (SFTP_SVGS[kind] || SFTP_SVGS.file) + '</span>';
  }

  // Renders a pane's tree recursively: directories first sorted by name,
  // chevron + 16px SVG icon + label. Both the remote and the local pane use the
  // exact same row markup and interaction model (OpenIDEA's Remote Host tree).
  function sftpTreeHtml(pane, entries, depth) {
    var st = sftpStateOf(pane);
    var rootsView = pane === 'local' && st.isRoots;
    return sftpSortEntries(entries).map(function (e) {
      var sel = st.selected.has(e.path);
      var canExpand = e.isDir && !rootsView;
      var expanded = !!(canExpand && st.expanded.has(e.path));
      var kind = e.isDir ? 'folder' : (e.isSymlink ? 'link' : sftpFileIconKind(e.name));
      var chevron = canExpand
        ? '<span class="tree-chevron' + (expanded ? ' open' : '') + '" data-act="sftp-toggle" data-pane="' + pane + '" data-path="' + esc(e.path) + '" title="' + (expanded ? '折叠目录' : '展开目录') + '">' + (expanded ? SFTP_SVGS.chevronDown : SFTP_SVGS.chevronRight) + '</span>'
        : '<span class="tree-chevron leaf">' + SFTP_SVGS.chevronRight + '</span>';
      var row = '<div class="list-row tree-row' + (sel ? ' selected' : '') + '" style="padding-left:' + (6 + depth * 16) + 'px" data-act="sftp-row" data-pane="' + pane + '" data-path="' + esc(e.path) + '" data-dir="' + (e.isDir ? '1' : '0') + '" data-roots="' + (rootsView ? '1' : '0') + '" data-depth="' + depth + '">' +
        chevron + sftpIconHtml(kind) + '<span class="name' + (e.isLink ? ' muted' : '') + '" title="' + esc(e.name) + '">' + esc(e.name) + '</span></div>';
      if (canExpand && expanded) {
        var child = st.children[e.path];
        row += '<div class="tree-children" data-parent="' + esc(e.path) + '">';
        if (!child || child.loading) row += '<div class="pane-msg small tree-msg"><span class="spinner"></span> 正在读取目录…</div>';
        else if (child.error) row += '<div class="pane-msg err small tree-msg">' + esc(child.error) + '</div>';
        else if (!child.entries.length) row += '<div class="pane-msg small tree-msg">空目录</div>';
        else row += sftpTreeHtml(pane, child.entries, depth + 1);
        row += '</div>';
      }
      return row;
    }).join('');
  }

  function sftpRemoteVisibleEntries() { return sftpVisibleEntries('remote'); }

  function renderSftp() {
    tagTipHide();
    var root = $('#tab-sftp');
    if (!root) return;
    // Re-rendering replaces the pane list elements; remember their scroll
    // offsets (and listed path) so a selection refresh does not jump to the top.
    var prevRemote = $('#sftp-remote-list'), prevLocal = $('#sftp-local-list');
    var remoteFocused = !!(prevRemote && document.activeElement === prevRemote);
    var localFocused = !!(prevLocal && document.activeElement === prevLocal);
    var remoteScroll = prevRemote ? [prevRemote.scrollTop, prevRemote.scrollLeft] : null;
    var localScroll = prevLocal ? [prevLocal.scrollTop, prevLocal.scrollLeft] : null;
    var remotePathKey = prevRemote ? (prevRemote.getAttribute('data-path') || '') : null;
    var localPathKey = prevLocal ? (prevLocal.getAttribute('data-path') || '') : null;
    var hosts = S.state.config.sshServers || [];
    var hostId = sftpActiveHostId();
    if (!hosts.length) {
      root.innerHTML = '<div class="empty"><div class="big">🗂️</div><div>还没有可连接的主机</div><p>请先在“主机”页添加主机。</p><button class="btn primary" data-act="new-host">＋ 添加主机</button></div>';
      return;
    }
    if (hostId && !S.sftp.hostId) S.sftp.hostId = hostId;
    var sftpHost = hostById(S.sftp.hostId || hostId);
    var r = S.sftp.remote, l = S.sftp.local;
    var ratio = sftpSplitRatio();
    var hostRatio = sftpHostRatio();
    var hostOptions = hosts.map(function (h) {
      return '<option value="' + h.id + '"' + (h.id === S.sftp.hostId ? ' selected' : '') + '>' + esc(h.username + '@' + h.ip + ':' + h.port + (h.description ? ' — ' + h.description : '')) + '</option>';
    }).join('');
    var html = '<datalist id="sftp-remote-history">' + S.sftp.remoteHistory.map(function (p) { return '<option value="' + esc(p) + '"></option>'; }).join('') + '</datalist>' +
      '<datalist id="sftp-local-history">' + S.sftp.localHistory.map(function (p) { return '<option value="' + esc(p) + '"></option>'; }).join('') + '</datalist>';

    // Remote pane: host bar (selector + resizable tag area + Connect) then the
    // shared path bar / tools / tree.
    html += '<div class="sftp-panes">';
    html += '<div class="pane pane-remote" style="flex-grow:' + ratio + '">' +
      '<div class="pane-hostbar" id="sftp-hostbar">' +
        '<select id="sftp-host-sel" data-change="sftp-host" title="选择主机" style="flex:' + hostRatio + ' 1 0">' + hostOptions + '</select>' +
        '<div class="hostbar-splitter" id="sftp-host-splitter" role="separator" aria-orientation="vertical" aria-label="调整主机选择框与标签区宽度" aria-valuemin="0" aria-valuemax="100" aria-valuenow="' + Math.round(hostRatio * 100) + '" tabindex="0" title="拖动调整主机选择框 / 标签区比例，双击恢复默认 85/15；聚焦后 ←/→ 微调，Home 复位"></div>' +
        '<div class="pane-host-tags" id="sftp-host-tags" style="flex:' + (1 - hostRatio) + ' 1 0">' + (sftpHost ? tagBadgesHtml(sftpHost.tags) : '') + '</div>' +
        '<button class="btn small' + (S.sftp.connected ? '' : ' primary') + '" data-act="sftp-connect">' + (S.sftp.connected ? '断开' : '连接') + '</button>' +
      '</div>' +
      '<div class="pane-head"><span class="pane-title">远端</span>' +
      '<button class="btn tiny" data-act="sftp-pane-up" data-pane="remote"' + (r.parent === null || r.parent === undefined ? ' disabled' : '') + ' title="上级目录（Parent Folder）">↑</button>' +
      '<button class="btn tiny" data-act="sftp-pane-home" data-pane="remote" title="主目录（~）">~</button>' +
      '<input class="path-input" id="sftp-remote-path" type="text" list="sftp-remote-history" autocomplete="off" value="' + esc(r.path || '') + '" placeholder="~" title="输入路径后按回车跳转；下拉可选择最近访问的目录">' +
      '<button class="btn tiny" data-act="sftp-pane-go" data-pane="remote">转到</button></div>' +
      '<div class="pane-tools">' +
        '<button class="btn tiny primary" data-act="sftp-download" title="把远端选中的文件/目录下载到当前本地目录">↓ 下载所选</button>' +
        '<button class="btn tiny" data-act="sftp-mkdir">新建文件夹</button>' +
        '<button class="btn tiny" data-act="sftp-rename" title="重命名选中的单项">重命名</button>' +
        '<button class="btn tiny danger" data-act="sftp-delete">删除</button>' +
        '<button class="btn tiny" data-act="sftp-chmod" title="修改权限（如 755）">权限</button>' +
        '<button class="btn tiny" data-act="sftp-terminal" title="在远端当前目录打开终端">终端</button>' +
        '<span class="spacer"></span>' +
        '<button class="btn tiny" data-act="sftp-pane-refresh" data-pane="remote"' + (S.sftp.connected ? '' : ' disabled') + ' title="刷新当前远端目录与已展开的目录">⟳ 刷新</button>' +
        '<button class="btn tiny" data-act="sftp-pane-collapse-all" data-pane="remote"' + (S.sftp.connected ? '' : ' disabled') + ' title="折叠全部目录">⇈ 折叠全部</button>' +
      '</div><div class="pane-list" id="sftp-remote-list" tabindex="0" data-path="' + esc(r.path || '') + '">';
    if (!S.sftp.connected) html += '<div class="pane-msg">未连接：点击上方“连接”按钮读取远端目录。</div>';
    else if (r.loading) html += '<div class="pane-msg"><span class="spinner"></span> 正在读取远程目录…</div>';
    else if (r.error) html += '<div class="pane-msg err">' + esc(r.error) + '</div>';
    else if (!r.loaded) html += '<div class="pane-msg">点击“连接”读取远程目录。</div>';
    else if (!r.entries.length) html += '<div class="pane-msg">空目录</div>';
    else html += sftpTreeHtml('remote', r.entries, 0);
    html += '</div></div>';
    html += '<div class="sftp-splitter" role="separator" aria-orientation="horizontal" aria-label="调整远端与本地窗格高度" aria-valuemin="0" aria-valuemax="100" aria-valuenow="' + Math.round(ratio * 100) + '" tabindex="0" title="拖动调整远端 / 本地窗格比例，双击恢复 50/50；聚焦后 ↑/↓ 微调，Home 复位"></div>';

    // Local pane (mirrors the remote pane: ↑ / ~ / path input / Go, same tools row)
    html += '<div class="pane pane-local" style="flex-grow:' + (1 - ratio) + '"><div class="pane-head"><span class="pane-title">本地</span>' +
      '<button class="btn tiny" data-act="sftp-pane-up" data-pane="local"' + (l.parent === null || l.parent === undefined || l.isRoots ? ' disabled' : '') + ' title="上级目录（Parent Folder）">↑</button>' +
      '<button class="btn tiny" data-act="sftp-pane-home" data-pane="local" title="用户主目录（~）">~</button>' +
      '<input class="path-input" id="sftp-local-path" type="text" list="sftp-local-history" autocomplete="off" value="' + esc(l.isRoots ? '' : (l.path || '')) + '" placeholder="本地目录路径（~ 表示用户主目录）" title="输入路径后按回车跳转；支持绝对路径与 ~；项目外目录需授予 process:powershell 或 fs.read">' +
      '<button class="btn tiny" data-act="sftp-pane-go" data-pane="local">转到</button></div>' +
      '<div class="pane-tools">' +
        '<button class="btn tiny primary" data-act="sftp-upload" title="把本地窗格选中的文件/目录上传到当前远端目录">↑ 上传所选</button>' +
        '<button class="btn tiny" data-act="sftp-local-project" title="跳转到当前项目根目录">项目根目录</button>' +
        '<button class="btn tiny" data-act="sftp-local-drives" title="显示磁盘根目录">磁盘根</button>' +
        '<button class="btn tiny" data-act="sftp-local-browse" title="使用系统目录选择框">浏览…</button>' +
        '<span class="spacer"></span>' +
        '<button class="btn tiny" data-act="sftp-pane-refresh" data-pane="local" title="刷新当前本地目录与已展开的目录">⟳ 刷新</button>' +
        '<button class="btn tiny" data-act="sftp-pane-collapse-all" data-pane="local" title="折叠全部目录">⇈ 折叠全部</button>' +
      '</div><div class="pane-list" id="sftp-local-list" tabindex="0" data-path="' + esc(l.isRoots ? ':roots' : (l.path || '')) + '">';
    if (l.loading) html += '<div class="pane-msg"><span class="spinner"></span> 正在读取本地目录…</div>';
    else if (l.error) html += '<div class="pane-msg err">' + esc(l.error) + '</div><div class="pane-msg"><button class="btn tiny" data-act="sftp-local-drives">查看磁盘根目录</button> <button class="btn tiny" data-act="sftp-local-project">打开项目根目录</button></div>';
    else if (l.isRoots) html += l.roots.length ? sftpTreeHtml('local', l.roots, 0) : '<div class="pane-msg">没有可用的磁盘。</div>';
    else if (!l.loaded) html += '<div class="pane-msg">尚未加载本地目录。</div>';
    else if (!l.entries.length) html += '<div class="pane-msg">空目录</div>';
    else html += sftpTreeHtml('local', l.entries, 0);
    html += '</div></div>';
    html += '</div>'; // .sftp-panes

    root.innerHTML = html;
    var nextRemote = $('#sftp-remote-list'), nextLocal = $('#sftp-local-list');
    if (nextRemote && remoteScroll && remotePathKey === (nextRemote.getAttribute('data-path') || '')) {
      nextRemote.scrollTop = remoteScroll[0];
      nextRemote.scrollLeft = remoteScroll[1];
    }
    if (nextLocal && localScroll && localPathKey === (nextLocal.getAttribute('data-path') || '')) {
      nextLocal.scrollTop = localScroll[0];
      nextLocal.scrollLeft = localScroll[1];
    }
    if (nextRemote && remoteFocused) { try { nextRemote.focus({ preventScroll: true }); } catch (e) {} }
    if (nextLocal && localFocused) { try { nextLocal.focus({ preventScroll: true }); } catch (e) {} }
    sftpApplyHostRatio(false);
    layoutTagStacks(root);
  }

  function sftpSelectedEntries(pane) {
    var st = sftpStateOf(pane);
    if (pane === 'local' && st.isRoots) return [];
    return Object.keys(st.index || {}).map(function (k) { return st.index[k]; })
      .filter(function (e) { return st.selected.has(e.path); });
  }

  async function sftpDoUpload() {
    var hostId = S.sftp.hostId;
    if (!hostId) return;
    if (!sftpEnsureConnected()) return;
    var picked = sftpSelectedEntries('local');
    if (!picked.length) { toast('请先在本地窗格选择要上传的文件或目录（Ctrl+点击可多选）。', 'warn'); return; }
    try {
      var res = await withAuth(function () {
        return rpc('sftp-upload', { hostId: hostId, localPaths: picked.map(function (e) { return e.path; }), remoteDir: S.sftp.remote.path || '' }, 60000);
      });
      toast('上传任务 #' + res.jobId + ' 已开始', 'success');
    } catch (e) { if (!e.cancelled) showError(e); }
  }

  async function sftpDoDownload() {
    var hostId = S.sftp.hostId;
    if (!hostId) return;
    if (!sftpEnsureConnected()) return;
    var picked = sftpSelectedEntries('remote');
    if (!picked.length) { toast('请先在远端窗格选择要下载的文件或目录。', 'warn'); return; }
    if (S.sftp.local.isRoots || !S.sftp.local.path) { toast('请先在本地窗格选择保存目录。', 'warn'); return; }
    var localDir = S.sftp.local.path;
    try {
      var res = await withAuth(function () {
        return rpc('sftp-download', { hostId: hostId, items: picked.map(function (e) { return { path: e.path, isDir: e.isDir }; }), localDir: localDir }, 600000);
      });
      toast('已下载 ' + res.count + ' 项到 ' + res.localDir, 'success');
      await sftpLocalLoad(localDir);
    } catch (e) { if (!e.cancelled) showError(e); }
  }

  // ---------------------------------------------------------------------
  // Hot reload tab
  // ---------------------------------------------------------------------

  function hotLog(level, text) {
    S.hot.log.push({ ts: nowSec(), level: level, text: text });
    if (S.hot.log.length > 200) S.hot.log.splice(0, S.hot.log.length - 200);
  }

  function hotActiveHostId() {
    var hosts = S.state.config.sshServers || [];
    if (S.hot.hostId && hosts.some(function (h) { return h.id === S.hot.hostId; })) return S.hot.hostId;
    if (S.state.hot && S.state.hot.lastHostId && hosts.some(function (h) { return h.id === S.state.hot.lastHostId; })) return S.state.hot.lastHostId;
    if (S.state.ui.selectedHost && hosts.some(function (h) { return h.id === S.state.ui.selectedHost; })) return S.state.ui.selectedHost;
    return hosts.length ? hosts[0].id : null;
  }

  function renderHot() {
    var root = $('#tab-hot');
    if (!root) return;
    var hosts = S.state.config.sshServers || [];
    if (!hosts.length) {
      root.innerHTML = '<div class="empty"><div class="big">♨</div><div>还没有可连接的主机</div><p>请先在“主机”页添加主机。</p><button class="btn primary" data-act="new-host">＋ 添加主机</button></div>';
      return;
    }
    var hostId = hotActiveHostId();
    if (hostId && !S.hot.hostId) S.hot.hostId = hostId;
    var env = S.hot.env;
    var tool = (env && env.tool) || S.state.hot || {};
    var hasTool = (tool.toolArchive && tool.toolArchive.length) || (tool.toolParts && tool.toolParts.length);
    var busy = S.hot.busy;
    var html = '<div class="toolbar"><span class="small muted">主机</span>' +
      '<select data-change="hot-host" class="grow">' + hosts.map(function (h) {
        return '<option value="' + h.id + '"' + (h.id === S.hot.hostId ? ' selected' : '') + '>' + esc(h.username + '@' + h.ip + ':' + h.port + ' [' + hostTagText(h) + ']') + '</option>';
      }).join('') + '</select>' +
      '<button class="btn small primary" data-act="hot-load-env"' + (busy ? ' disabled' : '') + '>检查环境 / 刷新进程</button></div>';

    // Step 1: tool pack
    html += '<div class="step-card mb8"><div class="row wrap"><span class="step-no">1</span><b>Arthas 工具包</b>' +
      (env ? (env.arthasReady ? '<span class="badge ok">远端已就绪</span>' : '<span class="badge warn">远端未初始化</span>') : '<span class="badge">尚未检查</span>') +
      '<span class="spacer"></span><span class="small muted">本地：' + (hasTool ? (tool.toolArchive ? esc(tool.toolArchive) : ('已缓存（约 17 MB，' + (tool.toolParts || []).length + ' 个临时分片，上传时自动合并）')) : '未准备') + '</span></div>' +
      '<div class="row wrap mt8">' +
        '<button class="btn small" data-act="hot-download"' + (busy ? ' disabled' : '') + ' title="从 arthas.aliyun.com 镜像下载约 17 MB 的 arthas-packaging zip">① 下载 Arthas 工具包（~17MB）</button>' +
        '<button class="btn small" data-act="hot-pick-archive"' + (busy ? ' disabled' : '') + ' title="选择本地的 arthas-packaging-*.zip 或 .tar.gz">② 选择本地压缩包…</button>' +
        '<button class="btn small primary" data-act="hot-upload"' + (busy || !hasTool ? ' disabled' : '') + ' title="上传到 /tmp/EasyDeploy/tool 并解压到 arthas-bin">③ 上传并初始化</button>' +
        (hasTool ? '<button class="btn small ghost" data-act="hot-clear-archive"' + (busy ? ' disabled' : '') + '>清除本地包</button>' : '') +
        (busy ? '<span class="busy-note"><span class="spinner"></span>' + esc(busy) + '</span>' : '') +
      '</div>' +
      '<div class="hint small muted mt4">工具包会解压到 <span class="mono">/tmp/EasyDeploy/tool/arthas-bin</span>（与 easy-deploy 相同的目录约定），远端需要 unzip 或 jar 之一用于解压。</div>' +
    '</div>';

    // Step 2: processes
    html += '<div class="step-card mb8"><div class="row wrap"><span class="step-no">2</span><b>Java 进程（jps）</b>' +
      (env && env.warning ? '<span class="badge warn">jps 警告</span>' : '') + '</div>';
    if (!env) {
      html += '<div class="pane-msg">点击上方“检查环境 / 刷新进程”查看远端 Java 进程。</div>';
    } else {
      if (env.warning) html += '<div class="hint-box warn mt4">' + esc(env.warning) + '</div>';
      var procs = env.processes || [];
      if (!procs.length) {
        html += '<div class="pane-msg">没有发现 Java 进程（或远端缺少 jps）。</div>';
      } else {
        html += '<div class="list mt8">' + procs.map(function (p) {
          var chosen = S.hot.selectedPid === p.pid;
          return '<div class="list-row' + (chosen ? ' selected' : '') + '">' +
            '<span class="dot ' + (p.attached ? 'success' : '') + '"></span>' +
            '<span class="name"><span class="mono">' + esc(p.pid) + '</span> ' + esc(p.name) + '</span>' +
            (p.attached ? '<span class="badge ok">已 Attach :' + esc(p.httpPort) + '</span>' : '<span class="badge">未 Attach</span>') +
            '<button class="btn tiny primary" data-act="hot-attach" data-pid="' + esc(p.pid) + '"' + (busy ? ' disabled' : '') + '>' + (p.attached ? '重新 Attach' : 'Attach') + '</button>' +
            '<button class="btn tiny' + (chosen ? ' primary' : '') + '" data-act="hot-select-pid" data-pid="' + esc(p.pid) + '" data-port="' + (p.httpPort || '') + '" title="设为热更新目标进程">' + (chosen ? '✓ 目标' : '选为目标') + '</button>' +
          '</div>';
        }).join('') + '</div>';
      }
      html += '<div class="hint small muted mt4">Attach 使用 <span class="mono">arthas-boot.jar -attach-only &lt;pid&gt; --telnet-port &lt;http+1&gt; --http-port &lt;http&gt;</span>，默认 HTTP 端口 ' + esc(env.suggestedPort || 3658) + '，端口会记录在 <span class="mono">/tmp/EasyDeploy/proc/&lt;pid&gt;</span>。</div>';
    }
    html += '</div>';

    // Step 3: class retransform
    html += '<div class="step-card mb8"><div class="row wrap"><span class="step-no">3</span><b>热更新类（retransform）</b>' +
      '<span class="spacer"></span><span class="small">' + (S.hot.selectedPid ? ('目标进程：<span class="mono">' + esc(S.hot.selectedPid) + '</span>' + (S.hot.selectedPort ? (' :' + esc(S.hot.selectedPort)) : '（端口在 Attach 时确定）')) : '<span class="muted">未选择目标进程</span>') + '</span></div>' +
      '<div class="row wrap mt8"><input id="hot-class-query" type="text" class="grow" placeholder="输入类名，例如 OrderService 或 com.acme.Order" value="' + esc(S.hot.classesFor) + '" data-input="hot-query">' +
      '<button class="btn small" data-act="hot-search">搜索已编译的类</button></div>' +
      '<div class="hint small muted mt4">在项目已编译的输出目录（target/classes、build/classes、classes）中查找 .class 文件，上传到 <span class="mono">/tmp/EasyDeploy/classes/&lt;module&gt;/&lt;package&gt;/</span> 后调用 Arthas retransform。</div>';
    if (S.hot.classes.length) {
      html += '<div class="list mt8" style="max-height:180px;overflow:auto">' + S.hot.classes.map(function (c) {
        var chosen = S.hot.selectedClass && S.hot.selectedClass.abs === c.abs;
        return '<div class="list-row' + (chosen ? ' selected' : '') + '" data-act="hot-select-class" data-abs="' + esc(c.abs) + '" style="cursor:pointer">' +
          '<span class="name"><span class="mono">' + esc(c.className) + '</span></span><span class="meta">' + esc(c.module) + '</span></div>';
      }).join('') + '</div>' +
      '<div class="row mt8"><button class="btn primary" data-act="hot-retransform"' + (busy || !S.hot.selectedPid || !S.hot.selectedClass ? ' disabled' : '') + '>♨ 热更新选中类</button>' +
      '<span class="small muted">' + (S.hot.selectedClass ? esc(S.hot.selectedClass.rel) : '请选择一个类') + '</span></div>';
    } else if (S.hot.classesFor) {
      html += '<div class="pane-msg">没有找到匹配“' + esc(S.hot.classesFor) + '”的已编译类。请确认项目已编译。</div>';
    }
    html += '</div>';

    // Hot log
    html += '<div class="step-card"><div class="row"><b>操作记录</b><span class="spacer"></span><button class="btn tiny ghost" data-act="hot-clear-log">清空</button></div>' +
      '<div class="log" style="max-height:140px;min-height:48px;margin:6px 0 0">' +
      (S.hot.log.length ? S.hot.log.map(function (l) { return logLineHtml({ ts: l.ts, level: l.level, text: l.text }); }).join('') : '<div class="empty-log">暂无记录。</div>') +
      '</div></div>';

    root.innerHTML = html;
  }

  async function hotLoadEnv() {
    var hostId = hotActiveHostId();
    if (!hostId) return;
    S.hot.hostId = hostId;
    S.hot.loading = true;
    renderHot();
    try {
      var res = await withAuth(function () { return rpc('hot-env', { hostId: hostId }, 120000); });
      S.hot.env = res;
      if (res.tool) S.state.hot = res.tool;
      // Restore the last selected process if it still exists.
      if (!S.hot.selectedPid) {
        var last = S.state.hot && S.state.hot.lastHostId === hostId ? S.state.hot.lastPid : null;
        var procs = res.processes || [];
        var pick = procs.find(function (p) { return p.pid === last; }) || procs.find(function (p) { return p.attached; });
        if (pick) { S.hot.selectedPid = pick.pid; S.hot.selectedPort = pick.httpPort || null; }
      }
      if (!res.arthasReady) hotLog('warn', '远端尚未初始化 Arthas 工具包（/tmp/EasyDeploy/tool/arthas-bin/arthas-boot.jar 不存在）。');
      else hotLog('info', '已连接主机并检查 Arthas 环境，共发现 ' + (res.processes || []).length + ' 个 Java 进程。');
    } catch (e) {
      if (!e.cancelled) showError(e);
    }
    S.hot.loading = false;
    renderHot();
  }

  async function hotBusy(label, fn) {
    if (S.hot.busy) return;
    S.hot.busy = label;
    renderHot();
    try {
      await fn();
    } catch (e) {
      if (!e.cancelled) { showError(e); hotLog('error', e.message || String(e)); }
    }
    S.hot.busy = '';
    renderHot();
  }

  async function hotAttachPrompt(pid) {
    var env = S.hot.env || {};
    var def = S.hot.selectedPort || env.suggestedPort || 3658;
    var val = await promptModal('Attach Arthas — PID ' + pid, '本机回连的 HTTP 端口（Telnet 端口为 HTTP + 1）', String(def), {
      inputType: 'number', min: 1024, max: 60000, okLabel: 'Attach',
      hint: '会执行 java -jar /tmp/EasyDeploy/tool/arthas-bin/arthas-boot.jar -attach-only ' + pid + ' --telnet-port <端口+1> --http-port <端口>。已 Attach 的进程会直接复用原端口。',
      validate: function (v) { var n = parseInt(v, 10); return (n >= 1024 && n <= 60000) ? '' : '端口必须在 1024–60000 之间。'; }
    });
    if (val === null) return;
    var port = parseInt(val, 10);
    await hotBusy('正在 Attach 进程 ' + pid + '…', async function () {
      var hostId = S.hot.hostId;
      var res = await withAuth(function () { return rpc('hot-attach', { hostId: hostId, pid: pid, httpPort: port }, 180000); });
      S.hot.selectedPid = pid;
      S.hot.selectedPort = res.httpPort;
      hotLog('info', 'Attach process [' + pid + '] successful' + (res.already ? '（已存在）' : '') + ', http port ' + res.httpPort + (res.already ? '' : ', telnet port ' + (res.httpPort + 1)));
      S.hot.env = null;
      S.hot.loading = true;
      try {
        var env = await rpc('hot-env', { hostId: hostId }, 120000);
        S.hot.env = env;
      } catch (e2) { showError(e2); }
      S.hot.loading = false;
    });
  }

  async function hotSearchClasses() {
    var q = S.hot.classesFor;
    if (!q) { toast('请输入类名关键字。', 'warn'); return; }
    try {
      var res = await rpc('hot-classes', { query: q });
      S.hot.classes = res.files || [];
      if (S.hot.selectedClass && !S.hot.classes.some(function (c) { return c.abs === S.hot.selectedClass.abs; })) S.hot.selectedClass = null;
      if (!S.hot.classes.length) hotLog('warn', '没有找到匹配“' + q + '”的已编译类。');
    } catch (e) { showError(e); S.hot.classes = []; }
    renderHot();
  }

  async function hotRetransform() {
    var c = S.hot.selectedClass;
    var pid = S.hot.selectedPid;
    if (!c) { toast('请先搜索并选择一个类。', 'warn'); return; }
    if (!pid) { toast('请先在上方选择一个目标 Java 进程，必要时先 Attach。', 'warn'); return; }
    await hotBusy('正在热更新 ' + c.className + '…', async function () {
      var hostId = S.hot.hostId;
      var res = await withAuth(function () {
        return rpc('hot-retransform', { hostId: hostId, pid: pid, classFile: c.abs, httpPort: S.hot.selectedPort || undefined }, 180000);
      });
      S.hot.selectedPort = res.httpPort || S.hot.selectedPort;
      hotLog('info', 'Arthas Retransform Success: ' + res.className + ' → ' + res.remotePath);
      toast('Class update successfully: ' + res.className, 'success');
    });
  }

  // ---------------------------------------------------------------------
  // Export / import / clean
  // ---------------------------------------------------------------------

  function openExportModal() {
    var st = S.state.settings || {};
    openModal({
      title: '导出配置', size: 'narrow',
      render: function (body) {
        body.innerHTML = '<div class="hint-box">导出的内容会被加密（AES-128-CBC），文件格式与 easy-deploy 的导入导出兼容。</div>' +
          '<div class="field"><span class="lbl">导出密码 *</span><input id="ex-password" type="password" autocomplete="off" placeholder="导入时需要输入相同密码"></div>' +
          '<div class="small muted">当前导出选项（可在设置中修改）：' +
            '<div class="mt4">主机 ' + (S.state.config.sshServers || []).length + ' 台' +
            ' · 命令 ' + (st.exportCommands ? '包含' : '不包含') +
            ' · 上传配置 ' + (st.exportProfiles ? '包含' : '不包含') +
            ' · 服务器标签 ' + (st.exportTags ? '包含' : '不包含') + '</div></div>' +
          '<div class="hint small muted mt8">导出不包含部署分组（与 easy-deploy 格式保持一致）。</div>';
      },
      footer: function (foot) {
        foot.innerHTML = '<button class="btn" data-act="modal-close">取消</button><button class="btn primary" data-act="export-run">导出并保存…</button>';
      }
    });
  }

  function defaultExportName() {
    var st = S.state.settings || {};
    var n = (st.defaultExportPath || '').trim();
    if (!n) return 'EasyDeploy@' + S.state.version + '.json';
    return n;
  }

  async function runExport() {
    var pw = $('#ex-password').value;
    if (!pw) { toast('请输入导出密码。', 'warn'); return; }
    var m = topModal();
    try {
      m.setTitle('正在导出…');
      var res = await rpc('export', { password: pw }, 60000);
      if (typeof api.saveFile !== 'function') {
        m.close();
        toast('当前 IDE 不支持保存文件对话框，无法写出导出文件。', 'error');
        return;
      }
      var bytes = b64ToBytes(res.dataBase64);
      var chosen = await api.saveFile({ name: defaultExportName(), data: bytes, filters: [{ name: 'Easy Deploy 配置', extensions: ['json'] }] });
      m.close();
      if (chosen) toast('已导出 ' + res.hosts + ' 台主机的配置到 ' + chosen, 'success');
      else toast('已取消保存导出文件', 'warn');
    } catch (e) {
      m.setTitle('导出配置');
      showError(e);
    }
  }

  function openImportModal() {
    S.importData = null;
    openModal({
      title: '导入配置', size: 'wide',
      render: function (body) { renderImportStep(body, null); },
      footer: function (foot) { renderImportFooter(foot); }
    });
  }

  function renderImportStep(body, preview) {
    var html = '<div class="hint-box">选择由 Easy Deploy / easy-deploy 导出的加密配置文件（*.json），输入导出时设置的密码后先预览再导入。</div>' +
      '<div class="field"><span class="lbl">配置文件</span><div class="field-row">' +
        '<input id="im-file" type="text" readonly value="' + esc(S.importData ? S.importData.name : '') + '" placeholder="尚未选择文件">' +
        '<button class="btn small" data-act="import-pick">选择文件…</button>' +
      '</div></div>' +
      '<div class="field"><span class="lbl">解密密码 *</span><input id="im-password" type="password" autocomplete="off" placeholder="导出时设置的密码"></div>';
    if (preview) {
      html += '<div class="section-title">导入预览 <span class="badge">版本 ' + esc(preview.version || '未知') + '</span></div>' +
        '<div class="small muted mb8">主机 ' + preview.hosts.length + ' 台 · 命令 ' + preview.totalCommands + ' 条 · 上传配置 ' + preview.totalProfiles + ' 个' +
          (preview.serverTags && preview.serverTags.length ? ' · 标签：' + preview.serverTags.map(esc).join('、') : '') + '</div>';
      if (preview.hosts.length) {
        html += '<div class="list">' + preview.hosts.map(function (h) {
          return '<div class="list-row"><span class="name"><span class="mono">' + esc(h.username + '@' + h.address) + '</span> ' + (h.description ? esc(h.description) : '') + '</span>' +
            tagBadgesHtml(h.tags, '', preview.tagColors) +
            (h.hasProxy ? '<span class="badge">代理</span>' : '') +
            (h.authType === 2 ? '<span class="badge">密钥</span>' : '<span class="badge">密码</span>') +
            '<span class="meta">命令 ' + h.commands + ' · 上传 ' + h.profiles + '</span></div>';
        }).join('') + '</div>';
      } else {
        html += '<div class="hint-box warn">文件里没有可导入的主机。</div>';
      }
    }
    body.innerHTML = html;
    layoutTagStacks(body);
  }

  function renderImportFooter(foot) {
    foot.innerHTML = '<button class="btn" data-act="modal-close">取消</button>' +
      '<button class="btn" data-act="import-preview">解密并预览</button>' +
      '<button class="btn primary" data-act="import-commit"' + (S.importPreview ? '' : ' disabled') + '>确认导入</button>';
  }

  async function importPick() {
    if (typeof api.openFile !== 'function') { toast('当前 IDE 不支持打开文件对话框。', 'error'); return; }
    try {
      var f = await api.openFile({ filters: [{ name: 'Easy Deploy 配置', extensions: ['json'] }] });
      if (!f) return;
      var bytes = f.data instanceof Uint8Array ? f.data : new Uint8Array(f.data);
      S.importData = { name: f.name || 'config.json', base64: bytesToB64(bytes) };
      S.importPreview = null;
      var m = topModal();
      renderImportStep(m.body, null);
      renderImportFooter(m.foot);
    } catch (e) { showError({ message: '读取文件失败：' + (e && e.message ? e.message : e) }); }
  }

  async function importPreview() {
    if (!S.importData) { toast('请先选择要导入的配置文件。', 'warn'); return; }
    var pw = $('#im-password').value;
    if (!pw) { toast('请输入解密密码。', 'warn'); return; }
    try {
      var res = await rpc('import-preview', { dataBase64: S.importData.base64, password: pw }, 60000);
      S.importPreview = res.preview;
      var m = topModal();
      m.setTitle('导入配置 — 预览');
      renderImportStep(m.body, res.preview);
      renderImportFooter(m.foot);
      var p = $('#im-password', m.body);
      if (p) p.value = pw;
    } catch (e) { showError(e); }
  }

  async function importCommit() {
    try {
      var res = await rpc('import-commit', {}, 60000);
      if (res.state) applyState(res.state);
      var m = topModal();
      if (m) m.close();
      var s = res.summary || {};
      var html = '<div class="kv">' +
        '<span class="k">新增主机</span><span class="v">' + (s.servers || 0) + '</span>' +
        '<span class="k">新增命令</span><span class="v">' + (s.commands || 0) + '</span>' +
        '<span class="k">新增上传配置</span><span class="v">' + (s.profiles || 0) + '</span>' +
        '<span class="k">新增标签</span><span class="v">' + (s.tags || 0) + '</span>' +
      '</div>';
      if (s.skipped && s.skipped.length) html += '<div class="hint-box warn mt8"><b>已跳过：</b><br>' + s.skipped.map(esc).join('<br>') + '</div>';
      if (s.warnings && s.warnings.length) html += '<div class="hint-box mt8"><b>提示：</b><br>' + s.warnings.map(esc).join('<br>') + '</div>';
      openModal({
        title: '导入完成', size: 'narrow', focus: false,
        render: function (body) { body.innerHTML = html; },
        footer: function (foot, mm) { foot.innerHTML = '<button class="btn primary" data-act="modal-close">完成</button>'; void mm; }
      });
      toast('配置导入完成', 'success');
    } catch (e) { showError(e); }
  }

  function openCleanModal() {
    openModal({
      title: '清除全部配置', size: 'narrow',
      render: function (body) {
        body.innerHTML = '<div class="hint-box err">此操作会删除所有主机、命令、上传配置、部署分组并清空标签（包括 Default，不再自动创建），且无法撤销。建议先导出备份。</div>' +
          '<div class="field"><span class="lbl">请输入 <span class="mono">Clean All Configuration</span> 以确认</span>' +
          '<input id="clean-phrase" type="text" autocomplete="off" placeholder="Clean All Configuration"></div>';
      },
      footer: function (foot) {
        foot.innerHTML = '<button class="btn" data-act="modal-close">取消</button><button class="btn danger" data-act="clean-run">清除全部配置</button>';
      }
    });
  }

  // ---------------------------------------------------------------------
  // Action registry (event delegation)
  // ---------------------------------------------------------------------

  var ACTIONS = {
    // toolbar / tabs
    'tab': function (el) {
      var which = el.getAttribute('data-tab');
      setTab(which);
      // The run-configuration registry can change while the IDE runs a
      // configuration outside the panel; refresh it when opening the tab.
      if (which === 'deploy') rpc('ready').then(function (st) { applyState(st); }).catch(function () {});
    },
    'refresh': async function () {
      try { applyState(await rpc('ready')); } catch (e) { showError(e); }
      if (S.tab === 'sftp' && S.sftp.connected) sftpRemoteLoad(S.sftp.remote.path || '');
      toast('已刷新', 'success');
    },
    'settings': function () { rpc('open-settings', {}).catch(showError); },
    'modal-close': function () { if (topModal()) topModal().close(); },

    // hosts
    'new-host': function () { currentEditingHost = null; openHostEditor(null); },
    'select-host': function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      persistUi({ selectedHost: id });
      $$('#tab-hosts .host-row').forEach(function (row) { row.classList.toggle('selected', parseInt(row.getAttribute('data-id'), 10) === id); });
    },
    'host-filter-clear': function () { S.hostFilter.tag = ''; S.hostFilter.search = ''; renderHosts(); },
    'host-tag-filter-toggle': function () {
      var wrap = $('#host-tag-filter');
      if (!wrap) return;
      var menu = wrap.querySelector('.tag-filter-menu');
      var btn = wrap.querySelector('.tag-filter-btn');
      if (!menu || !btn) return;
      var open = menu.classList.contains('hidden');
      menu.classList.toggle('hidden', !open);
      btn.setAttribute('aria-expanded', open ? 'true' : 'false');
      if (open) {
        var sel = menu.querySelector('.tag-filter-item.selected') || menu.querySelector('.tag-filter-item');
        if (sel && sel.scrollIntoView) sel.scrollIntoView({ block: 'nearest' });
      }
    },
    'host-tag-filter-pick': function (el) {
      S.hostFilter.tag = el.getAttribute('data-tag') || '';
      renderHosts();
    },
    'tags-manage': function () { openTagsModal(); },
    'tag-add': async function () {
      var inp = $('#tag-new');
      var v = inp ? inp.value.trim() : '';
      if (!v) { toast('请输入标签名。', 'warn'); return; }
      if (isReservedTagName(v)) { toast('“无标签 / Untagged”是系统保留名称，不能用作标签名。', 'warn'); return; }
      if ((S.state.config.serverTags || []).indexOf(v) >= 0) { toast('标签“' + v + '”已存在。', 'warn'); return; }
      var colorEl = $('#tag-new-color');
      var color = colorEl ? colorEl.value : tagsModalColor;
      tagsModalColor = color;
      try { await mutate('add-tag', { tag: v, color: color }); openTagsModal(); } catch (e) { showError(e); }
    },
    'tag-rename-start': function (el) {
      tagsModalEditing = el.getAttribute('data-tag') || '';
      openTagsModal();
    },
    'tag-rename-save': function (el) { commitTagRename(el.getAttribute('data-tag') || tagsModalEditing); },
    'tag-rename-cancel': function () { tagsModalEditing = null; openTagsModal(); },
    'tag-color-preset': function (el) {
      var color = el.getAttribute('data-color') || '#3574f0';
      tagsModalColor = color;
      var input = $('#tag-new-color');
      if (input) input.value = color;
      $$('#tag-new-palette .tag-palette-swatch').forEach(function (b) {
        b.classList.toggle('active', (b.getAttribute('data-color') || '').toLowerCase() === color.toLowerCase());
      });
    },
    'tag-remove': async function (el) {
      var tag = el.getAttribute('data-tag');
      var ok = await confirmModal('删除标签', '确定删除标签“' + tag + '”吗？该标签会从所有使用它的主机上移除（只使用该标签的主机将变为“' + untaggedLabel() + '”）。', '删除', true);
      if (!ok) return;
      try {
        await mutate('remove-tag', { tag: tag });
        if (tagsModalEditing === tag) tagsModalEditing = null;
        openTagsModal();
      } catch (e) { showError(e); }
    },
    'host-menu': function (el) { openHostMenu(parseInt(el.getAttribute('data-id'), 10)); },
    'host-edit': function (el) {
      var h = hostById(parseInt(el.getAttribute('data-id'), 10));
      if (topModal()) topModal().close();
      if (h) { currentEditingHost = h; openHostEditor(h); }
    },
    'he-tag-toggle': function () {
      var menu = $('#he-tag-menu');
      var input = $('#he-tag');
      if (!menu || !input) return;
      var show = menu.classList.contains('hidden');
      if (show) hostEditorTagRefresh();
      menu.classList.toggle('hidden', !show);
      input.setAttribute('aria-expanded', show ? 'true' : 'false');
      if (show) input.focus();
    },
    'he-tag-pick': function (el) { hostEditorToggleTag(el.getAttribute('data-tag') || ''); },
    'he-tag-unpick': function (el) {
      var tag = el.getAttribute('data-tag') || '';
      hostEditorTags = hostEditorTags.filter(function (t) { return t !== tag; });
      hostEditorTagRefresh();
    },
    'he-tag-create': function (el) {
      var tag = (el.getAttribute('data-tag') || '').trim();
      if (isReservedTagName(tag)) { toast('“无标签 / Untagged”是系统保留名称，不能用作标签名。', 'warn'); return; }
      hostEditorCreateTag(tag);
    },
    'he-proxy-toggle': function () {
      var combo = $('#he-proxy-combo');
      if (!combo) return;
      var menu = combo.querySelector('.host-picker-menu');
      var btn = combo.querySelector('.host-picker-btn');
      var hidden = combo.querySelector('#he-proxy');
      if (!menu || !btn) return;
      if (menu.classList.contains('hidden')) {
        var cur = hidden && hidden.value ? parseInt(hidden.value, 10) || 0 : 0;
        var hostId = currentEditingHost ? currentEditingHost.id : 0;
        var hosts = (S.state.config.sshServers || []).filter(function (s) { return s.id !== hostId; });
        menu.innerHTML = hostPickerMenuHtml(hosts, cur);
        menu.classList.remove('hidden');
        btn.setAttribute('aria-expanded', 'true');
        layoutTagStacks(menu);
        syncHostPickerTitles(menu);
        var sel = menu.querySelector('.host-picker-item.selected') || menu.querySelector('.host-picker-item');
        if (sel && sel.scrollIntoView) sel.scrollIntoView({ block: 'nearest' });
      } else {
        menu.classList.add('hidden');
        btn.setAttribute('aria-expanded', 'false');
      }
    },
    'he-proxy-pick': function (el) {
      var combo = $('#he-proxy-combo');
      if (!combo) return;
      var id = parseInt(el.getAttribute('data-id'), 10) || 0;
      var hidden = combo.querySelector('#he-proxy');
      if (hidden) hidden.value = id ? String(id) : '';
      var face = combo.querySelector('#he-proxy-face');
      if (face) face.innerHTML = hostPickerFaceHtml(id);
      var menu = combo.querySelector('.host-picker-menu');
      var btn = combo.querySelector('.host-picker-btn');
      if (menu) menu.classList.add('hidden');
      if (btn) {
        btn.setAttribute('aria-expanded', 'false');
        try { btn.focus(); } catch (e) { /* ignore */ }
      }
      layoutTagStacks(combo);
      syncHostPickerTitles(combo);
    },
    'he-browse-key': async function () {
      try {
        var res = await rpc('pick-file', { title: '选择 SSH 私钥文件' });
        if (res && res.path) $('#he-key').value = res.path;
      } catch (e) { showError(e); }
    },
    'he-save': function () { saveHostEditor(); },
    'he-test': async function () {
      var body = topModal() && topModal().body;
      if (!body) return;
      var ip = ($('#he-ip', body) ? $('#he-ip', body).value : '').trim();
      var username = ($('#he-user', body) ? $('#he-user', body).value : '').trim();
      var port = parseInt($('#he-port', body) ? $('#he-port', body).value : '', 10);
      var authRadio = body.querySelector('input[name="he-auth"]:checked');
      var authType = authRadio && authRadio.value === '2' ? 2 : 1;
      var key = $('#he-key', body) ? $('#he-key', body).value.trim() : '';
      var proxyVal = $('#he-proxy', body) ? $('#he-proxy', body).value : '';
      if (!ip) { toast('请填写主机地址（IP 或域名）。', 'warn'); return; }
      if (!username) { toast('请填写用户名。', 'warn'); return; }
      if (!port || port < 1 || port > 65535) { toast('端口必须在 1–65535 之间。', 'warn'); return; }
      if (authType === 2 && !key) { toast('私钥认证需要填写私钥文件路径（或改用密码 / ssh-agent）。', 'warn'); return; }
      var server = {
        id: currentEditingHost ? currentEditingHost.id : 0,
        uid: currentEditingHost ? currentEditingHost.uid : '',
        ip: ip, port: port, username: username,
        tags: hostEditorTags.slice(),
        description: $('#he-desc', body) ? $('#he-desc', body).value.trim() : '',
        proxy: proxyVal ? parseInt(proxyVal, 10) : null,
        authType: authType,
        pemPrivateKey: key,
        successCommandExitCode: 0
      };
      var pwEl = $('#he-password', body);
      var ppEl = $('#he-passphrase', body);
      var payload = { server: server };
      if (pwEl && pwEl.value) payload.password = pwEl.value;
      if (ppEl && ppEl.value) payload.passphrase = ppEl.value;
      toast('正在测试连接…');
      try {
        var res = await rpc('test-connection', payload, 60000);
        if (res.ok) toast('连接成功（' + res.latencyMs + ' ms）', 'success');
        else toast('连接失败：' + (res.message || '未知错误'), 'error', 6000);
      } catch (e) { showError(e); }
    },
    'host-clear-secret': async function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      try {
        await mutate('clear-secret', { hostId: id });
        toast('已清除该主机的会话密码与已保存凭据', 'success');
        if (topModal() && topModal().key === 'host-editor') { var hh = hostById(id); currentEditingHost = hh; openHostEditor(hh); }
        else if (topModal() && topModal().key === 'host-menu') { openHostMenu(id); }
      } catch (e) { showError(e); }
    },
    'host-test': async function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      if (topModal()) topModal().close();
      toast('正在测试连接…');
      try {
        var res = await rpc('test-connection', { hostId: id }, 60000);
        if (res.ok) toast('连接成功（' + res.latencyMs + ' ms）', 'success');
        else toast('连接失败：' + (res.message || '未知错误'), 'error', 6000);
      } catch (e) { showError(e); }
    },
    'host-delete': async function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      var h = hostById(id);
      var ok = true;
      if (S.state.settings.confirmBeforeDelete !== false) {
        ok = await confirmModal('删除主机', '确定删除主机 ' + (h ? hostTitle(h) : ('#' + id)) + ' 吗？\n它的命令、上传配置也会一并删除，并从部署分组中移除。', '删除', true);
      }
      if (!ok) return;
      try {
        await mutate('delete-host', { id: id });
        if (S.sftp.hostId === id) { S.sftp.hostId = null; S.sftp.remote.loaded = false; S.sftp.remote.path = ''; }
        if (S.hot.hostId === id) { S.hot.hostId = null; S.hot.env = null; }
        toast('主机已删除', 'success');
      } catch (e) { showError(e); }
    },
    'terminal': async function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      if (topModal()) topModal().close();
      try {
        await withAuth(function () { return rpc('terminal', { hostId: id }); });
        toast('终端已打开', 'success');
      } catch (e) { if (!e.cancelled) showError(e); }
    },
    'open-sftp': function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      if (topModal()) topModal().close();
      S.sftp.hostId = id;
      S.sftp.connected = false;
      S.sftp.remote = { path: '', parent: undefined, entries: [], selected: new Set(), loading: false, error: '', loaded: false, expanded: new Set(), children: {}, index: {} };
      persistUi({ selectedHost: id, tab: 'sftp' });
      setTab('sftp', true);
    },
    'hot-open-host': function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      if (topModal()) topModal().close();
      S.hot.hostId = id;
      S.hot.env = null;
      S.hot.selectedPid = null;
      S.hot.selectedPort = null;
      persistUi({ selectedHost: id, tab: 'hot' });
      setTab('hot', true);
    },

    // upload picker / profile editor
    'upload-picker': function (el) {
      openUploadPicker(parseInt(el.getAttribute('data-id'), 10));
    },
    'upload-run': async function (el) {
      var hostId = parseInt(el.getAttribute('data-host'), 10);
      var profileId = parseInt(el.getAttribute('data-id'), 10);
      try {
        var res = await withAuth(function () { return rpc('upload', { hostId: hostId, profileId: profileId }, 60000); });
        if (topModal()) topModal().close();
        toast('上传任务 #' + res.jobId + ' 已开始', 'success');
      } catch (e) { if (!e.cancelled) showError(e); }
    },
    'profile-new': function (el) {
      openProfileEditor(null, parseInt(el.getAttribute('data-host'), 10));
    },
    'profile-edit': function (el) {
      var p = profileById(parseInt(el.getAttribute('data-id'), 10));
      if (p) openProfileEditor(p, p.sshId);
    },
    'profile-duplicate': function (el) {
      var p = profileById(parseInt(el.getAttribute('data-id'), 10));
      if (!p) return;
      var copy = JSON.parse(JSON.stringify(p));
      copy.id = 0; copy.uid = ''; copy.name = p.name + ' Copy'; copy.commandId = p.postCommandId ? null : p.commandId;
      openProfileEditor(copy, p.sshId);
    },
    'profile-delete': async function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      var p = profileById(id);
      var ok = true;
      if (S.state.settings.confirmBeforeDelete !== false) ok = await confirmModal('删除上传配置', '确定删除上传配置“' + (p ? p.name : ('#' + id)) + '”吗？部署分组中的相关条目也会被移除。', '删除', true);
      if (!ok) return;
      try {
        await mutate('delete-profile', { id: id });
        if (S.state.ui.selectedHost) await refreshUploadPicker(S.state.ui.selectedHost);
      } catch (e) { showError(e); }
    },
    'pe-remove': function (el) {
      syncProfileDraftFromDom();
      profileDraft.entries.splice(parseInt(el.getAttribute('data-index'), 10), 1);
      refreshProfileEditor();
    },
    'pe-add-empty': function () {
      syncProfileDraftFromDom();
      profileDraft.entries.push({ path: '', useRegex: false });
      refreshProfileEditor();
    },
    'pe-add-file': async function () {
      syncProfileDraftFromDom();
      try {
        var res = await rpc('pick-file', { title: '选择要上传的文件' });
        if (res && res.path) { profileDraft.entries.push({ path: res.path, useRegex: false }); refreshProfileEditor(); }
      } catch (e) { showError(e); }
    },
    'pe-add-dir': async function () {
      syncProfileDraftFromDom();
      try {
        var res = await rpc('pick-directory', { title: '选择要上传的目录' });
        if (res && res.path) { profileDraft.entries.push({ path: res.path, useRegex: false }); refreshProfileEditor(); }
      } catch (e) { showError(e); }
    },
    'pe-paste': async function () {
      syncProfileDraftFromDom();
      var text = await promptModal('粘贴多行路径', '每行一个本地文件或目录（也可以写 path::1 表示正则条目）', '', { multiline: true, rows: 5, okLabel: '添加' });
      if (text === null) return;
      parseFileEntries(text).forEach(function (e) { profileDraft.entries.push(e); });
      refreshProfileEditor();
    },
    'pe-add-from-project': async function () {
      syncProfileDraftFromDom();
      var root = S.state.projectRoot;
      if (!root) { toast('当前没有打开的项目。', 'warn'); return; }
      var rel = await promptModal('添加项目内路径', '项目根目录：' + root + '\n输入相对于项目根目录的文件或目录（留空表示整个项目目录）', '', { placeholder: '例如 target/app.jar 或 dist' });
      if (rel === null) return;
      rel = rel.trim().replace(/^[\\/]+/, '');
      var p = rel ? (root.replace(/[\\/]+$/, '') + '/' + rel) : root;
      profileDraft.entries.push({ path: p, useRegex: false });
      refreshProfileEditor();
    },
    'profile-save': function () { saveProfileEditor(); },

    // commands
    'command-picker': function (el) { openCommandPicker(parseInt(el.getAttribute('data-id'), 10)); },
    'cmd-new': function (el) {
      commandEditingId = null;
      openCommandEditor(null, parseInt(el.getAttribute('data-host'), 10));
    },
    'cmd-edit': function (el) {
      var c = commandById(parseInt(el.getAttribute('data-id'), 10));
      if (!c) return;
      commandEditingId = c.id;
      openCommandEditor(c, parseInt(el.getAttribute('data-host'), 10));
    },
    'cmd-duplicate': function (el) {
      var c = commandById(parseInt(el.getAttribute('data-id'), 10));
      if (!c) return;
      var copy = JSON.parse(JSON.stringify(c));
      copy.id = 0; copy.uid = ''; copy.title = c.title + ' Copy';
      commandEditingId = null;
      openCommandEditor(copy, parseInt(el.getAttribute('data-host'), 10));
    },
    'cmd-delete': async function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      var hostId = parseInt(el.getAttribute('data-host'), 10);
      var c = commandById(id);
      var ok = true;
      if (S.state.settings.confirmBeforeDelete !== false) ok = await confirmModal('删除命令', '确定删除命令“' + (c ? c.title : ('#' + id)) + '”吗？引用它的上传配置会取消关联。', '删除', true);
      if (!ok) return;
      try { await mutate('delete-command', { id: id }); openCommandPicker(hostId); } catch (e) { showError(e); }
    },
    'cmd-run': async function (el) {
      var hostId = parseInt(el.getAttribute('data-host'), 10);
      var commandId = parseInt(el.getAttribute('data-id'), 10);
      try {
        var res = await withAuth(function () { return rpc('run-command', { hostId: hostId, commandId: commandId }, 60000); });
        if (topModal()) topModal().close();
        toast('命令任务 #' + res.jobId + ' 已开始', 'success');
      } catch (e) { if (!e.cancelled) showError(e); }
    },
    'cmd-copy-line': async function (el) {
      var c = commandById(parseInt(el.getAttribute('data-id'), 10));
      if (!c) return;
      try { await rpc('copy-text', { text: 'cd ' + c.dir + '; ' + c.content }); toast('已复制命令行', 'success'); } catch (e) { showError(e); }
    },
    'cmd-save': function () { saveCommandEditor(); },

    // deploy groups
    'group-new': function () { openGroupEditor(null); },
    'open-run-configs': function () { rpc('open-run-configs', {}, 8000).catch(function (e) { showError(e); }); },
    'group-runconfig': function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      rpc('group-to-runconfig', { groupId: id }, 8000).then(function () {
        toast('已创建运行配置，可在 Before launch 中添加 Maven 等前置任务', 'success');
      }).catch(showError);
    },
    'runconfig-open': function (el) {
      var cid = el.getAttribute('data-id') || '';
      rpc('open-run-configs', cid ? { configId: cid } : {}, 8000).catch(function (e) { showError(e); });
    },
    'new-runconfig': async function () {
      var name = await promptModal('新建运行配置', '配置名称', '新部署配置', { hint: '将在 IDE 中创建一个空的 Easy Deploy 运行配置并打开编辑；添加部署项后在该配置里点运行即可（Before launch 会先执行）。' });
      if (name === null || name === undefined) return;
      name = String(name).trim();
      if (!name) { toast('请填写配置名称。', 'warn'); return; }
      try {
        await mutate('new-runconfig', { name: name }, 8000);
        toast('已创建运行配置并在 IDE 中打开；保存并运行后部署项会同步到列表', 'success');
      } catch (e) { showError(e); }
    },
    'runconfig-forget': async function (el) {
      var id = el.getAttribute('data-id') || '';
      var name = el.getAttribute('data-name') || '';
      var ok = await confirmModal('移除运行配置记录', '仅从部署页列表移除这条记录，不会删除 IDE 中的运行配置。继续吗？', '移除', true);
      if (!ok) return;
      try {
        await mutate('runconfig-forget', { id: id, name: name });
        toast('已移除记录', 'success');
      } catch (e) { showError(e); }
    },
    'group-edit': function (el) {
      var g = groupById(parseInt(el.getAttribute('data-id'), 10));
      if (g) openGroupEditor(g);
    },
    'group-run': function (el) { runDeploy(parseInt(el.getAttribute('data-id'), 10)); },
    'group-default': async function (el) {
      try { await mutate('set-default-group', { id: parseInt(el.getAttribute('data-id'), 10) }); toast('已设为默认分组', 'success'); } catch (e) { showError(e); }
    },
    'group-delete': async function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      var g = groupById(id);
      var ok = true;
      if (S.state.settings.confirmBeforeDelete !== false) ok = await confirmModal('删除部署分组', '确定删除部署分组“' + (g ? g.name : ('#' + id)) + '”吗？', '删除', true);
      if (!ok) return;
      try { await mutate('delete-group', { id: id }); toast('分组已删除', 'success'); } catch (e) { showError(e); }
    },
    'ge-add': function () {
      syncGroupDraft();
      var hosts = S.state.config.sshServers || [];
      if (!hosts.length) { toast('请先添加主机。', 'warn'); return; }
      var h = hosts[0];
      var profs = profilesOfHost(h.id);
      groupDraft.entries.push({ active: true, sshId: h.id, profileId: profs.length ? profs[0].id : 0 });
      refreshGroupEditor();
    },
    'ge-remove': function (el) {
      syncGroupDraft();
      groupDraft.entries.splice(parseInt(el.getAttribute('data-index'), 10), 1);
      refreshGroupEditor();
    },
    'group-save': function () { saveGroupEditor(); },

    // console
    'console-toggle': function () { S.consoleCollapsed = !S.consoleCollapsed; renderConsole(); },
    'job-select': function (el) { selectJob(parseInt(el.getAttribute('data-id'), 10)); },
    'target-select': function (el) {
      S.selectedTarget = parseInt(el.getAttribute('data-id'), 10);
      renderConsole();
    },
    'job-cancel': async function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      try { await rpc('cancel-job', { jobId: id }); } catch (e) { showError(e); }
    },
    'job-detail': function (el) { openJobDetail(parseInt(el.getAttribute('data-id'), 10)); },
    'job-copy-log': async function (el) {
      var jobId = parseInt(el.getAttribute('data-job'), 10);
      var targetId = parseInt(el.getAttribute('data-target'), 10);
      var lines = S.logs.get(jobId + ':' + targetId) || [];
      var text = lines.map(function (l) { return l.text; }).join('\n');
      try { await rpc('copy-text', { text: text }); toast('已复制 ' + lines.length + ' 行日志', 'success'); } catch (e) { showError(e); }
    },
    'job-close': async function (el) {
      var id = parseInt(el.getAttribute('data-id'), 10);
      if (!id) return;
      try {
        var res = await rpc('close-job', { jobId: id });
        applyJobsSnapshot(res);
      } catch (e) { showError(e); }
    },
    'clear-jobs': async function () {
      try {
        var res = await rpc('clear-jobs', {});
        applyJobsSnapshot(res);
      } catch (e) { showError(e); }
    },

    // sftp
    'sftp-connect': function () {
      if (S.sftp.connected) { sftpDisconnect(); return; }
      sftpConnect(sftpActiveHostId());
    },
    'sftp-pane-up': function (el) {
      var pane = el.getAttribute('data-pane') || 'remote';
      if (pane === 'remote') {
        if (!sftpEnsureConnected()) return;
        var p = S.sftp.remote.parent;
        if (p !== null && p !== undefined) sftpRemoteLoad(p);
      } else {
        var lp = S.sftp.local.parent;
        if (lp !== null && lp !== undefined && !S.sftp.local.isRoots) sftpLocalLoad(lp);
      }
    },
    'sftp-pane-home': function (el) {
      var pane = el.getAttribute('data-pane') || 'remote';
      if (pane === 'remote') { if (!sftpEnsureConnected()) return; sftpRemoteLoad(''); }
      else sftpLocalLoad('~');
    },
    'sftp-pane-go': function (el) {
      var pane = el.getAttribute('data-pane') || 'remote';
      if (pane === 'remote') {
        if (!sftpEnsureConnected()) return;
        var v = $('#sftp-remote-path') ? $('#sftp-remote-path').value.trim() : '';
        sftpRemoteLoad(v);
      } else {
        var lv = $('#sftp-local-path') ? $('#sftp-local-path').value.trim() : '';
        sftpLocalLoad(lv);
      }
    },
    'sftp-pane-refresh': function (el) {
      var pane = el.getAttribute('data-pane') || 'remote';
      if (pane === 'remote') { if (!sftpEnsureConnected()) return; sftpRemoteRefreshAll(); }
      else sftpLocalRefreshAll();
    },
    'sftp-pane-collapse-all': function (el) {
      var pane = el.getAttribute('data-pane') || 'remote';
      if (pane === 'remote') {
        if (!sftpEnsureConnected()) return;
        S.sftp.remote.expanded = new Set();
      } else {
        S.sftp.local.expanded = new Set();
      }
      S.sftp.lastRowClick = null;
      renderSftp();
    },
    'sftp-toggle': function (el) {
      S.sftp.lastRowClick = null;
      var pane = el.getAttribute('data-pane') || 'remote';
      var p = el.getAttribute('data-path');
      if (!p) return;
      if (pane === 'remote') { if (!sftpEnsureConnected()) return; sftpRemoteToggle(p); }
      else sftpLocalToggle(p);
    },
    'sftp-local-browse': async function () {
      try {
        var init = S.sftp.local.isRoots ? undefined : (S.sftp.local.path || undefined);
        var res = await rpc('pick-directory', { title: '选择本地目录', initial: init });
        if (res && res.path) sftpLocalLoad(res.path);
      } catch (e) { showError(e); }
    },
    'sftp-local-project': function () {
      if (!S.state.projectRoot) { toast('当前没有打开的项目。', 'warn'); return; }
      sftpLocalLoad(S.state.projectRoot);
    },
    'sftp-local-drives': function () { sftpLocalLoad(''); },
    'sftp-row': function (el, e) {
      var pane = el.getAttribute('data-pane') || 'remote';
      if (pane === 'remote' && !S.sftp.connected) return;
      var path = el.getAttribute('data-path');
      var isDir = el.getAttribute('data-dir') === '1';
      var isRoots = el.getAttribute('data-roots') === '1';
      var now = Date.now();
      // The list is re-rendered after each click, so a native dblclick may be
      // lost when the first clicked element is replaced. Track the last click
      // ourselves: a second plain click on the same row within 500 ms expands
      // or collapses a directory (or downloads a remote file); a single click
      // only selects.
      var st = sftpStateOf(pane);
      if (e.shiftKey && !e.ctrlKey && !e.metaKey) {
        var visible = sftpVisibleEntries(pane);
        var anchorPath = st.anchor || Array.from(st.selected)[0] || path;
        var aIdx = -1, bIdx = -1;
        visible.forEach(function (item, idx) { if (item.path === anchorPath) aIdx = idx; if (item.path === path) bIdx = idx; });
        if (aIdx >= 0 && bIdx >= 0) {
          var range = visible.slice(Math.min(aIdx, bIdx), Math.max(aIdx, bIdx) + 1).map(function (item) { return item.path; });
          st.selected = new Set(range);
          st.lead = path;
          S.sftp.lastRowClick = null;
          renderSftp();
          return;
        }
      }
      var prev = S.sftp.lastRowClick;
      var doubleClick = prev && prev.pane === pane && prev.path === path && now - prev.ts <= 500 &&
        !(e.ctrlKey || e.metaKey) && !e.shiftKey && !prev.ctrl;
      S.sftp.lastRowClick = { pane: pane, path: path, ts: now, ctrl: !!(e.ctrlKey || e.metaKey) };
      if (doubleClick) {
        S.sftp.lastRowClick = null;
        S.sftp.lastNavTs = now;
        if (isDir) {
          if (pane === 'remote') { if (!sftpEnsureConnected()) return; sftpRemoteToggle(path); }
          else if (isRoots) sftpLocalLoad(path);
          else sftpLocalToggle(path);
        } else if (pane === 'remote') {
          S.sftp.remote.selected = new Set([path]); renderSftp(); sftpDoDownload();
        }
        return;
      }
      if (e.ctrlKey || e.metaKey) {
        if (st.selected.has(path)) st.selected.delete(path); else st.selected.add(path);
      } else {
        st.selected = new Set([path]);
      }
      st.anchor = path;
      st.lead = path;
      renderSftp();
    },
    'sftp-upload': function () { sftpDoUpload(); },
    'sftp-download': function () { sftpDoDownload(); },
    'sftp-mkdir': async function () {
      var hostId = S.sftp.hostId;
      if (!hostId) return;
      if (!sftpEnsureConnected()) return;
      var name = await promptModal('新建文件夹', '在当前远程目录 ' + (S.sftp.remote.path || '~') + ' 下创建：', '', {
        okLabel: '创建', validate: function (v) { if (!v.trim()) return '请输入文件夹名称。'; if (/[\\/]/.test(v)) return '名称中不能包含斜杠。'; return ''; }
      });
      if (name === null) return;
      try {
        await withAuth(function () { return rpc('sftp-mkdir', { hostId: hostId, path: joinRemote(S.sftp.remote.path, name.trim()) }); });
        toast('文件夹已创建', 'success');
        sftpRemoteRefreshAll();
      } catch (e) { if (!e.cancelled) showError(e); }
    },
    'sftp-rename': async function () {
      var hostId = S.sftp.hostId;
      if (!sftpEnsureConnected()) return;
      var picked = sftpSelectedEntries('remote');
      if (picked.length !== 1) { toast('请先在远端窗格选择要重命名的单个条目。', 'warn'); return; }
      var e = picked[0];
      var name = await promptModal('重命名', '新名称：', e.name, {
        okLabel: '重命名', validate: function (v) { if (!v.trim()) return '请输入新名称。'; if (/[\\/]/.test(v)) return '名称中不能包含斜杠。'; return ''; }
      });
      if (name === null || name.trim() === e.name) return;
      try {
        var parent = e.path.replace(/\/[^\/]+$/, '') || '/';
        await withAuth(function () { return rpc('sftp-rename', { hostId: hostId, from: e.path, to: joinRemote(parent, name.trim()) }); });
        toast('已重命名', 'success');
        sftpRemoteRefreshAll();
      } catch (err) { if (!err.cancelled) showError(err); }
    },
    'sftp-delete': async function () {
      var hostId = S.sftp.hostId;
      if (!sftpEnsureConnected()) return;
      var picked = sftpSelectedEntries('remote');
      if (!picked.length) { toast('请先在远端窗格选择要删除的条目。', 'warn'); return; }
      var ok = true;
      if (S.state.settings.confirmBeforeDelete !== false) {
        ok = await confirmModal('删除远程文件', '确定删除以下 ' + picked.length + ' 项吗？目录会被递归删除（rm -rf），操作不可恢复。\n\n' + picked.map(function (e) { return e.path; }).join('\n'), '删除', true);
      }
      if (!ok) return;
      try {
        await withAuth(function () { return rpc('sftp-delete', { hostId: hostId, paths: picked.map(function (e) { return e.path; }) }); });
        toast('已删除 ' + picked.length + ' 项', 'success');
        sftpRemoteRefreshAll();
      } catch (err) { if (!err.cancelled) showError(err); }
    },
    'sftp-chmod': async function () {
      var hostId = S.sftp.hostId;
      if (!sftpEnsureConnected()) return;
      var picked = sftpSelectedEntries('remote');
      if (picked.length !== 1) { toast('请先在远端窗格选择要修改权限的单个条目。', 'warn'); return; }
      var e = picked[0];
      var mode = await promptModal('修改权限', e.path + ' 的八进制权限（例如 755 或 644）：', e.permissions || '644', {
        okLabel: '修改', validate: function (v) { return /^[0-7]{3,4}$/.test(v.trim()) ? '' : '请输入 3–4 位八进制权限，例如 755。'; }
      });
      if (mode === null) return;
      try {
        await withAuth(function () { return rpc('sftp-chmod', { hostId: hostId, path: e.path, mode: mode.trim() }); });
        toast('权限已修改', 'success');
        sftpRemoteRefreshAll();
      } catch (err) { if (!err.cancelled) showError(err); }
    },
    'sftp-terminal': async function () {
      var hostId = S.sftp.hostId;
      if (!hostId) return;
      if (!sftpEnsureConnected()) return;
      try {
        await withAuth(function () { return rpc('terminal', { hostId: hostId, dir: S.sftp.remote.path || undefined }); });
        toast('终端已打开', 'success');
      } catch (e) { if (!e.cancelled) showError(e); }
    },

    // hot reload
    'hot-load-env': function () { hotLoadEnv(); },
    'hot-download': function () {
      hotBusy('正在下载 Arthas 工具包（约 17 MB）…', async function () {
        var res = await rpc('hot-download', {}, 600000);
        if (res.tool) S.state.hot = res.tool;
        hotLog('info', 'Arthas 工具包已下载：' + fmtSize(res.size) + '，共 ' + res.parts + ' 个分片，保存在插件私有目录。');
        toast('Arthas 工具包下载完成（' + fmtSize(res.size) + '）', 'success');
        S.hot.env = null;
      });
    },
    'hot-pick-archive': async function () {
      try {
        var res = await rpc('pick-file', { title: '选择 Arthas 工具包（arthas-packaging-*.zip 或 .tar.gz）', filters: [{ name: 'Arthas 工具包', extensions: ['zip', 'tar.gz', 'tgz'] }, { name: '所有文件', extensions: ['*'] }] });
        if (!res || !res.path) return;
        var r2 = await rpc('hot-set-archive', { path: res.path });
        if (r2.tool) S.state.hot = r2.tool;
        hotLog('info', '已选择本地工具包：' + r2.archive);
        toast('已选择本地工具包', 'success');
        S.hot.env = null;
        renderHot();
      } catch (e) { showError(e); }
    },
    'hot-clear-archive': async function () {
      try { var rc = await rpc('hot-clear-archive', {}); if (rc.tool) S.state.hot = rc.tool; S.hot.env = null; hotLog('info', '已清除本地工具包缓存。'); renderHot(); } catch (e) { showError(e); }
    },
    'hot-upload': function () {
      var hostId = S.hot.hostId;
      if (!hostId) return;
      hotBusy('正在上传并初始化 Arthas 工具包…', async function () {
        var res = await withAuth(function () { return rpc('hot-upload', { hostId: hostId }, 300000); });
        hotLog('info', 'Tool kit initialization successful: ' + (res.message || ''));
        toast('Arthas 工具包初始化成功', 'success');
        try { S.hot.env = await rpc('hot-env', { hostId: hostId }, 120000); } catch (e) { /* keep old env */ }
      });
    },
    'hot-attach': function (el) {
      var pid = el.getAttribute('data-pid');
      hotAttachPrompt(pid);
    },
    'hot-select-pid': function (el) {
      S.hot.selectedPid = el.getAttribute('data-pid');
      var port = parseInt(el.getAttribute('data-port'), 10);
      S.hot.selectedPort = isNaN(port) ? null : port;
      renderHot();
    },
    'hot-search': function () { hotSearchClasses(); },
    'hot-select-class': function (el) {
      var abs = el.getAttribute('data-abs');
      S.hot.selectedClass = S.hot.classes.find(function (c) { return c.abs === abs; }) || null;
      renderHot();
    },
    'hot-retransform': function () { hotRetransform(); },
    'hot-clear-log': function () { S.hot.log = []; renderHot(); },

    // export / import / clean
    'export-open': function () { openExportModal(); },
    'export-run': function () { runExport(); },
    'import-open': function () { openImportModal(); },
    'import-pick': function () { importPick(); },
    'import-preview': function () { importPreview(); },
    'import-commit': function () { importCommit(); },
    'clean-run': async function () {
      var phrase = $('#clean-phrase').value;
      if (phrase !== 'Clean All Configuration') { toast('确认文本不匹配，请输入 Clean All Configuration。', 'warn'); return; }
      try {
        await mutate('clean', { phrase: phrase });
        if (topModal()) topModal().close();
        S.sftp.hostId = null; S.sftp.remote.loaded = false; S.sftp.remote.path = '';
        S.hot.hostId = null; S.hot.env = null; S.hot.classes = [];
        toast('已清除全部配置', 'success');
      } catch (e) { showError(e); }
    }
  };

  // Change handlers for <select data-change="...">
  var CHANGES = {
    'tag-color-change': async function (el) {
      var tag = el.getAttribute('data-tag');
      var color = el.value;
      try {
        await mutate('set-tag-color', { tag: tag, color: color });
        if (S.tab === 'hosts') renderHosts();
      } catch (e) { showError(e); }
      openTagsModal();
    },
    'pe-cmd': function () {
      syncProfileDraftFromDom();
      refreshProfileEditor();
    },
    'sftp-host': function (el) {
      var id = parseInt(el.value, 10);
      S.sftp.hostId = id;
      S.sftp.connected = false;
      S.sftp.remote = { path: '', parent: undefined, entries: [], selected: new Set(), loading: false, error: '', loaded: false, expanded: new Set(), children: {}, index: {} };
      persistUi({ selectedHost: id });
      renderSftp();
    },
    'hot-host': function (el) {
      var id = parseInt(el.value, 10);
      S.hot.hostId = id;
      S.hot.env = null;
      S.hot.selectedPid = null;
      S.hot.selectedPort = null;
      S.hot.classes = [];
      S.hot.selectedClass = null;
      persistUi({ selectedHost: id });
      renderHot();
    },
    'ge-host': function (el) {
      syncGroupDraft();
      var i = parseInt(el.getAttribute('data-index'), 10);
      var hostId = parseInt(el.value, 10);
      var entry = groupDraft.entries[i];
      if (!entry) return;
      entry.sshId = hostId;
      var profs = profilesOfHost(hostId);
      entry.profileId = profs.length ? profs[0].id : 0;
      refreshGroupEditor();
    }
  };

  // Input handlers (debounced)
  var inputTimer = null;
  var INPUTS = {
    'host-search': function (el) { S.hostFilter.search = el.value; renderHosts(); restoreFocus('host-search'); },
    'hot-query': function (el) { S.hot.classesFor = el.value; }
  };
  var FOCUS_INPUT = null;

  function restoreFocus(key) {
    FOCUS_INPUT = key;
    setTimeout(function () {
      if (!FOCUS_INPUT) return;
      var sel = '[data-input="' + FOCUS_INPUT + '"]';
      var el = $(sel);
      FOCUS_INPUT = null;
      if (el) {
        el.focus();
        try { el.setSelectionRange(el.value.length, el.value.length); } catch (e) { /* ignore */ }
      }
    }, 0);
  }

  document.addEventListener('mouseover', function (e) {
    var el = e.target && e.target.closest ? e.target.closest('.tag-badges[data-tags], #he-tag-chips[data-tags]') : null;
    if (el) tagTipShow(el);
    else if (tagTipFor) tagTipHide();
  });
  document.addEventListener('mouseout', function (e) {
    var el = e.target && e.target.closest ? e.target.closest('.tag-badges[data-tags], #he-tag-chips[data-tags]') : null;
    if (!el) return;
    var to = e.relatedTarget;
    if (to && el.contains(to)) return;
    if (tagTipFor === el) tagTipHide();
  });
  window.addEventListener('scroll', tagTipHide, true);
  window.addEventListener('resize', scheduleTagLayout);

  document.addEventListener('click', function (e) {
    if (tagTipFor) tagTipHide();
    var inTagCombo = e.target.closest ? e.target.closest('.tag-combo') : null;
    if (!inTagCombo) {
      $$('.tag-combo-menu').forEach(function (m) { m.classList.add('hidden'); });
      $$('.tag-combo input').forEach(function (i) { i.setAttribute('aria-expanded', 'false'); });
    }
    var inTagFilter = e.target.closest ? e.target.closest('.tag-filter') : null;
    if (!inTagFilter) {
      $$('.tag-filter-menu').forEach(function (m) { m.classList.add('hidden'); });
      $$('.tag-filter-btn').forEach(function (b) { b.setAttribute('aria-expanded', 'false'); });
    }
    var el = e.target.closest ? e.target.closest('[data-act]') : null;
    if (!el) return;
    var act = el.getAttribute('data-act');
    var fn = ACTIONS[act];
    if (!fn) return;
    if (el.disabled) return;
    e.preventDefault();
    try { fn(el, e); } catch (err) { showError({ message: String(err && err.message ? err.message : err) }); }
  });

  document.addEventListener('dblclick', function (e) {
    var crz = e.target.closest ? e.target.closest('#console-resizer') : null;
    if (crz) {
      S.sftp.consoleH = null;
      applyConsoleHeight();
      persistUi({ consoleHeight: null });
      return;
    }
    var sp = e.target.closest ? e.target.closest('.sftp-splitter') : null;
    if (sp) {
      S.sftp.splitRatio = null;
      sftpApplySplitRatio(true);
      return;
    }
    var hsp = e.target.closest ? e.target.closest('#sftp-host-splitter') : null;
    if (hsp) {
      S.sftp.hostRatio = null;
      sftpApplyHostRatio(true);
      return;
    }
    var el = e.target.closest ? e.target.closest('[data-act]') : null;
    if (!el) return;
    var act = el.getAttribute('data-act');
    if (act === 'sftp-row') {
      // SFTP rows handle double clicks in their click action (see 'sftp-row')
      // because the list re-renders between the two clicks.
      return;
    }
    if (el.getAttribute('data-dbl') === 'host' || act === 'select-host') {
      var hostEl = el.closest('.host-row');
      if (!hostEl) return;
      var id = parseInt(hostEl.getAttribute('data-id'), 10);
      var action = (S.state.settings && S.state.settings.doubleClickAction) || 'sftp';
      if (action === 'sftp') {
        S.sftp.hostId = id; S.sftp.remote.loaded = false;
        persistUi({ selectedHost: id, tab: 'sftp' });
        setTab('sftp', true);
      } else if (action === 'terminal') {
        withAuth(function () { return rpc('terminal', { hostId: id }); }).then(function () { toast('终端已打开', 'success'); }).catch(function (err) { if (!err.cancelled) showError(err); });
      } else if (action === 'properties') {
        var h = hostById(id);
        if (h) { currentEditingHost = h; openHostEditor(h); }
      }
    }
  });

  document.addEventListener('change', function (e) {
    var el = e.target;
    if (!el || !el.getAttribute) return;
    var key = el.getAttribute('data-change');
    if (key && CHANGES[key]) { CHANGES[key](el, e); return; }
    // sync profile draft fields on change so a following click does not lose them
    if (el.getAttribute && (el.getAttribute('data-model') || '').indexOf('pe-') === 0) {
      // read lazily in syncProfileDraftFromDom; nothing to do here
    }
  });

  document.addEventListener('input', function (e) {
    var el = e.target;
    if (!el || !el.getAttribute) return;
    var key = el.getAttribute('data-input');
    if (!key || !INPUTS[key]) return;
    if (key === 'host-search') {
      S.hostFilter.search = el.value;
      clearTimeout(inputTimer);
      inputTimer = setTimeout(function () { renderHosts(); var n = $('[data-input="host-search"]'); if (n) { n.focus(); try { n.setSelectionRange(n.value.length, n.value.length); } catch (er) { /* ignore */ } } }, 180);
    } else {
      INPUTS[key](el, e);
    }
  });

  // Disable the webview's default right-click menu everywhere in the panel.
  document.addEventListener('contextmenu', function (e) { e.preventDefault(); });

  // Dragging the single divider between the remote and local SFTP panes adjusts
  // their height ratio (double-click resets it to 50/50); dragging the top edge
  // of the task console adjusts the console height (double-click resets it).
  document.addEventListener('mousedown', function (e) {
    if (e.button !== 0) return;
    var target = e.target;
    if (!target || !target.closest) return;

    var crz = target.closest('#console-resizer');
    if (crz) {
      var consoleEl = $('#console');
      if (!consoleEl) return;
      e.preventDefault();
      var cStartY = e.clientY;
      var cStartH = consoleEl.getBoundingClientRect().height;
      var cMoved = false;
      function onConsoleMove(ev) {
        var h = consoleClampHeight(cStartH - (ev.clientY - cStartY));
        if (h == null) return;
        cMoved = true;
        S.sftp.consoleH = h;
        applyConsoleHeight();
      }
      function onConsoleUp() {
        document.removeEventListener('mousemove', onConsoleMove);
        document.removeEventListener('mouseup', onConsoleUp);
        document.body.classList.remove('console-resizing');
        if (cMoved) persistUi({ consoleHeight: S.sftp.consoleH });
      }
      document.body.classList.add('console-resizing');
      document.addEventListener('mousemove', onConsoleMove);
      document.addEventListener('mouseup', onConsoleUp);
      return;
    }

    var hsp = target.closest('#sftp-host-splitter');
    if (hsp) {
      var bar = $('#sftp-hostbar'), sel = $('#sftp-host-sel'), tags = $('#sftp-host-tags');
      if (!bar || !sel || !tags) return;
      e.preventDefault();
      var selW = sel.getBoundingClientRect().width;
      var tagsW = tags.getBoundingClientRect().width;
      var total = Math.max(1, selW + tagsW);
      var startX = e.clientX;
      var moved = false;
      function onHostMove(ev) {
        moved = true;
        var newW = Math.max(SFTP_HOST_MIN_W, Math.min(total - SFTP_HOST_MIN_W, selW + (ev.clientX - startX)));
        S.sftp.hostRatio = newW / total;
        sftpApplyHostRatio(false);
      }
      function onHostUp() {
        document.removeEventListener('mousemove', onHostMove);
        document.removeEventListener('mouseup', onHostUp);
        document.body.classList.remove('hostbar-resizing');
        if (moved) sftpApplyHostRatio(true);
      }
      document.body.classList.add('hostbar-resizing');
      document.addEventListener('mousemove', onHostMove);
      document.addEventListener('mouseup', onHostUp);
      return;
    }

    var sp = target.closest('.sftp-splitter');
    if (!sp) return;
    var box = $('.sftp-panes');
    if (!box) return;
    e.preventDefault();
    var boxTop = box.getBoundingClientRect().top;
    var avail = Math.max(1, box.clientHeight - sp.offsetHeight);
    var moved = false;
    function onMove(ev) {
      moved = true;
      var offset = ev.clientY - boxTop - sp.offsetHeight / 2;
      S.sftp.splitRatio = sftpClampSplitRatio(offset / avail);
      sftpApplySplitRatio(false);
    }
    function onUp() {
      document.removeEventListener('mousemove', onMove);
      document.removeEventListener('mouseup', onUp);
      document.body.classList.remove('sftp-resizing');
      if (moved) sftpApplySplitRatio(true);
      S.sftp.lastRowClick = null;
    }
    document.body.classList.add('sftp-resizing');
    document.addEventListener('mousemove', onMove);
    document.addEventListener('mouseup', onUp);
  });

  // Keyboard support for the SFTP divider and the task-console resizer.
  document.addEventListener('keydown', function (e) {
    var target = e.target;
    if (!target || !target.closest) return;
    var sp = target.closest('.sftp-splitter');
    if (sp) {
      if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown' && e.key !== 'Home') return;
      e.preventDefault();
      if (e.key === 'Home') { S.sftp.splitRatio = null; sftpApplySplitRatio(true); return; }
      var step = e.shiftKey ? 0.1 : 0.05;
      S.sftp.splitRatio = sftpClampSplitRatio(sftpSplitRatio() + (e.key === 'ArrowDown' ? step : -step));
      sftpApplySplitRatio(true);
      return;
    }
    var hsp = target.closest('#sftp-host-splitter');
    if (hsp) {
      if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight' && e.key !== 'Home') return;
      e.preventDefault();
      if (e.key === 'Home') { S.sftp.hostRatio = null; sftpApplyHostRatio(true); return; }
      var hstep = e.shiftKey ? 0.1 : 0.05;
      S.sftp.hostRatio = sftpClampHostRatio(sftpHostRatio() + (e.key === 'ArrowRight' ? hstep : -hstep));
      sftpApplyHostRatio(true);
      return;
    }
    var crz = target.closest('#console-resizer');
    if (crz) {
      if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown' && e.key !== 'Home') return;
      e.preventDefault();
      if (e.key === 'Home') {
        S.sftp.consoleH = null;
        applyConsoleHeight();
        persistUi({ consoleHeight: null });
        return;
      }
      var el = $('#console');
      var cur = el ? el.getBoundingClientRect().height : CONSOLE_MIN_H;
      var delta = e.shiftKey ? 40 : 16;
      var next = consoleClampHeight(cur + (e.key === 'ArrowUp' ? delta : -delta));
      S.sftp.consoleH = next;
      applyConsoleHeight();
      persistUi({ consoleHeight: S.sftp.consoleH });
    }
  });

  // Enter key in path inputs
  // Keyboard navigation inside either SFTP tree (IDE tree key model subset).
  document.addEventListener('keydown', function (e) {
    if (S.tab !== 'sftp') return;
    var pane = null;
    var list = null;
    if (S.sftp.connected) {
      var rl = $('#sftp-remote-list');
      if (rl && (e.target === rl || rl.contains(e.target))) { pane = 'remote'; list = rl; }
    }
    if (!list) {
      var ll = $('#sftp-local-list');
      if (ll && (e.target === ll || ll.contains(e.target))) { pane = 'local'; list = ll; }
    }
    if (!list) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    var keys = ['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End', 'Enter'];
    if (keys.indexOf(e.key) < 0) return;
    e.preventDefault();
    var st = sftpStateOf(pane);
    var visible = sftpVisibleEntries(pane);
    if (!visible.length) return;
    var cur = st.lead || Array.from(st.selected)[0] || '';
    var idx = -1;
    visible.forEach(function (item, i) { if (item.path === cur) idx = i; });
    var rootsView = pane === 'local' && st.isRoots;
    var toggle = function (p) { if (pane === 'remote') sftpRemoteToggle(p); else sftpLocalToggle(p); };
    var selectAt = function (i) {
      if (i < 0 || i >= visible.length) return;
      var p = visible[i].path;
      st.selected = new Set([p]);
      st.lead = p;
      st.anchor = p;
      S.sftp.lastRowClick = null;
      renderSftp();
      sftpScrollSelectedIntoView(pane);
    };
    if (e.key === 'ArrowDown') { selectAt(idx < 0 ? 0 : Math.min(visible.length - 1, idx + 1)); return; }
    if (e.key === 'ArrowUp') { selectAt(idx < 0 ? visible.length - 1 : Math.max(0, idx - 1)); return; }
    if (e.key === 'Home') { selectAt(0); return; }
    if (e.key === 'End') { selectAt(visible.length - 1); return; }
    var entry = idx >= 0 ? visible[idx] : null;
    if (!entry) { selectAt(0); return; }
    if (e.key === 'ArrowRight') {
      if (entry.isDir && !rootsView) {
        if (!st.expanded.has(entry.path)) { toggle(entry.path); return; }
        var child = (st.children[entry.path] && st.children[entry.path].entries) || [];
        if (child.length) {
          var next = child[0].path;
          visible.forEach(function (item, i) { if (item.path === next) selectAt(i); });
        }
      }
      return;
    }
    if (e.key === 'ArrowLeft') {
      if (entry.isDir && !rootsView && st.expanded.has(entry.path)) { toggle(entry.path); return; }
      var parentPath = sftpEntryParent(entry.path, pane);
      visible.forEach(function (item, i) { if (item.path === parentPath) selectAt(i); });
      return;
    }
    if (e.key === 'Enter') {
      if (entry.isDir) {
        if (rootsView) sftpLocalLoad(entry.path);
        else toggle(entry.path);
        return;
      }
      if (pane === 'remote') {
        S.sftp.remote.selected = new Set([entry.path]);
        renderSftp();
        sftpDoDownload();
      }
    }
  });

  document.addEventListener('keydown', function (e) {
    if (e.key !== 'Enter') return;
    var id = e.target && e.target.id;
    if (id === 'sftp-remote-path') { e.preventDefault(); sftpRemoteLoad(e.target.value.trim()); }
    else if (id === 'sftp-local-path') { e.preventDefault(); sftpLocalLoad(e.target.value.trim()); }
    else if (id === 'hot-class-query') { e.preventDefault(); hotSearchClasses(); }
    else if (id === 'clean-phrase') { e.preventDefault(); ACTIONS['clean-run'](); }
    else if (id === 'ex-password') { e.preventDefault(); runExport(); }
    else if (id === 'im-password') { e.preventDefault(); importPreview(); }
  });

  // ---------------------------------------------------------------------
  // Boot
  // ---------------------------------------------------------------------

  // Report the machine's timezone (east-positive minutes) so the engine can
  // render "Finished at:" in local time (WASI has no timezone database).
  function reportTimezone() {
    try {
      return rpc('tz-offset', { offsetMinutes: -new Date().getTimezoneOffset() }).then(function (res) {
        if (res && S.state && 'effectiveMinutes' in res) {
          var changed = S.state.effectiveTzOffset !== res.effectiveMinutes;
          S.state.effectiveTzOffset = res.effectiveMinutes;
          if (changed) renderConsole();
        }
        return res;
      }).catch(function () { return undefined; });
    } catch (e) { return Promise.resolve(undefined); }
  }

  async function boot() {
    // Initial render placeholders
    if (!HAS_API) {
      $('#tab-hosts').innerHTML = '<div class="hint-box err">未检测到 window.openidea 桥接接口：请在 OpenIDEA 的 Easy Deploy 面板中打开此页面。</div>';
      return;
    }
    await reportTimezone();
    try {
      var st = await rpc('ready');
      S.tab = (st.ui && st.ui.tab) || 'hosts';
      applyState(st);
      setTab(S.tab, true);
      handlePending(st.ui && st.ui.pending);
    } catch (e) {
      showError(e);
      $('#tab-hosts').innerHTML = '<div class="hint-box err">初始化失败：' + esc(e && e.message ? e.message : String(e)) + '</div>';
    }
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', boot);
  else boot();
})();
