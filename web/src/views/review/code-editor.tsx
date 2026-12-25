// The text editor. CodeMirror is large, so this file is only loaded when editing starts.
// The text comes from the target: CodeMirror draws it as text nodes, never as HTML.
import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { unifiedMergeView } from "@codemirror/merge";
import { Compartment, EditorState, Text } from "@codemirror/state";
import { EditorView, highlightSpecialChars, keymap } from "@codemirror/view";
import { useEffect, useRef } from "react";

import { toLf } from "@/lib/line-endings";

const theme = EditorView.theme(
  {
    "&": { backgroundColor: "#0c0c0e", border: "1px solid var(--border)", borderRadius: "6px" },
    "&.cm-focused": { outline: "2px solid var(--ring)" },
    ".cm-scroller": { fontFamily: "var(--font-mono)", lineHeight: "1.6" },
    ".cm-content": { caretColor: "var(--foreground)", minHeight: "12rem", padding: "8px 0" },
    ".cm-line": { overflowWrap: "anywhere" },
  },
  { dark: true },
);

export default function CodeEditor({
  initial,
  original,
  readOnly,
  onChange,
}: {
  /** Read once: give the editor a new key to replace its text. */
  initial: string;
  /** The server's text, to show the differences against. */
  original: string | null;
  readOnly: boolean;
  onChange: (text: string) => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const locked = useRef(new Compartment());
  const changed = useRef(onChange);
  changed.current = onChange;

  useEffect(() => {
    const editor = new EditorView({
      parent: host.current!,
      state: EditorState.create({
        doc: initial,
        extensions: [
          // Only "\n" breaks a line: a lone "\r" is a character of the file and stays one.
          EditorState.lineSeparator.of("\n"),
          EditorView.clipboardInputFilter.of(toLf),
          history(),
          keymap.of([...defaultKeymap, ...historyKeymap]),
          highlightSpecialChars(),
          EditorView.lineWrapping,
          EditorView.contentAttributes.of({ "aria-label": "File text" }),
          theme,
          locked.current.of([]),
          EditorView.updateListener.of((u) => u.docChanged && changed.current(u.state.sliceDoc())),
          original === null
            ? []
            : unifiedMergeView({
                original: Text.of(original.split("\n")),
                mergeControls: false,
                collapseUnchanged: { margin: 3, minSize: 6 },
              }),
        ],
      }),
    });
    view.current = editor;
    return () => editor.destroy();
  }, []);

  useEffect(() => {
    view.current?.dispatch({
      effects: locked.current.reconfigure([EditorState.readOnly.of(readOnly), EditorView.editable.of(!readOnly)]),
    });
  }, [readOnly]);

  return <div ref={host} className="review-editor min-w-0" />;
}
