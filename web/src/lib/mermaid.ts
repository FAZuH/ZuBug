// Diagram rendering settings and output safety. No mermaid import here: the
// renderer loads it lazily only when a document has a mermaid fence.
import type { MermaidConfig } from "mermaid";

export const SYSTEM_FONT_STACK =
  'ui-monospace, "IBM Plex Mono", "SF Mono", Menlo, Consolas, "Liberation Mono", monospace';

export const MAX_MERMAID_SOURCE = 50_000;
export const MAX_MERMAID_SVG = 4_000_000;

export const MERMAID_SECURE_KEYS = [
  "secure",
  "securityLevel",
  "startOnLoad",
  "htmlLabels",
  "fontFamily",
  "suppressErrorRendering",
  "themeCSS",
  "theme",
  "themeVariables",
  "maxTextSize",
  "maxEdges",
] as const;

export const MERMAID_CONFIG: MermaidConfig = {
  startOnLoad: false,
  securityLevel: "strict",
  htmlLabels: false,
  fontFamily: SYSTEM_FONT_STACK,
  suppressErrorRendering: true,
  theme: "dark",
  themeVariables: {
    background: "#0c0c0e",
    primaryColor: "#18181b",
    primaryTextColor: "#fafafa",
    primaryBorderColor: "#3f3f46",
    secondaryColor: "#101013",
    tertiaryColor: "#09090b",
    lineColor: "#a1a1aa",
    textColor: "#fafafa",
    fontSize: "13px",
    fontFamily: SYSTEM_FONT_STACK,
  },
  themeCSS:
    '.nodeLabel, .edgeLabel, .label, .labelText, .titleText, text { font-family: "IBM Plex Mono", ui-monospace, Menlo, Consolas, monospace; }',
  maxTextSize: MAX_MERMAID_SOURCE,
  maxEdges: 500,
  secure: [...MERMAID_SECURE_KEYS],
};

export function mermaidSourceAllowed(source: string): boolean {
  return source.length <= MAX_MERMAID_SOURCE;
}

/** The root guard runs after mermaid parses the diagram and before any render call. */

const SVG_TAGS = new Set([
  "svg",
  "g",
  "defs",
  "style",
  "title",
  "desc",
  "symbol",
  "view",
  "use",
  "marker",
  "pattern",
  "mask",
  "clippath",
  "filter",
  "switch",
  "lineargradient",
  "radialgradient",
  "stop",
  "path",
  "rect",
  "circle",
  "ellipse",
  "line",
  "polyline",
  "polygon",
  "text",
  "tspan",
  "textpath",
  "switch",
  "fedropshadow",
  "fegaussianblur",
  "feoffset",
  "feblend",
  "fecolormatrix",
  "fecomposite",
  "feflood",
  "femerge",
  "femergenode",
  "femorphology",
  "feturbulence",
  "fedisplacementmap",
  "fecomponenttransfer",
  "fefuncr",
  "fefuncg",
  "fefuncb",
  "fefunca",
]);

const DROP_CONTENT = new Set([
  "script",
  "iframe",
  "object",
  "embed",
  "image",
  "img",
  "audio",
  "video",
  "form",
  "input",
  "button",
  "textarea",
  "select",
  "link",
  "meta",
  "base",
  "handler",
  "listener",
  "animate",
  "animatemotion",
  "animatetransform",
  "set",
]);

const FOREIGN_TAGS = new Set(["div", "span", "p", "b", "i", "em", "strong", "small", "sub", "sup", "code", "br", "wbr"]);

function localName(tag: string): string {
  const lower = tag.toLowerCase();
  const colon = lower.lastIndexOf(":");
  return colon === -1 ? lower : lower.slice(colon + 1);
}

function escapeAttr(value: string): string {
  return value
    .replace(/&(?!(?:#\d+|#x[0-9a-f]+|[a-z][a-z0-9]+);)/gi, "&amp;")
    .replace(/"/g, "&quot;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}

const ENTITY_VALUES: Record<string, string> = {
  lt: "<",
  gt: ">",
  amp: "&",
  quot: '"',
  apos: "'",
  nbsp: " ",
  colon: ":",
  lpar: "(",
  rpar: ")",
  sol: "/",
  bsol: "\\",
  period: ".",
  comma: ",",
  percnt: "%",
  num: "#",
  tab: "\t",
  newline: "\n",
};

function decodeForCheck(input: string): string {
  let current = input;
  for (let round = 0; round < 3; round++) {
    const next = current
      .replace(/&#x([0-9a-f]+);?/gi, (_all, hex: string) => String.fromCodePoint(Math.min(parseInt(hex, 16), 0x10ffff)))
      .replace(/&#(\d+);?/g, (_all, dec: string) => String.fromCodePoint(Math.min(parseInt(dec, 10), 0x10ffff)))
      .replace(/&([a-z]+);?/gi, (all, name: string) => ENTITY_VALUES[name.toLowerCase()] ?? all)
      .replace(/\\([0-9a-f]{1,6})(?:\r\n|[ \t\r\n\f])?/gi, (_all, hex: string) =>
        String.fromCodePoint(Math.min(parseInt(hex, 16), 0x10ffff)),
      )
      .replace(/\\(.)/gs, "$1");
    if (next === current) return current;
    current = next;
  }
  return current;
}

const CSS_UNSAFE =
  /(?:url\s*\(\s*(['"]?)(?!#)|(?:-webkit-)?image-set\s*\(|@import\b|@charset\b|@namespace\b|expression\s*\(|javascript\s*:|vbscript\s*:|data\s*:\s*text\/html|behavior\s*:|-moz-binding\s*:)/i;

const LOADING_TAG =
  /<\s*(?:img|image|picture|video|audio|source|track|iframe|frame|frameset|embed|object|applet|link|style|script|svg|use|input|portal|mglyph|base|meta)\b/i;
const RESOURCE_ATTR = /<[^>]*\b(?:src|srcset|poster|background|srcdoc|data)\s*=/i;
const NON_ANCHOR_HREF = /<\s*(?!\/)(?!a\b)[^>]*\b(?:href|xlink:href)\s*=/i;

/** HTML or CSS that can make Mermaid load a resource when a label is inserted as HTML. */
export function mermaidTextLoadsResource(text: string): boolean {
  const decoded = decodeForCheck(text).replace(/\/\*[\s\S]*?\*\//g, "");
  return LOADING_TAG.test(decoded) || RESOURCE_ATTR.test(decoded) || NON_ANCHOR_HREF.test(decoded) || CSS_UNSAFE.test(decoded);
}

export function mermaidSourceLoadsResource(source: string): boolean {
  return mermaidTextLoadsResource(source);
}

/** Refuse any parsed model that carries an image field, a remote participant icon or loading label HTML. */
export function mermaidModelLoadsResource(db: unknown): boolean {
  const seen = new WeakSet<object>();
  const visit = (value: unknown, key: string | undefined, parentKey: string | undefined): boolean => {
    if (typeof value === "string") {
      if ((key === "img" || key === "image") && value.trim().length > 0) return true;
      if (key === "icon" && parentKey === "properties" && value.trim().length > 0 && !value.trim().startsWith("@")) return true;
      return mermaidTextLoadsResource(value);
    }
    if (typeof value !== "object" || value === null) {
      if ((key === "img" || key === "image") && value !== undefined && value !== null && value !== "") return true;
      return false;
    }
    if (seen.has(value)) return false;
    seen.add(value);
    if (value instanceof Map) {
      for (const [entryKey, entryValue] of value) {
        if (visit(entryValue, String(entryKey), key)) return true;
      }
      return false;
    }
    if (value instanceof Set) {
      for (const entryValue of value) {
        if (visit(entryValue, undefined, key)) return true;
      }
      return false;
    }
    if (Array.isArray(value)) {
      for (const entryValue of value) {
        if (visit(entryValue, key, parentKey)) return true;
      }
      return false;
    }
    for (const [property, propertyValue] of Object.entries(value)) {
      if (typeof propertyValue === "function") continue;
      if (visit(propertyValue, property, key)) return true;
    }
    return false;
  };
  return visit(db, undefined, undefined);
}

function sanitizeCss(css: string): string {
  const normalized = decodeForCheck(css).replace(/\/\*[\s\S]*?\*\//g, "");
  if (CSS_UNSAFE.test(normalized)) return "";
  return css.replace(/<\s*\/\s*style/gi, "").replace(/</g, "");
}

const UNSAFE_VALUE = /(?:javascript\s*:|vbscript\s*:|data\s*:\s*text\/html|expression\s*\(|url\s*\(\s*['"]?(?!#))/i;
const LINK_ATTRIBUTES = new Set([
  "href",
  "xlink:href",
  "target",
  "rel",
  "download",
  "hreflang",
  "referrerpolicy",
  "ping",
  "rev",
  "charset",
  "coords",
  "shape",
  "media",
  "type",
]);

function cleanAttributes(raw: string, unwrapLink = false): string {
  let out = "";
  const re = /([^\s=\/>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(raw)) !== null) {
    const name = match[1];
    const value = match[2] ?? match[3] ?? match[4] ?? "";
    const lower = name.toLowerCase();
    const local = lower.slice(lower.lastIndexOf(":") + 1);
    if (local.startsWith("on")) continue;
    if (unwrapLink && (LINK_ATTRIBUTES.has(lower) || LINK_ATTRIBUTES.has(local))) continue;
    if (["src", "srcset", "action", "formaction", "dynsrc", "lowsrc", "ping", "background", "poster", "srcdoc", "data"].includes(lower)) continue;
    if (["src", "srcset", "action", "formaction", "dynsrc", "lowsrc", "ping", "background", "poster", "srcdoc", "data"].includes(local)) continue;
    if (local === "href") {
      if (unwrapLink || !value.trim().startsWith("#")) continue;
    } else if (local === "style") {
      const cleaned = sanitizeCss(value).trim();
      if (cleaned) out += ` ${name}="${escapeAttr(cleaned)}"`;
      continue;
    } else if (UNSAFE_VALUE.test(value) || UNSAFE_VALUE.test(decodeForCheck(value))) {
      continue;
    }
    out += ` ${name}="${escapeAttr(value)}"`;
  }
  return out;
}

/** Safe HTML labels for foreignObject: plain text and simple tags, nothing active. */
function sanitizeForeignContent(inner: string): string | null {
  let out = "";
  const stack: string[] = [];
  let hasElement = false;
  let i = 0;
  while (i < inner.length) {
    const lt = inner.indexOf("<", i);
    if (lt === -1) {
      out += inner.slice(i);
      break;
    }
    out += inner.slice(i, lt);
    if (inner.startsWith("<!--", lt)) {
      const close = inner.indexOf("-->", lt + 4);
      if (close === -1) return null;
      i = close + 3;
      continue;
    }
    const end = tagEnd(inner, lt);
    if (end === -1) return null;
    const raw = inner.slice(lt, end + 1);
    i = end + 1;
    const match = /^<\s*(\/?)\s*([A-Za-z][\w:.-]*)/.exec(raw);
    if (!match) return null;
    const closing = match[1] === "/";
    const name = match[2];
    const tag = localName(name);
    const selfClosing = /\/\s*>$/.test(raw);

    if (DROP_CONTENT.has(tag) || tag === "style" || tag === "svg" || tag === "math" || tag === "template" || tag === "a") {
      return null;
    }
    if (closing) {
      const top = stack[stack.length - 1];
      if (top && localName(top) === tag) {
        stack.pop();
        out += `</${top}>`;
      }
      continue;
    }
    if (!FOREIGN_TAGS.has(tag)) continue;
    hasElement = true;
    const attrs = raw
      .replace(/^<\s*[A-Za-z][\w:.-]*/, "")
      .replace(/\/?\s*>$/, "");
    out += `<${name}${cleanAttributes(attrs, true)}${selfClosing ? "/>" : ">"}`;
    if (!selfClosing) stack.push(name);
  }
  if (stack.length > 0 || !hasElement) return null;
  return out;
}

function tagEnd(svg: string, start: number): number {
  let quote = "";
  for (let i = start + 1; i < svg.length; i++) {
    const char = svg[i];
    if (quote) {
      if (char === quote) quote = "";
    } else if (char === '"' || char === "'") {
      quote = char;
    } else if (char === ">") {
      return i;
    }
  }
  return -1;
}

/** Keeps only inert SVG: no scripts, links, images, foreign HTML or remote resources. */
export function sanitizeMermaidSvg(input: string): string | null {
  const svg = input.trim();
  if (svg.length === 0 || svg.length > MAX_MERMAID_SVG || !/^<svg[\s>]/i.test(svg)) return null;

  let out = "";
  const stack: { key: string; emitted: string }[] = [];
  let skipTag: string | null = null;
  let skipDepth = 0;
  let i = 0;

  while (i < svg.length) {
    const lt = svg.indexOf("<", i);
    if (lt === -1) {
      if (!skipTag) out += svg.slice(i);
      break;
    }
    if (!skipTag) out += svg.slice(i, lt);

    if (svg.startsWith("<!--", lt)) {
      const close = svg.indexOf("-->", lt + 4);
      if (close === -1) return null;
      i = close + 3;
      continue;
    }
    if (svg.startsWith("<![CDATA[", lt)) {
      const close = svg.indexOf("]]>", lt + 9);
      if (close === -1) return null;
      i = close + 3;
      continue;
    }
    if (svg.startsWith("<!", lt) || svg.startsWith("<?", lt)) {
      const end = tagEnd(svg, lt);
      if (end === -1) return null;
      i = end + 1;
      continue;
    }

    const end = tagEnd(svg, lt);
    if (end === -1) return null;
    const raw = svg.slice(lt, end + 1);
    i = end + 1;

    const match = /^<\s*(\/?)\s*([A-Za-z][\w:.-]*)/.exec(raw);
    if (!match) return null;
    const closing = match[1] === "/";
    const name = match[2];
    const tag = localName(name);
    const selfClosing = /\/\s*>$/.test(raw);

    if (skipTag !== null) {
      if (!closing && tag === skipTag && !selfClosing) skipDepth++;
      else if (closing && tag === skipTag) {
        skipDepth--;
        if (skipDepth === 0) skipTag = null;
      }
      continue;
    }

    if (DROP_CONTENT.has(tag)) {
      if (!closing && !selfClosing) {
        skipTag = tag;
        skipDepth = 1;
      }
      continue;
    }

    if (closing) {
      const top = stack[stack.length - 1];
      if (top && top.key === tag) {
        stack.pop();
        if (top.emitted) out += `</${top.emitted}>`;
      }
      continue;
    }

    if (tag === "style") {
      const rest = svg.slice(i);
      const close = /<\/style\s*>/i.exec(rest);
      if (!close) return null;
      const attrs = raw.replace(/^<\s*style/i, "").replace(/\/?\s*>$/, "");
      out += `<style${cleanAttributes(attrs)}>${sanitizeCss(rest.slice(0, close.index))}</style>`;
      i += close.index + close[0].length;
      continue;
    }

    const attrsRaw = raw
      .replace(/^<\s*[A-Za-z][\w:.-]*/, "")
      .replace(/\/?\s*>$/, "");

    if (tag === "foreignobject") {
      if (selfClosing) {
        out += `<${name}${cleanAttributes(attrsRaw)}/>`;
        continue;
      }
      const rest = svg.slice(i);
      const close = /<\/foreignobject\s*>/i.exec(rest);
      if (!close) return null;
      const safe = sanitizeForeignContent(rest.slice(0, close.index));
      i += close.index + close[0].length;
      if (safe === null) continue;
      out += `<${name}${cleanAttributes(attrsRaw)}>${safe}</${name}>`;
      continue;
    }

    if (tag === "a") {
      out += `<g${cleanAttributes(attrsRaw, true)}${selfClosing ? "/>" : ">"}`;
      if (!selfClosing) stack.push({ key: "a", emitted: "g" });
      continue;
    }

    if (!SVG_TAGS.has(tag)) continue;

    out += `<${name}${cleanAttributes(attrsRaw)}${selfClosing ? "/>" : ">"}`;
    if (!selfClosing) stack.push({ key: tag, emitted: name });
  }

  if (skipTag !== null || stack.length > 0) return null;
  if (!/^<svg[\s>]/i.test(out) || !/<\/svg>$/i.test(out)) return null;
  return out;
}

export function mermaidDataUrl(svg: string): string | null {
  const clean = sanitizeMermaidSvg(svg);
  if (clean === null) return null;
  return (
    "data:image/svg+xml;charset=utf-8," +
    encodeURIComponent(clean)
      .replace(/'/g, "%27")
      .replace(/\(/g, "%28")
      .replace(/\)/g, "%29")
  );
}

export function mermaidSvgSize(svg: string): { width: number; height: number } | null {
  const match = /viewBox\s*=\s*["']\s*-?[\d.]+\s+-?[\d.]+\s+([\d.]+)\s+([\d.]+)\s*["']/i.exec(svg);
  if (!match) return null;
  const width = Number(match[1]);
  const height = Number(match[2]);
  if (!(width > 0 && height > 0 && width <= 100_000 && height <= 100_000)) return null;
  return { width, height };
}
