// The editor works on "\n" text. The file keeps its own line endings and
// byte-order mark, line by line, so saving never rewrites a line the owner left alone.

interface Line {
  text: string;
  end: string;
}

export function splitBom(raw: string): { bom: string; body: string } {
  return raw.startsWith("\uFEFF") ? { bom: "\uFEFF", body: raw.slice(1) } : { bom: "", body: raw };
}

export function toLf(text: string): string {
  return text.replace(/\r\n/g, "\n");
}

function lines(raw: string): Line[] {
  const parts = raw.split(/(\r?\n)/);
  const out: Line[] = [];
  for (let i = 0; i < parts.length; i += 2) out.push({ text: parts[i], end: parts[i + 1] ?? "" });
  return out;
}

/** Above this many cells the middle of a file is matched by position instead. */
const MAX_CELLS = 4_000_000;

/** For each new line, the index of the old line it is, or -1. */
function match(old: Line[], next: string[]): number[] {
  const found = new Array<number>(next.length).fill(-1);
  let start = 0;
  while (start < old.length && start < next.length && old[start].text === next[start]) {
    found[start] = start;
    start++;
  }
  let oldEnd = old.length;
  let nextEnd = next.length;
  while (oldEnd > start && nextEnd > start && old[oldEnd - 1].text === next[nextEnd - 1]) found[--nextEnd] = --oldEnd;

  const rows = oldEnd - start;
  const cols = nextEnd - start;
  if (rows * cols > MAX_CELLS) {
    // Lines found exactly once on both sides, in order, anchor the match.
    const once = new Map<string, number>();
    for (let i = start; i < oldEnd; i++) once.set(old[i].text, once.has(old[i].text) ? -1 : i);
    let last = start - 1;
    for (let j = start; j < nextEnd; j++) {
      const i = once.get(next[j]) ?? -1;
      if (i > last) found[j] = last = i;
      else if (last + 1 < oldEnd && old[last + 1].text === next[j]) found[j] = ++last;
    }
    return found;
  }
  // Longest common subsequence.
  const width = cols + 1;
  const length = new Uint32Array((rows + 1) * width);
  for (let i = rows - 1; i >= 0; i--)
    for (let j = cols - 1; j >= 0; j--)
      length[i * width + j] =
        old[start + i].text === next[start + j]
          ? length[(i + 1) * width + j + 1] + 1
          : Math.max(length[(i + 1) * width + j], length[i * width + j + 1]);
  for (let i = 0, j = 0; i < rows && j < cols; ) {
    if (old[start + i].text === next[start + j]) found[start + j++] = start + i++;
    else if (length[(i + 1) * width + j] >= length[i * width + j + 1]) i++;
    else j++;
  }
  return found;
}

/** `edited` (with "\n") written with the line endings of `previous`, neither with a byte-order mark. */
export function applyEdit(previous: string, edited: string): string {
  const old = lines(previous);
  const next = edited.split("\n");
  const crlf = old.filter((l) => l.end === "\r\n").length;
  const usual = crlf * 2 > old.length - 1 ? "\r\n" : "\n";
  const found = match(old, next);
  const taken = new Set(found);
  // A line changed in place keeps the ending it had.
  let at = 0;
  return next
    .map((text, j) => {
      let i = found[j];
      if (i < 0 && at < old.length && !taken.has(at)) i = at;
      if (i >= 0) at = i + 1;
      if (j === next.length - 1) return text;
      return text + (old[i]?.end || usual);
    })
    .join("");
}
