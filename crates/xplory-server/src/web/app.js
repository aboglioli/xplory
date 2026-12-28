const KEY = 'xplory.key';
const PARTS = [
  'metadata', 'text', 'markdown', 'html', 'links', 'data', 'assets', 'http',
  'screenshot', 'network', 'accessibility', 'file',
];

const view = document.querySelector('#view');
const nav = document.querySelector('#nav');
const usage = document.querySelector('#usage');
let server = null;

class ApiFailure extends Error {
  constructor(status, problem) {
    super(problem.detail ?? problem.title ?? `The server answered ${status}.`);
    this.status = status;
    this.fields = problem.errors ?? [];
  }
}

function h(tag, properties = {}, ...children) {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(properties ?? {})) {
    if (value === undefined || value === null || value === false) continue;
    if (name.startsWith('on')) element.addEventListener(name.slice(2), value);
    else if (name in element && name !== 'list') element[name] = value;
    else element.setAttribute(name, value === true ? '' : value);
  }
  element.append(...children.flat().filter((child) => child !== null && child !== undefined && child !== false));
  return element;
}

function field(label, control, hint) {
  return h('div', { className: 'field' }, h('label', { htmlFor: control.id }, label), control,
    hint && h('span', { className: 'quiet' }, hint));
}

function outside(address, text = address) {
  if (!/^https?:\/\//i.test(address ?? '')) return h('span', {}, text ?? '');
  return h('a', { href: address, target: '_blank', rel: 'noopener noreferrer' }, text);
}

function table(headings, rows, empty) {
  if (rows.length === 0) return h('p', { className: 'notice' }, empty);
  return h('div', { className: 'scroll' }, h('table', {},
    h('thead', {}, h('tr', {}, headings.map((heading) => h('th', { scope: 'col' }, heading)))),
    h('tbody', {}, rows.map((cells) => h('tr', {}, cells.map((cell) =>
      h('td', { className: typeof cell === 'number' ? 'number' : '' }, cell instanceof Node ? cell : String(cell ?? ''))))))));
}

function json(value) {
  return h('pre', { tabIndex: 0 }, JSON.stringify(value, null, 2));
}

function when(instant) {
  return instant ? new Date(instant).toLocaleString() : '';
}

function failureNote(error) {
  const fields = (error.fields ?? []).map((one) => `${one.field}: ${one.message}`);
  return h('p', { className: 'notice bad', role: 'alert' }, [error.message, ...fields].join(' '));
}

async function send(method, path, body) {
  const headers = {};
  const key = sessionStorage.getItem(KEY);
  if (key) headers.authorization = `Bearer ${key}`;
  if (body !== undefined) headers['content-type'] = 'application/json';
  let response;
  try {
    response = await fetch(path, {
      method, headers, body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    throw new ApiFailure(0, { detail: 'The server did not answer. Check that it is running.' });
  }
  if (!response.ok) {
    throw new ApiFailure(response.status, await response.json().catch(() => ({})));
  }
  return response;
}

async function call(method, path, body) {
  const response = await send(method, path, body);
  const kind = response.headers.get('content-type') ?? '';
  if (!kind.includes('json')) return null;
  const answer = await response.json();
  showUsage(answer.usage);
  return answer;
}

function showUsage(used) {
  if (!used) return;
  const left = used.remaining_cost_today;
  usage.textContent = `Last request cost ${used.cost}` + (left === undefined ? '' : `, ${left} left today`);
}

async function showing(target, button, work) {
  target.replaceChildren(h('p', { className: 'quiet', role: 'status' }, 'Working…'));
  if (button) button.disabled = true;
  try {
    target.replaceChildren(...[await work()].flat().filter(Boolean));
  } catch (error) {
    if (error.status === 401) {
      sessionStorage.removeItem(KEY);
      return askForKey(error.message);
    }
    target.replaceChildren(failureNote(error));
  } finally {
    if (button) button.disabled = false;
  }
}

function parsed(text, name) {
  if (!text.trim()) return undefined;
  try {
    return JSON.parse(text);
  } catch (error) {
    throw new Error(`${name} is not valid JSON: ${error.message}`);
  }
}

function askForKey(reason) {
  nav.replaceChildren();
  usage.textContent = '';
  const input = h('input', { id: 'key', type: 'password', autocomplete: 'off', required: true, spellcheck: false });
  view.replaceChildren(
    h('h1', {}, 'Enter your key'),
    reason && h('p', { className: 'notice' }, reason),
    h('form', {
      onsubmit: (event) => {
        event.preventDefault();
        sessionStorage.setItem(KEY, input.value.trim());
        start();
      },
    },
    field('Key', input, 'It starts with xpl_ and stays in this tab until you close it.'),
    h('div', {}, h('button', {}, 'Continue'))),
  );
  input.focus();
}

function traceOf(read) {
  if (!read.trace?.length) return null;
  return h('ol', { className: 'trace', 'aria-label': 'How the page was read' }, read.trace.map((step) =>
    h('li', {}, h('code', {}, step.step),
      h('small', {}, [step.outcome, step.cost !== undefined && `cost ${step.cost}`, step.elapsed_ms !== undefined && `${step.elapsed_ms} ms`]
        .filter(Boolean).join(', ')),
      step.detail && h('small', {}, ` ${step.detail}`))));
}

async function stored(address, name) {
  const response = await send('GET', address);
  const link = h('a', { href: URL.createObjectURL(await response.blob()), download: name });
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 10_000);
}

function partOf(name, value) {
  if (name === 'screenshot') {
    const image = h('img', { alt: 'Screenshot of the page' });
    const holder = h('div', {}, h('p', { className: 'quiet' }, 'Loading the image…'));
    send('GET', value.url).then((response) => response.blob()).then((blob) => {
      image.src = URL.createObjectURL(blob);
      image.onload = () => URL.revokeObjectURL(image.src);
      holder.replaceChildren(image);
    }).catch((error) => holder.replaceChildren(failureNote(error)));
    return holder;
  }
  if (name === 'file') {
    return h('p', {}, `${value.name}, ${value.media_type}, ${value.bytes} bytes `,
      h('button', { type: 'button', className: 'plain', onclick: () => stored(value.url, value.name) }, 'Download'));
  }
  if (name === 'links') {
    return table(['Text', 'Address'], value.map((link) => [link.text, outside(link.url)]), 'No links.');
  }
  if (name === 'metadata') {
    return table(['Field', 'Value', 'Found in'], Object.entries(value).filter(([field]) => field !== 'sources').map(([field, one]) =>
      [field, outside(one), value.sources?.[field] ?? '']), 'No metadata.');
  }
  return typeof value === 'string' ? h('pre', { tabIndex: 0 }, value) : json(value);
}

function readAnswer(read) {
  const state = read.ok
    ? h('p', { className: 'notice' }, h('span', { className: 'good' }, 'Read'), ` through ${read.via ?? 'cache'}`,
      read.cached ? ' (from the cache)' : '', `, status ${read.status}, `, outside(read.final_url ?? read.url))
    : h('p', { className: 'notice bad', role: 'alert' },
      `${read.failure.detail} (${read.failure.code}, try again: ${read.failure.retry.replaceAll('_', ' ')})`);
  const parts = Object.entries(read.content ?? {}).filter(([, value]) => value !== null);
  const notes = read.notes?.length > 0 && h('ul', { className: 'notice', 'aria-label': 'What is incomplete' }, read.notes.map((note) =>
    h('li', {}, h('code', {}, note.option), ` ${note.code.replaceAll('_', ' ')}`,
      note.total_chars === undefined ? '' : `: ${note.returned_chars} of ${note.total_chars} characters from ${note.offset}`,
      note.next_offset === undefined ? '' : `, go on with offset ${note.next_offset}`)));
  return [state, traceOf(read), notes || null, ...parts.flatMap(([name, value]) => [h('h2', {}, name), partOf(name, value)])];
}

function readView() {
  const result = h('section', { 'aria-live': 'polite' });
  const address = h('input', { id: 'url', type: 'url', required: true, placeholder: 'https://example.com/', spellcheck: false });
  const boxes = PARTS.map((part) => h('input', { type: 'checkbox', value: part, checked: part === 'metadata' || part === 'markdown' }));
  const render = h('select', { id: 'render' }, [['', 'When the page needs it'], ...(server.render ? [['true', 'Always']] : []), ['false', 'Never']]
    .map(([value, label]) => h('option', { value }, label)));
  const more = h('textarea', { id: 'more', spellcheck: false, placeholder: '{"scope": {"include": "main"}, "select": {"fields": {"price": ".price"}}}' });
  const button = h('button', {}, 'Read');
  const copied = h('span', { className: 'quiet', role: 'status' });
  const body = () => {
    const extra = parsed(more.value, 'More options') ?? {};
    const chosen = Object.fromEntries(boxes.filter((box) => box.checked).map((box) => [box.value, true]));
    const select = { ...chosen, ...extra.select };
    const page = { ...(render.value === '' ? {} : { render: render.value === 'true' }), ...extra.page };
    return { url: address.value.trim(), ...extra, page, select };
  };
  const copy = async () => {
    try {
      const text = JSON.stringify(body()).replaceAll("'", "'\\''");
      await navigator.clipboard.writeText(`curl -s ${location.origin}/v1/read -H "Authorization: Bearer $XPLORY_KEY" -H 'content-type: application/json' -d '${text}'`);
      copied.textContent = 'Copied. It reads the key from XPLORY_KEY.';
    } catch (error) {
      copied.textContent = error.message;
    }
  };
  view.replaceChildren(h('h1', {}, 'Read a page'),
    h('form', {
      onsubmit: (event) => {
        event.preventDefault();
        showing(result, button, async () => readAnswer(await call('POST', '/v1/read', body())));
      },
    },
    h('div', { className: 'field' }, h('label', { htmlFor: 'url' }, 'Address'), h('div', { className: 'address' }, address, button)),
    h('fieldset', {}, h('legend', {}, 'What you want back'), boxes.map((box) => h('label', {}, box, box.value))),
    h('div', { className: 'row' }, field('Use a browser', render)),
    h('details', {}, h('summary', {}, 'More options'),
      field('The groups request, page, scope, select and limits, as JSON', more)),
    h('div', { className: 'row' }, h('button', { type: 'button', className: 'plain', onclick: copy }, 'Copy as curl'), copied)),
    result);
}

function crawlView() {
  const result = h('section', { 'aria-live': 'polite' });
  const address = h('input', { id: 'url', type: 'url', required: true, placeholder: 'https://example.com/docs/', spellcheck: false });
  const pages = h('input', { id: 'pages', type: 'number', min: 1, max: 200, value: 10 });
  const depth = h('input', { id: 'depth', type: 'number', min: 0, max: 10, value: 2 });
  const include = h('input', { id: 'include', placeholder: '/docs/*', spellcheck: false });
  const next = h('input', { id: 'next', placeholder: 'a[rel=next]', spellcheck: false });
  const button = h('button', {}, 'Crawl');
  view.replaceChildren(h('h1', {}, 'Crawl a site'),
    h('form', {
      onsubmit: (event) => {
        event.preventDefault();
        const follow = { max_pages: pages.valueAsNumber };
        if (include.value.trim()) follow.include_paths = include.value.trim().split(/\s+/);
        if (next.value.trim()) follow.next = next.value.trim();
        else follow.max_depth = depth.valueAsNumber;
        showing(result, button, async () => {
          const crawl = await call('POST', '/v1/crawl', { url: address.value.trim(), follow });
          return [
            h('p', { className: 'notice' }, `${crawl.pages.length} pages, cost ${crawl.cost}. Stopped: ${crawl.stopped.replaceAll('_', ' ')}. Links not read: ${crawl.unread_links}.`),
            table(['Page', 'Title', 'Depth', 'Way', ''], crawl.pages.map((page) => [
              outside(page.url ?? page.final_url),
              page.ok ? page.content?.metadata?.title : h('span', { className: 'bad' }, page.failure?.detail ?? 'Failed'),
              page.depth, page.via, page.id ? h('a', { href: `#history/${page.id}` }, 'Open') : '',
            ]), 'No pages.'),
          ];
        });
      },
    },
    h('div', { className: 'field' }, h('label', { htmlFor: 'url' }, 'Start at'), h('div', { className: 'address' }, address, button)),
    h('div', { className: 'row' }, field('Pages at most', pages), field('Links away at most', depth, 'Not used with a next page link.'),
      field('Only paths like', include), field('Next page link', next))),
    result);
}

function searchView() {
  const result = h('section', { 'aria-live': 'polite' });
  const query = h('input', { id: 'query', type: 'search', required: true });
  const button = h('button', {}, 'Search');
  view.replaceChildren(h('h1', {}, 'Search the web'),
    server.search ? null : h('p', { className: 'notice' }, 'This server has no search provider. Set search.searxng_url to use one.'),
    h('form', {
      onsubmit: (event) => {
        event.preventDefault();
        showing(result, button, async () => {
          const found = await call('POST', '/v1/search', { query: query.value });
          if (found.results.length === 0) return h('p', { className: 'notice' }, 'Nothing found. Try other words.');
          return h('ol', { className: 'results' }, found.results.map((one) => h('li', {},
            outside(one.url, one.title || one.url), h('p', {}, one.snippet ?? ''), h('code', {}, one.url))));
        });
      },
    }, h('div', { className: 'field' }, h('label', { htmlFor: 'query' }, 'Question or words'), h('div', { className: 'address' }, query, button))),
    result);
}

function scriptView() {
  const result = h('section', { 'aria-live': 'polite' });
  const programs = h('section');
  const source = h('textarea', { id: 'source', required: true, spellcheck: false, rows: 14 });
  source.value = "async (xplory, input) => {\n  const page = await xplory.read(input.url, { select: { metadata: true } });\n  return page.ok ? page.content.metadata.title : page.failure;\n}";
  const input = h('textarea', { id: 'input', spellcheck: false, rows: 3 });
  input.value = '{"url": "https://example.com/"}';
  const button = h('button', {}, 'Run');
  view.replaceChildren(h('h1', {}, 'Run a script'),
    h('form', {
      onsubmit: (event) => {
        event.preventDefault();
        showing(result, button, async () => {
          const run = await call('POST', '/v1/run', { source: source.value, input: parsed(input.value, 'Input') ?? null });
          return [
            h('p', { className: run.ok ? 'notice' : 'notice bad' }, run.ok
              ? `Finished in ${run.elapsed_ms} ms with ${run.calls} calls.` : `${run.failure.detail} (${run.failure.code})`),
            run.ok && h('h2', {}, 'Returned'), run.ok && json(run.value ?? null),
            run.logs.length > 0 && h('h2', {}, 'Logged'), run.logs.length > 0 && h('pre', { tabIndex: 0 }, run.logs.join('\n')),
          ];
        });
      },
    }, field('Function', source, 'JavaScript or TypeScript. It runs next to the browser and only what it returns comes back.'),
    field('Input, as JSON', input), h('div', {}, button)),
    result, programs);
  if (!server.capabilities.includes('programs')) return;
  showing(programs, null, async () => {
    const list = await call('GET', '/v1/programs');
    return [h('h2', {}, 'Stored programs'), table(['Name', 'Description', ''], list.items.map((program) => [
      program.name, program.description, h('button', {
        type: 'button', className: 'plain',
        onclick: async () => {
          source.value = (await call('GET', `/v1/programs/${encodeURIComponent(program.name)}`)).source;
          source.focus();
        },
      }, 'Load'),
    ]), 'No stored programs yet. Store one with PUT /v1/programs/{name}.')];
  });
}

function historyView(id) {
  const result = h('section');
  if (id) {
    view.replaceChildren(h('p', {}, h('a', { href: '#history' }, 'All reads')), h('h1', {}, 'A read'), result);
    showing(result, null, async () => readAnswer(await call('GET', `/v1/reads/${encodeURIComponent(id)}`)));
    return;
  }
  view.replaceChildren(h('h1', {}, 'Your reads'), result);
  const page = (cursor) => showing(result, null, async () => {
    const list = await call('GET', `/v1/reads${cursor ? `?cursor=${encodeURIComponent(cursor)}` : ''}`);
    return [table(['Page', 'Result', 'Way', 'Cost', 'When'], list.items.map((read) => [
      h('a', { href: `#history/${read.id}` }, read.url),
      h('span', { className: read.ok ? 'good' : 'bad' }, read.ok ? 'Read' : read.failure.code.replaceAll('_', ' ')),
      read.via ?? (read.cached ? 'cache' : ''), read.cost, when(read.recorded_at),
    ]), 'Nothing read yet.'),
    list.next_cursor && h('p', {}, h('button', { type: 'button', className: 'plain', onclick: () => page(list.next_cursor) }, 'Older reads'))];
  });
  page();
}

function watchesView(id) {
  const result = h('section');
  if (id) {
    view.replaceChildren(h('p', {}, h('a', { href: '#watches' }, 'All watches')), h('h1', {}, 'Checks'), result);
    showing(result, null, async () => {
      const list = await call('GET', `/v1/watches/${encodeURIComponent(id)}/checks`);
      return table(['When', 'Result', 'Saw', 'Notice', ''], list.items.map((check) => [
        when(check.checked_at), check.result, check.failure ?? check.seen, check.noticed ? 'sent' : '',
        check.read_id ? h('a', { href: `#history/${check.read_id}` }, 'Open') : '',
      ]), 'No checks yet.');
    });
    return;
  }
  const address = h('input', { id: 'url', type: 'url', required: true, spellcheck: false });
  const selector = h('input', { id: 'selector', spellcheck: false, placeholder: '.price' });
  const kind = h('select', { id: 'kind' }, ['changes', 'falls_below', 'rises_above', 'moves_by', 'appears', 'disappears']
    .map((one) => h('option', { value: one }, one.replaceAll('_', ' '))));
  const value = h('input', { id: 'value' });
  const every = h('input', { id: 'every', type: 'number', min: 5, max: 43200, value: 60 });
  const notify = server.notify.map((name) => h('input', { type: 'checkbox', value: name }));
  const button = h('button', {}, 'Watch');
  const note = h('div');
  const list = () => showing(result, null, async () => {
    const watches = await call('GET', '/v1/watches');
    const act = (method, path, body) => async (event) => {
      event.target.disabled = true;
      try {
        await call(method, path, body);
        await list();
      } catch (error) {
        event.target.disabled = false;
        note.replaceChildren(failureNote(error));
      }
    };
    return table(['Watch', 'When it', 'Last saw', 'State', ''], watches.items.map((watch) => {
      const path = `/v1/watches/${watch.id}`;
      const isActive = watch.state === 'active';
      return [
        h('a', { href: `#watches/${watch.id}` }, watch.name),
        [watch.condition.when.replaceAll('_', ' '), watch.condition.value ?? watch.condition.percent ?? watch.condition.text].filter((one) => one !== undefined).join(' '),
        watch.last_seen, watch.paused_because ?? watch.state,
        h('div', { className: 'row' },
          h('button', { type: 'button', className: 'plain', onclick: act('POST', `${path}/check`) }, 'Check now'),
          h('button', { type: 'button', className: 'plain', onclick: act('PUT', `${path}/state`, { state: isActive ? 'paused' : 'active' }) }, isActive ? 'Pause' : 'Resume'),
          h('button', {
            type: 'button', className: 'plain',
            onclick: (event) => confirm(`Remove the watch “${watch.name}”?`) && act('DELETE', path)(event),
          }, 'Remove')),
      ];
    }), 'Nothing is watched yet.');
  });
  const condition = () => {
    const chosen = { when: kind.value };
    if (kind.value === 'moves_by') chosen.percent = Number(value.value);
    else if (kind.value === 'falls_below' || kind.value === 'rises_above') chosen.value = Number(value.value);
    else if (kind.value !== 'changes') chosen.text = value.value;
    return chosen;
  };
  view.replaceChildren(h('h1', {}, 'Watch a page'),
    h('form', {
      onsubmit: (event) => {
        event.preventDefault();
        showing(note, button, async () => {
          const read = selector.value.trim() ? { select: { fields: { value: selector.value.trim() } } } : {};
          const watch = await call('POST', '/v1/watches', {
            url: address.value.trim(), read, condition: condition(), every_minutes: every.valueAsNumber,
            notify: notify.filter((box) => box.checked).map((box) => box.value),
          });
          list();
          return h('p', { className: 'notice' }, `Watching. The first check saw: ${watch.last_seen ?? 'nothing'}`);
        });
      },
    },
    h('div', { className: 'field' }, h('label', { htmlFor: 'url' }, 'Address'), h('div', { className: 'address' }, address, button)),
    h('div', { className: 'row' }, field('Part of the page', selector), field('Tell me when it', kind), field('Number or text', value), field('Every, in minutes', every)),
    notify.length > 0
      ? h('fieldset', {}, h('legend', {}, 'Send the notice to'), notify.map((box) => h('label', {}, box, box.value)))
      : h('p', { className: 'quiet' }, 'This server has no notice destinations, so checks are only listed here.')),
    note, h('h2', {}, 'Your watches'), result);
  list();
}

function serverView() {
  const sessions = h('section');
  const keys = h('section');
  view.replaceChildren(h('h1', {}, 'This server'),
    h('p', {}, `xplory ${server.version}, signed in as ${server.caller}. `, h('a', { href: '/openapi.json' }, 'API description')),
    h('h2', {}, 'Ways to read a page'),
    table(['Way', 'Cost', 'Answers'], server.ways.map((way) => [way.available ? way.way : `${way.way} (not available)`, way.cost, way.answers.join(', ')]), 'None.'),
    h('h2', {}, 'What your key may do'), h('p', {}, server.capabilities.join(', ')),
    sessions, keys,
    sessionStorage.getItem(KEY) && h('p', {}, h('button', {
      type: 'button', className: 'plain',
      onclick: () => {
        sessionStorage.removeItem(KEY);
        askForKey();
      },
    }, 'Forget the key')));
  if (server.render && server.capabilities.includes('render')) {
    const list = () => showing(sessions, null, async () => {
      const open = await call('GET', '/v1/sessions');
      return [h('h2', {}, 'Open browser sessions'), table(['Page', 'Opened', ''], open.items.map((session) => [
        session.url ? outside(session.url) : 'Blank page', when(session.opened_at),
        h('button', { type: 'button', className: 'plain', onclick: () => call('DELETE', `/v1/sessions/${session.id}`).then(list, list) }, 'Close'),
      ]), 'No session is open.')];
    });
    list();
  }
  if (server.capabilities.includes('admin')) {
    showing(keys, null, async () => {
      const list = await call('GET', '/v1/keys');
      return [h('h2', {}, 'Keys'), table(['Name', 'Starts with', 'May', 'Daily cost', 'State'], list.items.map((key) => [
        key.name, h('code', {}, key.prefix), key.capabilities.join(', '), key.daily_cost || 'no limit',
        key.revoked_at ? `revoked ${when(key.revoked_at)}` : 'valid',
      ]), 'No keys. This server trusts every caller.')];
    });
  }
}

const VIEWS = {
  read: { label: 'Read', show: readView, needs: 'read' },
  crawl: { label: 'Crawl', show: crawlView, needs: 'read' },
  search: { label: 'Search', show: searchView, needs: 'search' },
  script: { label: 'Script', show: scriptView, needs: 'run' },
  watches: { label: 'Watches', show: watchesView, needs: 'saved' },
  history: { label: 'History', show: historyView, needs: 'read' },
  server: { label: 'Server', show: serverView },
};

function route() {
  if (!server) return;
  const [name, id] = location.hash.slice(1).split('/');
  const allowed = Object.entries(VIEWS).filter(([, one]) => !one.needs || server.capabilities.includes(one.needs));
  const current = allowed.some(([key]) => key === name) ? name : allowed[0][0];
  nav.replaceChildren(...allowed.map(([key, one]) =>
    h('a', { href: `#${key}`, 'aria-current': key === current ? 'page' : undefined }, one.label)));
  document.title = `${VIEWS[current].label} · xplory`;
  VIEWS[current].show(id ? decodeURIComponent(id) : undefined);
}

async function start() {
  try {
    server = await call('GET', '/v1/capabilities');
    route();
  } catch (error) {
    if (error.status === 401) {
      const isRefused = sessionStorage.getItem(KEY) !== null;
      sessionStorage.removeItem(KEY);
      return askForKey(isRefused ? 'That key is not valid. Check it and try again.' : undefined);
    }
    view.replaceChildren(failureNote(error));
  }
}

addEventListener('hashchange', () => {
  route();
  view.focus();
});
start();
