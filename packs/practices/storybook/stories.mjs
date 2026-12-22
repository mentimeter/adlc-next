// The measurement command of the `storybook` practice. adlc-next runs it at the static checks.
//
// It reads the targets that adlc-next lists in ADLC_MEASURE_TARGETS and writes one observation for
// each target to ADLC_MEASURE_OUT, as `adlc.measurement/1`. It exits 0 when it finished.
//
//   a changed component file     passes when a story sits next to it (check `story`)
//   `storybook:build`            passes when the story build command succeeds (check `build`)
//   `storybook:test`             passes when the story test command succeeds, or none is set (check `test`).
//                                It does not run when the build failed, and then it fails (check `test`)
//   a file that needs no story   passes at once (check `excluded`)
//
// A failed build or test is a failed observation, never a non-zero exit. The script exits with a
// non-zero code only when it cannot do its work, such as when `settings.json` holds a command that it
// refuses. The commands, the globs and the exclusions are in `settings.json` next to this file.
//
// A command in `settings.json` is an object: `{"argv": ["npm", "run", "build-storybook"], "env": {"MODE": "test"}}`.
// `argv` is the program and its arguments. The script never splits a string and starts no shell.
// `argv[0]` is a plain program name, such as `npm`, or a path inside the repository, such as
// `./tools/build.sh`. `env` is optional. It holds strings, added to the environment of the command.
//
// adlc-next runs this file from a copy of the run base, outside the repository. So the script imports only
// built-in modules of Node and files of its own pack folder. It reaches repository code by running the
// commands of `settings.json`.
import { spawnSync } from "node:child_process";
import { lstatSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const settings = JSON.parse(readFileSync(join(here, "settings.json"), "utf8"));

const regexOf = (glob) => {
  let out = "";
  for (let i = 0; i < glob.length; i++) {
    const c = glob[i];
    if (c === "*" && glob[i + 1] === "*") {
      if (glob[i + 2] === "/") {
        out += "(?:.*/)?";
        i += 2;
      } else {
        out += ".*";
        i += 1;
      }
    } else if (c === "*") {
      out += "[^/]*";
    } else if (c === "?") {
      out += "[^/]";
    } else {
      out += c.replace(/[.+^${}()|[\]\\]/g, "\\$&");
    }
  }
  return new RegExp(`^${out}$`);
};
const anyMatch = (globs, path) => (globs ?? []).some((glob) => regexOf(glob).test(path));

const oneLine = (text) => text.replace(/\s+/g, " ").trim().slice(-400);

// The command of a setting, or a message that says why the script refuses it.
const commandOf = (name, value) => {
  if (value === null || value === undefined) return { command: null };
  const refuse = (why) => ({
    refusal: `settings.json: \`${name}\` ${why}. Write it as {"argv": ["program", "argument"], "env": {"NAME": "value"}}, with "env" optional.`,
  });
  if (typeof value !== "object" || Array.isArray(value)) {
    return refuse("is not an object with `argv`; a command line string is not accepted");
  }
  const unknown = Object.keys(value).find((key) => key !== "argv" && key !== "env");
  if (unknown) return refuse(`has the unknown key \`${unknown}\``);
  const { argv, env = {} } = value;
  if (!Array.isArray(argv) || argv.length === 0 || !argv.every((word) => typeof word === "string" && word !== "")) {
    return refuse("needs `argv`, a list of words, with at least the program");
  }
  if (env === null || typeof env !== "object" || Array.isArray(env)) return refuse("has an `env` that is not an object");
  for (const [key, text] of Object.entries(env)) {
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) return refuse(`has the \`env\` name \`${key}\`, which is not a variable name`);
    if (typeof text !== "string") return refuse(`has an \`env\` value for \`${key}\` that is not a string`);
  }
  const [program] = argv;
  if (program.includes("/") || program.includes("\\")) {
    const root = process.cwd();
    const inside = relative(root, resolve(root, program));
    if (inside === "" || inside.startsWith("..") || isAbsolute(inside)) {
      return refuse(`starts with \`${program}\`, a path outside the repository. Name a program such as \`npm\`, or a path inside the repository`);
    }
  }
  return { command: { argv, env } };
};

const commands = {};
for (const name of ["build", "test"]) {
  const parsed = commandOf(name, settings[name]);
  if (parsed.refusal) {
    process.stderr.write(`${parsed.refusal}\n`);
    process.exit(2);
  }
  commands[name] = parsed.command;
}

const run = ({ argv, env }) => {
  const [program, ...args] = argv;
  const line = argv.join(" ");
  const done = spawnSync(program, args, {
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    env: { ...process.env, ...env },
  });
  if (done.status === 0) return { ok: true };
  const output = oneLine(`${done.stderr ?? ""} ${done.stdout ?? ""}`) || done.error?.message || "no output";
  return { ok: false, message: `\`${line}\` did not succeed: ${output}` };
};

const storyOf = (component) => {
  const at = component.lastIndexOf("/");
  const folder = at < 0 ? "" : component.slice(0, at);
  const name = at < 0 ? component : component.slice(at + 1);
  const stem = name.includes(".") ? name.slice(0, name.lastIndexOf(".")) : name;
  let entries = [];
  try {
    entries = readdirSync(folder || ".");
  } catch {
    return null;
  }
  return (
    entries
      .filter((file) => file.startsWith(`${stem}.stories.`))
      .map((file) => (folder ? `${folder}/${file}` : file))
      .filter((path) => lstatSync(path).isFile() && anyMatch(settings.stories, path))
      .sort()[0] ?? null
  );
};

const observation = (target, check, ok, finding) => ({
  target,
  labels: { check },
  passed: ok ? 1 : 0,
  failed: ok ? 0 : 1,
  skipped: 0,
  errored: 0,
  ...(finding ? { findings: [finding] } : {}),
});

const finding = (rule, message) => ({ path: ".storybook", line: 1, rule, message });

let built = null;
const build = () => (built ??= commands.build ? run(commands.build) : { ok: false, message: "settings.json: `build` is not set. Set it to the story build command." });

const observe = (target) => {
  if (target === "storybook:build") {
    const result = build();
    return observation(target, "build", result.ok, result.ok ? null : finding("storybook/build", result.message));
  }
  if (target === "storybook:test") {
    if (!commands.test) return observation(target, "test", true, null);
    if (!build().ok) {
      return observation(
        target,
        "test",
        false,
        finding("storybook/test", `\`${commands.test.argv.join(" ")}\` did not run, because the build failed.`),
      );
    }
    const result = run(commands.test);
    return observation(target, "test", result.ok, result.ok ? null : finding("storybook/test", result.message));
  }
  if (
    anyMatch(settings.stories, target) ||
    anyMatch(settings.exclude, target) ||
    anyMatch(settings.tests, target)
  ) {
    return observation(target, "excluded", true, null);
  }
  const story = storyOf(target);
  if (story) return observation(target, "story", true, null);
  const dot = target.lastIndexOf(".");
  const stem = dot < 0 ? target : target.slice(0, dot);
  const ext = dot < 0 ? "tsx" : target.slice(dot + 1);
  return observation(target, "story", false, {
    path: target,
    line: 1,
    rule: "storybook/missing-story",
    message: `The component \`${target}\` has no story. Add one in the same folder, such as \`${stem}.stories.${ext}\`.`,
  });
};

const targets = readFileSync(process.env.ADLC_MEASURE_TARGETS, "utf8")
  .split("\n")
  .filter((line) => line.length > 0);
const result = {
  schema: "adlc.measurement/1",
  observations: targets.map(observe),
};
writeFileSync(process.env.ADLC_MEASURE_OUT, JSON.stringify(result));
