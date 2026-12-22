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
  | 'metadata' | 'text' | 'markdown' | 'html' | 'links' | 'structured' | 'resources'
  | 'response' | 'excerpts' | 'extracted' | 'screenshot' | 'network' | 'accessibility';

interface ReadOptions {
  want?: Part[];
  /** `auto` uses the cheapest way that can do everything asked. A way that cannot is refused, never ignored. */
  via?: 'auto' | 'head' | 'http' | 'browser' | `program:${string}`;
  /** How the site is asked. Works on every way; headers go only to the site asked for. */
  request?: {
    headers?: Record<string, string>;
    cookies?: Record<string, string>;
    timeout_ms?: number;
    ignore_robots?: boolean;
  };
  /** A live page. Its presence, even empty, means the read uses the browser. */
  page?: {
    wait_for?: string;
    actions?: Action[];
    viewport?: { width: number; height: number };
    profile?: string;
    full_page?: boolean;
    /** Kinds of resources the page does not load. */
    block?: ('image' | 'font' | 'media' | 'stylesheet')[];
    /** Parts of addresses; matching responses come back with their body in `content.captured`. */
    capture?: string[];
  };
  /** Which content to keep. Works over http and the browser alike. */
  select?: {
    include?: string | string[];
    exclude?: string | string[];
    main_content?: boolean;
    query?: string;
    /** Named fields, returned as `content.extracted`. Without `want`, only they come back. */
    extract?: Record<string, Field>;
    max_chars?: number;
  };
  limits?: { max_age_seconds?: number; max_cost?: number; max_bytes?: number };
}

/** A CSS selector (the text of its first match), or a rule. Nested `fields` are read inside each match. */
type Field =
  | string
  | { selector?: string; attribute?: string; all?: boolean; fields?: Record<string, Field> };

type Action =
  | { action: 'click'; selector: string }
  | { action: 'fill'; selector: string; value: string }
  | { action: 'type'; selector: string; text: string }
  | { action: 'check'; selector: string }
  | { action: 'uncheck'; selector: string }
  | { action: 'wait_for_url'; contains: string }
  | { action: 'go_back' }
  | { action: 'reload' }
  | { action: 'select'; selector: string; value: string }
  | { action: 'press'; key: string }
  | { action: 'hover'; selector: string }
  | { action: 'scroll_to'; selector: string }
  | { action: 'scroll_to_bottom' }
  | { action: 'wait_for'; selector: string }
  | { action: 'wait'; milliseconds: number };

interface Read {
  id: string;
  ok: boolean;
  url: string;
  final_url: string | null;
  status: number | null;
  via: string | null;
  cached: boolean;
  cost: number;
  failure: { code: string; detail: string } | null;
  content: {
    metadata?: Record<string, unknown>;
    text?: string;
    markdown?: string;
    html?: string;
    links?: { url: string; text: string; kind: string }[];
    structured?: unknown[];
    extracted?: Record<string, unknown>;
    captured?: { address: string; status: number | null; content_type?: string; body?: string; is_truncated?: boolean }[];
    [part: string]: unknown;
  } | null;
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
