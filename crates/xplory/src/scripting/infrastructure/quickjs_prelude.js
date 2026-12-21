(() => {
  const send = globalThis.__send;
  const log = globalThis.__log;
  delete globalThis.__send;
  delete globalThis.__log;
  const waiting = new Map();
  let last = 0;
  const call = (name, argument) =>
    new Promise((resolve, reject) => {
      const id = ++last;
      waiting.set(id, [resolve, reject]);
      send(id, String(name), JSON.stringify(argument === undefined ? null : argument));
    });
  const settle = (id, isFulfilled, text) => {
    const entry = waiting.get(id);
    if (!entry) return;
    waiting.delete(id);
    if (isFulfilled) entry[0](JSON.parse(text));
    else entry[1](new Error(text));
  };
  const show = (value) => {
    if (typeof value === 'string') return value;
    if (value instanceof Error) return value.message;
    try {
      return JSON.stringify(value);
    } catch {
      return String(value);
    }
  };
  const write = (...values) => log(values.map(show).join(' '));
  globalThis.console = Object.freeze({ log: write, info: write, warn: write, error: write, debug: write });
  const page = (session) => {
    const step = (body, options) =>
      call('session.step', {
        session,
        ...body,
        ...(options && options.ignoreRobots ? { ignore_robots: true } : {}),
      });
    const act = (action) => step({ step: 'act', ...action }).then(() => undefined);
    return Object.freeze({
      id: session,
      goto: (url, options) => step({ step: 'goto', url: String(url) }, options).then((r) => ({ url: r.url, status: r.status })),
      click: (selector) => act({ action: 'click', selector }),
      fill: (selector, value) => act({ action: 'fill', selector, value: String(value) }),
      select: (selector, value) => act({ action: 'select', selector, value: String(value) }),
      press: (key) => act({ action: 'press', key }),
      hover: (selector) => act({ action: 'hover', selector }),
      scrollTo: (selector) => act({ action: 'scroll_to', selector }),
      scrollToBottom: () => act({ action: 'scroll_to_bottom' }),
      waitFor: (selector) => act({ action: 'wait_for', selector }),
      wait: (milliseconds) => act({ action: 'wait', milliseconds }),
      evaluate: (script, argument) =>
        step({
          step: 'evaluate',
          script: typeof script === 'function' ? script.toString() : String(script),
          argument: argument === undefined ? null : argument,
        }).then((r) => (r.value === undefined ? null : r.value)),
      content: () => step({ step: 'content' }).then((r) => r.content),
      text: () => step({ step: 'text' }).then((r) => r.content),
      find: (text) => step({ step: 'find', text: String(text) }).then((r) => r.value),
      screenshot: (options) =>
        step({ step: 'screenshot', full_page: Boolean(options && options.fullPage) }).then((r) => r.screenshot_base64),
      url: () => step({ step: 'evaluate', script: '() => location.href', argument: null }).then((r) => r.value),
      close: () => call('session.close', { session }),
    });
  };
  globalThis.xplory = Object.freeze({
    read: (url, options) => call('read', { url: String(url), ...(options || {}) }),
    search: (query, options) => call('search', { query: String(query), ...(options || {}) }),
    browser: Object.freeze({
      open: (options) => call('session.open', options || {}).then((opened) => page(opened.id)),
    }),
    sleep: (milliseconds) => call('sleep', Number(milliseconds) || 0),
    call,
    log: write,
  });
  return settle;
})()
