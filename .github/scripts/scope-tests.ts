// Checks that every test name after --exact in a test.scopes command of .adlc/config.json
// still exists in one of the packages that the command names. A renamed or deleted test would
// otherwise leave a scope command that runs fewer tests and still passes.
// Run it from the repository root: node .github/scripts/scope-tests.ts <nextest-list.json> [config]
import { readFileSync } from "node:fs";

type ExactScope = {
  paths: string[];
  packages: string[] | null;
  names: string[];
};

function object(value: unknown, context: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new Error(`${context} must be an object.`);
  }
  return value as Record<string, unknown>;
}

function packagesOf(words: string[]): string[] | null {
  const packages: string[] = [];
  let workspace = false;
  for (let index = 0; index < words.length; index++) {
    const word = words[index];
    if (word === "-p" || word === "--package") {
      const name = words[index + 1];
      if (!name || name.startsWith("-")) throw new Error(`${word} needs a package name.`);
      packages.push(name);
      index += 1;
    } else if (word.startsWith("--package=")) {
      const name = word.slice("--package=".length);
      if (!name) throw new Error("--package= needs a package name.");
      packages.push(name);
    } else if (word.startsWith("-p") && word.length > 2) {
      packages.push(word.slice(2));
    } else if (word === "--workspace" || word === "--all") {
      workspace = true;
    }
  }
  return workspace ? null : packages;
}

export function exactScopes(configText: string): ExactScope[] {
  const config = object(JSON.parse(configText), "The config");
  const test = object(config.test, "test");
  const scopes = test.scopes;
  if (!Array.isArray(scopes)) throw new Error("test.scopes must be a list.");
  const found: ExactScope[] = [];
  for (const value of scopes) {
    const scope = object(value, "A test.scopes entry");
    if (typeof scope.command !== "string") throw new Error("A test.scopes entry needs a command string.");
    const paths = scope.paths;
    if (!Array.isArray(paths) || !paths.every((path) => typeof path === "string")) {
      throw new Error("A test.scopes entry needs a paths list of strings.");
    }
    const words = scope.command.trim().split(/\s+/).filter(Boolean);
    const separator = words.indexOf("--");
    if (separator === -1) continue;
    const args = words.slice(separator + 1);
    const exact = args.indexOf("--exact");
    if (exact === -1) continue;
    const packages = packagesOf(words.slice(0, separator));
    if (packages !== null && packages.length === 0) {
      throw new Error(`The test.scopes entry ${paths.join(", ")} uses --exact without a named package.`);
    }
    found.push({ paths, packages, names: args.slice(exact + 1).filter((word) => !word.startsWith("-")) });
  }
  return found;
}

export function testsByPackage(listText: string): Map<string, Set<string>> {
  const root = object(JSON.parse(listText), "The nextest list");
  const suites = object(root["rust-suites"], "rust-suites");
  const tests = new Map<string, Set<string>>();
  for (const value of Object.values(suites)) {
    const suite = object(value, "A nextest suite");
    if (typeof suite["package-name"] !== "string" || !suite["package-name"]) {
      throw new Error("A nextest suite has no package-name.");
    }
    const testcases = object(suite.testcases, "testcases");
    const names = tests.get(suite["package-name"]) ?? new Set<string>();
    for (const name of Object.keys(testcases)) names.add(name);
    tests.set(suite["package-name"], names);
  }
  if (tests.size === 0) throw new Error("The nextest list holds no suites.");
  return tests;
}

export function missingScopeTests(configText: string, listText: string): string[] {
  const tests = testsByPackage(listText);
  const errors: string[] = [];
  for (const scope of exactScopes(configText)) {
    const where = scope.paths.length ? `test.scopes paths ${scope.paths.join(", ")}` : "a test.scopes entry";
    if (scope.packages === null) {
      const all = new Set([...tests.values()].flatMap((names) => [...names]));
      for (const name of scope.names) {
        if (!all.has(name)) errors.push(`${where} names the test \`${name}\`, which no test in the workspace has.`);
      }
      continue;
    }
    const missingPackages = scope.packages.filter((name) => !tests.has(name));
    for (const name of missingPackages) errors.push(`${where} names the package \`${name}\`, which is not in the test list.`);
    const names = new Set(scope.packages.flatMap((name) => [...(tests.get(name) ?? [])]));
    for (const name of scope.names) {
      if (!names.has(name)) {
        errors.push(`${where} names the test \`${name}\`, which no test in ${scope.packages.join(", ")} has.`);
      }
    }
  }
  return errors;
}

if (import.meta.main) {
  try {
    const listPath = process.argv[2];
    if (!listPath) throw new Error("Run: node .github/scripts/scope-tests.ts <nextest-list.json> [config]");
    const configPath = process.argv[3] ?? ".adlc/config.json";
    const errors = missingScopeTests(readFileSync(configPath, "utf8"), readFileSync(listPath, "utf8"));
    if (errors.length) {
      console.error(errors.join("\n"));
      process.exitCode = 1;
    } else {
      console.log("Every --exact name in test.scopes is a test in its named packages.");
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : "The test.scopes check failed.");
    process.exitCode = 1;
  }
}
