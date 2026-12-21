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
  var backend = { servers: [], profiles: [] };
  var backendError = '';
  var rows = [];
  var parallel = false;
  var selectedIndex = -1;
  var picker = null;
  var pickerBusy = false;

  var seq = 0;
  var pending = {};

  function $(id) { return document.getElementById(id); }

  function esc(value) {
    return String(value == null ? '' : value).replace(/[&<>"']/g, function (ch) {
      return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[ch];
    });
  }

  function errMsg(err) {
    if (!err) return '未知错误';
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
        reject(new Error('当前不在 OpenIDEA 中'));
        return;
      }
      var rid = ++seq;
      var timer = setTimeout(function () {
        delete pending[rid];
        reject(new Error('插件未响应（' + op + '）'));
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
    else waiter.reject(msg.error || { message: '插件返回错误' });
  }

  async function loadBackend() {
    try {
      var data = await rpc('runconfig-state');
      backend = {
        servers: Array.isArray(data && data.servers) ? data.servers : [],
        profiles: Array.isArray(data && data.profiles) ? data.profiles : []
      };
      backendError = '';
    } catch (e) {
      backendError = errMsg(e);
    }
  }

  function serverById(id) {
    for (var i = 0; i < backend.servers.length; i++) if (backend.servers[i].id === id) return backend.servers[i];
    return null;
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
      setMsg(true, '无法保存运行配置：' + errMsg(e));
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
      serverText = esc(server.ip + ':' + server.port);
      serverTitle = esc([server.label, server.username + '@' + server.ip + ':' + server.port, server.tag].filter(Boolean).join(' · '));
    } else {
      serverText = '<span class="missing">已删除的主机 #' + esc(row.sshId) + '</span>';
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
        profileText = '<span class="missing" title="该上传配置属于其他主机">' + profileText + '（主机不匹配）</span>';
      }
    } else {
      profileText = '<span class="missing">已删除的上传配置 #' + esc(row.profileId) + '</span>';
    }
    return '<tr class="' + (index === selectedIndex ? 'selected' : '') + '" data-row="' + index + '">' +
      '<td class="col-active"><input type="checkbox" class="row-active" data-row="' + index + '"' + (row.active ? ' checked' : '') + ' title="Active：是否在运行时启用"></td>' +
      '<td class="col-server" title="' + serverTitle + '">' + serverText + '</td>' +
      '<td class="col-profile" title="' + profileTitle + '">' + profileText + '</td>' +
      '<td class="col-local" title="' + localTitle + '">' + localText + '</td>' +
      '<td class="col-remote mono" title="' + esc(profile ? profile.location || '' : '') + '">' + remoteText + '</td>' +
      '<td class="col-command" title="' + esc(command || '无') + '">' + esc(command || '—') + '</td>' +
      '<td class="col-act"><button class="rc-row-del" type="button" data-del="' + index + '" title="移除该部署项">✕</button></td>' +
      '</tr>';
  }

  function renderTable() {
    var tbody = $('rc-tbody');
    if (!tbody) return;
    tbody.innerHTML = rows.map(rowHtml).join('');
    var empty = $('rc-empty');
    if (empty) empty.style.display = rows.length ? 'none' : 'flex';
    var parallelBox = $('rc-parallel');
    if (parallelBox) parallelBox.checked = !!parallel;
    var removeBtn = $('rc-remove');
    if (removeBtn) removeBtn.disabled = !(selectedIndex >= 0 && selectedIndex < rows.length);
  }

  var backendLoaded = false;

  function validateRows() {
    var errs = [];
    rows.forEach(function (row, index) {
      var prefix = '第 ' + (index + 1) + ' 行：';
      var server = serverById(row.sshId);
      var profile = profileById(row.profileId);
      if (!server) errs.push(prefix + '主机 #' + row.sshId + ' 不存在');
      if (!profile) {
        errs.push(prefix + '上传配置 #' + row.profileId + ' 不存在');
      } else if (server && profile.sshId !== server.id) {
        errs.push(prefix + '上传配置 [' + profile.name + '] 不属于主机 [' + server.label + ']');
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
      setMsg(false, '正在加载主机与上传配置…');
    } else if (backendError) {
      setMsg(true, '无法读取主机与上传配置：' + backendError + (rows.length ? '（仍可保存已有配置）' : ''));
    } else if (rows.length) {
      errs = validateRows();
      if (errs.length) setMsg(true, errs.join('；'));
      else setMsg(false, '');
    } else {
      setMsg(false, '尚未添加部署项：点击右上角 ＋ 选择主机与上传配置。');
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
    var serverQuery = picker.serverQuery.trim().toLowerCase();
    var profileQuery = picker.profileQuery.trim().toLowerCase();
    var servers = backend.servers.filter(function (s) {
      if (!serverQuery) return true;
      return matches(s.label, serverQuery) || matches(s.ip, serverQuery) || matches(s.username, serverQuery) || matches(s.tag, serverQuery);
    });
    var serverHtml = servers.length ? servers.map(function (s) {
      var selected = s.id === picker.serverId;
      var sub = [s.label, s.username + '@' + s.tag].filter(Boolean).join(' · ');
      return '<div class="rc-item' + (selected ? ' selected' : '') + '" data-server="' + s.id + '">' +
        '<span class="rc-item-main mono">' + esc(s.ip + ':' + s.port) + '</span>' +
        '<span class="rc-item-sub">' + esc(sub) + '</span></div>';
    }).join('') : '<div class="rc-list-empty">没有匹配的主机</div>';
    $('rc-server-list').innerHTML = serverHtml;

    var profiles = backend.profiles.filter(function (p) {
      if (p.sshId !== picker.serverId) return false;
      if (!profileQuery) return true;
      return matches(p.name, profileQuery) || matches(p.location, profileQuery) || matches(p.file, profileQuery);
    });
    var profileHtml;
    if (!picker.serverId) {
      profileHtml = '<div class="rc-list-empty">请先在左侧选择主机</div>';
    } else if (!profiles.length) {
      var anyForServer = backend.profiles.some(function (p) { return p.sshId === picker.serverId; });
      profileHtml = '<div class="rc-list-empty">' + (anyForServer ? '没有匹配的上传配置' : '该主机还没有上传配置，请先在 Easy Deploy 面板中创建') + '</div>';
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
      if (!backendError) setMsg(true, '还没有主机：请先在 Easy Deploy 面板中新增主机与上传配置。');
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
      pickerHint('该部署项已经存在', true);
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
  }

  // ------------------------------------------------------------------
  // Boot
  // ------------------------------------------------------------------
  async function init() {
    if (!RC) {
      document.body.innerHTML = '<div style="padding:12px;color:#b26a00">此页面只能在 OpenIDEA 的运行/调试配置中使用。</div>';
      return;
    }
    if (api && typeof api.onMessage === 'function') api.onMessage(onPluginMessage);
    bindEvents();
    try {
      snap = await RC.get();
    } catch (e) {
      setMsg(true, '无法读取运行配置：' + errMsg(e));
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
