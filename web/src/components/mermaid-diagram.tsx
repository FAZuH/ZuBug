// A mermaid fence is just source until its diagram renders. Mermaid runs in a
// hidden frame with its own CSP; only the sanitised SVG image reaches this page.
import { useEffect, useState, type ReactNode } from "react";

import { renderMermaidInFrame } from "@/lib/mermaid-frame";
import { mermaidDataUrl, mermaidSvgSize, sanitizeMermaidSvg } from "@/lib/mermaid";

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

    void (async () => {
      try {
        const svg = await renderMermaidInFrame(source);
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
  return (
    <img
      src={diagram.src}
      width={diagram.width}
      height={diagram.height}
      alt={source}
      className="markdown-diagram"
    />
  );
}
