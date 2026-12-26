// A mermaid fence is just source until its diagram renders. Mermaid is a separate
// chunk, imported only when this component mounts, and the result is shown only as
// an inert SVG image: hostile diagrams cannot run scripts, add links or load URLs.
import { useEffect, useState, type ReactNode } from "react";

import { MERMAID_CONFIG, mermaidDataUrl, mermaidSourceAllowed, mermaidSvgSize, sanitizeMermaidSvg } from "@/lib/mermaid";

let mermaidLoader: Promise<typeof import("mermaid").default> | null = null;
let renderCounter = 0;

function loadMermaid() {
  if (mermaidLoader === null) {
    mermaidLoader = import("mermaid").then(({ default: mermaid }) => {
      mermaid.initialize(MERMAID_CONFIG);
      return mermaid;
    });
  }
  return mermaidLoader;
}

interface Rendered {
  src: string;
  width?: number;
  height?: number;
}

export function MermaidDiagram({ source, fallback }: { source: string; fallback: ReactNode }) {
  const [diagram, setDiagram] = useState<Rendered | null>(null);

  useEffect(() => {
    let cancelled = false;
    setDiagram(null);
    if (!mermaidSourceAllowed(source)) return;

    void (async () => {
      try {
        const mermaid = await loadMermaid();
        if (cancelled) return;
        const id = `md-mermaid-${++renderCounter}`;
        const { svg } = await mermaid.render(id, source);
        if (cancelled) return;
        const clean = sanitizeMermaidSvg(svg);
        if (clean === null) return;
        const src = mermaidDataUrl(clean);
        if (src === null) return;
        const size = mermaidSvgSize(clean);
        if (!cancelled) setDiagram({ src, ...size });
      } catch {
        if (!cancelled) setDiagram(null);
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [source]);

  if (diagram === null) return <>{fallback}</>;
  return <img src={diagram.src} width={diagram.width} height={diagram.height} alt="" className="markdown-diagram" />;
}
