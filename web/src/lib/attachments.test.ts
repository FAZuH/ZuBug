import { describe, expect, test } from "bun:test";
import { attachedAs, attachmentNote, zipNote } from "./attachments";
import type { ReviewFile } from "./review";

const file = (path: string, over: Partial<ReviewFile> = {}): ReviewFile => ({
  path,
  size: 12,
  kind: "text",
  write: false,
  target: null,
  outside: false,
  ...over,
});

const link = (name: string, target: string) => file("attachments/" + name, { target });

describe("attachedAs", () => {
  test("names every link that leads to the file, in order", () => {
    const files = [link("z-copy.py", "poc.py"), link("poc.py", "poc.py"), link("other.txt", "other.txt")];
    expect(attachedAs(files, "poc.py")).toEqual(["attachments/poc.py", "attachments/z-copy.py"]);
  });

  test("is empty for a file nothing links to, and for a link that leads outside", () => {
    const files = [file("attachments/gone", { outside: true }), file("poc.py")];
    expect(attachedAs(files, "poc.py")).toEqual([]);
  });
});

describe("attachmentNote", () => {
  test("says nothing about a file that is not attached", () => {
    expect(attachmentNote([file("poc.py")], "poc.py")).toBe("");
  });

  test("says view only when the server does not let the attached text be saved", () => {
    const files = [link("poc.py", "poc.py"), file("poc.py")];
    expect(attachmentNote(files, "poc.py")).toBe("Attached as attachments/poc.py. View only on this server.");
  });

  test("leaves view only out when the server lets it be saved", () => {
    const files = [link("poc.py", "poc.py"), file("poc.py", { write: true })];
    expect(attachmentNote(files, "poc.py")).toBe("Attached as attachments/poc.py.");
  });

  test("reads the link's own entry when the target is not listed", () => {
    const files = [link("run.txt", "attachments/raw/run.txt")];
    expect(attachmentNote(files, "attachments/raw/run.txt")).toBe(
      "Attached as attachments/run.txt. View only on this server.",
    );
  });

  test("does not call a picture view only: no picture is ever edited", () => {
    const files = [link("shot.png", "shot.png"), file("shot.png", { kind: "image" })];
    expect(attachmentNote(files, "shot.png")).toBe("Attached as attachments/shot.png.");
  });
});

describe("zipNote", () => {
  const zip = file(".scratch/stored-xss-evidence.zip", { kind: "other" });

  test("says a file of the evidence folder is in the zip", () => {
    expect(zipNote([zip], ".scratch/evidence/run/response.txt", "stored-xss")).toBe(
      "The evidence zip is built from this file. Saving it does not rebuild the zip.",
    );
  });

  test.each([
    ["a file outside the evidence folder", "poc.py"],
    ["a folder that only starts like it", ".scratch/evidence-old/response.txt"],
    ["the zip itself", ".scratch/stored-xss-evidence.zip"],
  ])("says nothing about %s", (_, path) => {
    expect(zipNote([zip], path, "stored-xss")).toBe("");
  });

  test("says nothing while the finding has no zip of its own", () => {
    const other = file(".scratch/another-finding-evidence.zip", { kind: "other" });
    expect(zipNote([other], ".scratch/evidence/response.txt", "stored-xss")).toBe("");
  });
});
