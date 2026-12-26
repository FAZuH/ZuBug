// Text written by an agent that reads hostile content, cut into pieces so that
// no character can make the screen differ from what would be used.

export interface Piece {
  /** hidden: draws nothing, draws as something else or reorders; `text` is its code point. */
  kind: "text" | "hidden" | "foreign";
  text: string;
}

// Controls but newline and tab, format characters (bidi, zero width), spaces
// that are not the space, line separators, marks, unassigned and private code
// points, and the letters and symbols that draw blank.
const HIDDEN =
  /[^\P{Cc}\n\t]|[^\P{Zs} ]|[\p{Cf}\p{Cs}\p{Co}\p{Cn}\p{Zl}\p{Zp}\p{M}\p{Default_Ignorable_Code_Point}\u2800]/u;

// Marks and joiners belong to ordinary writing and emoji.
const WRITING = /[\p{M}\u200c\u200d]/u;

/**
 * `exact` is for text that will be used as written (a command, a path, a tool
 * name); without it the text is only read.
 */
export function pieces(value: string, exact: boolean): Piece[] {
  const out: Piece[] = [];
  for (const char of value) {
    const code = char.codePointAt(0) ?? 0;
    // foreign: not ASCII, so it may only look like the letter it seems to be.
    // A tab looks like a space in a block, so an exact text spells it out too.
    const hidden = (HIDDEN.test(char) || (exact && char === "\t")) && (exact || !WRITING.test(char));
    const kind = hidden ? "hidden" : exact && code > 0x7e ? "foreign" : "text";
    const last = out[out.length - 1];
    if (kind === "hidden") out.push({ kind, text: "U+" + code.toString(16).toUpperCase().padStart(4, "0") });
    else if (last && last.kind === kind) last.text += char;
    else out.push({ kind, text: char });
  }
  return out;
}

/** The same spelled-out text as a plain string, for labels and titles. */
export function visibleText(value: string, exact = false): string {
  return pieces(value, exact)
    .map((piece) => piece.text)
    .join("");
}
