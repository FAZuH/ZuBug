// The editor with its Save and Cancel: in place on a laptop, the whole screen on a phone.
import { lazy, Suspense, useEffect, useRef, useState } from "react";

import { LoadingRows } from "@/components/shared";
import { Button } from "@/components/ui/button";
import { isDirty, isEvidence } from "@/lib/edit-session";
import { Link } from "@/lib/router";
import { splitBom, toLf } from "@/lib/line-endings";
import { cn } from "@/lib/utils";
import { Note, RenderGuard, TOUCH } from "./documents";
import type { Editor, Editing } from "./use-editor";

const CodeEditor = lazy(() => import("./code-editor"));

const WARNING = "rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-sm [overflow-wrap:anywhere]";

function Warnings({ editing, notes }: { editing: Editing; notes: string[] }) {
  const { session, path } = editing;
  const theirs = toLf(splitBom(session.server.raw).body);
  return (
    <>
      {isEvidence(path) && (
        <p className={WARNING}>This is captured evidence. Editing it changes what was recorded as proof of a run.</p>
      )}
      {notes.map(
        (note) =>
          note && (
            <p key={note} className={WARNING}>
              {note}
            </p>
          ),
      )}
      {session.conflict && (
        <p role="alert" className={WARNING}>
          This file changed on the server since you started. Nothing was overwritten. Lines marked as removed are the
          server's, lines marked as added are yours. Edit your text, then save it over the server's version.
          {session.text === theirs && " Your text now matches the server's."}
        </p>
      )}
      {editing.problem && (
        <div
          role="alert"
          className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-sm"
        >
          <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
            Not saved. {editing.problem} Your text is still here.
          </span>
          {editing.findingUnassigned && (
            <Link
              to="/findings"
              className="shrink-0 text-primary underline-offset-2 hover:underline pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center"
            >
              My findings
            </Link>
          )}
        </div>
      )}
      {!editing.kept && (
        <p role="alert" className={WARNING}>
          No copy of your text is being kept (browser storage is full or blocked, or you logged out in another tab). Save
          before you close the page.
        </p>
      )}
    </>
  );
}

function Buttons({ editor, editing, className }: { editor: Editor; editing: Editing; className: string }) {
  const { session, saving } = editing;
  const dirty = isDirty(session);
  return (
    <div className={cn("flex flex-wrap items-center gap-2", className)}>
      <Button type="button" variant="outline" size="sm" className={TOUCH} disabled={saving} onClick={editor.cancel}>
        Cancel
      </Button>
      {session.conflict && (
        <Button type="button" variant="outline" size="sm" className={TOUCH} disabled={saving} onClick={editor.takeServer}>
          Use server version
        </Button>
      )}
      <span role="status" className="min-w-0 flex-1 text-xs text-muted-foreground">
        {saving ? "Saving…" : dirty ? "Unsaved changes" : "No changes"}
      </span>
      <Button type="button" size="sm" className={cn(TOUCH, "min-w-20")} disabled={!dirty || saving} onClick={() => void editor.save()}>
        {session.conflict ? "Save over server version" : "Save"}
      </Button>
    </div>
  );
}

function Text({ editor, editing }: { editor: Editor; editing: Editing }) {
  const { session } = editing;
  const theirs = session.conflict ? toLf(splitBom(session.server.raw).body) : null;
  return (
    <RenderGuard
      key={editing.revision}
      fallback={<Note>The editor could not be loaded. Any unsaved text is kept; reload the page and try again.</Note>}
    >
      <Suspense fallback={<LoadingRows count={3} />}>
        <CodeEditor initial={session.text} original={theirs} readOnly={editing.saving} onChange={editor.change} />
      </Suspense>
    </RenderGuard>
  );
}

/** What is left of the screen above an on-screen keyboard. */
function useVisibleBox() {
  const read = () => ({
    top: window.visualViewport?.offsetTop ?? 0,
    height: window.visualViewport?.height ?? window.innerHeight,
  });
  const [box, setBox] = useState(read);
  useEffect(() => {
    const update = () => setBox(read());
    const viewport = window.visualViewport ?? window;
    viewport.addEventListener("resize", update);
    viewport.addEventListener("scroll", update);
    return () => {
      viewport.removeEventListener("resize", update);
      viewport.removeEventListener("scroll", update);
    };
  }, []);
  return box;
}

type EditorProps = { editor: Editor; editing: Editing; notes: string[] };

export function InlineEditor({ editor, editing, notes }: EditorProps) {
  return (
    <div className="flex min-w-0 flex-col gap-3">
      <div className="sticky top-0 z-10 flex flex-col gap-2 bg-card py-2">
        <h2 className="font-mono text-xs [overflow-wrap:anywhere]">Editing {editing.path}</h2>
        <Buttons editor={editor} editing={editing} className="" />
      </div>
      <Warnings editing={editing} notes={notes} />
      <Text editor={editor} editing={editing} />
    </div>
  );
}

export function FullScreenEditor({ editor, editing, notes }: EditorProps) {
  const box = useVisibleBox();
  const dialog = useRef<HTMLDivElement>(null);
  // The page behind is hidden: a screen reader has to be taken along.
  useEffect(() => dialog.current?.focus(), []);
  return (
    <div ref={dialog} tabIndex={-1} role="dialog" aria-modal="true" aria-label={"Editing " + editing.path} className="fixed inset-x-0 z-50 flex flex-col bg-background" style={box}>
      <h2 className="max-h-16 shrink-0 overflow-y-auto border-b px-3 py-2 font-mono text-xs [overflow-wrap:anywhere]">
        Editing {editing.path}
      </h2>
      <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto overscroll-contain p-3">
        <Warnings editing={editing} notes={notes} />
        <Text editor={editor} editing={editing} />
      </div>
      <Buttons editor={editor} editing={editing} className="shrink-0 border-t px-3 py-2 pb-[max(0.5rem,env(safe-area-inset-bottom))]" />
    </div>
  );
}
