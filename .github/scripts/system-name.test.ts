// Every text that a person or an agent reads calls the system ADLC. "the core" is an internal word,
// so no tracked text file may hold it: not docs, packets, refusals, adapters, skills, vectors or code comments.
// Committed run records under .adlc/changes/ are signed evidence of past runs, so they keep their words.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));

// "the core" in any case, also when a line break, a comment marker or an escaped "\n" splits or starts it.
// "the cores" (processor cores) does not match.
export const coreWord = /(?:(?<![a-z])|(?<=\\n))the(?:\s|\\\r?\n)+(?:(?:\/\/[/!]?|#|\*|>)[ \t]*)?core\b/gi;

// The places that hold the word, as `path:line: text`.
export function coreWordIn(path: string, text: string): string[] {
  return [...text.matchAll(coreWord)].map((match) => {
    const line = text.slice(0, match.index).split("\n").length;
    return `${path}:${line}: ${match[0].replace(/\s+/g, " ")}`;
  });
}

test("the matcher finds the word and leaves processor cores alone", () => {
  const cases: [string, number][] = [
    ["The core reads the ticket.", 1],
    ["and the core's packet", 1],
    ["THE CORE", 1],
    ["after the\n/// core writes", 1],
    ['"the \\\n     core asks"', 1],
    ["done.\\nThe core saved", 1],
    ["half of the cores that the process may use", 0],
    ["ADLC reads the ticket.", 0],
    ["lathe core", 0],
    ["the `adlc-core` crate", 0],
  ];
  for (const [text, count] of cases) {
    assert.equal(coreWordIn("x", text).length, count, text);
  }
});

test("no tracked text file calls the system the core", () => {
  const self = ".github/scripts/system-name.test.ts";
  const files = execFileSync("git", ["ls-files", "-z"], { cwd: root, encoding: "utf8" })
    .split("\0")
    .filter((path) => path !== "" && path !== self && !path.startsWith(".adlc/changes/"));
  const found: string[] = [];
  for (const path of files) {
    let bytes: Buffer;
    try {
      bytes = readFileSync(root + path);
    } catch {
      continue; // A file that git lists but the checkout lacks, such as a deleted file not yet staged.
    }
    if (bytes.includes(0)) continue; // A binary file.
    found.push(...coreWordIn(path, bytes.toString("utf8")));
  }
  assert.deepEqual(found, [], 'Call the system ADLC, not "the core". Rewrite these places:\n' + found.join("\n"));
});
