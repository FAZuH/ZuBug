// What the review page says about a file that is attached, or that goes into the evidence zip.
import type { ReviewFile } from "./review";

/** The links under attachments/ that lead to `path`. */
export function attachedAs(files: ReviewFile[], path: string): string[] {
  return files
    .filter((f) => f.target === path)
    .map((f) => f.path)
    .sort((a, b) => a.localeCompare(b));
}

export function attachmentNote(files: ReviewFile[], path: string): string {
  const links = attachedAs(files, path);
  if (links.length === 0) return "";
  // A target the listing does not name is described by the link that leads to it.
  const entry = files.find((f) => f.path === path) ?? files.find((f) => f.path === links[0])!;
  const viewOnly = entry.kind === "text" && !entry.write;
  return `Attached as ${links.join(", ")}.` + (viewOnly ? " View only on this server." : "");
}

/** `zb evidence package` zips .scratch/evidence/ into .scratch/<slug>-evidence.zip. */
export function zipNote(files: ReviewFile[], path: string, slug: string): string {
  const zipped = path.startsWith(".scratch/evidence/") && files.some((f) => f.path === `.scratch/${slug}-evidence.zip`);
  return zipped ? "The evidence zip is built from this file. Saving it does not rebuild the zip." : "";
}
