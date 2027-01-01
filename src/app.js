'use strict';
const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const { getCurrentWindow } = window.__TAURI__.window;
const { open, save, ask } = window.__TAURI__.dialog;

const state = { stages: new Map(), root: '', settings: {}, accounts: { accounts: [] }, instances: [], running: new Set(), selected: null, logs: new Map() };
const $ = (s) => document.querySelector(s);
const MAX_LOG = 3000;

const LANGUAGES = {
  en: 'English', uk: 'Українська', de: 'Deutsch', pl: 'Polski', es: 'Español', fr: 'Français',
  ru: 'Русский', kk: 'Қазақша', 'pt-BR': 'Português (Brasil)', tr: 'Türkçe', ja: '日本語', ko: '한국어', 'zh-CN': '简体中文',
};
const LANG_KEY = 'framelauncher.language';
const dictionaries = {};
let lang = 'en';

function t(key, params = {}) {
  const [ns, name] = key.split('.');
  const text = dictionaries[lang]?.[ns]?.[name] ?? dictionaries.en?.[ns]?.[name] ?? key;
  return text.replace(/\{(\w+)\}/g, (match, p) => (p in params ? String(params[p]) : match));
}
function trError(err) {
  const text = String(err);
  const match = /^i18n:([\w.]+)(?:\|(.*))?$/s.exec(text);
  if (!match) return text;
  let params = {};
  try { params = JSON.parse(match[2] || '{}'); } catch { }
  return t(match[1], params);
}
function cachedLanguage() {
  try {
    const saved = localStorage.getItem(LANG_KEY);
    return Object.hasOwn(LANGUAGES, saved) ? saved : 'en';
  } catch { return 'en'; }
}
async function loadDictionary(code) {
  if (dictionaries[code]) return;
  dictionaries[code] = await invoke('get_locale', { code });
}
let languageRequest = 0;
async function setLanguage(code) {
  const next = Object.hasOwn(LANGUAGES, code) ? code : 'en';
  const mine = ++languageRequest;
  await Promise.all([loadDictionary('en'), loadDictionary(next)]);
  if (mine !== languageRequest) return;
  lang = next;
  try { localStorage.setItem(LANG_KEY, next); } catch { }
  document.documentElement.lang = next;
  applyStatic();
}

const STATIC_KEYS = [
  ...['create', 'import', 'modrinth', 'settings', 'root', 'console', 'accounts'].map((a) => [`[data-action="${a}"]`, 'i18n', `toolbar.${a}`]),
  ['#win-min', 'i18nTitle', 'window.minimize'], ['#win-max', 'i18nTitle', 'window.maximize'], ['#win-close', 'i18nTitle', 'window.close'],
  ['#search', 'i18nPlaceholder', 'main.search'],
  ['#sort option[value="name"]', 'i18n', 'sort.name'],
  ['#sort option[value="last_played"]', 'i18n', 'sort.lastPlayed'],
  ['#sort option[value="mc_version"]', 'i18n', 'sort.version'],
];
function setText(el, text) {
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  let target = null;
  while (walker.nextNode()) {
    const node = walker.currentNode;
    if (node.textContent.trim() && !node.parentElement.closest('svg')) target = node;
  }
  if (target) target.textContent = text;
  else if (!el.childElementCount) el.textContent = text;
  else if (el.title) el.title = text;
}
function applyStatic() {
  for (const [selector, attr, key] of STATIC_KEYS) {
    document.querySelectorAll(selector).forEach((el) => { el.dataset[attr] ||= key; });
  }
  document.querySelectorAll('[data-i18n]').forEach((el) => setText(el, t(el.dataset.i18n)));
  document.querySelectorAll('[data-i18n-placeholder]').forEach((el) => { el.placeholder = t(el.dataset.i18nPlaceholder); });
  document.querySelectorAll('[data-i18n-title]').forEach((el) => { el.title = t(el.dataset.i18nTitle); });
}
document.head.append(Object.assign(document.createElement('link'), { rel: 'stylesheet', href: 'i18n.css' }));

function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k in el) el[k] = v;
    else el.setAttribute(k, v);
  }
  el.append(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
  return el;
}
const btn = (text, onclick, className = '') => h('button', { type: 'button', className, onclick }, text);
const field = (text, input) => h('label', { className: 'field' }, text, input);
const check = (text, input) => h('label', { className: 'check' }, input, text);
const select = (options, value) => {
  const el = h('select', {}, options.map(([v, t]) => h('option', { value: v }, t)));
  if (value !== undefined && value !== null) el.value = value;
  return el;
};
const empty = (text) => h('p', { className: 'empty' }, text);
const size = (n) => (n > 1048576 ? t('unit.mb', { n: (n / 1048576).toLocaleString(lang, { maximumFractionDigits: 1 }) }) : t('unit.kb', { n: Math.ceil(n / 1024) }));
const BUILTIN_ICONS = ['vanilla', 'fabric', 'forge', 'neoforge', 'quilt', 'modpack', 'stone', 'sand', 'gem', 'creeper', 'enderman', 'gear', 'snowflake', 'pine-tree'];
const iconSrc = (i) => {
  if (i.icon === 'default') return `icons/${i.loader.toLowerCase()}.svg`;
  if (i.icon.startsWith('builtin:')) return `icons/${i.icon.slice(8)}.svg`;
  if (i.icon.startsWith('instance:')) return convertFileSrc(`${state.root}/instances/${i.id}/${i.icon.slice(9)}`);
  return convertFileSrc(`${state.root}/icons/${i.icon}`);
};
const byId = (id) => state.instances.find((i) => i.id === id);
const nameOf = (i) => `${i.mc_version} • ${i.loader}`;

function toast(message, isError = false) {
  const el = h('div', { className: `toast${isError ? ' err' : ''}` }, trError(message));
  $('#toasts')?.append(el);
  setTimeout(() => el.remove(), isError ? 8000 : 3500);
}
async function run(action, done) {
  try {
    await action();
    if (done) toast(done);
    return true;
  } catch (err) {
    toast(err, true);
    return false;
  }
}
const confirmAsk = (text) => ask(text, { title: 'FrameLauncher', kind: 'warning', okLabel: t('common.yes'), cancelLabel: t('common.no') });

const PATHS = {
  box: 'M8 1.5l6 3v7l-6 3-6-3v-7zM2 4.5l6 3 6-3M8 7.5v7', plus: 'M8 3v10M3 8h10', import: 'M8 2v8M5 7l3 3 3-3M3 13h10', gear: 'M8 5.5a2.5 2.5 0 100 5 2.5 2.5 0 000-5M8 1v2M8 13v2M1 8h2M13 8h2M3 3l1.5 1.5M11.5 11.5L13 13M13 3l-1.5 1.5M4.5 11.5L3 13',
  folder: 'M2 4h4l1.5 2H14v7H2z', terminal: 'M3 4l4 4-4 4M8 12h5', user: 'M8 2.5a2.8 2.8 0 100 5.6 2.8 2.8 0 000-5.6M2.5 14c.5-6 10.5-6 11 0',
};
document.querySelectorAll('[data-icon]').forEach((el) => {
  el.insertAdjacentHTML('afterbegin', `<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><path d="${PATHS[el.dataset.icon]}"/></svg>`);
});

const modals = [];
function modal(title, wide = false, onClose = () => {}) {
  const body = h('div', { className: 'body' });
  const close = () => {
    const index = modals.indexOf(close);
    if (index < 0) return;
    modals.splice(index, 1);
    overlay.remove();
    onClose();
  };
  const overlay = h('div', { className: 'overlay' },
    h('div', { className: `modal${wide ? ' wide' : ''}`, role: 'dialog', ariaModal: 'true' },
      h('header', {}, h('b', {}, title), btn('✕', close, 'small')), body));
  document.body.append(overlay);
  modals.push(close);
  return { body, close };
}
function tabs(container, items, initial = 0) {
  const buttons = items.map(([title], i) => btn(title, () => show(i)));
  const show = (i) => {
    buttons.forEach((b, n) => b.classList.toggle('active', n === i));
    const pane = h('div', { className: 'pane' });
    container.replaceChildren(pane);
    items[i][1](pane);
  };
  return { buttons, show: () => show(initial) };
}
function topTabs(body, items, initial = 0) {
  const content = h('div', {});
  const t = tabs(content, items, initial);
  body.append(h('div', { className: 'tabs' }, t.buttons), content);
  t.show();
}

function visible() {
  const query = ($('#search')?.value || '').trim().toLowerCase();
  const group = $('#group-filter')?.value || '';
  const sort = $('#sort')?.value || 'name';
  return state.instances
    .filter((i) => i.name.toLowerCase().includes(query) && (!group || i.group === group))
    .sort((a, b) => {
      if (sort === 'last_played') return (b.last_played || '').localeCompare(a.last_played || '');
      if (sort === 'mc_version') return b.mc_version.localeCompare(a.mc_version, undefined, { numeric: true });
      return a.name.localeCompare(b.name, lang);
    });
}

function card(i) {
  return h('button', {
    type: 'button',
    className: `card${state.selected === i.id ? ' selected' : ''}${state.running.has(i.id) ? ' running' : ''}`,
    title: i.name,
    'data-id': i.id,
    onclick: () => choose(i.id),
    ondblclick: () => launch(i.id),
    onkeydown: (e) => { if (e.key === 'Enter') { e.preventDefault(); launch(i.id); } },
    oncontextmenu: (e) => { e.preventDefault(); choose(i.id); contextMenu(e, i.id); },
  }, h('img', { src: iconSrc(i), alt: '' }), h('b', {}, i.name), h('small', {}, nameOf(i)));
}
function choose(id) {
  state.selected = id;
  document.querySelectorAll('.card').forEach((c) => c.classList.toggle('selected', c.dataset.id === id));
  renderSide();
}

function render() {
  const groups = [...new Set(state.instances.map((i) => i.group).filter(Boolean))].sort();
  const filter = $('#group-filter');
  if (filter) {
    const current = filter.value;
    filter.replaceChildren(h('option', { value: '' }, t('main.allGroups')), ...groups.map((g) => h('option', { value: g }, g)));
    filter.value = groups.includes(current) ? current : '';
  }

  const list = visible();
  const sections = new Map();
  for (const i of list) {
    const key = i.group || '';
    if (!sections.has(key)) sections.set(key, []);
    sections.get(key).push(i);
  }
  const nodes = [...sections.keys()].sort().flatMap((key) => [
    groups.length ? h('h3', { className: 'group-title' }, key || t('main.noGroup')) : null,
    h('div', { className: 'cards' }, sections.get(key).map(card)),
  ]).filter(Boolean);
  $('#grid')?.replaceChildren(...(nodes.length ? nodes : [empty(t(state.instances.length ? 'main.noMatches' : 'main.noInstances'))]));
  if ($('#count')) $('#count').textContent = t('main.count', { count: state.instances.length });
  renderSide();
}

function actions(id) {
  return [
    ['launch', () => launch(id)],
    ['edit', () => editModal(id)],
    ['icon', () => changeIcon(id)],
    ['clone', () => cloneInstance(id)],
    ['export', () => exportInstance(id)],
    ['folder', () => run(() => invoke('open_folder', { instanceId: id, sub: null }))],
    ['delete', () => deleteInstance(id)],
  ];
}
const actionLabel = (kind) => t(kind === 'delete' ? 'common.delete' : `action.${kind}`);
function renderSide() {
  const side = $('#side');
  if (!side) return;
  const i = byId(state.selected);
  if (!i) return side.replaceChildren(empty(t('side.select')));
  const busy = state.running.has(i.id);
  const [, ...rest] = actions(i.id);
  const phase = state.stages.get(i.id) || 'running';
  const launchButton = btn(t(busy ? `play.${phase}` : 'action.launch'), () => launch(i.id), 'primary');
  launchButton.disabled = busy;
  side.replaceChildren(
    h('img', { src: iconSrc(i), alt: '' }), h('h2', {}, i.name),
    h('p', { className: 'muted center' }, `${nameOf(i)} · ${t('unit.playtime', { hours: Math.floor(i.playtime_sec / 3600), minutes: Math.floor(i.playtime_sec / 60) % 60 })}`),
    launchButton,
    busy && phase === 'running' ? btn(t('play.logs'), () => consoleModal(i.id)) : '',
    ...rest.map(([kind, fn]) => btn(actionLabel(kind), fn, kind === 'delete' ? 'danger' : '')));
}
function contextMenu(event, id) {
  const menu = $('#menu');
  menu.replaceChildren(...actions(id).filter(([kind]) => kind !== 'icon')
    .map(([kind, fn]) => btn(kind === 'edit' ? t('action.editShort') : actionLabel(kind), () => { menu.hidden = true; fn(); }, kind === 'delete' ? 'danger' : '')));
  menu.hidden = false;
  menu.style.left = `${Math.min(event.clientX, innerWidth - menu.offsetWidth - 8)}px`;
  menu.style.top = `${Math.min(event.clientY, innerHeight - menu.offsetHeight - 8)}px`;
}

async function reload() {
  state.instances = await invoke('list_instances');
  render();
}
function status() {
  const badge = $('#status');
  if (badge) {
    badge.textContent = state.running.size ? t('status.running', { count: state.running.size }) : t('status.ready');
    badge.classList.toggle('busy', state.running.size > 0);
  }
  snow.sync();
}

async function launch(id) {
  if (state.running.has(id)) return toast(t('launch.already'));
  state.running.add(id);
  state.stages.set(id, 'java');
  state.logs.set(id, []);
  refreshConsoles();
  render();
  status();
  if (state.settings.open_console_on_launch) consoleModal(id);
  let failure = null;
  try {
    await invoke('launch_instance', { instanceId: id });
  } catch (err) {
    failure = trError(err);
    toast(err, true);
  }
  if (failure !== null) {
    state.running.delete(id);
    $('#progress').value = 0;
    progress = { failed: true, id, reason: failure };
    renderProgress();
    status();
  }
  await reload();
}
async function changeIcon(id) {
  const { body, close } = modal(t('feat.icons'));
  const apply = async (path) => {
    close();
    await run(async () => { await invoke('set_instance_icon', { instanceId: id, path }); await reload(); });
  };
  body.append(h('div', { className: 'icon-grid' }, ...BUILTIN_ICONS.map((name) =>
    btn(h('img', { src: `icons/${name}.svg`, alt: name }), () => apply(`builtin:${name}`)))),
    btn(t('feat.upload'), async () => {
      const path = await open({ filters: [{ name: t('file.images'), extensions: ['png', 'jpg', 'jpeg', 'webp'] }] });
      if (path) await apply(path);
    }));
}
async function cloneInstance(id) {
  const source = state.instances.find((i) => i.id === id);
  const copyFiles = h('input', { type: 'checkbox', checked: true });
  const newName = await askInstanceName(`${source?.name ?? ''} (2)`, t('clone.confirm'), check(t('clone.files'), copyFiles));
  if (!newName) return;
  toast(t('clone.progress'));
  await run(async () => { await invoke('clone_instance', { instanceId: id, newName, copyFiles: copyFiles.checked }); await reload(); }, t('clone.done'));
}
async function exportInstance(id) {
  const safe = byId(id).name.replace(/[\\/:*?"<>|]/g, '_');
  const { body, close } = modal(t('feat.format'));
  const choose = (ext, command) => btn(`.${ext}`, async () => {
    close();
    const destPath = await save({ defaultPath: `${safe}.${ext}`, filters: [{ name: ext, extensions: [ext] }] });
    if (destPath) await run(() => invoke(command, { instanceId: id, destPath }), t('export.done'));
  });
  body.append(h('div', { className: 'row' }, choose('zip', 'export_instance_zip'), choose('mrpack', 'export_instance_mrpack')));
}
async function deleteInstance(id) {
  if (!(await confirmAsk(t('delete.confirmInstance', { name: byId(id).name })))) return;
  await run(async () => {
    await invoke('delete_instance', { instanceId: id });
    state.selected = null;
    await reload();
  }, t('delete.done'));
}

let versionsCache = null;
function versionPicker(current = {}) {
  const version = select([['', t('common.loading')]]);
  const snapshots = h('input', { type: 'checkbox' });
  const loader = select(['Vanilla', 'Fabric', 'Quilt', 'NeoForge', 'Forge'].map((l) => [l, l]), current.loader || 'Vanilla');
  const fabric = select([]);
  const fabricField = field(t('version.loaderVersion'), fabric);
  let token = 0;
  const loaders = async () => {
    const mine = ++token;
    fabricField.hidden = loader.value === 'Vanilla';
    fabric.replaceChildren();
    if (fabricField.hidden || !version.value) return;
    await run(async () => {
      const list = await invoke('get_loader_versions', { loader: loader.value, mcVersion: version.value });
      if (mine !== token) return;
      fabric.replaceChildren(...list.map((l) => h('option', { value: l.version }, l.stable ? t('version.stable', { version: l.version }) : l.version)));
      const preferred = list.find((l) => l.version === current.loader_version) || list.find((l) => l.stable);
      if (preferred) fabric.value = preferred.version;
      if (!list.length) toast(t('version.noLoader'), true);
    });
  };
  const fill = () => {
    const previous = version.value || current.mc_version;
    const list = (versionsCache || []).filter((v) => v.kind === 'release' || (snapshots.checked && v.kind === 'snapshot') || v.id === current.mc_version);
    version.replaceChildren(...list.map((v) => h('option', { value: v.id }, v.id)));
    if (list.some((v) => v.id === previous)) version.value = previous;
    loaders();
  };
  snapshots.addEventListener('change', fill);
  version.addEventListener('change', loaders);
  loader.addEventListener('change', loaders);
  run(async () => { versionsCache ||= await invoke('fetch_mc_versions'); fill(); });
  return {
    nodes: [field(t('version.minecraft'), version), check(t('version.snapshots'), snapshots), field(t('version.loader'), loader), fabricField],
    value: () => ({ mcVersion: version.value, loader: loader.value, loaderVersion: loader.value === 'Vanilla' ? null : fabric.value || null }),
  };
}

function modrinthPanel(types, context) {
  const type = select(types);
  const query = h('input', { type: 'search', placeholder: t('modrinth.search') });
  const results = h('div', { className: 'list' });
  let token = 0;
  const search = async () => {
    const mine = ++token;
    results.replaceChildren(empty(t('modrinth.searching')));
    const { instance } = context;
    const kind = type.value;
    const isPack = kind === 'modpack';
    const ok = await run(async () => {
      const hits = await invoke('search_modrinth', {
        query: query.value,
        mcVersion: !isPack && instance() ? instance().mc_version : null,
        loader: kind === 'mod' && instance() ? instance().loader : null,
        projectType: type.value,
        limit: 20,
      });
      if (mine !== token) return;
      results.replaceChildren(...(hits.length ? hits.map((hit) => {
        const install = btn(t('modrinth.install'), async () => {
          if (isPack) return versionsModal(hit, kind, context);
          install.disabled = true;
          await run(() => installContent(hit, context, kind));
          install.disabled = false;
        });
        return h('div', { className: 'item' },
          hit.icon_url ? h('img', { src: hit.icon_url, alt: '' }) : null,
          h('div', { className: 'grow' }, h('b', {}, hit.title), h('div', { className: 'muted' }, hit.description)),
          isPack ? null : btn(t('modrinth.versions'), () => versionsModal(hit, kind, context)),
          install);
      }) : [empty(t('common.nothing'))]));
    });
    if (!ok && mine === token) results.replaceChildren();
  };
  query.addEventListener('keydown', (e) => { if (e.key === 'Enter') search(); });
  type.addEventListener('change', search);
  search();
  return h('div', { className: 'pane' }, h('div', { className: 'row' }, types.length > 1 ? type : null, query, btn(t('modrinth.find'), search)), results);
}

async function installContent(hit, context, kind, versionId = null) {
  const i = context.instance();
  if (!i) throw t('modrinth.selectFirst');
  const args = { instanceId: i.id, projectId: hit.project_id, versionId };
  const files = kind === 'mod' ? await invoke('install_modrinth_version', args) : await invoke('install_modrinth_content', { ...args, kind });
  toast(files.length ? t('modrinth.installed', { files: files.join(', ') }) : t('modrinth.modPresent'));
  context.changed?.();
}

function versionsModal(hit, kind, context) {
  const isPack = kind === 'modpack';
  const instance = context.instance();
  if (!isPack && !instance) return toast(t('modrinth.selectFirst'), true);
  const { body, close } = modal(`${hit.title} · ${t('modrinth.versions')}`);
  const list = h('div', { className: 'list' }, empty(t('common.loading')));
  const mc = h('select', {});
  const loader = h('select', {});
  let all = [];
  const draw = () => {
    const shown = all.filter((v) => (!mc.value || v.game_versions.includes(mc.value)) && (!loader.value || v.loaders.includes(loader.value)));
    list.replaceChildren(...(shown.length ? shown.map((v) => {
      const install = btn(t('modrinth.install'), async () => {
        install.disabled = true;
        await run(async () => {
          if (!isPack) await installContent(hit, context, kind, v.id);
          else {
            const path = await invoke('download_mrpack', { versionId: v.id });
            let imported = false;
            try {
              imported = await importPack(path);
            } finally {
              await invoke('discard_mrpack', { path });
            }
            if (!imported) return;
          }
          close();
        });
        install.disabled = false;
      }, 'small');
      return h('div', { className: 'item' },
        h('span', { className: 'grow' }, `${v.version_number} • Minecraft ${v.game_versions.join(', ')} • ${v.loaders.join(', ')} • ${v.version_type}`),
        install);
    }) : [empty(t('common.nothing'))]));
  };
  const options = (el, key, label) => {
    const values = [...new Set(all.flatMap((v) => v[key]))];
    if (key === 'game_versions') values.sort((a, b) => b.localeCompare(a, undefined, { numeric: true }));
    el.replaceChildren(h('option', { value: '' }, label), ...values.map((x) => h('option', { value: x }, x)));
    el.addEventListener('change', draw);
  };
  body.append(!isPack ? '' : h('div', { className: 'row' }, mc, loader), list);
  run(async () => {
    all = await invoke('get_modrinth_versions', { projectId: hit.project_id, mcVersion: isPack ? null : instance.mc_version, loader: kind === 'mod' ? instance.loader : null });
    if (isPack) {
      options(mc, 'game_versions', `${t('version.minecraft')}: *`);
      options(loader, 'loaders', `${t('version.loader')}: *`);
    }
    draw();
  });
}

function askInstanceName(initial, confirmText, extra = '') {
  return new Promise((resolve) => {
    let result = null;
    let request = 0;
    const { body, close } = modal(t('name.title'), false, () => resolve(result));
    const input = h('input', { value: initial, maxLength: 100 });
    const preview = h('p', { className: 'muted', role: 'status' });
    const confirm = btn(confirmText, () => {
      if (!input.value.trim()) return;
      result = input.value.trim();
      close();
    }, 'primary');
    const update = async () => {
      const mine = ++request;
      const name = input.value.trim();
      confirm.disabled = !name;
      if (!name) return preview.replaceChildren();
      await run(async () => {
        const folder = await invoke('preview_folder_name', { name });
        if (mine === request) preview.textContent = t('name.folder', { folder });
      });
    };
    input.addEventListener('input', update);
    input.addEventListener('keydown', (e) => {
      if (e.key !== 'Enter' || e.isComposing) return;
      e.preventDefault();
      confirm.click();
    });
    body.classList.add('pane');
    body.append(field(t('field.instanceName'), input), preview, extra, h('div', { className: 'row' }, btn(t('name.cancel'), close), confirm));
    input.focus();
    input.select();
    update();
  });
}
async function showCreated(created) {
  state.selected = created.id;
  await reload();
}
let importing = false;
async function importPack(path, done = showCreated) {
  if (importing) return;
  importing = true;
  let imported = false;
  await run(async () => {
    const initial = await invoke('read_mrpack_name', { path });
    const customName = await askInstanceName(initial, t('import.button'));
    if (customName === null) return;
    await done(await invoke('import_mrpack', { mrpackPath: path, customName }));
    toast(t('import.done'));
    imported = true;
  });
  importing = false;
  progress = null;
  renderProgress();
  return imported;
}
let dropTarget = null;
function modrinthModal() {
  const { body } = modal('Modrinth', true);
  let target = state.selected || '';
  const kinds = [['modpack', t('modrinth.modpacks')], ['mod', t('content.mods')], ['resourcepack', t('content.resourcepacks')], ['shader', t('content.shaders')]];
  topTabs(body, kinds.map(([kind, label]) => [label, (pane) => {
    const holder = h('div', {});
    const draw = () => holder.replaceChildren(modrinthPanel([[kind, label]], { instance: () => byId(target) }));
    if (kind !== 'modpack') {
      const picker = select([['', '—'], ...state.instances.map((i) => [i.id, `${i.name} (${nameOf(i)})`])], target);
      picker.addEventListener('change', () => { target = picker.value; draw(); });
      pane.append(field(t('modrinth.target'), picker));
    }
    pane.append(holder);
    draw();
  }]));
}
function createModal(initial = 0) {
  const { body, close } = modal(t('toolbar.create'), true);
  const done = async (created) => {
    state.selected = created.id;
    await reload();
    close();
  };
  topTabs(body, [
    [t('create.custom'), (pane) => {
      const group = h('input', { placeholder: t('create.optional'), maxLength: 40 });
      const picker = versionPicker();
      const autoRam = h('input', { type: 'checkbox', checked: true });
      const ramText = document.createTextNode('');
      const ramField = check(ramText, autoRam);
      ramField.hidden = true;
      let recommendedMb = null;
      run(async () => {
        const ram = await invoke('recommended_ram');
        if (!ram) return;
        recommendedMb = ram.recommended_mb;
        ramText.textContent = t('create.ramAuto', { ram: ram.recommended_mb, total: Math.round(ram.total_mb / 1024) });
        ramField.hidden = false;
      });
      const create = btn(t('common.create'), async () => {
        create.disabled = true;
        const v = picker.value();
        if (!v.mcVersion) toast(t('version.wait'), true);
        else {
          const customName = await askInstanceName(`Minecraft ${v.mcVersion}`, t('common.create'));
          if (customName !== null) await run(async () => done(await invoke('create_instance', { customName, group: group.value || null, maxRamMb: autoRam.checked ? recommendedMb : null, ...v })), t('create.done'));
        }
        create.disabled = false;
      }, 'primary');
      pane.append(field(t('field.group'), group), ...picker.nodes, ramField, h('div', {}, create));
    }],
    [t('create.importTab'), (pane) => {
      pane.append(h('div', {}, btn(t('common.chooseFile'), async () => {
        const path = await open({ filters: [{ name: t('file.modpack'), extensions: ['mrpack'] }] });
        if (path) await importPack(path, done);
      }, 'primary')));
    }],
    [t('create.catalog'), (pane) => {
      pane.append(modrinthPanel([['modpack', t('modrinth.modpacks')], ['mod', t('content.mods')]], { instance: () => byId(state.selected) }));
    }],
  ], initial);
}

const consoles = new Set();
const lineNode = (l) => h('div', { className: l.level }, trError(l.line));
function consoleView(id) {
  let filter = 'ALL';
  const box = h('div', { className: 'log' });
  const auto = h('input', { type: 'checkbox', checked: true });
  const lines = () => (id ? state.logs.get(id) || [] : [...state.logs.values()].flat()).filter((l) => filter === 'ALL' || l.level === filter);
  const scroll = () => { if (auto.checked) box.scrollTop = box.scrollHeight; };
  const redraw = () => { box.replaceChildren(...lines().slice(-MAX_LOG).map(lineNode)); scroll(); };
  const buttons = ['ALL', 'WARN', 'ERROR'].map((f) => btn(f === 'ALL' ? t('console.all') : f, () => {
    filter = f;
    buttons.forEach((b) => b.classList.toggle('active', b.dataset.f === f));
    redraw();
  }, f === 'ALL' ? 'active' : ''));
  buttons.forEach((b, n) => { b.dataset.f = ['ALL', 'WARN', 'ERROR'][n]; });
  const view = {
    box, redraw,
    add(entry) {
      if ((id && entry.instance_id !== id) || (filter !== 'ALL' && entry.level !== filter)) return;
      box.append(lineNode(entry));
      while (box.childElementCount > MAX_LOG) box.firstChild.remove();
      scroll();
    },
  };
  consoles.add(view);
  const bar = h('div', { className: 'row' }, buttons, check(t('console.autoscroll'), auto),
    btn(t('console.copy'), () => run(() => navigator.clipboard.writeText(lines().map((l) => l.line).join('\n')), t('console.copied'))));
  requestAnimationFrame(redraw);
  return [bar, box];
}
function refreshConsoles() {
  for (const view of consoles) {
    if (view.box.isConnected) view.redraw();
    else consoles.delete(view);
  }
}
function consoleModal(id) {
  const { body } = modal(id ? t('console.titleFor', { name: byId(id)?.name }) : t('console.title'), true);
  const pane = h('div', { className: 'pane' }, consoleView(id));
  pane.style.height = '100%';
  body.append(pane);
}

function moveInstanceState(from, to) {
  if (from === to) return;
  if (state.selected === from) state.selected = to;
  if (state.logs.has(from)) {
    state.logs.set(to, state.logs.get(from).map((entry) => ({ ...entry, instance_id: to })));
    state.logs.delete(from);
  }
  state.stages.delete(from);
  if (progress?.id === from) progress.id = to;
}
function editModal(id) {
  const first = byId(id);
  if (!first) return;
  const { body } = modal(t('edit.title', { name: first.name }), true);
  body.before(h('img', { className: 'edit-icon', src: iconSrc(first), alt: '' }));
  const current = () => byId(id);
  const update = (changes) => run(async () => {
    let instance = { ...current(), ...changes };
    try {
      if (changes.name !== undefined && changes.name.trim() !== current().name) {
        const renamed = await invoke('rename_instance', { instanceId: id, newName: changes.name });
        moveInstanceState(id, renamed.id);
        id = renamed.id;
        instance = { ...instance, id, name: renamed.name };
      }
      await invoke('update_instance', { instance });
    } finally {
      await reload();
    }
  }, t('edit.saved'));
  const folder = (sub) => btn(t('edit.openFolder'), () => run(() => invoke('open_folder', { instanceId: id, sub })));

  const fileList = (pane, command, row, toolbar, container = 'list') => {
    const list = h('div', { className: container });
    let entries = [];
    let filter = '';
    const draw = () => {
      const shown = entries.filter((f) => f.name.toLowerCase().includes(filter));
      list.replaceChildren(...(shown.length ? shown.map((f) => row(f, load)) : [empty(t('edit.emptyList'))]));
    };
    const load = () => run(async () => { entries = await invoke(command, { instanceId: id }); draw(); });
    pane.append(h('div', { className: 'row' }, toolbar(load, (q) => { filter = q.toLowerCase(); draw(); })), list);
    load();
    return load;
  };
  const packs = (kind, command, sub) => (pane) => {
    let load = () => {};
    const add = async (paths) => {
      await run(() => invoke('add_content_files', { instanceId: id, kind, paths }), t('content.added'));
      load();
    };
    load = fileList(pane, command, (f, reload) => h('div', { className: 'item' },
      h('span', { className: 'grow' }, f.name), h('span', { className: 'muted' }, f.size ? size(f.size) : t('edit.directory')),
      btn(t('common.delete'), async () => {
        if (!await confirmAsk(t('mods.confirmDelete', { name: f.name }))) return;
        await run(() => invoke('delete_content', { instanceId: id, kind, fileName: f.name }));
        reload();
      }, 'small danger')), () => [btn(t('content.addFiles'), async () => {
        const paths = await open({ multiple: true, filters: [{ name: 'ZIP', extensions: ['zip'] }] });
        if (paths) await add(paths);
      }), folder(sub)]);
    pane.append(h('p', { className: 'muted' }, t('content.dropHint')));
    dropTarget = { pane, add };
  };

  const sections = [
    [t('tab.general'), (pane) => {
      const i = current();
      const name = h('input', { value: i.name });
      const group = h('input', { value: i.group || '' });
      const notes = h('textarea', { value: i.notes });
      const server = h('input', { value: i.auto_connect_server || '', placeholder: 'ip:port' });
      pane.append(field(t('field.name'), name), field(t('field.group'), group), field(t('field.notes'), notes), field(t('field.server'), server),
        h('div', {}, btn(t('common.save'), () => update({ name: name.value, group: group.value.trim() || null, notes: notes.value, auto_connect_server: server.value.trim() || null }), 'primary')));
    }],
    [t('tab.version'), (pane) => {
      const picker = versionPicker(current());
      pane.append(h('p', {}, t('version.current', { version: current().mc_version, loader: current().loader, loaderVersion: current().loader_version || '' })), ...picker.nodes,
        h('p', { className: 'muted' }, t('version.sha')),
        h('div', { className: 'row' },
          btn(t('version.save'), () => {
            const v = picker.value();
            if (!v.mcVersion || (v.loader !== 'Vanilla' && !v.loaderVersion)) return toast(t('version.wait'), true);
            return update({ mc_version: v.mcVersion, loader: v.loader, loader_version: v.loaderVersion });
          }, 'primary'),
          btn(t('version.verify'), () => launch(id))));
    }],
    [t('content.mods'), (pane) => {
      const reloadMods = fileList(pane, 'list_mods', (f, load) => h('div', { className: 'item' },
        h('input', { type: 'checkbox', checked: f.enabled, ariaLabel: t('mods.enable', { name: f.name }), onchange: async (e) => { await run(() => invoke('toggle_mod', { instanceId: id, fileName: f.name, enabled: e.target.checked })); load(); } }),
        h('span', { className: 'grow' }, f.name), h('span', { className: 'muted' }, size(f.size)),
        btn(t('common.delete'), async () => {
          if (await confirmAsk(t('mods.confirmDelete', { name: f.name }))) { await run(() => invoke('delete_mod', { instanceId: id, fileName: f.name })); load(); }
        }, 'small danger')),
      (load, filter) => [
        h('input', { type: 'search', placeholder: t('mods.searchInstalled'), oninput: (e) => filter(e.target.value) }),
        btn(t('mods.addJar'), async () => {
          const paths = await open({ multiple: true, filters: [{ name: t('content.mods'), extensions: ['jar'] }] });
          if (paths) { await run(() => invoke('add_mod_files', { instanceId: id, paths }), t('mods.added')); load(); }
        }),
        folder('mods'),
      ]);
      pane.append(h('b', {}, t('mods.fromModrinth')), modrinthPanel([['mod', t('content.mods')]], { instance: current, changed: reloadMods }));
    }],
    [t('content.resourcepacks'), packs('resourcepack', 'list_resourcepacks', 'resourcepacks')],
    [t('content.shaders'), packs('shader', 'list_shaderpacks', 'shaderpacks')],
    [t('content.worlds'), (pane) => fileList(pane, 'list_worlds', (f, load) => h('div', { className: 'item' },
      h('span', { className: 'grow' }, f.name),
      btn(t('worlds.backup'), async () => {
        const destPath = await save({ defaultPath: `${f.name}.zip`, filters: [{ name: 'ZIP', extensions: ['zip'] }] });
        if (destPath) await run(() => invoke('backup_world_zip', { instanceId: id, world: f.name, destPath }), t('worlds.backupDone'));
      }, 'small'),
      btn(t('common.delete'), async () => {
        if (await confirmAsk(t('worlds.confirmDelete', { name: f.name }))) { await run(() => invoke('delete_world', { instanceId: id, world: f.name })); load(); }
      }, 'small danger')), () => folder('saves'))],
    [t('content.screenshots'), (pane) => fileList(pane, 'list_screenshots', (f) => h('button', { type: 'button', title: f.name, onclick: () => run(() => invoke('open_folder', { instanceId: id, sub: `screenshots/${f.name}` })) },
      h('img', { src: convertFileSrc(f.path), alt: f.name, loading: 'lazy' }), h('span', { className: 'ellipsis' }, f.name)), () => folder('screenshots'), 'shots')],
    [t('tab.settings'), (pane) => {
      const i = current();
      const box = (checked) => h('input', { type: 'checkbox', checked });
      const useJava = box(i.overrides.java);
      const useRam = box(i.overrides.memory);
      const useArgs = box(i.overrides.jvm_args);
      const java = javaSelect(i.java_path);
      const min = h('input', { type: 'number', min: 128, step: 128, value: i.min_ram_mb });
      const max = h('input', { type: 'number', min: 256, step: 256, value: i.max_ram_mb });
      const args = h('textarea', { value: i.jvm_args });
      const sync = () => {
        java.el.disabled = !useJava.checked;
        min.disabled = max.disabled = !useRam.checked;
        args.disabled = !useArgs.checked;
      };
      [useJava, useRam, useArgs].forEach((c) => c.addEventListener('change', sync));
      sync();
      pane.append(check(t('override.java'), useJava), field('Java', java.el),
        check(t('override.ram'), useRam), h('div', { className: 'row' }, field('Min RAM (MB)', min), field('Max RAM (MB)', max)),
        check(t('override.args'), useArgs), field(t('field.jvmArgs'), args),
        h('div', {}, btn(t('common.save'), () => update({
          overrides: { java: useJava.checked, memory: useRam.checked, jvm_args: useArgs.checked },
          java_path: java.el.value || null, min_ram_mb: Number(min.value) || 0, max_ram_mb: Number(max.value) || 0, jvm_args: args.value,
        }), 'primary')));
    }],
    [t('tab.logs'), (pane) => topTabs(pane, [
      [t('tab.live'), (p) => p.append(...consoleView(id))],
      [t('tab.crash'), (p) => {
        const text = h('div', { className: 'log' });
        fileList(p, 'list_crash_reports', (f) => h('div', { className: 'item' }, h('span', { className: 'grow' }, f.name),
          btn(t('crash.view'), () => run(async () => { text.textContent = await invoke('read_text_file', { path: f.path }); }), 'small')), () => folder('crash-reports'));
        p.append(text);
      }],
    ])],
  ];

  const content = h('div', { className: 'pane' });
  const side = tabs(content, sections);
  const split = h('div', { className: 'split' }, h('nav', {}, side.buttons), content);
  body.append(split);
  side.show();
}

function javaSelect(value) {
  const el = select([['', t('common.auto')], ...(value ? [[value, value]] : [])], value || '');
  run(async () => {
    const list = await invoke('detect_java_installations');
    const chosen = el.value;
    const options = list.map((j) => [j.path, `Java ${j.major} (${j.version}, ${j.arch}) — ${j.path}`]);
    if (value && !list.some((j) => j.path === value)) options.push([value, value]);
    el.replaceChildren(...[['', t('common.auto')], ...options].map(([v, t]) => h('option', { value: v }, t)));
    el.value = chosen;
  });
  return { el };
}

function avatar(account) {
  const el = h('span', { className: 'avatar' }, account.username[0].toUpperCase());
  if (account.skin_url) {
    const img = new Image();
    img.onload = () => {
      el.textContent = '';
      Object.assign(el.style, { backgroundImage: `url("${encodeURI(account.skin_url)}")`, backgroundSize: '144px auto', backgroundPosition: '-18px -18px' });
    };
    img.src = account.skin_url;
  }
  return el;
}
const kindName = (a) => (a.account_type === 'elyby' ? 'Ely.by' : t('account.offline'));
function renderChip() {
  const chip = $('#account-chip');
  if (!chip) return;
  const active = state.accounts.accounts.find((a) => a.id === state.accounts.active_account_id);
  chip.replaceChildren(...(active
    ? [avatar(active), h('span', {}, active.username), h('small', {}, kindName(active))]
    : [h('span', {}, t('accounts.none'))]));
}
function accountsModal() {
  const { body } = modal(t('accounts.title'));
  const list = h('div', { className: 'list' });
  const apply = (command, args, done) => run(async () => {
    state.accounts = await invoke(command, args);
    renderChip();
    draw();
  }, done);
  const draw = () => list.replaceChildren(...(state.accounts.accounts.length ? state.accounts.accounts.map((a) => {
    const active = a.id === state.accounts.active_account_id;
    const activate = btn(t(active ? 'accounts.active' : 'accounts.activate'), () => apply('set_active_account', { accountId: a.id }), 'small');
    activate.disabled = active;
    return h('div', { className: 'item' }, avatar(a), h('span', { className: 'grow' }, `${a.username} · ${kindName(a)}`), activate,
      a.account_type === 'elyby' ? btn(t('accounts.refresh'), () => apply('refresh_elyby_account', { accountId: a.id }, t('accounts.refreshed')), 'small') : null,
      btn(t('common.delete'), async () => { if (await confirmAsk(t('accounts.confirmDelete', { name: a.username }))) apply('remove_account', { accountId: a.id }); }, 'small danger'));
  }) : [empty(t('accounts.empty'))]));
  draw();
  const forms = h('div', {});
  body.append(list, forms);
  topTabs(forms, [
    ['Ely.by', (pane) => {
      const login = h('input', { autocomplete: 'username' });
      const password = h('input', { type: 'password', autocomplete: 'current-password' });
      const totp = h('input', { inputMode: 'numeric', maxLength: 8, placeholder: t('login.totpHint') });
      const error = h('p', { className: 'error', role: 'alert' });
      const submit = btn(t('login.signIn'), async () => {
        submit.disabled = true;
        error.textContent = '';
        try {
          state.accounts = await invoke('login_elyby', { login: login.value, password: password.value, totpToken: totp.value || null });
          password.value = totp.value = '';
          renderChip();
          draw();
        } catch (err) {
          error.textContent = trError(err);
          if (String(err).includes('2FA')) totp.focus();
        }
        submit.disabled = false;
      }, 'primary');
      pane.addEventListener('keydown', (e) => { if (e.key === 'Enter' && e.target.tagName === 'INPUT') submit.click(); });
      pane.append(field(t('login.login'), login), field(t('login.password'), password), field(t('login.totp'), totp), error, h('div', {}, submit));
    }],
    [t('account.offline'), (pane) => {
      const name = h('input', { maxLength: 16, placeholder: 'Steve' });
      const submit = () => apply('add_offline_account', { username: name.value }, t('accounts.added'));
      name.addEventListener('keydown', (e) => { if (e.key === 'Enter') submit(); });
      pane.append(field(t('login.nickname'), name), h('div', {}, btn(t('common.add'), submit, 'primary')));
    }],
  ]);
}

function quickAccounts(event) {
  event.stopPropagation();
  const menu = $('#menu');
  const items = state.accounts.accounts.map((a) => {
    const item = btn('', () => {
      menu.hidden = true;
      run(async () => {
        state.accounts = await invoke('set_active_account', { accountId: a.id });
        renderChip();
      });
    }, a.id === state.accounts.active_account_id ? 'active' : '');
    item.append(avatar(a), h('span', {}, a.username));
    return item;
  });
  menu.replaceChildren(...items, btn(`${t('accounts.title')}…`, () => { menu.hidden = true; accountsModal(); }));
  menu.hidden = false;
  const box = $('#account-chip').getBoundingClientRect();
  menu.style.left = `${Math.max(8, box.right - menu.offsetWidth)}px`;
  menu.style.top = `${box.bottom + 4}px`;
}

function aboutPane(pane) {
  const result = h('p', { className: 'muted' });
  pane.append(h('h2', {}, 'FrameLauncher'), h('p', {}, `v${appVersion} · Rust + Tauri v2`),
    h('div', { className: 'row' },
      btn(t('toolbar.root'), TOOLBAR.root),
      btn(t('about.updates'), () => run(async () => {
        const update = await invoke('check_update');
        if (update) showUpdate(update);
        result.textContent = update ? t('about.newVersion', { version: update.version }) : t('about.latest');
      }))),
    result);
}

function systemLanguage() {
  const code = navigator.language || 'en';
  if (Object.hasOwn(LANGUAGES, code)) return code;
  const short = code.split('-')[0];
  if (short === 'pt') return 'pt-BR';
  if (short === 'zh') return 'zh-CN';
  return Object.hasOwn(LANGUAGES, short) ? short : 'en';
}
async function firstRun() {
  if (!state.settings.language_selected) await setLanguage(systemLanguage());
  const behind = document.querySelectorAll('.toolbar, .filters, .workspace, .statusbar, #account-chip');
  behind.forEach((el) => { el.inert = true; });
  const box = h('div', { className: 'modal gate', role: 'dialog', ariaModal: 'true' });
  const overlay = h('div', { className: 'overlay' }, box);
  document.body.append(overlay);
  if (!state.settings.language_selected) await languageStep(box);
  if (!state.settings.theme_selected) await themeStep(box);
  overlay.remove();
  behind.forEach((el) => { el.inert = false; });
}
function languageStep(box) {
  return new Promise((resolve) => {
    const title = h('b', {});
    const list = select(Object.entries(LANGUAGES), lang);
    list.size = 8;
    const next = btn('', () => run(async () => {
      await saveSettings({ language: lang, language_selected: true });
      resolve();
    }), 'primary');
    const label = () => { title.textContent = t('onboarding.title'); next.textContent = t('onboarding.continue'); };
    list.addEventListener('change', () => run(async () => { await setLanguage(list.value); label(); refreshUi(); }));
    label();
    refreshUi();
    box.replaceChildren(h('header', {}, title), h('div', { className: 'body pane' }, list, next));
    list.focus();
  });
}
function themePreview(id) {
  const el = h('div', { className: 'preview' },
    h('div', { className: 'pv-bar' }),
    h('div', { className: 'pv-body' }, h('div', { className: 'pv-card' }, h('i', {})), h('div', { className: 'pv-play' }, t('action.launch'))));
  el.dataset.theme = id;
  return el;
}
function themeStep(box) {
  return new Promise((resolve) => {
    let chosen = state.settings.theme;
    const cards = themeOptions().map(([id, name]) => {
      const card = btn('', () => {
        chosen = id;
        setTheme(id);
        cards.forEach((c) => c.classList.toggle('active', c === card));
      }, id === chosen ? 'active' : '');
      card.append(themePreview(id), h('span', {}, name));
      return card;
    });
    const next = btn(t('onboarding.continue'), () => run(async () => {
      await saveSettings({ theme: chosen, theme_selected: true });
      resolve();
    }), 'primary');
    box.classList.add('themes');
    box.replaceChildren(h('header', {}, h('b', {}, t('theme.title'))),
      h('div', { className: 'body pane' }, h('div', { className: 'theme-grid' }, cards), next));
    next.focus();
  });
}

const THEMES = { obsidian: 'Obsidian', cyan: 'Cyan', light: 'Light', amoled: 'AMOLED', 'VI?': 'VI?', 'aero-vista': 'Aero Vista', 'fluent-11': 'Fluent 11', frost: 'Winter / Frost' };
const themeName = (id) => (id === 'frost' ? t('theme.frost') : THEMES[id]);
const themeOptions = () => Object.keys(THEMES).map((id) => [id, themeName(id)]);

const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
const snow = (() => {
  const FRAME_MS = 1000 / 30;
  let canvas = null, ctx = null, request = 0, last = 0, flakes = [], isMinimized = false, isFocused = true;
  const flake = (y) => ({ x: Math.random() * innerWidth, y, r: 1 + Math.random() * 1.8, speed: 18 + Math.random() * 30, phase: Math.random() * 6.28 });
  const resize = () => {
    if (!canvas || !ctx) return;
    const ratio = Math.min(devicePixelRatio || 1, 2);
    canvas.width = canvas.clientWidth * ratio;
    canvas.height = canvas.clientHeight * ratio;
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.fillStyle = getComputedStyle(document.documentElement).getPropertyValue('--snow').trim() || '#fff';
    ctx.globalAlpha = 0.65;
  };
  const renderFrame = (now, dt = 0) => {
    if (!canvas || !ctx) return;
    const width = canvas.clientWidth, height = canvas.clientHeight;
    if (!width || !height) return;
    ctx.clearRect(0, 0, width, height);
    ctx.beginPath();
    for (const f of flakes) {
      if (dt > 0) {
        f.y += f.speed * dt;
        f.x += Math.sin(now / 1400 + f.phase) * 10 * dt;
        if (f.y > height + 4) Object.assign(f, flake(-4));
      }
      ctx.moveTo(f.x + f.r, f.y);
      ctx.arc(f.x, f.y, f.r, 0, 6.2832);
    }
    ctx.fill();
  };
  const draw = (now) => {
    request = requestAnimationFrame(draw);
    if (now - last < FRAME_MS - 1) return;
    const dt = Math.min((now - last) / 1000, 0.1);
    last = now;
    renderFrame(now, dt);
  };
  const freeze = () => {
    cancelAnimationFrame(request);
    request = 0;
  };
  const stop = () => {
    freeze();
    canvas?.remove();
    canvas = ctx = null;
  };
  const sync = () => {
    const hidden = document.hidden || isMinimized;
    document.body.classList.toggle('app-hidden', hidden);
    document.body.classList.toggle('app-paused', hidden || !isFocused);
    if (!state.settings?.snow_enabled || reducedMotion.matches || hidden || state.running.size) return stop();
    const isNew = !canvas;
    if (isNew) {
      canvas = h('canvas', { id: 'snow', ariaHidden: 'true' });
      document.body.append(canvas);
      ctx = canvas.getContext('2d', { alpha: true });
      if (!flakes.length) flakes = Array.from({ length: 70 }, () => flake(Math.random() * innerHeight));
    }
    resize();
    if (isNew) {
      last = performance.now();
      renderFrame(last, 0);
    }
    if (!isFocused) return freeze();
    if (!request) {
      last = performance.now();
      request = requestAnimationFrame(draw);
    }
  };
  addEventListener('resize', resize);
  document.addEventListener('visibilitychange', sync);
  addEventListener('blur', () => { isFocused = false; sync(); });
  addEventListener('focus', () => { isFocused = true; sync(); });
  reducedMotion.addEventListener('change', sync);
  return {
    sync,
    setMinimized: (v) => { isMinimized = Boolean(v); sync(); },
    setFocused: (v) => { isFocused = Boolean(v); sync(); },
  };
})();
const DEFAULT_ACCENT = '#60cdff';
const THEME_KEY = 'framelauncher.theme';
function setTheme(theme, glass = state.settings.glass_effects) {
  const root = document.documentElement;
  if (theme === 'liquid-glass' || theme === 'Liquid Glass') theme = 'VI?';
  root.dataset.theme = Object.hasOwn(THEMES, theme) ? theme : 'obsidian';
  root.dataset.glass = ['full', 'lite', 'off'].includes(glass) ? glass : 'full';
}
function applyTheme() {
  setTheme(state.settings.theme);
  applyAccent();
  snow.sync();
  try { localStorage.setItem(THEME_KEY, JSON.stringify([state.settings.theme, state.settings.glass_effects])); } catch { }
}
function applyAccent() {
  const accent = state.settings.theme_accent;
  const style = document.documentElement.style;
  if (/^#[0-9a-f]{6}$/i.test(accent) && accent.toLowerCase() !== DEFAULT_ACCENT) style.setProperty('--accent', accent);
  else style.removeProperty('--accent');
}
async function saveSettings(changes) {
  const settings = { ...state.settings, ...changes };
  await invoke('save_global_settings', { settings });
  state.settings = settings;
  applyTheme();
}
async function changeDataDir(path) {
  if (!(await confirmAsk(t('data.confirmMove')))) return;
  toast(t('data.moving'));
  try {
    await invoke('set_data_dir', { path, useExisting: false });
  } catch (err) {
    if (String(err) !== 'EXISTS') return toast(err, true);
    if (await confirmAsk(t('data.exists'))) {
      await run(() => invoke('set_data_dir', { path, useExisting: true }));
    }
  }
}
function dataDirField() {
  return h('div', { className: 'pane' }, h('b', {}, t('data.folder')), h('span', { className: 'muted' }, state.root),
    h('div', { className: 'row' },
      btn(t('data.change'), async () => {
        const path = await open({ directory: true });
        if (path) await changeDataDir(path);
      }),
      btn(t('data.reset'), () => changeDataDir(null))));
}
function settingsModal(initialTab = 0, draft = null) {
  const { body, close } = modal(t('settings.title'));
  const s = { ...state.settings, ...draft };
  const hide = h('input', { type: 'checkbox', checked: s.close_launcher_on_game_start });
  const consoleOpen = h('input', { type: 'checkbox', checked: s.open_console_on_launch });
  const threads = h('input', { type: 'number', min: 1, max: 64, value: s.max_concurrent_downloads });
  const accent = h('input', { type: 'color', value: s.theme_accent });
  const java = javaSelect(s.default_java_path);
  const min = h('input', { type: 'number', min: 128, step: 128, value: s.default_min_ram_mb });
  const max = h('input', { type: 'number', min: 256, step: 256, value: s.default_max_ram_mb });
  const args = h('textarea', { value: s.default_jvm_args });
  const authlib = h('input', { value: s.authlib_injector_path || '', placeholder: 'meta/runtimes/authlib-injector.jar' });
  const collect = () => ({
    close_launcher_on_game_start: hide.checked, open_console_on_launch: consoleOpen.checked,
    max_concurrent_downloads: Number(threads.value) || 16, theme_accent: accent.value,
    default_java_path: java.el.value || null, default_min_ram_mb: Number(min.value) || 0, default_max_ram_mb: Number(max.value) || 0,
    default_jvm_args: args.value, authlib_injector_path: authlib.value.trim() || null,
  });
  const theme = select(themeOptions(), s.theme);
  const snowToggle = h('input', { type: 'checkbox', checked: s.snow_enabled });
  snowToggle.addEventListener('change', () => run(() => saveSettings({ snow_enabled: snowToggle.checked })));
  const glass = select(['full', 'lite', 'off'].map((v) => [v, t(`theme.${v}`)]), s.glass_effects);
  theme.addEventListener('change', () => run(() => saveSettings({ theme: theme.value, theme_selected: true })));
  glass.addEventListener('change', () => run(() => saveSettings({ glass_effects: glass.value })));
  const resetAccent = btn(t('theme.resetAccent'), () => { accent.value = DEFAULT_ACCENT; run(() => saveSettings({ theme_accent: DEFAULT_ACCENT })); });
  const language = select(Object.entries(LANGUAGES), lang);
  language.addEventListener('change', () => run(async () => {
    const unsaved = collect();
    await setLanguage(language.value);
    state.settings.language = lang;
    refreshUi();
    close();
    settingsModal(1, unsaved);
    await saveSettings({ language: lang });
  }));
  const content = h('div', {});
  topTabs(content, [
    [t('tab.general'), (p) => p.append(check(t('settings.hide'), hide), check(t('settings.openConsole'), consoleOpen), field(t('settings.threads'), threads), dataDirField())],
    [t('tab.interface'), (p) => p.append(field(t('settings.language'), language), field(t('theme.label'), theme), field(t('theme.glass'), glass), field(t('settings.accent'), accent), h('div', {}, resetAccent), check(t('theme.snow'), snowToggle), h('p', { className: 'muted' }, t(reducedMotion.matches ? 'theme.snowReduced' : 'theme.snowHint')))],
    [t('settings.javaTab'), (p) => p.append(field('Java', java.el), field(t('field.minRam'), min), field(t('field.maxRam'), max), field(t('field.jvmArgs'), args))],
    [t('about.title'), aboutPane],
    ['Ely.by authlib-injector', (p) => p.append(field(t('settings.authlibPath'), authlib), h('div', {}, btn(t('common.chooseFile'), async () => {
      const path = await open({ filters: [{ name: 'JAR', extensions: ['jar'] }] });
      if (path) authlib.value = path;
    })))],
  ], initialTab);
  body.append(content, h('div', { className: 'row' }, btn(t('common.save'), () => run(() => saveSettings(collect()), t('settings.saved')), 'primary')));
}

let progress = null;
function renderProgress() {
  const el = $('#progress-text');
  if (!el) return;
  let open = $('#status-console');
  if (!open) {
    open = btn('', () => consoleModal(progress?.id), 'small');
    open.id = 'status-console';
    el.after(open);
  }
  open.hidden = !progress?.failed;
  open.textContent = t('toolbar.console');
  el.title = progress?.failed ? progress.reason : '';
  const bar = $('#progress');
  const active = Boolean(progress) && !progress.failed && progress.current < progress.total;
  if (bar) bar.hidden = !active;
  if (progress?.failed) el.textContent = `${t('launch.failed')}: ${progress.reason.split('\n')[0].slice(0, 100)}`;
  else el.textContent = active ? `${progress.stage}: ${progress.current}/${progress.total} ${progress.file_name}` : '';
}
function refreshUi() {
  render();
  status();
  renderChip();
  renderProgress();
}

const TOOLBAR = {
  create: () => createModal(0),
  import: () => createModal(1),
  modrinth: () => modrinthModal(),
  settings: () => settingsModal(),
  root: () => run(() => invoke('open_folder', { instanceId: null, sub: null })),
  console: () => consoleModal(state.selected),
  accounts: accountsModal,
};
document.querySelectorAll('[data-action]').forEach((el) => el.addEventListener('click', TOOLBAR[el.dataset.action]));
$('#account-chip')?.addEventListener('click', quickAccounts);
document.addEventListener('mouseover', (e) => {
  const b = e.target.closest('button');
  if (b && !b.title && b.scrollWidth > b.clientWidth) b.title = b.textContent.trim();
});
$('#win-min')?.addEventListener('click', () => getCurrentWindow().minimize());
$('#win-max')?.addEventListener('click', () => getCurrentWindow().toggleMaximize());
$('#win-close')?.addEventListener('click', () => getCurrentWindow().close());
$('#search')?.addEventListener('input', render);
$('#group-filter')?.addEventListener('change', render);
$('#sort')?.addEventListener('change', () => { render(); run(() => saveSettings({ sort_by: $('#sort').value })); });
document.addEventListener('click', (e) => { if (!$('#menu')?.contains(e.target)) $('#menu').hidden = true; });
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  if ($('#menu') && !$('#menu').hidden) $('#menu').hidden = true;
  else modals.at(-1)?.();
});
document.addEventListener('contextmenu', (e) => { if (!e.target.closest('input, textarea, .log')) e.preventDefault(); });

async function watchWindowState() {
  try {
    const appWindow = getCurrentWindow();
    let query = 0, focusQuery = 0;
    const syncFocus = async (focused) => {
      const id = ++focusQuery;
      const value = focused ?? await appWindow.isFocused().catch(() => document.hasFocus());
      if (id === focusQuery) snow.setFocused(value);
    };
    const refresh = async () => {
      const id = ++query;
      try {
        const minimized = await appWindow.isMinimized();
        if (id === query) snow.setMinimized(minimized);
      } catch { }
    };
    appWindow.onFocusChanged(({ payload: focused }) => { syncFocus(focused); refresh(); }).catch(() => {});
    appWindow.onResized(refresh).catch(() => {});
    await Promise.all([syncFocus(), refresh()]);
  } catch { }
}

async function start() {
  const safeListen = (ev, fn) => listen(ev, fn).catch(() => {});
  await safeListen('download-progress', ({ payload: p }) => {
    $('#progress').max = p.total || 1;
    $('#progress').value = p.current;
    progress = p;
    renderProgress();
  });
  await safeListen('launch-stage', ({ payload: p }) => {
    state.stages.set(p.instance_id, p.stage);
    renderSide();
  });
  await safeListen('java-download-progress', ({ payload: p }) => {
    if (p.stage === 'download') {
      for (const [id, phase] of state.stages) if (phase === 'java') state.stages.set(id, 'javaDownload');
      renderSide();
    }
    $('#progress').max = 100;
    $('#progress').value = p.percent;
    progress = { stage: t(`javaRuntime.${p.stage}`, { name: p.component }), current: p.percent, total: 100, file_name: '' };
    renderProgress();
  });
  await safeListen('game-log', ({ payload }) => {
    const list = state.logs.get(payload.instance_id) || [];
    list.push(payload);
    if (list.length > MAX_LOG) list.shift();
    state.logs.set(payload.instance_id, list);
    for (const view of consoles) {
      if (view.box.isConnected) view.add(payload);
    }
  });
  await safeListen('game-exit', async ({ payload }) => {
    state.running.delete(payload.instance_id);
    status();
    await reload();
    if (payload.code !== 0) {
      progress = { failed: true, id: payload.instance_id, reason: t('launch.exitCode', { code: payload.code ?? '?' }) };
      renderProgress();
      toast(t('launch.exitError'), true);
    }
  });
  await safeListen('tauri://drag-drop', ({ payload }) => {
    if ($('.gate')) return;
    const overlay = [...document.querySelectorAll('.overlay')].at(-1);
    const zips = payload.paths?.filter((p) => p.toLowerCase().endsWith('.zip')) || [];
    if (dropTarget?.pane.isConnected && overlay?.contains(dropTarget.pane)) {
      if (zips.length) dropTarget.add(zips);
      return;
    }
    const path = payload.paths?.find((p) => p.toLowerCase().endsWith('.mrpack'));
    if (path) importPack(path);
  });

  let initial = null;
  try {
    initial = await invoke('get_initial_state');
  } catch (err) {
    toast(err, true);
  }
  if (initial) {
    Object.assign(state, {
      root: initial.root || '',
      settings: initial.settings || {},
      accounts: initial.accounts || { accounts: [] },
      instances: initial.instances || [],
      running: new Set(initial.running || []),
    });
    if ($('#sort')) $('#sort').value = state.settings.sort_by || 'name';
    const stored = state.settings.language === 'pt' ? 'pt-BR' : state.settings.language;
    if (stored && stored !== lang) await run(() => setLanguage(stored));
    state.settings.language = lang;
  }

  applyTheme();
  refreshUi();
  await watchWindowState();

  if (initial && (!state.settings.language_selected || !state.settings.theme_selected)) {
    document.documentElement.style.visibility = '';
    await firstRun();
  }
  if (initial?.data_warning) toast(initial.data_warning, true);
}

document.documentElement.style.visibility = 'hidden';
try { setTheme(...JSON.parse(localStorage.getItem(THEME_KEY) || '["obsidian","full"]')); } catch { setTheme('obsidian', 'full'); }
run(async () => {
  try {
    await setLanguage(cachedLanguage());
  } finally {
    document.documentElement.style.visibility = '';
  }
}).then(() => run(start));

let appVersion = '';
invoke('app_version').then((version) => {
  appVersion = version;
  const badge = document.querySelector('.version-badge');
  if (badge) badge.textContent = `v${version}`;
}).catch(() => {});

const DISMISSED_UPDATE_KEY = 'dismissedUpdateVersion';

function normalizeReleaseVersion(version) {
  return String(version || '').trim().replace(/^[vV]/, '');
}

function showUpdate({ version }) {
  const normalizedVersion = normalizeReleaseVersion(version);
  if (!normalizedVersion) return;

  const dismiss = () => localStorage.setItem(DISMISSED_UPDATE_KEY, normalizedVersion);
  const { body, close } = modal(t('about.newVersion', { version: normalizedVersion }), false, dismiss);
  body.append(h('div', { className: 'row' },
    btn(t('feat.release'), () => {
      dismiss();
      close();
      run(() => invoke('open_release'));
    }, 'primary'),
    btn(t('feat.later'), close)));
}

async function checkForUpdateOnStartup() {
  try {
    const update = await invoke('check_update');
    if (!update) return;
    const version = normalizeReleaseVersion(update.version);
    if (!version || localStorage.getItem(DISMISSED_UPDATE_KEY) === version) return;
    showUpdate({ version });
  } catch { }
}

setTimeout(checkForUpdateOnStartup, 3000);