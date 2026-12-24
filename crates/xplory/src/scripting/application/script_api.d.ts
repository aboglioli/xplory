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
  /** Read one page. The answer has the same shape as `POST /v1/read`. */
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

type Part =
  | 'metadata' | 'text' | 'markdown' | 'html' | 'links' | 'data' | 'assets'
  | 'http' | 'screenshot' | 'network' | 'accessibility' | 'file';

interface ReadOptions {
  /**
   * Besides what an option already names: `select.fields`, `select.query`, `page.capture`, `page.full_page` and
   * `page.inline_screenshot`. Without it only those come back; without any of them, `metadata` and `markdown`.
   */
  want?: Part[];
  /** `auto` uses the cheapest way that can do everything asked. A way that cannot is refused, never ignored. */
  via?: 'auto' | 'partial' | 'fetch' | 'browser' | `program:${string}`;
  /** How the site is asked. Works on every way; headers go only to the site asked for. */
  request?: {
    headers?: Record<string, string>;
    cookies?: Record<string, string>;
    ignore_robots?: boolean;
    /** A proxy of the server, by name. */
    proxy?: string;
  };
  /** A live page. Any option of it means the read uses the browser. */
  page?: {
    wait_for?: string;
    actions?: Action[];
    viewport?: { width: number; height: number };
    profile?: string;
    /** Return a screenshot of the whole page. */
    full_page?: boolean;
    /** Return the screenshot as `content.screenshot.base64`. */
    inline_screenshot?: boolean;
    /** Kinds of resources the page does not load. */
    block?: ('image' | 'font' | 'media' | 'stylesheet')[];
    /** Parts of addresses; matching responses come back with their body in `content.captured`. */
    capture?: string[];
    /** Read same-site frames in the place of their `iframe`. */
    include_frames?: boolean;
  };
  /** Which content to keep. Works over http and the browser alike. */
  select?: {
    /** Work only on what matches. Applies to every part but `metadata` and `data`. */
    include?: string;
    exclude?: string;
    /** Keep the article, for `text`, `markdown` and `matches`. */
    main_content?: boolean;
    /** Free text; adds `matches`. */
    query?: string;
    /** The values to take, by name; `content.fields` has the same shape. */
    fields?: Record<string, Field>;
    max_chars?: number;
    /** Characters of `text`, `markdown` and `html` to skip: send the `next_offset` of the answer before to read on. */
    offset?: number;
  };
  limits?: { max_age_seconds?: number; max_cost?: number; max_bytes?: number; timeout_ms?: number };
}

/**
 * Written in the shape the value comes back in: `'h1'` is a text, `'a@href'` an attribute, `['.tag']` a list of every
 * match, `{ selector, fields }` an object. Inside `fields`, `':scope'` is the element itself and `'@class'` one of its attributes.
 */
type Field =
  | string
  | [Field]
  | { selector: string; fields: Record<string, Field> }
  | { selector: string; as: 'number' | 'html' | 'markdown' };

/** `iframe#pay >> button` reaches inside a frame of the same site. */
type Action =
  | { action: 'click'; selector: string }
  | { action: 'fill'; selector: string; value: string }
  | { action: 'type'; selector: string; text: string }
  | { action: 'check'; selector: string }
  | { action: 'uncheck'; selector: string }
  | { action: 'wait_for_url'; contains: string }
  | { action: 'wait_for_response'; contains: string }
  | { action: 'upload'; selector: string; file_name: string; base64: string; media_type?: string }
  | { action: 'go_back' }
  | { action: 'reload' }
  | { action: 'select'; selector: string; value: string }
  | { action: 'press'; key: string }
  | { action: 'hover'; selector: string }
  | { action: 'scroll_to'; selector: string }
  | { action: 'scroll_to_bottom' }
  | { action: 'wait_for'; selector: string }
  | { action: 'wait'; milliseconds: number };

/** What to do after a failure: give up, wait, repeat in a browser, or change the request. */
type Retry = 'never' | 'later' | 'with_browser' | 'with_changes';

interface Failure {
  code: string;
  detail: string;
  retry: Retry;
  retry_after_seconds?: number;
}

/** A value and where on the page it was found, such as `open_graph` or `site_resolver:oembed`. */
interface Sourced {
  value: string;
  source: string;
}

interface Exchange {
  url: string;
  method: string;
  status: number | null;
  resource_kind: string;
  content_type?: string;
  body?: string;
  truncated?: boolean;
}

interface Content {
  metadata?: {
    title?: Sourced; description?: Sourced; site_name?: Sourced; image?: Sourced; icon?: Sourced;
    author?: Sourced; language?: string; canonical?: string; published_at?: string;
  };
  text?: string;
  markdown?: string;
  html?: string;
  links?: { url: string; text: string; rel: string[]; kind: string; same_site: boolean }[];
  /** What the page declares about itself: its JSON-LD blocks and its OpenGraph and Twitter properties. */
  data?: { linked_data: unknown[]; open_graph: Record<string, string>; twitter: Record<string, string> };
  assets?: { url: string; kind: string }[];
  http?: {
    status: number; final_url: string; headers: { name: string; value: string }[];
    redirects: number; elapsed_ms: number; truncated: boolean;
  };
  matches?: string[];
  fields?: Record<string, unknown>;
  /** `base64` is present only when the read asked for `page.inline_screenshot`. */
  screenshot?: { media_type: string; bytes: number; url?: string; base64?: string };
  /** The bytes the site sent, kept on the server at `url`. */
  file?: { name: string; media_type: string; bytes: number; url: string };
  network?: Exchange[];
  captured?: Exchange[];
  accessibility?: unknown;
  /** Parts that are not whole. While one has a `next_offset`, there is more of it. */
  truncated?: { part: Part; total_chars: number; offset: number; returned_chars: number; next_offset?: number }[];
  /** What an option of `select` could not do, such as a selector that matched nothing. */
  notes?: { option: string; code: 'no_match' | 'not_a_number' | 'no_article' | 'cut' | 'not_markup' }[];
}

interface Read {
  id: string;
  ok: boolean;
  url: string;
  final_url: string | null;
  status: number | null;
  /** How it was read, as `kind` or `kind:implementation`: `fetch`, `browser:cdp`, `site:oembed`. */
  via: string | null;
  cached: boolean;
  cached_from?: string;
  cached_at?: string;
  cost: number;
  elapsed_ms: number;
  recorded_at: string;
  failure: Failure | null;
  content: Content | null;
  trace: { step: string; outcome: string; detail: string; cost: number; elapsed_ms: number }[];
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
  results: { url: string; title: string; snippet: string; source: string | null; published_at: string | null }[];
}

/**
 * A selector in an action is CSS, `text=Some visible text` (the smallest visible element containing it) or
 * `role=button[name="Text"]` (an ARIA role, explicit or implied by the tag, with an optional name). The
 * `$eval` family, `textContent`, `getAttribute`, `count` and `isVisible` take CSS only.
 */
interface Page {
  readonly id: string;
  goto(url: string, options?: { ignoreRobots?: boolean }): Promise<{ url: string | null; status: number | null }>;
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
