// Showing one file of a finding. Everything here was written by or copied from the target.
import { Component, lazy, Suspense, useState, type ReactNode, type RefObject } from "react";

import { ErrorAlert, LoadingRows } from "@/components/shared";
import { Button } from "@/components/ui/button";
import { getFileText, fileUrl, probeFile } from "@/lib/review-api";
import { sizeText, viewerKind, type FindingRef, type ReviewFile } from "@/lib/review";
import { useLoad, type Load } from "./use-load";

const SafeMarkdown = lazy(() => import("@/components/safe-markdown"));

export type Mode = "rendered" | "source";

/** 44px high on a phone, the usual small button on a laptop. */
export const TOUCH = "min-h-11 lg:min-h-8";

export function Note({ children }: { children: ReactNode }) {
  return <p className="text-sm text-muted-foreground [overflow-wrap:anywhere]">{children}</p>;
}

export function Source({ text }: { text: string }) {
  return (
    <pre
      tabIndex={0}
      aria-label="File source"
      className="max-w-full rounded-md border bg-zinc-950 p-3 font-mono text-[12.5px] leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere]"
    >
      {text}
    </pre>
  );
}

// A document can be built to break the parser, and the parser chunk can fail to load.
export class RenderGuard extends Component<{ fallback: ReactNode; children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}

export function Rendered({ text }: { text: string }) {
  return (
    <RenderGuard
      key={text}
      fallback={
        <div className="flex flex-col gap-2">
          <Note>This document could not be rendered. Its source:</Note>
          <Source text={text} />
        </div>
      }
    >
      <Suspense fallback={<LoadingRows count={3} />}>
        <SafeMarkdown text={text} />
      </Suspense>
    </RenderGuard>
  );
}

export function ModeToggle({ mode, onMode }: { mode: Mode; onMode: (m: Mode) => void }) {
  return (
    <div className="flex gap-1" role="group" aria-label="Markdown view">
      {(["rendered", "source"] as const).map((m) => (
        <Button
          key={m}
          type="button"
          size="sm"
          variant={mode === m ? "secondary" : "ghost"}
          className={TOUCH}
          aria-pressed={mode === m}
          onClick={() => onMode(m)}
        >
          {m === "rendered" ? "Rendered" : "Source"}
        </Button>
      ))}
    </div>
  );
}

export function useFileText(finding: FindingRef, path: string | null) {
  return useLoad(finding.platform + "/" + finding.handle + "/" + finding.slug + "/" + (path ?? ""), async (signal) =>
    path === null ? null : getFileText(finding, path, signal),
  );
}

export function TextBody({
  load,
  retry,
  children,
}: {
  load: Load<string | null>;
  retry: () => void;
  children: (text: string) => ReactNode;
}) {
  if (load.status === "loading") return <LoadingRows count={3} />;
  if (load.status === "error")
    return (
      <ErrorAlert title="Couldn't load this file." onRetry={retry}>
        <p>Try again in a moment.</p>
      </ErrorAlert>
    );
  if (load.data === null) return <Note>The server does not have this file.</Note>;
  return <>{children(load.data)}</>;
}

export function Video({
  finding,
  file,
  videoRef,
  onTime,
}: {
  finding: FindingRef;
  file: ReviewFile;
  videoRef?: RefObject<HTMLVideoElement>;
  /** The current time, when it moves or after a seek. */
  onTime?: (seconds: number) => void;
}) {
  const url = fileUrl(finding, file.path);
  const [failed, setFailed] = useState(false);
  const report = (video: HTMLVideoElement) => onTime?.(video.currentTime);
  return (
    <div className="flex flex-col gap-2">
      <video
        key={url}
        ref={videoRef}
        controls
        playsInline
        preload="metadata"
        src={url}
        aria-label={"Video " + file.path}
        className="aspect-video w-full rounded-md border bg-black"
        onLoadedMetadata={(e) => report(e.currentTarget)}
        onTimeUpdate={(e) => report(e.currentTarget)}
        onSeeked={(e) => report(e.currentTarget)}
        onError={() => {
          setFailed(true);
          void probeFile(url);
        }}
      />
      {failed && <Note>This video could not be played here.</Note>}
    </div>
  );
}

export function Download({ finding, file }: { finding: FindingRef; file: ReviewFile }) {
  return (
    <div className="flex flex-col items-start gap-2">
      <Note>Not shown in the page ({sizeText(file.size)}).</Note>
      <a
        href={fileUrl(finding, file.path)}
        download={file.path.split("/").pop()}
        className="inline-flex min-h-11 items-center rounded-md border px-4 text-sm hover:bg-accent lg:min-h-8"
      >
        Download
      </a>
    </div>
  );
}

export function FileViewer({ finding, file, mode }: { finding: FindingRef; file: ReviewFile; mode: Mode }) {
  const kind = viewerKind(file);
  const [load, retry] = useFileText(finding, kind === "markdown" || kind === "source" ? file.path : null);
  if (kind === "video") return <Video finding={finding} file={file} />;
  if (kind === "download") return <Download finding={finding} file={file} />;
  if (kind === "image") {
    const url = fileUrl(finding, file.path);
    return <img src={url} alt={file.path} className="max-w-full rounded-md border" onError={() => void probeFile(url)} />;
  }
  return (
    <TextBody load={load} retry={retry}>
      {(text) => (kind === "markdown" && mode === "rendered" ? <Rendered text={text} /> : <Source text={text} />)}
    </TextBody>
  );
}
