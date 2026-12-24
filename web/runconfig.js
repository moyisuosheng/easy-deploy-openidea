/* Easy Deploy run configuration form.
 *
 * Loaded by the IDE in a sandboxed frame with `?openidea=run-config`; talks to
 * the IDE through `window.openidea.runConfig` (get / patch / setErrors /
 * setHeight / onChange) and to the plugin through `postMessage` / `onMessage`
 * (view id `easy-deploy-run`, handled by Views::handle in lib.rs).
 */
(function () {
  'use strict';

  var FORM_HEIGHT = 330;
  var PICKER_HEIGHT = 560;

  var api = window.openidea || null;
  var RC = api && api.runConfig ? api.runConfig : null;

  var snap = null;
  var backend = { servers: [], profiles: [], tagColors: {} };
  var backendError = '';
  var rows = [];
  var parallel = false;
  var selectedIndex = -1;
  var picker = null;
  var pickerBusy = false;

  var seq = 0;
  var pending = {};

  function $(id) { return document.getElementById(id); }

  // ------------------------------------------------------------------
  // UI language: follows the IDE's UI language (`locale` in the
  // runconfig-state reply — host::locale(), e.g. "en" / "zh-CN").
  // English is the default markup; Chinese when the IDE reports zh-*.
  // ------------------------------------------------------------------
  var STRINGS = {
    en: {
      label: 'Deploy profile:',
      addTitle: 'Add a deploy entry (choose host and upload profile)',
      removeTitle: 'Remove the selected deploy entry',
      colActive: 'Active',
      colServer: 'Server',
      colProfile: 'Profile',
      colLocal: 'Local',
      colRemote: 'Remote',
      colCommand: 'Command',
      emptyTitle: 'No deploy entries to show',
      emptySub: 'Click ＋ above to choose a host and upload profile; when you press <b>Run</b>, the IDE\'s Before launch tasks run first, then uploads run in order (or in parallel) with their pre/post commands.',
      parallelLabel: 'Allow parallel upload',
      parallelTitle: 'Upload all Active deploy entries at the same time; the concurrency limit comes from "Parallel uploads per group" in the Easy Deploy settings',
      pickerAria: 'Select Upload Profile',
      pickerTitle: 'Select Upload Profile',
      pickerClose: 'Close',
      pickerServer: 'Server',
      pickerProfile: 'Upload profile',
      searchServer: 'Search hosts (IP / user / tag)…',
      searchProfile: 'Search upload profiles (name / remote dir / file)…',
      cancel: 'Cancel',
      ok: 'OK',
      msgUnknownError: 'Unknown error',
      msgDeletedHost: 'Deleted host #',
      msgDeletedProfile: 'Deleted upload profile #',
      msgHostMismatch: 'This upload profile belongs to another host',
      msgHostMismatchSuffix: '(host mismatch)',
      titleActive: 'Active: include this entry when running',
      titleCommandNone: 'None',
      titleRemoveRow: 'Remove this deploy entry',
      rowPrefix: 'Row {n}: ',
      errHostMissing: 'Host #{n} does not exist',
      errProfileMissing: 'Upload profile #{n} does not exist',
      errProfileOwner: 'Upload profile [{p}] does not belong to host [{s}]',
      msgLoading: 'Loading hosts and upload profiles…',
      msgLoadFailed: 'Cannot read hosts and upload profiles: ',
      msgLoadFailedTail: ' (existing entries can still be saved)',
      msgNoEntries: 'No deploy entries yet: click ＋ at the top right to choose a host and upload profile.',
      listNoServerMatch: 'No matching hosts',
      listPickServer: 'Select a host on the left first',
      listNoProfileMatch: 'No matching upload profiles',
      listNoProfilesForHost: 'This host has no upload profiles yet; create one in the Easy Deploy panel first',
      hintDuplicate: 'This deploy entry already exists',
      msgNoHosts: 'No hosts yet: add a host and upload profile in the Easy Deploy panel first.',
      msgPageOnlyInRunConfig: 'This page can only be used in the Run/Debug Configurations dialog of OpenIDEA.',
      msgReadSnapFailed: 'Cannot read the run configuration: ',
      msgSaveFailed: 'Cannot save the run configuration: ',
      msgNotInOpenIDEA: 'Not running inside OpenIDEA',
      msgRpcTimeout: 'The plugin did not respond ({op})',
      msgRpcError: 'The plugin returned an error',
      untagged: 'Untagged',
      errSep: '; '
    },
    zh: {
      label: '部署配置：',
      addTitle: '添加部署项（选择主机与上传配置）',
      removeTitle: '移除选中的部署项',
      colActive: '启用',
      colServer: '主机',
      colProfile: '上传配置',
      colLocal: '本地',
      colRemote: '远端',
      colCommand: '命令',
      emptyTitle: '没有要显示的部署项',
      emptySub: '点击上方 ＋ 选择主机与上传配置；按 <b>Run</b> 时先执行 IDE 的 Before launch 任务，再按顺序（或并行）上传并执行前置/后置命令。',
      parallelLabel: 'Allow parallel upload（并行上传）',
      parallelTitle: '同时上传所有 Active 的部署项；并发数取 Easy Deploy 设置中的“每个分组的并行上传数”',
      pickerAria: '选择上传配置',
      pickerTitle: '选择上传配置',
      pickerClose: '关闭',
      pickerServer: '主机',
      pickerProfile: '上传配置',
      searchServer: '搜索主机（IP / 用户名 / 标签）…',
      searchProfile: '搜索上传配置（名称 / 远端目录 / 文件）…',
      cancel: '取消',
      ok: '确定',
      msgUnknownError: '未知错误',
      msgDeletedHost: '已删除的主机 #',
      msgDeletedProfile: '已删除的上传配置 #',
      msgHostMismatch: '该上传配置属于其他主机',
      msgHostMismatchSuffix: '（主机不匹配）',
      titleActive: 'Active：是否在运行时启用',
      titleCommandNone: '无',
      titleRemoveRow: '移除该部署项',
      rowPrefix: '第 {n} 行：',
      errHostMissing: '主机 #{n} 不存在',
      errProfileMissing: '上传配置 #{n} 不存在',
      errProfileOwner: '上传配置 [{p}] 不属于主机 [{s}]',
      msgLoading: '正在加载主机与上传配置…',
      msgLoadFailed: '无法读取主机与上传配置：',
      msgLoadFailedTail: '（仍可保存已有配置）',
      msgNoEntries: '尚未添加部署项：点击右上角 ＋ 选择主机与上传配置。',
      listNoServerMatch: '没有匹配的主机',
      listPickServer: '请先在左侧选择主机',
      listNoProfileMatch: '没有匹配的上传配置',
      listNoProfilesForHost: '该主机还没有上传配置，请先在 Easy Deploy 面板中创建',
      hintDuplicate: '该部署项已经存在',
      msgNoHosts: '还没有主机：请先在 Easy Deploy 面板中新增主机与上传配置。',
      msgPageOnlyInRunConfig: '此页面只能在 OpenIDEA 的运行/调试配置中使用。',
      msgReadSnapFailed: '无法读取运行配置：',
      msgSaveFailed: '无法保存运行配置：',
      msgNotInOpenIDEA: '当前不在 OpenIDEA 中',
      msgRpcTimeout: '插件未响应（{op}）',
      msgRpcError: '插件返回错误',
      untagged: '无标签',
      errSep: '；'
    }
  };
  var lang = 'en';

  function isZhLocale(locale) {
    return /^zh(?:$|[-_])/i.test(String(locale || ''));
  }

  function t(key, vars) {
    var table = STRINGS[lang] || STRINGS.en;
    var s = Object.prototype.hasOwnProperty.call(table, key) ? table[key] : STRINGS.en[key];
    if (s == null) return key;
    if (vars) {
      s = s.replace(/\{(\w+)\}/g, function (m, k) {
        return Object.prototype.hasOwnProperty.call(vars, k) ? String(vars[k]) : m;
      });
    }
    return s;
  }

  // Applies `locale` to every element carrying data-i18n* attributes and
  // returns true when the effective language changed.
  function applyLocale(locale) {
    var next = isZhLocale(locale) ? 'zh' : 'en';
    if (next === lang) return false;
    lang = next;
    try { document.documentElement.lang = lang === 'zh' ? 'zh-CN' : 'en'; } catch (e) { /* ignore */ }
    var i;
    var nodes = document.querySelectorAll('[data-i18n]');
    for (i = 0; i < nodes.length; i++) nodes[i].textContent = t(nodes[i].getAttribute('data-i18n'));
    var htmlNodes = document.querySelectorAll('[data-i18n-html]');
    for (i = 0; i < htmlNodes.length; i++) htmlNodes[i].innerHTML = t(htmlNodes[i].getAttribute('data-i18n-html'));
    var titleNodes = document.querySelectorAll('[data-i18n-title]');
    for (i = 0; i < titleNodes.length; i++) titleNodes[i].setAttribute('title', t(titleNodes[i].getAttribute('data-i18n-title')));
    var phNodes = document.querySelectorAll('[data-i18n-placeholder]');
    for (i = 0; i < phNodes.length; i++) phNodes[i].setAttribute('placeholder', t(phNodes[i].getAttribute('data-i18n-placeholder')));
    var ariaNodes = document.querySelectorAll('[data-i18n-aria]');
    for (i = 0; i < ariaNodes.length; i++) ariaNodes[i].setAttribute('aria-label', t(ariaNodes[i].getAttribute('data-i18n-aria')));
    return true;
  }

  function esc(value) {
    return String(value == null ? '' : value).replace(/[&<>"']/g, function (ch) {
      return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[ch];
    });
  }

  function errMsg(err) {
    if (!err) return t('msgUnknownError');
    if (typeof err === 'string') return err;
    if (err.message) return String(err.message);
    try { return JSON.stringify(err); } catch (e) { return String(err); }
  }

  // ------------------------------------------------------------------
  // Plugin RPC (postMessage -> Views::handle -> post_view_message)
  // ------------------------------------------------------------------
  function rpc(op, payload) {
    return new Promise(function (resolve, reject) {
      if (!api || typeof api.postMessage !== 'function') {
        reject(new Error(t('msgNotInOpenIDEA')));
        return;
      }
      var rid = ++seq;
      var timer = setTimeout(function () {
        delete pending[rid];
        reject(new Error(t('msgRpcTimeout', { op: op })));
      }, 6000);
      pending[rid] = {
        resolve: function (value) { clearTimeout(timer); resolve(value); },
        reject: function (err) { clearTimeout(timer); reject(err); }
      };
      try {
        api.postMessage(JSON.stringify(Object.assign({ op: op, rid: rid }, payload || {})));
      } catch (e) {
        clearTimeout(timer);
        delete pending[rid];
        reject(e);
      }
    });
  }

  function onPluginMessage(text) {
    var msg;
    try { msg = JSON.parse(text); } catch (e) { return; }
    if (!msg || typeof msg !== 'object' || msg.op !== 'reply') return;
    if (msg.id == null || !pending[msg.id]) return;
    var waiter = pending[msg.id];
    delete pending[msg.id];
    if (msg.ok) waiter.resolve(msg.data);
    else waiter.reject(msg.error || { message: t('msgRpcError') });
  }

  async function loadBackend() {
    try {
      var data = await rpc('runconfig-state');
      backend = {
        servers: Array.isArray(data && data.servers) ? data.servers : [],
        profiles: Array.isArray(data && data.profiles) ? data.profiles : [],
        tagColors: (data && data.tagColors && typeof data.tagColors === 'object') ? data.tagColors : {}
      };
      backendError = '';
      // The IDE may have switched UI language since the last load.
      if (applyLocale(data && data.locale)) {
        renderTable();
        updateErrors();
        if (picker) renderPicker();
      }
    } catch (e) {
      backendError = errMsg(e);
    }
  }

  function serverById(id) {
    for (var i = 0; i < backend.servers.length; i++) if (backend.servers[i].id === id) return backend.servers[i];
    return null;
  }

  // Tag colors follow the panel: stored per tag, falling back to a fixed
  // palette by tag order when the config has no explicit color yet.
  var TAG_PALETTE = ['#3574f0', '#16a34a', '#d97706', '#dc2626', '#7c3aed', '#0891b2', '#db2777', '#65a30d', '#ea580c', '#4f46e5', '#0d9488', '#9333ea'];
  function tagColorOf(tag) {
    var t = tag || '';
    if (!t) return '#8b95a5';
    var c = backend.tagColors && backend.tagColors[t];
    if (typeof c === 'string' && /^#[0-9a-fA-F]{6}$/.test(c)) return c.toLowerCase();
    var idx = 0;
    for (var i = 0; i < backend.servers.length; i++) {
      if ((backend.servers[i].tags || []).indexOf(t) >= 0) { idx = i; break; }
    }
    return TAG_PALETTE[idx % TAG_PALETTE.length];
  }
  function tagChipHtml(tag) {
    var name = tag || '';
    var c = tagColorOf(name);
    return '<span class="rc-tag" style="color:' + c + ';background:color-mix(in srgb, ' + c + ' 15%, transparent);border-color:color-mix(in srgb, ' + c + ' 38%, transparent)">' + esc(name || t('untagged')) + '</span>';
  }
  // Colored chips for a host's tags; one gray Untagged / 无标签 chip when the
  // host has no tags. Every chip is rendered and a layout pass folds whichever
  // don't fit into a stacked "+N" chip (no fixed maximum); hovering the stack
  // opens #rc-tag-tip with every tag.
  function tagChipsHtml(tags) {
    var list = (tags || []).filter(function (x) { return !!x; });
    if (!list.length) {
      return '<span class="rc-tag-stack" data-tags="' + esc(JSON.stringify([''])) + '">' + tagChipHtml('') +
        '<span class="rc-tag rc-tag-more rc-tag-hidden"></span></span>';
    }
    return '<span class="rc-tag-stack" data-tags="' + esc(JSON.stringify(list)) + '">' +
      list.map(function (x) { return tagChipHtml(x); }).join('') +
      '<span class="rc-tag rc-tag-more rc-tag-hidden"></span></span>';
  }
  function layoutRcTagStack(stack) {
    if (!stack || !stack.isConnected) return;
    stack.classList.remove('stacked');
    var chips = Array.prototype.slice.call(stack.querySelectorAll(':scope > .rc-tag:not(.rc-tag-more)'));
    var moreEl = stack.querySelector(':scope > .rc-tag.rc-tag-more');
    chips.forEach(function (c) { c.classList.remove('rc-tag-hidden'); });
    var widths = chips.map(function (c) { return c.getBoundingClientRect().width; });
    var avail = stack.clientWidth;
    if (!(avail > 0)) return;
    var total = chips.length;
    if (total <= 1) { if (moreEl) moreEl.classList.add('rc-tag-hidden'); return; }
    var full = 0;
    for (var i = 0; i < total; i++) full += widths[i];
    full += 4 * (total - 1);
    if (full <= avail + 0.5) { if (moreEl) moreEl.classList.add('rc-tag-hidden'); return; }
    var moreW = 0;
    if (moreEl) {
      moreEl.textContent = '+' + total;
      moreEl.classList.remove('rc-tag-hidden');
      moreW = moreEl.getBoundingClientRect().width;
      moreEl.classList.add('rc-tag-hidden');
    }
    var k = total - 1;
    for (; k >= 0; k--) {
      var need;
      if (k === 0) need = moreW;
      else {
        var s = 0;
        for (var j = 0; j < k; j++) s += widths[j];
        need = s + 4 * k + moreW;
      }
      if (need <= avail + 0.5) break;
    }
    if (k < 0) k = 0;
    chips.forEach(function (c, idx) { c.classList.toggle('rc-tag-hidden', idx >= k); });
    if (moreEl) {
      if (k < total) {
        moreEl.textContent = '+' + (total - k);
        moreEl.classList.remove('rc-tag-hidden');
      } else {
        moreEl.classList.add('rc-tag-hidden');
      }
    }
    stack.classList.toggle('stacked', k >= 1);
  }
  function layoutRcTagStacks(root) {
    var stacks = (root || document).querySelectorAll('.rc-tag-stack[data-tags]');
    for (var i = 0; i < stacks.length; i++) layoutRcTagStack(stacks[i]);
  }
  var tagLayoutTimer = 0;
  function scheduleRcTagLayout() {
    if (tagLayoutTimer) return;
    tagLayoutTimer = setTimeout(function () { tagLayoutTimer = 0; layoutRcTagStacks(document); }, 20);
  }

  var tagTipEl = null;
  var tagTipFor = null;
  function tagTipEnsure() {
    if (!tagTipEl) {
      tagTipEl = document.createElement('div');
      tagTipEl.id = 'rc-tag-tip';
      tagTipEl.className = 'rc-tag-tip hidden';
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
    var tags = list.filter(function (x) { return !!x; });
    var tip = tagTipEnsure();
    tip.innerHTML = tags.length ? tags.map(function (x) { return tagChipHtml(x); }).join('') : tagChipHtml('');
    tip.classList.remove('hidden');
    var r = hostEl.getBoundingClientRect();
    var tr = tip.getBoundingClientRect();
    var left = Math.min(Math.max(6, r.left), Math.max(6, window.innerWidth - tr.width - 6));
    var top = r.bottom + 6;
    if (top + tr.height > window.innerHeight - 6) top = Math.max(6, r.top - tr.height - 6);
    tip.style.left = Math.round(left) + 'px';
    tip.style.top = Math.round(top) + 'px';
  }
  function profileById(id) {
    for (var i = 0; i < backend.profiles.length; i++) if (backend.profiles[i].id === id) return backend.profiles[i];
    return null;
  }

  // ------------------------------------------------------------------
  // Snapshot <-> form state
  // ------------------------------------------------------------------
  function parseLegacyEntry(text) {
    var parts = String(text == null ? '' : text).trim().split('@');
    var active = true, sshText, profileText;
    if (parts.length === 3) {
      active = parts[0].trim() !== '0' && parts[0].trim().toLowerCase() !== 'false';
      sshText = parts[1];
      profileText = parts[2];
    } else if (parts.length === 2) {
      sshText = parts[0];
      profileText = parts[1];
    } else {
      return null;
    }
    var sshId = parseInt(sshText, 10);
    var profileId = parseInt(profileText, 10);
    if (!(sshId > 0) || !(profileId > 0)) return null;
    return { active: active, sshId: sshId, profileId: profileId };
  }

  function parseRows(params) {
    var raw = params && params.deployProfiles;
    if (!raw) return [];
    var arr;
    try { arr = JSON.parse(raw); } catch (e) { return []; }
    if (!Array.isArray(arr)) return [];
    var out = [];
    for (var i = 0; i < arr.length; i++) {
      var item = arr[i];
      if (typeof item === 'string') {
        var legacy = parseLegacyEntry(item);
        if (legacy) out.push(legacy);
      } else if (item && typeof item === 'object') {
        var sshId = Number(item.sshId);
        var profileId = Number(item.profileId);
        if (sshId > 0 && profileId > 0) {
          out.push({ active: item.active !== false, sshId: sshId, profileId: profileId });
        }
      }
    }
    return out;
  }

  function parseParallel(params) {
    var v = params && params.parallelExec;
    return v === '1' || v === 'true' || v === true;
  }

  function syncFromSnap(renderNow) {
    var nextRows = parseRows(snap && snap.params);
    var nextParallel = parseParallel(snap && snap.params);
    var changed = JSON.stringify(nextRows) !== JSON.stringify(rows) || nextParallel !== parallel;
    if (!changed) return false;
    rows = nextRows;
    parallel = nextParallel;
    selectedIndex = -1;
    if (renderNow !== false) {
      renderTable();
      updateErrors();
    }
    return true;
  }

  async function saveParams() {
    var nextParams = Object.assign({}, (snap && snap.params) || {});
    nextParams.deployProfiles = JSON.stringify(rows.map(function (r) {
      return { active: !!r.active, sshId: r.sshId, profileId: r.profileId };
    }));
    nextParams.parallelExec = parallel ? '1' : '0';
    if (snap) snap.params = nextParams;
    renderTable();
    updateErrors();
    if (!RC) return;
    try {
      var next = await RC.patch({ params: nextParams });
      if (next && typeof next === 'object') {
        snap = next;
        syncFromSnap();
      }
    } catch (e) {
      setMsg(true, t('msgSaveFailed') + errMsg(e));
    }
  }

  // ------------------------------------------------------------------
  // Rendering
  // ------------------------------------------------------------------
  function commandText(profile) {
    if (!profile) return '';
    var title = profile.postCommandTitle || '';
    if (!title) return '';
    return (profile.postCommandSharable ? '*' : '') + title;
  }

  function rowHtml(row, index) {
    var server = serverById(row.sshId);
    var profile = profileById(row.profileId);
    var serverText, serverTitle = '', profileText, profileTitle = '', localText = '—', localTitle = '';
    var remoteText = '—', command = '';
    if (server) {
      serverText = '<span class="rc-server-cell"><span class="rc-ip">' + esc(server.ip + ':' + server.port) + '</span>' + tagChipsHtml(server.tags) + '</span>';
      serverTitle = esc([server.label, server.username + '@' + server.ip + ':' + server.port, (server.tags || []).join(', ')].filter(Boolean).join(' · '));
    } else {
      serverText = '<span class="missing">' + esc(t('msgDeletedHost')) + esc(row.sshId) + '</span>';
    }
    if (profile) {
      profileText = esc(profile.name);
      profileTitle = esc(profile.name + (profile.location ? ' · ' + profile.location : ''));
      if (profile.file) {
        localText = esc(String(profile.file).replace(/\s*\n\s*/g, '; '));
        localTitle = esc(profile.file);
      }
      remoteText = esc(profile.location || '—');
      command = commandText(profile);
      if (server && profile.sshId !== server.id) {
        profileText = '<span class="missing" title="' + esc(t('msgHostMismatch')) + '">' + profileText + esc(t('msgHostMismatchSuffix')) + '</span>';
      }
    } else {
      profileText = '<span class="missing">' + esc(t('msgDeletedProfile')) + esc(row.profileId) + '</span>';
    }
    return '<tr class="' + (index === selectedIndex ? 'selected' : '') + '" data-row="' + index + '">' +
      '<td class="col-active"><input type="checkbox" class="row-active" data-row="' + index + '"' + (row.active ? ' checked' : '') + ' title="' + esc(t('titleActive')) + '"></td>' +
      '<td class="col-server" title="' + serverTitle + '">' + serverText + '</td>' +
      '<td class="col-profile" title="' + profileTitle + '">' + profileText + '</td>' +
      '<td class="col-local" title="' + localTitle + '">' + localText + '</td>' +
      '<td class="col-remote mono" title="' + esc(profile ? profile.location || '' : '') + '">' + remoteText + '</td>' +
      '<td class="col-command" title="' + esc(command || t('titleCommandNone')) + '">' + esc(command || '—') + '</td>' +
      '<td class="col-act"><button class="rc-row-del" type="button" data-del="' + index + '" title="' + esc(t('titleRemoveRow')) + '">✕</button></td>' +
      '</tr>';
  }

  function renderTable() {
    tagTipHide();
    var tbody = $('rc-tbody');
    if (!tbody) return;
    tbody.innerHTML = rows.map(rowHtml).join('');
    var empty = $('rc-empty');
    if (empty) empty.style.display = rows.length ? 'none' : 'flex';
    var parallelBox = $('rc-parallel');
    if (parallelBox) parallelBox.checked = !!parallel;
    var removeBtn = $('rc-remove');
    if (removeBtn) removeBtn.disabled = !(selectedIndex >= 0 && selectedIndex < rows.length);
    layoutRcTagStacks(tbody);
  }

  var backendLoaded = false;

  function validateRows() {
    var errs = [];
    rows.forEach(function (row, index) {
      var prefix = t('rowPrefix', { n: index + 1 });
      var server = serverById(row.sshId);
      var profile = profileById(row.profileId);
      if (!server) errs.push(prefix + t('errHostMissing', { n: row.sshId }));
      if (!profile) {
        errs.push(prefix + t('errProfileMissing', { n: row.profileId }));
      } else if (server && profile.sshId !== server.id) {
        errs.push(prefix + t('errProfileOwner', { p: profile.name, s: server.label }));
      }
    });
    return errs;
  }

  function setMsg(isError, text) {
    var el = $('rc-msg');
    if (!el) return;
    if (!text) { el.style.display = 'none'; el.textContent = ''; return; }
    el.style.display = 'block';
    el.className = 'rc-msg' + (isError ? ' error' : '');
    el.textContent = text;
  }

  function updateErrors() {
    var errs = [];
    if (!backendLoaded) {
      // Hosts and profiles are still loading: do not flag existing rows as
      // missing before the data arrives.
      setMsg(false, t('msgLoading'));
    } else if (backendError) {
      setMsg(true, t('msgLoadFailed') + backendError + (rows.length ? t('msgLoadFailedTail') : ''));
    } else if (rows.length) {
      errs = validateRows();
      if (errs.length) setMsg(true, errs.join(t('errSep')));
      else setMsg(false, '');
    } else {
      setMsg(false, t('msgNoEntries'));
    }
    if (RC) {
      try {
        var p = RC.setErrors(errs.length ? { deployProfiles: errs.join('；') } : {});
        if (p && typeof p.catch === 'function') p.catch(function () {});
      } catch (e) { /* ignore */ }
    }
  }

  function safeSetHeight(height) {
    if (!RC) return;
    try {
      var p = RC.setHeight(height);
      if (p && typeof p.catch === 'function') p.catch(function () {});
    } catch (e) { /* ignore */ }
  }

  // ------------------------------------------------------------------
  // Picker (Select Upload Profile)
  // ------------------------------------------------------------------
  function matches(text, query) {
    return String(text == null ? '' : text).toLowerCase().indexOf(query) !== -1;
  }

  function renderPicker() {
    if (!picker) return;
    tagTipHide();
    var serverQuery = picker.serverQuery.trim().toLowerCase();
    var profileQuery = picker.profileQuery.trim().toLowerCase();
    var servers = backend.servers.filter(function (s) {
      if (!serverQuery) return true;
      return matches(s.label, serverQuery) || matches(s.ip, serverQuery) || matches(s.username, serverQuery) || matches((s.tags || []).join(' '), serverQuery);
    });
    var serverHtml = servers.length ? servers.map(function (s) {
      var selected = s.id === picker.serverId;
      var sub = [s.label, s.username + '@' + s.ip].filter(Boolean).join(' · ');
      return '<div class="rc-item' + (selected ? ' selected' : '') + '" data-server="' + s.id + '">' +
        '<span class="rc-item-main mono rc-server-cell"><span class="rc-ip">' + esc(s.ip + ':' + s.port) + '</span>' + tagChipsHtml(s.tags) + '</span>' +
        '<span class="rc-item-sub">' + esc(sub) + '</span></div>';
    }).join('') : '<div class="rc-list-empty">' + esc(t('listNoServerMatch')) + '</div>';
    $('rc-server-list').innerHTML = serverHtml;

    var profiles = backend.profiles.filter(function (p) {
      if (p.sshId !== picker.serverId) return false;
      if (!profileQuery) return true;
      return matches(p.name, profileQuery) || matches(p.location, profileQuery) || matches(p.file, profileQuery);
    });
    var profileHtml;
    if (!picker.serverId) {
      profileHtml = '<div class="rc-list-empty">' + esc(t('listPickServer')) + '</div>';
    } else if (!profiles.length) {
      var anyForServer = backend.profiles.some(function (p) { return p.sshId === picker.serverId; });
      profileHtml = '<div class="rc-list-empty">' + esc(anyForServer ? t('listNoProfileMatch') : t('listNoProfilesForHost')) + '</div>';
    } else {
      profileHtml = profiles.map(function (p) {
        var selected = p.id === picker.profileId;
        var sub = p.location || '';
        return '<div class="rc-item' + (selected ? ' selected' : '') + '" data-profile="' + p.id + '">' +
          '<span class="rc-item-main">' + esc(p.name) + '</span>' +
          '<span class="rc-item-sub mono">' + esc(sub) + '</span></div>';
      }).join('');
    }
    $('rc-profile-list').innerHTML = profileHtml;
    updatePickerFooter();
    layoutRcTagStacks(document);
  }

  function pickerHint(text, isError) {
    var el = $('rc-picker-hint');
    if (!el) return;
    el.textContent = text || '';
    el.className = 'rc-hint' + (isError ? ' error' : '');
  }

  function updatePickerFooter() {
    var ok = $('rc-picker-ok');
    if (ok) ok.disabled = !(picker && picker.profileId && profileById(picker.profileId));
  }

  async function openPicker() {
    if (picker || pickerBusy) return;
    pickerBusy = true;
    await loadBackend();
    pickerBusy = false;
    if (!backend.servers.length) {
      updateErrors();
      if (!backendError) setMsg(true, t('msgNoHosts'));
      return;
    }
    var first = backend.servers[0];
    for (var i = 0; i < backend.servers.length; i++) {
      var sid = backend.servers[i].id;
      if (backend.profiles.some(function (p) { return p.sshId === sid; })) { first = backend.servers[i]; break; }
    }
    picker = { serverId: first.id, profileId: null, serverQuery: '', profileQuery: '' };
    $('rc-server-search').value = '';
    $('rc-profile-search').value = '';
    pickerHint('');
    $('rc-picker').style.display = 'flex';
    safeSetHeight(PICKER_HEIGHT);
    renderPicker();
    renderTable();
    updateErrors();
    try { $('rc-server-search').focus(); } catch (e) { /* ignore */ }
  }

  function closePicker() {
    if (!picker) return;
    picker = null;
    var overlay = $('rc-picker');
    if (overlay) overlay.style.display = 'none';
    safeSetHeight(FORM_HEIGHT);
  }

  async function pickerConfirm() {
    if (!picker || !picker.profileId) return;
    var profile = profileById(picker.profileId);
    if (!profile) return;
    var duplicate = rows.some(function (r) { return r.sshId === profile.sshId && r.profileId === profile.id; });
    if (duplicate) {
      pickerHint(t('hintDuplicate'), true);
      return;
    }
    rows.push({ active: true, sshId: profile.sshId, profileId: profile.id });
    selectedIndex = rows.length - 1;
    picker = null;
    $('rc-picker').style.display = 'none';
    safeSetHeight(FORM_HEIGHT);
    await saveParams();
  }

  // ------------------------------------------------------------------
  // Events
  // ------------------------------------------------------------------
  function bindEvents() {
    $('rc-add').addEventListener('click', function () { openPicker(); });

    $('rc-remove').addEventListener('click', function () {
      if (!(selectedIndex >= 0 && selectedIndex < rows.length)) return;
      rows.splice(selectedIndex, 1);
      selectedIndex = -1;
      saveParams();
    });

    $('rc-parallel').addEventListener('change', function (event) {
      parallel = !!event.target.checked;
      saveParams();
    });

    var tbody = $('rc-tbody');
    tbody.addEventListener('change', function (event) {
      var target = event.target;
      if (!target || !target.classList || !target.classList.contains('row-active')) return;
      var index = parseInt(target.getAttribute('data-row'), 10);
      if (!(index >= 0 && index < rows.length)) return;
      rows[index].active = !!target.checked;
      saveParams();
    });
    tbody.addEventListener('click', function (event) {
      var target = event.target;
      var del = target && target.closest ? target.closest('.rc-row-del') : null;
      if (del) {
        var delIndex = parseInt(del.getAttribute('data-del'), 10);
        if (delIndex >= 0 && delIndex < rows.length) {
          rows.splice(delIndex, 1);
          selectedIndex = -1;
          saveParams();
        }
        event.stopPropagation();
        return;
      }
      if (target && target.classList && target.classList.contains('row-active')) return;
      var tr = target && target.closest ? target.closest('tr[data-row]') : null;
      if (!tr) return;
      var index = parseInt(tr.getAttribute('data-row'), 10);
      if (index === selectedIndex) return;
      selectedIndex = index;
      renderTable();
    });

    // Picker controls
    $('rc-picker-close').addEventListener('click', closePicker);
    $('rc-picker-cancel').addEventListener('click', closePicker);
    $('rc-picker-ok').addEventListener('click', pickerConfirm);
    $('rc-picker').addEventListener('mousedown', function (event) {
      if (event.target === $('rc-picker')) closePicker();
    });
    $('rc-server-search').addEventListener('input', function (event) {
      if (!picker) return;
      picker.serverQuery = event.target.value || '';
      renderPicker();
    });
    $('rc-profile-search').addEventListener('input', function (event) {
      if (!picker) return;
      picker.profileQuery = event.target.value || '';
      renderPicker();
    });
    $('rc-server-list').addEventListener('click', function (event) {
      if (!picker) return;
      var item = event.target && event.target.closest ? event.target.closest('.rc-item') : null;
      if (!item) return;
      var id = parseInt(item.getAttribute('data-server'), 10);
      if (!id || id === picker.serverId) return;
      picker.serverId = id;
      picker.profileId = null;
      picker.profileQuery = '';
      $('rc-profile-search').value = '';
      pickerHint('');
      renderPicker();
    });
    $('rc-profile-list').addEventListener('click', function (event) {
      if (!picker) return;
      var item = event.target && event.target.closest ? event.target.closest('.rc-item') : null;
      if (!item) return;
      var id = parseInt(item.getAttribute('data-profile'), 10);
      if (!id) return;
      picker.profileId = id;
      pickerHint('');
      renderPicker();
    });
    $('rc-profile-list').addEventListener('dblclick', function (event) {
      if (!picker) return;
      var item = event.target && event.target.closest ? event.target.closest('.rc-item') : null;
      if (!item) return;
      var id = parseInt(item.getAttribute('data-profile'), 10);
      if (!id) return;
      picker.profileId = id;
      pickerConfirm();
    });
    document.addEventListener('keydown', function (event) {
      if (event.key === 'Escape' && picker) {
        event.preventDefault();
        event.stopPropagation();
        closePicker();
      }
    }, true);
    document.addEventListener('mouseover', function (event) {
      var el = event.target && event.target.closest ? event.target.closest('.rc-tag-stack[data-tags]') : null;
      if (el) tagTipShow(el);
      else if (tagTipFor) tagTipHide();
    });
    document.addEventListener('mouseout', function (event) {
      var el = event.target && event.target.closest ? event.target.closest('.rc-tag-stack[data-tags]') : null;
      if (!el) return;
      var to = event.relatedTarget;
      if (to && el.contains(to)) return;
      if (tagTipFor === el) tagTipHide();
    });
    window.addEventListener('scroll', tagTipHide, true);
    window.addEventListener('resize', scheduleRcTagLayout);
  }

  // ------------------------------------------------------------------
  // Boot
  // ------------------------------------------------------------------
  async function init() {
    if (!RC) {
      document.body.innerHTML = '<div style="padding:12px;color:#b26a00">' + esc(t('msgPageOnlyInRunConfig')) + '</div>';
      return;
    }
    if (api && typeof api.onMessage === 'function') api.onMessage(onPluginMessage);
    // Report the machine's timezone (east-positive minutes) so deploy logs can
    // render "Finished at:" in local time.
    rpc('tz-offset', { offsetMinutes: -new Date().getTimezoneOffset() }).catch(function () {});
    bindEvents();
    try {
      snap = await RC.get();
    } catch (e) {
      setMsg(true, t('msgReadSnapFailed') + errMsg(e));
      return;
    }
    rows = parseRows(snap && snap.params);
    parallel = parseParallel(snap && snap.params);
    renderTable();
    updateErrors();
    safeSetHeight(FORM_HEIGHT);
    if (typeof RC.onChange === 'function') {
      RC.onChange(function (next) {
        if (!next || typeof next !== 'object') return;
        snap = next;
        syncFromSnap();
      });
    }
    await loadBackend();
    backendLoaded = true;
    renderTable();
    updateErrors();
    if (picker) renderPicker();
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', init);
  else init();
})();
