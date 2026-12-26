// Markdown from the attack target. react-markdown builds React elements and turns
// raw HTML into plain text; this file adds that nothing remote is loaded and every
// link says where it goes. Loaded lazily: only the review page needs the parser.
import { createContext, useContext, useRef, type ReactNode } from "react";
import Markdown, { type Components, type Options } from "react-markdown";
import remarkGfm from "remark-gfm";
import rehypeHighlight from "rehype-highlight";
import rehypeSlug from "rehype-slug";
import { remarkAlert } from "remark-github-blockquote-alert";
import { common } from "lowlight";
import hljsDockerfile from "highlight.js/lib/languages/dockerfile";
import hljsHttp from "highlight.js/lib/languages/http";
import hljsNginx from "highlight.js/lib/languages/nginx";
import type { Root } from "hast";

import { MermaidDiagram } from "./mermaid-diagram";
import { safeHref } from "@/lib/review";

const HEADING_PREFIX = "md-h-";
const FOOTNOTE_PREFIX = "md-";

const HIGHLIGHT_LANGUAGES = {
  ...common,
  http: hljsHttp,
  dockerfile: hljsDockerfile,
  nginx: hljsNginx,
};

interface HastNode {
  type: string;
  tagName?: string;
  properties?: Record<string, unknown>;
  children?: HastNode[];
  value?: string;
}

function childrenOf(node: HastNode): HastNode[] {
  return node.children ?? [];
}

/** In-document links point at prefixed document ids; nothing else is rewritten. */
function rehypeInternalLinks(): (tree: Root) => void {
  return (tree) => {
    const root = tree as unknown as HastNode;
    const ids = new Set<string>();
    const prefixIds = (node: HastNode) => {
      if (node.type === "element") {
        const id = node.properties?.id;
        if (typeof id === "string" && id && !id.startsWith(FOOTNOTE_PREFIX)) {
          const prefixed = FOOTNOTE_PREFIX + id;
          node.properties = { ...node.properties, id: prefixed };
          ids.add(prefixed);
        } else if (typeof id === "string" && id) {
          ids.add(id);
        }
      }
      for (const child of childrenOf(node)) prefixIds(child);
    };
    prefixIds(root);

    const walk = (node: HastNode) => {
      if (node.type === "element" && node.tagName === "a") {
        const href = node.properties?.href;
        if (typeof href === "string" && href.startsWith("#")) {
          const raw = href.slice(1);
          if (raw && !ids.has(raw)) {
            const heading = HEADING_PREFIX + raw;
            if (ids.has(heading)) node.properties = { ...node.properties, href: "#" + heading };
          }
        }
      }
      for (const child of childrenOf(node)) walk(child);
    };
    walk(root);
  };
}

const remarkPlugins: NonNullable<Options["remarkPlugins"]> = [remarkGfm, remarkAlert];
const rehypePlugins: NonNullable<Options["rehypePlugins"]> = [
  [rehypeSlug, { prefix: HEADING_PREFIX }],
  rehypeInternalLinks,
  [rehypeHighlight, { languages: HIGHLIGHT_LANGUAGES, detect: false }],
];
const remarkRehypeOptions = { clobberPrefix: FOOTNOTE_PREFIX };

const Address = ({ children }: { children: string }) => (
  <bdi dir="ltr" className="font-mono text-xs text-muted-foreground [overflow-wrap:anywhere]">
    {children}
  </bdi>
);

const MarkdownRoot = createContext<{ current: HTMLDivElement | null } | null>(null);

type AnchorProps = JSX.IntrinsicElements["a"] & { node?: unknown };

function jumpTo(root: { current: HTMLDivElement | null } | null, id: string) {
  const container = root?.current;
  if (!container || !id) return;
  const target = Array.from(container.querySelectorAll<HTMLElement>("[id]")).find((node) => node.id === id);
  target?.scrollIntoView({ block: "start" });
}

function InternalLink({
  targetId,
  domId,
  children,
  className,
  title,
  ariaLabel,
}: {
  targetId: string;
  domId?: string;
  children: ReactNode;
  className?: string;
  title?: string;
  ariaLabel?: string;
}) {
  const root = useContext(MarkdownRoot);
  return (
    <button
      type="button"
      id={domId}
      data-md-target={targetId}
      title={title}
      aria-label={ariaLabel}
      className={["cursor-pointer text-primary underline underline-offset-2", className].filter(Boolean).join(" ")}
      onClick={() => jumpTo(root, targetId)}
    >
      {children}
    </button>
  );
}

function SafeLink({ node: _, href = "", children, ...rest }: AnchorProps) {
  const className = typeof rest.className === "string" ? rest.className : undefined;
  const rawProps = rest as Record<string, unknown>;
  const domId = typeof rawProps.id === "string" ? rawProps.id : undefined;
  const ariaLabel =
    typeof rawProps["aria-label"] === "string"
      ? rawProps["aria-label"]
      : typeof rawProps.ariaLabel === "string"
        ? rawProps.ariaLabel
        : undefined;

  if (href.startsWith("#")) {
    const id = href.slice(1);
    if (!id) return <span>{children}</span>;
    return (
      <InternalLink targetId={id} domId={domId} className={className} title={rest.title} ariaLabel={ariaLabel}>
        {children}
      </InternalLink>
    );
  }

  const to = safeHref(href);
  if (to === null)
    return (
      <span>
        {children}
        {href && (
          <>
            {" "}
            <Address>{`(${href})`}</Address>
          </>
        )}
      </span>
    );
  return (
    <>
      <a href={to} target="_blank" rel="noopener noreferrer" className="text-primary underline underline-offset-2">
        {children}
      </a>{" "}
      <Address>{`(${to})`}</Address>
    </>
  );
}

function PlainLink({ node: _, href = "", children, ...rest }: AnchorProps) {
  const className = typeof rest.className === "string" ? rest.className : undefined;
  const rawProps = rest as Record<string, unknown>;
  const domId = typeof rawProps.id === "string" ? rawProps.id : undefined;
  const ariaLabel =
    typeof rawProps["aria-label"] === "string"
      ? rawProps["aria-label"]
      : typeof rawProps.ariaLabel === "string"
        ? rawProps.ariaLabel
        : undefined;

  if (href.startsWith("#")) {
    const id = href.slice(1);
    if (!id) return <span>{children}</span>;
    return (
      <InternalLink targetId={id} domId={domId} className={className} title={rest.title} ariaLabel={ariaLabel}>
        {children}
      </InternalLink>
    );
  }

  return (
    <span>
      {children}
      {href && (
        <>
          {" "}
          <Address>{`(${href})`}</Address>
        </>
      )}
    </span>
  );
}

function codeText(node: HastNode): string {
  if (node.type === "text") return node.value ?? "";
  return childrenOf(node).map(codeText).join("");
}

function isMermaidFence(node: HastNode): boolean {
  const classes = node.properties?.className;
  return Array.isArray(classes) && classes.some((item) => String(item) === "language-mermaid");
}

function MarkdownCodeBlock({ node, children, ...props }: JSX.IntrinsicElements["pre"] & { node?: HastNode }) {
  const code = childrenOf(node ?? { type: "root" }).find((child) => child.type === "element" && child.tagName === "code");
  if (code && isMermaidFence(code)) {
    return <MermaidDiagram source={codeText(code)} fallback={<pre>{children}</pre>} />;
  }
  return <pre {...props}>{children}</pre>;
}

const sharedComponents: Components = {
  pre: MarkdownCodeBlock,
  img({ node: _, src, alt }) {
    return (
      <span className="rounded border border-dashed px-1.5 py-0.5">
        image not loaded{alt ? ": " + alt : ""} <Address>{typeof src === "string" ? src : ""}</Address>
      </span>
    );
  },
  table({ node: _, ...props }) {
    return (
      <div className="max-w-full overflow-x-auto">
        <table {...props} />
      </div>
    );
  },
};

const linkComponents: Components = {
  ...sharedComponents,
  a: SafeLink,
};

const plainLinkComponents: Components = {
  ...sharedComponents,
  a: PlainLink,
};

export default function SafeMarkdown({ text, plainLinks = false }: { text: string; plainLinks?: boolean }) {
  const rootRef = useRef<HTMLDivElement>(null);
  return (
    <MarkdownRoot.Provider value={rootRef}>
      <div ref={rootRef} className="review-markdown">
        {/* The address is kept as written so it can be shown; `a` and `img` above decide what it may do. */}
        <Markdown
          remarkPlugins={remarkPlugins}
          rehypePlugins={rehypePlugins}
          remarkRehypeOptions={remarkRehypeOptions}
          urlTransform={(url) => url}
          components={plainLinks ? plainLinkComponents : linkComponents}
        >
          {text}
        </Markdown>
      </div>
    </MarkdownRoot.Provider>
  );
}
