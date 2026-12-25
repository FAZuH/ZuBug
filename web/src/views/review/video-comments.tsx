// Comments on the finding's video, saved together as the next feedback brief.
import { useRef, useState, type RefObject } from "react";

import { Button } from "@/components/ui/button";
import { drafts, VIDEO_COMMENTS_DRAFT } from "@/lib/drafts";
import type { FindingRef } from "@/lib/review";
import { saveBrief } from "@/lib/review-api";
import { cn } from "@/lib/utils";
import { encodeComments, formatStamp, newComment, oneLine, parseComments, byTime, type VideoComment } from "@/lib/video-feedback";
import { Note, TOUCH } from "./documents";

interface Notice {
  tone: "good" | "bad";
  text: string;
}

const readComments = (finding: FindingRef) => parseComments(drafts.get(finding, VIDEO_COMMENTS_DRAFT)?.text);

export function VideoComments({
  finding,
  videoRef,
  currentTime,
  onSaved,
}: {
  finding: FindingRef;
  videoRef: RefObject<HTMLVideoElement>;
  currentTime: number;
  onSaved: () => void;
}) {
  const [comments, setComments] = useState<VideoComment[]>(() => readComments(finding));
  const [kept, setKept] = useState(() => drafts.lasting(finding, VIDEO_COMMENTS_DRAFT));
  const epoch = useRef(drafts.epoch());
  const [text, setText] = useState("");
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const [notice, setNotice] = useState<Notice | null>(null);

  const write = (next: VideoComment[]) => {
    const ordered = byTime(next);
    setComments(ordered);
    setNotice(null);
    if (ordered.length === 0) {
      drafts.remove(finding, VIDEO_COMMENTS_DRAFT);
      setKept(true);
      return;
    }
    setKept(drafts.put(finding, VIDEO_COMMENTS_DRAFT, { base: "", text: encodeComments(ordered) }, epoch.current));
  };

  const add = () => {
    const at = videoRef.current?.currentTime ?? currentTime;
    const comment = newComment(at, text);
    if (!comment) return;
    write([...comments, comment]);
    setText("");
  };

  const remove = (index: number) => {
    write(comments.filter((_, i) => i !== index));
  };

  const jump = (at: number) => {
    const video = videoRef.current;
    if (video) video.currentTime = at;
  };

  const save = async () => {
    if (savingRef.current || comments.length === 0) return;
    savingRef.current = true;
    setSaving(true);
    setNotice(null);
    try {
      const result = await saveBrief(finding, comments);
      if (result.kind === "failed") {
        setNotice({ tone: "bad", text: `Not saved. ${result.message} Your comments are still here.` });
        return;
      }
      drafts.remove(finding, VIDEO_COMMENTS_DRAFT);
      setComments([]);
      setKept(true);
      setNotice({
        tone: "good",
        text: result.committed
          ? `Saved ${result.path}.`
          : `${result.path} saved, not committed: ${result.commitError || "the server gave no reason"}`,
      });
      onSaved();
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  };

  const canAdd = oneLine(text) !== "" && !saving;
  const saveLabel =
    comments.length === 0
      ? "Save comments as feedback"
      : `Save ${comments.length} ${comments.length === 1 ? "comment" : "comments"} as feedback`;

  return (
    <section aria-label="Video comments" className="flex min-w-0 flex-col gap-3">
      <form
        className="flex min-w-0 flex-col gap-2 sm:flex-row sm:items-center"
        onSubmit={(e) => {
          e.preventDefault();
          add();
        }}
      >
        <input
          type="text"
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={`Comment at ${formatStamp(currentTime)}…`}
          aria-label="Video comment at current time"
          disabled={saving}
          className="min-h-11 w-full min-w-0 flex-1 rounded-md border bg-zinc-950 px-3 py-2 text-base outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:opacity-50 lg:min-h-8 lg:text-sm"
        />
        <Button type="submit" size="sm" className={cn(TOUCH, "w-full shrink-0 sm:w-auto")} disabled={!canAdd}>
          Add comment
        </Button>
      </form>

      {comments.length > 0 ? (
        <ul aria-label="Comments" className="divide-y divide-border rounded-md border">
          {comments.map((comment, index) => (
            <li key={`${comment.at}:${index}`} className="flex min-w-0 items-start gap-2 px-2 py-1.5">
              <button
                type="button"
                onClick={() => jump(comment.at)}
                aria-label={`Jump to ${formatStamp(comment.at)}`}
                className={cn(
                  TOUCH,
                  "inline-flex shrink-0 items-center rounded-md px-1 font-mono text-xs text-primary underline-offset-2 hover:underline",
                )}
              >
                {formatStamp(comment.at)}
              </button>
              <span className="min-w-0 flex-1 py-1 text-sm [overflow-wrap:anywhere]">{comment.text}</span>
              <Button
                type="button"
                variant="outline"
                size="sm"
                className={cn(TOUCH, "shrink-0")}
                aria-label={`Remove comment at ${formatStamp(comment.at)}`}
                disabled={saving}
                onClick={() => remove(index)}
              >
                Remove
              </Button>
            </li>
          ))}
        </ul>
      ) : (
        <Note>No comments yet. Pause the video where something should change, then add a comment.</Note>
      )}

      <div className="flex flex-wrap items-center gap-2">
        <span className="min-w-40 flex-1 text-xs text-muted-foreground">All comments are saved as one feedback brief.</span>
        <Button type="button" size="sm" className={cn(TOUCH, "shrink-0")} disabled={comments.length === 0 || saving} onClick={() => void save()}>
          {saving ? "Saving…" : saveLabel}
        </Button>
      </div>

      {notice && (
        <div
          role={notice.tone === "bad" ? "alert" : "status"}
          className={cn(
            "flex items-center gap-3 rounded-md border px-3 py-1 text-sm",
            notice.tone === "good" ? "border-emerald-500/40 bg-emerald-500/10" : "border-red-500/40 bg-red-500/10",
          )}
        >
          <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{notice.text}</span>
          <Button type="button" variant="ghost" size="sm" className={TOUCH} onClick={() => setNotice(null)}>
            Dismiss
          </Button>
        </div>
      )}

      {comments.length > 0 && !kept && (
        <p role="alert" className="rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-sm [overflow-wrap:anywhere]">
          No copy of these comments is being kept (browser storage is full or blocked, or you logged out in another tab). Save
          before you close the page.
        </p>
      )}
    </section>
  );
}
