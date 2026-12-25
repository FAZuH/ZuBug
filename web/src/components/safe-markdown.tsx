// Markdown from the attack target. react-markdown builds React elements and turns
// raw HTML into plain text; this file adds that nothing remote is loaded and every
// link says where it goes. Loaded lazily: only the review page needs the parser.
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";

import { safeHref } from "@/lib/review";

const Address = ({ children }: { children: string }) => (
  <bdi dir="ltr" className="font-mono text-xs text-muted-foreground [overflow-wrap:anywhere]">
    {children}
  </bdi>
);

const components: Components = {
  a({ node: _, href = "", children }) {
    const to = safeHref(href);
    if (to === null)
      return (
        <span>
          {children}
          {href && !href.startsWith("#") && (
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
  },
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

export default function SafeMarkdown({ text }: { text: string }) {
  return (
    <div className="review-markdown">
      {/* The address is kept as written so it can be shown; `a` and `img` above decide what it may do. */}
      <Markdown remarkPlugins={[remarkGfm]} urlTransform={(url) => url} components={components}>
        {text}
      </Markdown>
    </div>
  );
}
