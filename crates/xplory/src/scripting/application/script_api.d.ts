/**
 * The API a script receives. A script is exactly one function:
 *
 *   async (xplory: Xplory, input: unknown) => { ... return value; }
 *
 * TypeScript types are removed before it runs; nothing is type-checked.
 * Only the returned value comes back, as JSON. There are no imports, no
 * timers, no network and no file system: everything goes through `xplory`.
 */
interface Xplory {
  /** Read one page. The answer has the same shape as `POST /v1/reads`. */
  read(url: string, options?: ReadOptions): Promise<Read>;
  /** Search the web. The answer has the same shape as `POST /v1/search`. */
  search(query: string, options?: SearchOptions): Promise<Search>;
  browser: {
    /** Open a browser page of your own. It is closed when the script ends. */
    open(options?: { profile?: string; viewport?: { width: number; height: number } }): Promise<Page>;
  };
  /** Pause, at most 60 seconds a call. */
  sleep(milliseconds: number): Promise<void>;
  /** Write a line to the logs returned with the result. `console.log` does the same. */
  log(...values: unknown[]): void;
}

interface ReadOptions {
  /** How the site is asked. Works on every way. Headers and cookies go only to the origin asked for; `accept`,
   * `accept-language` and `user-agent` also follow a redirect or a request of the page to another one. */
  request?: {
    headers?: Record<string, string>;
    cookies?: Record<string, string>;
    ignore_robots?: boolean;
    /** A proxy of the server, by name. */
    proxy?: string;
  };
  /** A live page. Any option of it but `render: false` means the read uses the browser. */
  page?: {
    /** `true` always uses a browser, `false` never does. Without it, only when the page needs one. */
    render?: boolean;
    wait_for?: string;
    actions?: Action[];
    viewport?: { width: number; height: number };
    profile?: string;
    /** Kinds of resources the page does not load. */
    block?: ('image' | 'font' | 'media' | 'stylesheet')[];
    /** Read same-site frames in the place of their `iframe`. */
    include_frames?: boolean;
  };
  /** The part of the page to work on. It applies to every part taken from the markup, but not to `metadata` and `data`. */
  scope?: { include?: string; exclude?: string };
  /** What to return; `content` has the same keys. Without it, `metadata` and `markdown`. */
  select?: {
    metadata?: true;
    markdown?: true | TextOptions;
    text?: true | TextOptions;
    html?: true | (Region & { max_chars?: number; offset?: number });
    /** The values to take, by name; `content.fields` has the same shape. */
    fields?: Record<string, Field>;
    /** The passages where the words of a query appear most: a list for one query, a list under each name for several. */
    matches?: Region & {
      query: string | Record<string, string>;
      main_content?: boolean;
      /** At most 5, for each query. */
      limit?: number;
      /** At most 600, for each passage. */
      max_chars?: number;
    };
    links?: true | Region;
    data?: true;
    assets?: true | Region;
    http?: true;
    file?: true;
    screenshot?: true | { full_page?: boolean; inline?: boolean };
    /** `body` needs `url_contains`: `true` for the text of each answer, `fields` for values of its JSON, by JSONPath. */
    network?: NetworkFilter | { filters: Record<string, NetworkFilter> };
    accessibility?: true;
  };
  limits?: { snapshot_chars?: number; max_age_seconds?: number; max_cost?: number; max_bytes?: number; timeout_ms?: number };
}

type NetworkFilter = true | { url_contains: string[]; body?: true | { fields: Record<string, Field> } };

interface Region {
  include?: string;
  exclude?: string;
}

interface TextOptions extends Region {
  /** Keep the article, without menus and sidebars. */
  main_content?: boolean;
  max_chars?: number;
  /** Characters to skip: send the `next_offset` of the note before to read on. */
  offset?: number;
}

/**
 * Written in the shape the value comes back in: `'h1'` is a text, `'a@href'` an attribute, `['.tag']` a list of every
 * match, `{ selector, fields }` an object. Inside `fields`, `':scope'` is the element itself and `'@class'` one of its attributes.
 * `exclude` leaves out of the element what it matches. With `optional: true` a field that is not there is no reason to try a browser, and leaves no note.
 * A place that starts with `$` is a JSONPath: `'$..price'` looks in the `data` of a page, in the whole document when the address
 * answers JSON, and inside `fields` in the value found or in the JSON written in the element.
 */
type Field = FieldValue | [FieldValue] | { fields: Record<string, Field> };

type FieldValue =
  | string
  | { selector: string; fields: Record<string, Field>; exclude?: string; optional?: boolean }
  | { selector: string; as: 'number' | 'links' | 'assets'; exclude?: string; optional?: boolean }
  | { selector: string; as: 'html' | 'markdown'; max_chars?: number; exclude?: string; optional?: boolean }
  | { selector: string; max_chars: number; exclude?: string; optional?: boolean }
  | { selector: string; exclude: string; optional?: boolean }
  | { selector: string; optional: true };

/** `iframe#pay >> button` reaches inside a frame of the same site. */
type Action =
  | { do: 'click'; selector: string }
  | { do: 'fill'; selector: string; value: string }
  | { do: 'type'; selector: string; text: string }
  | { do: 'check'; selector: string }
  | { do: 'uncheck'; selector: string }
  | { do: 'wait_for_url'; contains: string }
  | { do: 'wait_for_response'; contains: string }
  | { do: 'upload'; selector: string; file_name: string; base64: string; media_type?: string }
  | { do: 'go_back' }
  | { do: 'reload' }
  | { do: 'select'; selector: string; value: string }
  | { do: 'press'; key: string }
  | { do: 'hover'; selector: string }
  | { do: 'scroll_to'; selector: string }
  | { do: 'scroll_to_bottom' }
  | { do: 'wait_for'; selector: string }
  | { do: 'wait'; milliseconds: number };

/** What to do after a failure: give up, wait, repeat in a browser, or change the request. */
type Retry = 'never' | 'later' | 'with_browser' | 'with_changes';

interface Failure {
  code: string;
  detail: string;
  retry: Retry;
  /** Which options were refused, when `code` is `validation`. */
  errors?: { field: string; reason: 'invalid' | 'missing' | 'unknown' | 'repeated' | 'conflict'; conflicts_with?: string; message: string }[];
  retry_after_seconds?: number;
}

interface Exchange {
  url: string;
  method: string;
  status?: number;
  resource_kind: string;
  content_type?: string;
  /** The text of the answer, or the values `body.fields` took from it. */
  body?: unknown;
  truncated?: boolean;
}

interface Content {
  metadata?: {
    title?: string; description?: string; site_name?: string; image?: string; icon?: string;
    author?: string; language?: string; canonical?: string; published_at?: string;
    /** Where each was found, by name, such as `open_graph` or `site_resolver:oembed`. */
    sources?: Record<string, string>;
  };
  text?: string;
  markdown?: string;
  html?: string;
  links?: { url: string; text: string; rel: string[]; kind: string; same_site: boolean }[];
  /** What the page declares about itself: its JSON-LD blocks and its OpenGraph and Twitter properties. */
  data?: { linked_data: unknown[]; open_graph: Record<string, string>; twitter: Record<string, string> };
  assets?: { url: string; kind: string }[];
  http?: {
    headers: { name: string; value: string }[];
    redirects: number; elapsed_ms: number; truncated: boolean;
  };
  matches?: string[] | Record<string, string[]>;
  fields?: Record<string, unknown>;
  /** `base64` is present only when the read asked for `select.screenshot.inline`. */
  screenshot?: { media_type: string; bytes: number; url?: string; base64?: string };
  /** The bytes the site sent, kept on the server at `url`. */
  file?: { name: string; media_type: string; bytes: number; url: string };
  network?: Exchange[] | Record<string, Exchange[]>;
  accessibility?: { role: string; name?: string; value?: string }[];
}

/** Something an option asked for that came back incomplete. A text that was cut says how much of it came back. */
interface Note {
  option: string;
  code: 'no_match' | 'not_a_number' | 'placeholder' | 'no_article' | 'cut' | 'page_cut' | 'not_markup' | 'not_json' | 'unavailable' | 'gated';
  total_chars?: number;
  offset?: number;
  returned_chars?: number;
  /** Where to read on from. While it is there, there is more of the text. */
  next_offset?: number;
  /** How much of the part `limits.snapshot_chars` kept, from its start. */
  retained_chars?: number;
}

interface Read {
  id: string;
  ok: boolean;
  url: string;
  /** What is not known is absent: a read that failed may have no `final_url`, `status`, `via` or `content`. */
  final_url?: string;
  status?: number;
  /** How it was read, as `kind` or `kind:implementation`: `fetch`, `browser:cdp`, `site:oembed`. */
  via?: string;
  cached: boolean;
  cached_from?: string;
  cached_at?: string;
  cost: number;
  elapsed_ms: number;
  recorded_at: string;
  /** Present when `ok` is false. */
  failure?: Failure;
  content?: Content;
  notes?: Note[];
  trace: { step: string; outcome: string; reason?: string; detail: string; cost: number; elapsed_ms: number }[];
}

/** What was taken from an open page. It is not kept in the history and costs nothing beyond the page. */
interface OpenPageRead {
  url: string;
  content: Content;
  notes?: Note[];
}

interface SearchOptions {
  limit?: number;
  language?: string;
  freshness?: 'day' | 'week' | 'month' | 'year';
  site?: string;
}

interface Search {
  query: string;
  cost: number;
  provider: string;
  results: { url: string; title: string; snippet: string; source?: string; published_at?: string }[];
}

/**
 * A selector in an action is CSS, `text=Some visible text` (the smallest visible element containing it) or
 * `role=button[name="Text"]` (an ARIA role, explicit or implied by the tag, with an optional name). The
 * `$eval` family, `textContent`, `getAttribute`, `count` and `isVisible` take CSS only.
 */
interface Page {
  readonly id: string;
  /**
   * Takes content from the page as it is now, without loading it again. `scope` and `select` are those of `xplory.read`, except
   * `http`, `file`, `network` and `accessibility`, which belong to a read; a screenshot comes inside as `base64`.
   * Without `select`: `metadata` and `markdown`.
   */
  read(options?: Pick<ReadOptions, 'scope' | 'select'>): Promise<OpenPageRead>;
  goto(url: string, options?: { ignoreRobots?: boolean }): Promise<{ url?: string; status?: number }>;
  click(selector: string): Promise<void>;
  fill(selector: string, value: string): Promise<void>;
  /** Types with real key events, for inputs that react to each key. */
  type(selector: string, text: string): Promise<void>;
  check(selector: string): Promise<void>;
  uncheck(selector: string): Promise<void>;
  select(selector: string, value: string): Promise<void>;
  press(key: string): Promise<void>;
  hover(selector: string): Promise<void>;
  scrollTo(selector: string): Promise<void>;
  scrollToBottom(): Promise<void>;
  waitFor(selector: string): Promise<void>;
  wait(milliseconds: number): Promise<void>;
  /** Waits until the page address contains the text. */
  waitForURL(contains: string): Promise<void>;
  goBack(): Promise<void>;
  reload(): Promise<void>;
  /** Run a function inside the page. It cannot see the script's variables; pass what it needs as the argument. */
  evaluate<T = unknown>(script: string | ((argument: any) => T | Promise<T>), argument?: unknown): Promise<T>;
  /** Runs a function on the first match; throws when nothing matches. */
  $eval<T = unknown>(selector: string, script: string | ((element: any, argument: any) => T), argument?: unknown): Promise<T>;
  /** Runs a function on the array of every match. */
  $$eval<T = unknown>(selector: string, script: string | ((elements: any[], argument: any) => T), argument?: unknown): Promise<T>;
  textContent(selector: string): Promise<string | null>;
  getAttribute(selector: string, name: string): Promise<string | null>;
  count(selector: string): Promise<number>;
  isVisible(selector: string): Promise<boolean>;
  title(): Promise<string>;
  content(): Promise<string>;
  text(): Promise<string>;
  find(text: string): Promise<unknown>;
  screenshot(options?: { fullPage?: boolean }): Promise<string>;
  url(): Promise<string>;
  close(): Promise<void>;
}
