// Review of one finding, and editing its text files. The laptop page is a grid of two
// columns: the editor takes a document's place and an Ask panel can join the right column.
import { useEffect, useRef, useState, type ReactNode } from "react";

import { ChevronLeftIcon, ChevronRightIcon } from "@/components/icons";
import { ErrorAlert, Eyebrow, LoadingRows, PAGE_TITLE_CLASS, SeverityBadge, findingStateClass } from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { Button, buttonVariants } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { enc, getJSON, s, type AnyObj } from "@/lib/api";
import { showsAsk, showsEvidenceZip, showsVideoFeedback, type Role } from "@/lib/accounts";
import { attachmentNote, zipNote } from "@/lib/attachments";
import { copyText } from "@/lib/clipboard";
import {
  MAX_TEXT_BYTES,
  fileGroups,
  openTarget,
  parseForm,
  queuePosition,
  reviewPath,
  shownDocument,
  sizeText,
  splitChecks,
  verdictTone,
  videoFiles,
  viewerKind,
  type FindingRef,
  type FormDoc,
  type ReviewFile,
} from "@/lib/review";
import { drafts } from "@/lib/drafts";
import { isDirty } from "@/lib/edit-session";
import {
  FINDING_UNASSIGNED_MESSAGE,
  getFiles,
  getQueue,
  getReview,
  isFindingUnavailableError,
  recordUrl,
  type Check,
  type Review,
} from "@/lib/review-api";
import { Link } from "@/lib/router";
import { useMedia } from "@/lib/use-media";
import { cn } from "@/lib/utils";
import {
  Download,
  FileViewer,
  ModeToggle,
  Note,
  Rendered,
  Source,
  TextBody,
  TOUCH,
  Video,
  useFileText,
  type Mode,
} from "./documents";
import { AskPanel } from "./ask-panel";
import { FullScreenEditor, InlineEditor } from "./editor-panel";
import { EvidenceZipPanel } from "./evidence-zip-panel";
import { useEditor, type Editor } from "./use-editor";
import { useLastGood } from "./use-last-good";
import { useLoad, type Load } from "./use-load";
import { VideoComments } from "./video-comments";

type Doc = "form" | "notes" | "file";
type Part = "form" | "notes" | "files" | "video" | "ask";

const PARTS: { id: Part; label: string }[] = [
  { id: "form", label: "Form" },
  { id: "notes", label: "Notes" },
  { id: "files", label: "Files" },
  { id: "video", label: "Video" },
  { id: "ask", label: "Ask" },
];

const LINK_BUTTON =
  "inline-flex min-h-11 min-w-11 items-center justify-center gap-1 rounded-md border px-3 text-sm lg:min-h-8 lg:min-w-0";

// ------- copying -------

type Copy = (id: string, text: string) => void;

function useCopy() {
  const [copied, setCopied] = useState("");
  const [manual, setManual] = useState<string | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const copy: Copy = (id, text) => {
    void copyText(text).then((ok) => {
      if (!ok) return setManual(text);
      setCopied(id);
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setCopied(""), 2000);
    });
  };
  return { copied, copy, manual, closeManual: () => setManual(null) };
}

function ManualCopy({ text, onClose }: { text: string | null; onClose: () => void }) {
  return (
    <Dialog open={text !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Copy by hand</DialogTitle>
          <DialogDescription>The browser did not allow copying. Select the text and copy it.</DialogDescription>
        </DialogHeader>
        <textarea
          readOnly
          value={text ?? ""}
          aria-label="Text to copy"
          onFocus={(e) => e.target.select()}
          className="h-48 w-full min-w-0 rounded-md border bg-zinc-950 p-2 font-mono text-base"
        />
      </DialogContent>
    </Dialog>
  );
}

function CopyBodyButton({ form, copied, copy, className }: { form: FormDoc | null; copied: string; copy: Copy; className?: string }) {
  return (
    <Button type="button" size="sm" className={cn(TOUCH, className)} disabled={!form?.body} onClick={() => form && copy("body", form.body)}>
      {copied === "body" ? "Copied" : "Copy form body"}
    </Button>
  );
}

function Fields({ form, copied, copy }: { form: FormDoc; copied: string; copy: Copy }) {
  if (form.frontMatter === "missing") return <Note>FORM.md has no front matter, so there are no fields to copy.</Note>;
  if (form.frontMatter === "unclosed")
    return <Note>The front matter of FORM.md is not closed: fields and form body cannot be told apart. See the source.</Note>;
  return (
    <dl aria-label="Form fields" className="divide-y divide-border rounded-md border">
      {form.fields.map(({ key, value }) => (
        <div key={key} className="flex items-center gap-3 px-3 py-1.5">
          <div className="min-w-0 flex-1">
            <dt className="font-mono text-[11px] uppercase tracking-[0.12em] text-muted-foreground [overflow-wrap:anywhere]">{key}</dt>
            <dd className="text-sm [overflow-wrap:anywhere]">{value || <span className="text-muted-foreground">empty</span>}</dd>
          </div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className={cn(TOUCH, "min-w-16 shrink-0")}
            aria-label={"Copy " + key}
            disabled={!value}
            onClick={() => copy("field:" + key, value)}
          >
            {copied === "field:" + key ? "Copied" : "Copy"}
          </Button>
        </div>
      ))}
    </dl>
  );
}

// ------- header -------

function Verdicts({ review }: { review: Load<Review | null> }) {
  if (review.status !== "ok" || !review.data) return null;
  if (review.data.verdicts.length === 0) return <Badge variant="outline" className="text-muted-foreground">No review verdicts yet</Badge>;
  return review.data.verdicts.map((v, i) => {
    const tone = verdictTone(v.result);
    return (
      <Badge
        key={i}
        variant="outline"
        title={v.at || undefined}
        className={cn(
          "max-w-full shrink font-mono text-[11px] whitespace-normal [overflow-wrap:anywhere]",
          tone === "good" && "border-emerald-500/40 bg-emerald-500/15 text-emerald-300",
          tone === "bad" && "border-red-500/40 bg-red-500/15 text-red-300",
        )}
      >
        <span className="min-w-0">
          {v.name} {v.result}
        </span>
        {v.at && <span className="shrink-0 whitespace-nowrap text-muted-foreground">{v.at.slice(0, 10)}</span>}
      </Badge>
    );
  });
}

function Warnings({ review, retry, open }: { review: Load<Review | null>; retry: () => void; open: boolean }) {
  if (review.status === "loading") return <Note>Loading verdicts and checks…</Note>;
  if (review.status === "error")
    return (
      <div className="flex flex-wrap items-center gap-2">
        <Note>Couldn't load verdicts and checks.</Note>
        <Button type="button" variant="outline" size="sm" className={TOUCH} onClick={retry}>
          Retry
        </Button>
      </div>
    );
  if (!review.data) return <Note>Review verdicts and checks are not available on this server.</Note>;
  const { failed, warnings, explained, evidence } = splitChecks(review.data.checks);
  return (
    <>
      {failed.map((c, i) => (
        <p key={i} role="alert" className="rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-sm [overflow-wrap:anywhere]">
          The checks could not run: {c.message}
        </p>
      ))}
      {evidence.length > 0 && (
        <ul
          aria-label="Evidence warnings"
          className="flex flex-col gap-1 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-sm"
        >
          {evidence.map((c, i) => (
            <li key={i} className="whitespace-pre-wrap [overflow-wrap:anywhere] first-letter:uppercase">
              {c.message}
            </li>
          ))}
        </ul>
      )}
      {warnings.length > 0 && (
        <details open={open} className="rounded-md border border-amber-500/40 bg-amber-500/10 px-3 text-sm">
          <summary className={SUMMARY}>
            {warnings.length} {warnings.length === 1 ? "warning" : "warnings"} from the checks
          </summary>
          <CheckList checks={warnings} codeClass="text-amber-300" />
        </details>
      )}
      {failed.length === 0 && warnings.length === 0 && evidence.length === 0 && (
        <Note>The checks found nothing to warn about.</Note>
      )}
      {explained.length > 0 && (
        <details className="rounded-md border px-3 text-sm text-muted-foreground">
          <summary className={SUMMARY}>
            {explained.length} check {explained.length === 1 ? "result" : "results"} already explained
          </summary>
          <CheckList checks={explained} />
        </details>
      )}
    </>
  );
}

const SUMMARY = "flex min-h-11 cursor-pointer items-center lg:min-h-9";

function CheckList({ checks, codeClass }: { checks: Check[]; codeClass?: string }) {
  return (
    <ul className="flex flex-col gap-1.5 pb-2">
      {checks.map((c, i) => (
        <li key={i} className="whitespace-pre-wrap [overflow-wrap:anywhere]">
          <span className={cn("font-mono text-xs", codeClass)}>{c.code}</span> {c.message}
        </li>
      ))}
    </ul>
  );
}

function Queue({ finding }: { finding: FindingRef }) {
  const [queue] = useLoad("queue", getQueue);
  if (queue.status === "loading") return null;
  if (queue.status === "error" || !queue.data) return <span className="text-xs text-muted-foreground">Queue not available</span>;
  const at = queuePosition(queue.data, finding);
  const step = (to: FindingRef | null, label: string, children: ReactNode) =>
    to ? (
      <Link to={reviewPath(to.platform, to.handle, to.slug)} aria-label={label} className={cn(LINK_BUTTON, "hover:bg-accent")}>
        {children}
      </Link>
    ) : (
      <span aria-label={label} aria-disabled="true" role="link" className={cn(LINK_BUTTON, "opacity-40")}>
        {children}
      </span>
    );
  return (
    <nav aria-label="Review queue" className="flex items-center gap-2">
      {step(at.previous, "Previous finding", (
        <>
          <ChevronLeftIcon className="size-3.5" />
          <span className="hidden sm:inline">Previous</span>
        </>
      ))}
      <span className="text-xs text-muted-foreground tabular-nums">
        {at.index >= 0 ? `${at.index + 1} of ${at.total} ready` : `${at.total} ready, not this one`}
      </span>
      {step(at.next, "Next finding", (
        <>
          <span className="hidden sm:inline">Next</span>
          <ChevronRightIcon className="size-3.5" />
        </>
      ))}
    </nav>
  );
}

// ------- files and video -------

function FileList({ files, onOpen, openPath }: { files: ReviewFile[]; onOpen: (f: ReviewFile) => void; openPath?: string }) {
  if (files.length === 0) return <Note>This finding has no files.</Note>;
  const groups = fileGroups(files);
  const row = (f: ReviewFile) => {
    const target = openTarget(f, files);
    const name = (
      <span className="min-w-0 flex-1 font-mono text-xs [overflow-wrap:anywhere]">
        {f.path}
        {!f.outside && f.target && <span className="text-muted-foreground"> → {f.target}</span>}
      </span>
    );
    return (
      <li key={f.path}>
        {target ? (
          <button
            type="button"
            onClick={() => onOpen(target)}
            aria-current={openPath === target.path ? "true" : undefined}
            className="flex min-h-11 w-full items-center gap-3 rounded-md px-2 py-1.5 text-left hover:bg-accent aria-[current]:bg-accent lg:min-h-8"
          >
            {name}
            <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
              {sizeText(target.size)}
              {viewerKind(target) === "download" && " · download"}
            </span>
          </button>
        ) : (
          <div className="flex min-h-11 items-center gap-3 px-2 py-1.5 lg:min-h-8">
            {name}
            <span className="max-w-32 text-right text-xs text-amber-300">outside the finding or missing</span>
          </div>
        )}
      </li>
    );
  };
  return (
    <div className="flex flex-col gap-4">
      {[
        ["Attachments", groups.attachments],
        ["Files", groups.files],
      ].map(([label, list]) => {
        const rows = list as ReviewFile[];
        return (
          rows.length > 0 && (
            <section key={label as string} aria-label={label as string} className="flex flex-col gap-1">
              <Eyebrow>{label as string}</Eyebrow>
              <ul className="divide-y divide-border">{rows.map(row)}</ul>
            </section>
          )
        );
      })}
    </div>
  );
}

function Videos({
  finding,
  files,
  onSaved,
  allowFeedback,
}: {
  finding: FindingRef;
  files: ReviewFile[];
  onSaved: () => void;
  allowFeedback: boolean;
}) {
  const videos = videoFiles(files);
  const [chosen, setChosen] = useState(0);
  const videoRef = useRef<HTMLVideoElement>(null);
  const [currentTime, setCurrentTime] = useState(0);
  if (videos.length === 0) return <Note>This finding has no video.</Note>;
  const file = videos[chosen] ?? videos[0];
  const key = finding.platform + "/" + finding.handle + "/" + finding.slug;
  return (
    <div className="flex flex-col gap-3">
      {videos.length > 1 && (
        <div className="flex flex-wrap gap-1" role="group" aria-label="Which video">
          {videos.map((v, i) => (
            <Button
              key={v.path}
              type="button"
              size="sm"
              variant={v === file ? "secondary" : "ghost"}
              className={TOUCH}
              aria-pressed={v === file}
              onClick={() => {
                setChosen(i);
                setCurrentTime(0);
              }}
            >
              {v.path}
            </Button>
          ))}
        </div>
      )}
      <Video key={file.path} finding={finding} file={file} videoRef={videoRef} onTime={setCurrentTime} />
      {allowFeedback && (
        <VideoComments key={key} finding={finding} videoRef={videoRef} currentTime={currentTime} onSaved={onSaved} />
      )}
    </div>
  );
}

function Panel({ label, children, className }: { label: string; children: ReactNode; className?: string }) {
  return (
    <Card role="region" aria-label={label} className={cn("min-w-0 gap-3 p-3 shadow-none lg:p-4", className)}>
      {children}
    </Card>
  );
}

// ------- editing -------

/** The server says which files may be written; the web keeps no list of its own. */
function editable(files: ReviewFile[] | null, path: string): boolean {
  const entry = files?.find((f) => f.path === path);
  const file = entry && openTarget(entry, files!);
  return !!file && file.write && !file.outside && file.kind === "text" && file.size <= MAX_TEXT_BYTES;
}

/** The text file the Ask panel may name: the open file when it is a readable text file. */
function askablePath(files: ReviewFile[] | null, path: string): string {
  if (!files || !path) return "";
  const entry = files.find((f) => f.path === path);
  const file = entry && openTarget(entry, files);
  return file && !file.outside && file.kind === "text" && file.size <= MAX_TEXT_BYTES ? file.path : "";
}

function EditButton({ editor, path, label = "Edit", className }: { editor: Editor; path: string; label?: string; className?: string }) {
  return (
    <Button
      type="button"
      variant="outline"
      size="sm"
      className={cn(TOUCH, className)}
      aria-label={label + " " + path}
      disabled={editor.opening === path}
      onClick={() => void editor.start(path)}
    >
      {label}
    </Button>
  );
}

function EditNotices({ editor, finding, files, copy }: { editor: Editor; finding: FindingRef; files: ReviewFile[] | null; copy: Copy }) {
  const unsaved = drafts.paths(finding).filter((path) => path !== editor.editing?.path);
  const { notice } = editor;
  return (
    <>
      {notice && (
        <div
          role={notice.tone === "bad" ? "alert" : "status"}
          className={cn(
            "flex flex-wrap items-center gap-x-3 gap-y-1 rounded-md border px-3 py-1 text-sm",
            notice.tone === "good" ? "border-emerald-500/40 bg-emerald-500/10" : "border-amber-500/40 bg-amber-500/10",
          )}
        >
          <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{notice.text}</span>
          {notice.findingUnassigned && (
            <Link
              to="/findings"
              className="shrink-0 text-primary underline-offset-2 hover:underline pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center"
            >
              My findings
            </Link>
          )}
          <Button type="button" variant="ghost" size="sm" className={TOUCH} onClick={editor.dismissNotice}>
            Dismiss
          </Button>
        </div>
      )}
      {unsaved.map((path) => (
        <div key={path} className="flex flex-wrap items-center gap-2 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-sm">
          <span className="min-w-40 flex-1 [overflow-wrap:anywhere]">
            Unsaved text for {path} is {drafts.lasting(finding, path) ? "kept in this browser." : "held only until this page is closed."}
          </span>
          {files && editable(files, path) ? (
            <EditButton editor={editor} path={path} label="Continue editing" />
          ) : (
            files && (
              <Button type="button" variant="outline" size="sm" className={TOUCH} onClick={() => copy("draft", drafts.get(finding, path)?.text ?? "")}>
                Copy text
              </Button>
            )
          )}
          <Button type="button" variant="ghost" size="sm" className={TOUCH} onClick={() => editor.discardDraft(path)}>
            Discard
          </Button>
        </div>
      ))}
    </>
  );
}

// ------- the page -------

export function ReviewView({ platform, handle, slug, role }: FindingRef & { role: Role }) {
  const finding = { platform, handle, slug };
  const parts = PARTS.filter((p) => showsAsk(role) || p.id !== "ask");
  const wide = useMedia("(min-width: 1024px)");
  const [doc, setDoc] = useState<Doc>("form");
  const [part, setPart] = useState<Part>("form");
  const [lastDocPart, setLastDocPart] = useState<Exclude<Part, "ask">>("form");
  const [opened, setOpened] = useState<ReviewFile | null>(null);
  const [mode, setMode] = useState<Mode>("rendered");
  const { copied, copy, manual, closeManual } = useCopy();
  const documentRef = useRef<HTMLDivElement>(null);

  const key = platform + "/" + handle + "/" + slug;
  const [record, retryRecord] = useLoad(key, (signal) => getJSON(recordUrl(finding), signal));
  const [files, retryFiles] = useLoad(key, (signal) => getFiles(finding, signal));
  const listing = useLastGood(key, files);
  const [review, retryReview] = useLoad(key, (signal) => getReview(finding, signal));

  const list = listing?.files ?? null;
  const formDoc = shownDocument(list ?? [], "FORM.md");
  const notesDoc = shownDocument(list ?? [], "NOTES.md");
  const [formLoad, retryForm] = useFileText(finding, formDoc.kind === "text" ? "FORM.md" : null);
  const [notesLoad, retryNotes] = useFileText(finding, notesDoc.kind === "text" ? "NOTES.md" : null);
  const formText = formLoad.status === "ok" ? formLoad.data : null;
  const form = formText === null ? null : parseForm(formText);

  const detail: AnyObj = record.status === "ok" ? record.data : {};
  const title = s(detail.title) || slug;
  useEffect(() => {
    document.title = `Review: ${title} · zb web`;
  }, [title]);

  const norm = (detail.severity_normalized ?? {}) as AnyObj;

  const filesGate = (children: (files: ReviewFile[]) => ReactNode) => {
    if (files.status === "loading") return listing ? children(listing.files) : <LoadingRows count={3} />;
    if (files.status === "error")
      return (
        <ErrorAlert title="Couldn't load the files of this finding." onRetry={retryFiles}>
          <p>Try again in a moment.</p>
        </ErrorAlert>
      );
    if (!files.data)
      return <Note>This server cannot show the files of this finding. It may be older than this page: update it, then reload.</Note>;
    return children(files.data.files);
  };

  const formBody = () =>
    filesGate(() =>
      formDoc.kind === "download" ? (
        <Download finding={finding} file={formDoc.file} />
      ) : formDoc.kind === "text" ? (
        <TextBody load={formLoad} retry={retryForm}>
          {(text) => (
            <div className="flex min-w-0 flex-col gap-3">
              {form && <Fields form={form} copied={copied} copy={copy} />}
              {mode === "rendered" && form?.frontMatter !== "unclosed" ? <Rendered text={form?.body ?? ""} /> : <Source text={text} />}
            </div>
          )}
        </TextBody>
      ) : (
        <Note>This finding has no FORM.md yet.</Note>
      ),
    );

  const notesBody = () =>
    filesGate(() =>
      notesDoc.kind === "download" ? (
        <Download finding={finding} file={notesDoc.file} />
      ) : notesDoc.kind === "text" ? (
        <TextBody load={notesLoad} retry={retryNotes}>
          {(text) => (mode === "rendered" ? <Rendered text={text} /> : <Source text={text} />)}
        </TextBody>
      ) : (
        <Note>This finding has no NOTES.md.</Note>
      ),
    );

  const openedBody = () =>
    opened && (
      <>
        <h2 className="font-mono text-xs [overflow-wrap:anywhere]">{opened.path}</h2>
        {list && attachmentNote(list, opened.path) && <Note>{attachmentNote(list, opened.path)}</Note>}
        <FileViewer key={opened.path + ":" + version} finding={finding} file={opened} mode={mode} />
      </>
    );

  const showsMarkdown = (d: Doc | Part) =>
    (d === "form" && formDoc.kind === "text") ||
    (d === "notes" && notesDoc.kind === "text") ||
    ((d === "file" || d === "files") && !!opened && viewerKind(opened) === "markdown");

  // A save can change what the checks say: load the file, the fields and the checks again.
  const [version, setVersion] = useState(0);
  const editor = useEditor(
    finding,
    () => {
      setVersion((v) => v + 1);
      retryFiles();
      retryForm();
      retryNotes();
      retryReview();
    },
    role === "reviewer",
  );
  const { editing } = editor;
  const scrolled = useRef(0);
  useEffect(() => {
    if (wide) return;
    if (editing) scrolled.current = scrolled.current || window.scrollY;
    else if (scrolled.current) {
      window.scrollTo(0, scrolled.current);
      scrolled.current = 0;
    }
  }, [wide, !!editing]);

  const docPath = (d: Doc | Part) => (d === "form" ? "FORM.md" : d === "notes" ? "NOTES.md" : (opened?.path ?? ""));

  const rawOpenPath = editing ? editing.path : wide ? docPath(doc) : part === "ask" ? docPath(lastDocPart) : docPath(part);
  const askOpenPath = askablePath(list, rawOpenPath);
  const unsavedAsk = drafts.paths(finding).length > 0 || (editing ? isDirty(editing.session) : false);

  const editNotes = editing && list ? [attachmentNote(list, editing.path), zipNote(list, editing.path, slug)] : [];

  const open = (file: ReviewFile) => {
    if (editing) {
      if (!editor.mayLeave()) return;
      editor.close();
    }
    setOpened(file);
    setDoc("file");
    if (wide) requestAnimationFrame(() => documentRef.current?.scrollIntoView({ block: "nearest" }));
    else window.scrollTo(0, 0);
  };

  const header = (
    <header className="flex min-w-0 flex-col gap-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Link
          to={`/findings/${enc(platform)}/${enc(handle)}/${enc(slug)}`}
          className="inline-flex min-h-11 items-center gap-1 text-sm text-muted-foreground hover:text-foreground lg:min-h-8"
        >
          <ChevronLeftIcon className="size-3.5" /> Finding
        </Link>
        {record.status !== "error" && <Queue finding={finding} />}
      </div>
      <h1 tabIndex={-1} data-view-title className={PAGE_TITLE_CLASS}>
        {title}
      </h1>
      {record.status === "ok" && (
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <SeverityBadge
            label={s(norm.label) || s(detail.severity_raw) || "-"}
            bucket={s(norm.bucket) || "unknown"}
            score={typeof norm.score === "number" ? norm.score.toFixed(1) : undefined}
          />
          <Badge variant="outline" className={cn("max-w-full shrink font-mono text-[11px] whitespace-normal [overflow-wrap:anywhere]", findingStateClass(s(detail.state)))}>
            {s(detail.state) || "-"}
          </Badge>
          <Verdicts review={review} />
        </div>
      )}
      {record.status === "ok" && <Warnings key={String(wide)} review={review} retry={retryReview} open={wide} />}
    </header>
  );

  if (record.status === "error") {
    const unassigned = role === "reviewer" && isFindingUnavailableError(record.error);
    return (
      <div className="flex flex-col gap-4">
        {header}
        {unassigned ? (
          <div className="flex flex-col items-start gap-3">
            <p role="alert" className="text-sm text-muted-foreground">
              {FINDING_UNASSIGNED_MESSAGE}
            </p>
            <Link to="/findings" className={cn(buttonVariants({ variant: "outline", size: "sm" }), "pointer-coarse:min-h-11")}>
              My findings
            </Link>
          </div>
        ) : (
          <ErrorAlert title="Couldn't load this finding." onRetry={retryRecord}>
            <p>It may not exist under that address.</p>
          </ErrorAlert>
        )}
      </div>
    );
  }

  return (
    <>
    {!wide && editing && <FullScreenEditor editor={editor} editing={editing} notes={editNotes} />}
    <div className={cn("flex min-w-0 flex-col gap-4", !wide && "pb-32", !wide && editing && "hidden")}>
      {header}
      <EditNotices editor={editor} finding={finding} files={list} copy={copy} />

      {wide ? (
        <div className="grid grid-cols-[minmax(0,1fr)_360px] items-start gap-4">
          <div ref={documentRef} className="flex min-w-0 flex-col gap-4">
            <Panel label="Documents" className={editing ? "overflow-visible" : undefined}>
              {editing ? (
                <InlineEditor editor={editor} editing={editing} notes={editNotes} />
              ) : (
              <>
              <div className="flex flex-wrap items-center gap-2">
                <div className="flex min-w-0 flex-wrap gap-1" role="group" aria-label="Document">
                  {(["form", "notes", ...(opened ? (["file"] as const) : [])] as Doc[]).map((d) => (
                    <Button key={d} type="button" size="sm" variant={doc === d ? "secondary" : "ghost"} aria-pressed={doc === d} className="max-w-60" onClick={() => setDoc(d)}>
                      <span className="truncate">{d === "form" ? "FORM.md" : d === "notes" ? "NOTES.md" : opened?.path.split("/").pop()}</span>
                    </Button>
                  ))}
                </div>
                <div className="ml-auto flex flex-wrap items-center gap-2">
                  {showsMarkdown(doc) && <ModeToggle mode={mode} onMode={setMode} />}
                  {editable(list, docPath(doc)) && <EditButton editor={editor} path={docPath(doc)} />}
                  <CopyBodyButton form={form} copied={copied} copy={copy} />
                </div>
              </div>
              {doc === "form" ? formBody() : doc === "notes" ? notesBody() : openedBody()}
              </>
              )}
            </Panel>
            <Panel label="Video">
              <Eyebrow>PoC video</Eyebrow>
              {filesGate((all) => (
                <Videos
                  finding={finding}
                  files={all}
                  onSaved={retryFiles}
                  allowFeedback={showsVideoFeedback(role)}
                />
              ))}
            </Panel>
          </div>
          <aside className="flex min-w-0 flex-col gap-4">
            {showsAsk(role) && (
              <Panel label="Ask">
                <AskPanel finding={finding} openPath={askOpenPath} unsaved={unsavedAsk} files={list} editor={editor} />
              </Panel>
            )}
            <Panel label="Files and attachments">
              {listing?.evidenceZip && showsEvidenceZip(role) && (
                <EvidenceZipPanel finding={finding} zip={listing.evidenceZip} onRebuilt={retryFiles} />
              )}
              {filesGate((all) => (
                <FileList files={all} onOpen={open} openPath={doc === "file" ? opened?.path : undefined} />
              ))}
            </Panel>
          </aside>
        </div>
      ) : (
        <>
          <Panel label={PARTS.find((p) => p.id === part)!.label}>
            {showsMarkdown(part) && <ModeToggle mode={mode} onMode={setMode} />}
            {part === "files" && listing?.evidenceZip && showsEvidenceZip(role) && (
              <EvidenceZipPanel finding={finding} zip={listing.evidenceZip} onRebuilt={retryFiles} />
            )}
            {part === "form" && formBody()}
            {part === "notes" && notesBody()}
            {part === "video" &&
              filesGate((all) => (
                <Videos
                  finding={finding}
                  files={all}
                  onSaved={retryFiles}
                  allowFeedback={showsVideoFeedback(role)}
                />
              ))}
            {part === "files" &&
              (opened ? (
                <>
                  <div className="flex justify-between gap-2">
                    <Button type="button" variant="outline" size="sm" className={cn(TOUCH, "w-fit")} onClick={() => setOpened(null)}>
                      <ChevronLeftIcon className="size-3.5" /> All files
                    </Button>
                    {editable(list, opened.path) && <EditButton editor={editor} path={opened.path} />}
                  </div>
                  {openedBody()}
                </>
              ) : (
                filesGate((all) => <FileList files={all} onOpen={open} />)
              ))}
            {part === "ask" && showsAsk(role) && (
              <AskPanel finding={finding} openPath={askOpenPath} unsaved={unsavedAsk} files={list} editor={editor} />
            )}
          </Panel>
          <div className="fixed inset-x-0 bottom-0 z-40 border-t bg-background pb-[env(safe-area-inset-bottom)]">
            {((part === "form" && form) || (part === "notes" && editable(list, "NOTES.md"))) && (
              <div className="flex gap-2 border-b px-3 py-2">
                {editable(list, docPath(part)) && <EditButton editor={editor} path={docPath(part)} className="min-w-20" />}
                {part === "form" && <CopyBodyButton form={form} copied={copied} copy={copy} className="flex-1" />}
              </div>
            )}
            <nav aria-label="Parts" className="flex">
              {parts.map((p) => (
                <button
                  key={p.id}
                  type="button"
                  aria-current={part === p.id ? "page" : undefined}
                  onClick={() => {
                    if (p.id !== "ask") setLastDocPart(p.id);
                    setPart(p.id);
                    window.scrollTo(0, 0);
                  }}
                  className="min-h-13 flex-1 border-t-2 border-transparent text-sm text-muted-foreground aria-[current]:border-primary aria-[current]:text-foreground"
                >
                  {p.label}
                </button>
              ))}
            </nav>
          </div>
        </>
      )}
      <p role="status" className="sr-only">
        {copied ? "Copied" : ""}
      </p>
      <ManualCopy text={manual} onClose={closeManual} />
    </div>
    </>
  );
}
