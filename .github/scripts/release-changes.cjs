#!/usr/bin/env node
"use strict";
// Decide whether a change is release-generated only. A generated-only change
// touches nothing but the files the release workflow writes: CHANGELOG.md,
// manifest.json (version-only), version.json (deletion), paths listed in
// .github/version-files whose marker-line version token is the only diff, and
// for Rust workspaces Cargo.toml's workspace version with the matching
// workspace package versions in the changed Cargo.lock files.
//
//   node .github/scripts/release-changes.cjs --base <rev> --head <rev>
//   node .github/scripts/release-changes.cjs --base <rev> --head <rev> --github-output "$GITHUB_OUTPUT"
//
// The diff is merge-base(base, head)..head for pull requests, or
// base..head with --direct for pushes. Any missing ref, merge-base error,
// diff error, mode-only edit, or unrecognised path reports
// generated_only=false (fail closed).

const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

// In a synced project both scripts sit in .github/scripts/; in the template
// repository itself version-files.cjs lives in the common module.
function loadVersionFiles() {
  for (const candidate of ["./version-files.cjs", "../../../../common/shared/.github/scripts/version-files.cjs"]) {
    try {
      return require(candidate);
    } catch (err) {
      if (err.code !== "MODULE_NOT_FOUND") throw err;
    }
  }
  throw new Error("version-files.cjs not found");
}

const { parseList, rewriteLine } = loadVersionFiles();

const DEFAULT_LIST = ".github/version-files";
const SENTINEL_VERSION = "0.0.0";

const USAGE = `usage: release-changes.cjs --base <rev> --head <rev> [--direct] [--root <dir>] [--github-output <file>]

  --base <rev>           base commit (merge-base is taken with head by default)
  --head <rev>           head commit
  --direct               diff base..head directly instead of the merge base
  --root <dir>           repository root (default: cwd)
  --github-output <file> append generated_only=true|false to the file
  -h, --help             show this help`;

class UsageError extends Error {}

function parseArgs(argv) {
  const opts = { base: null, head: null, root: ".", githubOutput: null, direct: false, help: false };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    switch (arg) {
      case "--base":
        if (i + 1 >= argv.length) throw new UsageError("--base needs a value");
        opts.base = argv[++i];
        break;
      case "--head":
        if (i + 1 >= argv.length) throw new UsageError("--head needs a value");
        opts.head = argv[++i];
        break;
      case "--direct":
        opts.direct = true;
        break;
      case "--root":
        if (i + 1 >= argv.length) throw new UsageError("--root needs a value");
        opts.root = argv[++i];
        break;
      case "--github-output":
        if (i + 1 >= argv.length) throw new UsageError("--github-output needs a value");
        opts.githubOutput = argv[++i];
        break;
      case "-h":
      case "--help":
        opts.help = true;
        break;
      default:
        throw new UsageError(`unknown argument: ${arg}`);
    }
  }
  if (!opts.help && (opts.base === null || opts.head === null)) {
    throw new UsageError("--base and --head are required");
  }
  return opts;
}

function git(root, args) {
  const result = spawnSync("git", ["-C", root, ...args], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  return result;
}

function revExists(root, rev) {
  if (!rev) return false;
  // A rev starting with "-" is not a commit name here.
  if (rev.startsWith("-")) return false;
  return git(root, ["rev-parse", "--verify", "--quiet", `${rev}^{commit}`]).status === 0;
}

function mergeBase(root, base, head) {
  const result = git(root, ["merge-base", base, head]);
  if (result.status !== 0) return null;
  return result.stdout.trim() || null;
}

function changedEntries(root, from, to) {
  const result = git(root, ["diff", "--raw", "-z", "--no-renames", from, to]);
  if (result.status !== 0) return null;
  const parts = result.stdout.split("\0");
  if (parts.length && parts[parts.length - 1] === "") parts.pop();
  if (parts.length % 2 !== 0) return null;
  const entries = [];
  for (let i = 0; i < parts.length; i += 2) {
    const header = parts[i];
    const file = parts[i + 1];
    if (!header.startsWith(":") || file === undefined || file === "") return null;
    const fields = header.slice(1).split(" ");
    if (fields.length < 5) return null;
    const [oldMode, newMode, , , status] = fields;
    if (!status) return null;
    entries.push({ status: status.charAt(0), path: file, oldMode, newMode });
  }
  return entries;
}

function showFile(root, rev, rel) {
  const result = git(root, ["show", `${rev}:${rel}`]);
  if (result.status !== 0) return null;
  return result.stdout;
}

function versionFilesAt(root, rev) {
  const content = showFile(root, rev, DEFAULT_LIST);
  if (content === null) return new Set();
  return new Set(parseList(content));
}

function normalizeMarkerLines(content) {
  const lines = [];
  for (const line of content.split("\n")) {
    try {
      lines.push(rewriteLine(line, SENTINEL_VERSION).line);
    } catch (err) {
      return null;
    }
  }
  return lines.join("\n");
}

function manifestOnlyVersion(root, from, to) {
  const before = showFile(root, from, "manifest.json");
  const after = showFile(root, to, "manifest.json");
  if (before === null || after === null) return false;
  let oldObj;
  let newObj;
  try {
    oldObj = JSON.parse(before);
    newObj = JSON.parse(after);
  } catch (err) {
    return false;
  }
  if (!oldObj || typeof oldObj !== "object" || Array.isArray(oldObj)) return false;
  if (!newObj || typeof newObj !== "object" || Array.isArray(newObj)) return false;
  if (!Object.prototype.hasOwnProperty.call(oldObj, "version")) return false;
  if (!Object.prototype.hasOwnProperty.call(newObj, "version")) return false;
  const oldRest = { ...oldObj };
  const newRest = { ...newObj };
  delete oldRest.version;
  delete newRest.version;
  return JSON.stringify(oldRest) === JSON.stringify(newRest);
}

function versionFileTokenOnly(root, from, to, rel) {
  const before = showFile(root, from, rel);
  const after = showFile(root, to, rel);
  if (before === null || after === null) return false;
  const oldNorm = normalizeMarkerLines(before);
  const newNorm = normalizeMarkerLines(after);
  if (oldNorm === null || newNorm === null) return false;
  return oldNorm === newNorm;
}

function tomlSection(text, name) {
  const lines = text.split("\n");
  const out = [];
  let active = false;
  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed.startsWith("[")) {
      active = trimmed.replace(/\s*#.*$/, "") === `[${name}]`;
      continue;
    }
    if (active) out.push(line);
  }
  return out.join("\n");
}

function cargoWorkspaceVersion(text) {
  const lines = text.split("\n");
  const normalized = [];
  let inWorkspacePackage = false;
  let version = null;
  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed.startsWith("[")) {
      inWorkspacePackage = trimmed.replace(/\s*#.*$/, "") === "[workspace.package]";
      normalized.push(line);
      continue;
    }
    if (inWorkspacePackage && version === null) {
      const match = /^(\s*version\s*=\s*")([^"]*)(".*)$/.exec(line);
      if (match) {
        if (!/^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.test(match[2])) return null;
        version = match[2];
        normalized.push(`${match[1]}__VERSION__${match[3]}`);
        continue;
      }
    }
    normalized.push(line);
  }
  if (version === null) return null;
  return { version, normalized: normalized.join("\n") };
}

function workspaceMemberNames(root, rev) {
  const toml = showFile(root, rev, "Cargo.toml");
  if (toml === null) return null;
  const workspace = tomlSection(toml, "workspace");
  const members = /(?:^|\n)\s*members\s*=\s*\[([\s\S]*?)\]/.exec(workspace);
  if (!members) return null;
  const paths = [...members[1].matchAll(/["']([^"']+)["']/g)].map((match) => match[1]);
  if (paths.length === 0) return null;
  const names = new Set();
  for (const raw of paths) {
    const dir = raw.replace(/^\.\//, "").replace(/\/$/, "");
    if (!dir || dir.startsWith("/") || dir.split("/").includes("..")) return null;
    const memberToml = showFile(root, rev, `${dir}/Cargo.toml`);
    if (memberToml === null) return null;
    const packageSection = tomlSection(memberToml, "package");
    const name = /^\s*name\s*=\s*"([^"]+)"\s*$/m.exec(packageSection);
    if (!name) return null;
    names.add(name[1]);
  }
  return names;
}

function normalizeLockVersions(text, names, version) {
  const lines = text.split("\n");
  const out = [];
  let block = null;
  let replacements = 0;
  const flush = () => {
    if (!block) return;
    let name = null;
    for (const line of block) {
      const match = /^\s*name\s*=\s*"([^"]+)"\s*$/.exec(line);
      if (match) {
        name = match[1];
        break;
      }
    }
    for (const line of block) {
      if (name !== null && names.has(name)) {
        const match = /^(\s*version\s*=\s*")([^"]*)(".*)$/.exec(line);
        if (match && match[2] === version) {
          out.push(`${match[1]}__VERSION__${match[3]}`);
          replacements += 1;
          continue;
        }
      }
      out.push(line);
    }
    block = null;
  };
  for (const line of lines) {
    if (line.trim() === "[[package]]") {
      flush();
      block = [line];
      continue;
    }
    if (block && line.trim().startsWith("[")) {
      flush();
      out.push(line);
      continue;
    }
    if (block) block.push(line);
    else out.push(line);
  }
  flush();
  return { normalized: out.join("\n"), replacements };
}

// A Rust release commit changes the [workspace.package] version in Cargo.toml
// and the matching workspace package entries in every Cargo.lock that carries
// one. Any other edit in these files reports null (fail closed), and at least
// one workspace lock must carry the version bump.
function cargoLockPaths(root, rev) {
  const result = git(root, ["ls-tree", "-r", "--name-only", rev]);
  if (result.status !== 0) return null;
  return result.stdout
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line === "Cargo.lock" || line.endsWith("/Cargo.lock"));
}

function cargoReleasePaths(root, from, to, entries) {
  const byPath = new Map(entries.map((entry) => [entry.path, entry]));
  const tomlEntry = byPath.get("Cargo.toml");
  if (!tomlEntry || tomlEntry.status !== "M" || tomlEntry.oldMode !== tomlEntry.newMode) return null;
  const beforeToml = showFile(root, from, "Cargo.toml");
  const afterToml = showFile(root, to, "Cargo.toml");
  if (beforeToml === null || afterToml === null) return null;
  const before = cargoWorkspaceVersion(beforeToml);
  const after = cargoWorkspaceVersion(afterToml);
  if (!before || !after || before.version === after.version) return null;
  if (before.normalized !== after.normalized) return null;
  const namesBefore = workspaceMemberNames(root, from);
  const namesAfter = workspaceMemberNames(root, to);
  if (!namesBefore || !namesAfter || namesBefore.size === 0) return null;
  if (namesBefore.size !== namesAfter.size) return null;
  for (const name of namesBefore) {
    if (!namesAfter.has(name)) return null;
  }
  const names = new Set([...namesBefore, ...namesAfter]);
  const beforeLocks = cargoLockPaths(root, from);
  const afterLocks = cargoLockPaths(root, to);
  if (beforeLocks === null || afterLocks === null) return null;
  const lockPaths = [];
  for (const entry of entries) {
    if (entry.path !== "Cargo.lock" && !entry.path.endsWith("/Cargo.lock")) continue;
    if (entry.status !== "M" || entry.oldMode !== entry.newMode) return null;
    const beforeLock = showFile(root, from, entry.path);
    const afterLock = showFile(root, to, entry.path);
    if (beforeLock === null || afterLock === null || beforeLock === afterLock) return null;
    const normalizedBefore = normalizeLockVersions(beforeLock, names, before.version);
    const normalizedAfter = normalizeLockVersions(afterLock, names, after.version);
    if (normalizedBefore.replacements === 0 || normalizedAfter.replacements === 0) return null;
    if (normalizedBefore.normalized !== normalizedAfter.normalized) return null;
    lockPaths.push(entry.path);
  }
  if (lockPaths.length === 0) return null;
  for (const lockPath of new Set([...beforeLocks, ...afterLocks])) {
    if (byPath.has(lockPath)) continue;
    const beforeLock = showFile(root, from, lockPath);
    if (beforeLock === null) return null;
    const normalizedBefore = normalizeLockVersions(beforeLock, names, before.version);
    if (normalizedBefore.replacements > 0) return null;
  }
  return new Set(["Cargo.toml", ...lockPaths]);
}

function classify(root, base, head, options = {}) {
  try {
    if (!revExists(root, base) || !revExists(root, head)) {
      return { generatedOnly: false, changed: 0, reason: "base or head revision not found" };
    }
    let from;
    if (options.direct) {
      from = base;
    } else {
      from = mergeBase(root, base, head);
      if (!from) return { generatedOnly: false, changed: 0, reason: "no merge base for base and head" };
    }
    const entries = changedEntries(root, from, head);
    if (entries === null) return { generatedOnly: false, changed: 0, reason: "diff failed" };
    if (entries.length === 0) {
      return { generatedOnly: true, changed: 0, reason: "no changed files" };
    }
    const versionFiles = new Set([...versionFilesAt(root, from), ...versionFilesAt(root, head)]);
    const cargoPaths = cargoReleasePaths(root, from, head, entries);
    const notGenerated = [];
    for (const entry of entries) {
      const rel = entry.path;
      const status = entry.status;
      if (status === "M" && entry.oldMode !== entry.newMode) {
        notGenerated.push(`mode change ${rel}`);
        continue;
      }
      if (cargoPaths && cargoPaths.has(rel)) continue;
      if (rel === "CHANGELOG.md") {
        if (status === "M" || status === "A") continue;
      } else if (rel === "manifest.json") {
        if (status === "M" && manifestOnlyVersion(root, from, head)) continue;
      } else if (rel === "version.json") {
        if (status === "D") continue;
      } else if (versionFiles.has(rel)) {
        if (status === "M" && versionFileTokenOnly(root, from, head, rel)) continue;
      }
      notGenerated.push(`${status} ${rel}`);
    }
    if (notGenerated.length) {
      return { generatedOnly: false, changed: entries.length, reason: notGenerated.join(", ") };
    }
    return { generatedOnly: true, changed: entries.length, reason: "all changed paths are release-generated" };
  } catch (err) {
    return { generatedOnly: false, changed: 0, reason: `error: ${err.message}` };
  }
}

function main() {
  try {
    const opts = parseArgs(process.argv.slice(2));
    if (opts.help) {
      process.stdout.write(USAGE + "\n");
      return 0;
    }
    const root = path.resolve(opts.root);
    const result = classify(root, opts.base, opts.head, { direct: opts.direct });
    const value = result.generatedOnly ? "true" : "false";
    if (opts.githubOutput) {
      fs.appendFileSync(opts.githubOutput, `generated_only=${value}\n`);
    }
    process.stdout.write(`release-changes: generated_only=${value} (${result.reason})\n`);
    return 0;
  } catch (err) {
    if (err instanceof UsageError) {
      process.stderr.write(`release-changes: ${err.message}\n${USAGE}\n`);
      return 2;
    }
    throw err;
  }
}

if (require.main === module) {
  process.exitCode = main();
}

module.exports = { classify, parseArgs };
