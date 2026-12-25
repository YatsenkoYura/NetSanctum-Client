// Every Russian text the client can show must have an English one: in
// `src/lib/en.json`, or beside it in a `tr("…", "…")` of the native code.
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const russian = /[А-Яа-яЁё]/;
const english = JSON.parse(readFileSync(join(root, "src/lib/en.json"), "utf8"));
const placeholders = (text) => (text.match(/\{[^{}]*\}/g) ?? []).sort().join();

function files(dir, pattern) {
  return readdirSync(join(root, dir), { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && pattern.test(entry.name))
    .map((entry) => join(entry.parentPath, entry.name));
}

const used = new Map();
const problems = [];
const add = (key, file) => used.has(key) || used.set(key, relative(root, file));

for (const file of files("src", /\.(svelte|ts)$/)) {
  const code = readFileSync(file, "utf8").replace(/<!--[\s\S]*?-->/g, "").replace(/^\s*(\/\/|\/?\*).*$/gm, "");
  const rest = code.replace(/"((?:[^"\\\n]|\\.)*)"/g, (whole, text) => {
    if (russian.test(text)) add(text, file);
    return '""';
  });
  // What is left is markup or a template literal, which `t` cannot look up.
  // Regular expressions and comments at the end of a line do not count.
  for (const line of rest.split("\n")) {
    if (russian.test(line.replace(/\/(?:\^|\[)[^\n]*\/[a-z]*\.test/g, "").replace(/\s\/\/.*$/, ""))) problems.push(`${relative(root, file)}: not wrapped in t(): ${line.trim()}`);
  }
}

for (const file of [...files("src-tauri/src", /\.rs$/), ...files("src-tauri/android", /\.kt$/)]) {
  if (file.endsWith("tests.rs")) continue;
  const code = readFileSync(file, "utf8")
    .split(/#\[cfg\(test\)\]\s*mod tests/)[0]
    .replace(/^\s*\/\/.*$/gm, "")
    // Both languages are given in place.
    .replace(/\btr\(\s*"(?:[^"\\]|\\.)*",\s*"(?:[^"\\]|\\.)*",?\s*\)/g, "tr()");
  for (const [, text] of code.matchAll(/"((?:[^"\\]|\\[\s\S])*)"/g)) {
    if (russian.test(text)) add(text.replace(/\\\n\s*/g, "").replace(/\$\{/g, "{"), file);
  }
}

for (const [key, file] of used) {
  if (english[key] === undefined) problems.push(`${file}: no English for: ${key}`);
}
for (const [key, text] of Object.entries(english)) {
  if (placeholders(key) !== placeholders(text)) problems.push(`en.json: other placeholders in: ${key}`);
  if (russian.test(text)) problems.push(`en.json: Russian in the English of: ${key}`);
  if (!used.has(key) && !key.includes("{#}")) problems.push(`en.json: not used any more: ${key}`);
}

if (process.argv.includes("--keys")) console.log(JSON.stringify([...used.keys()], null, 0));
else if (problems.length) {
  console.error(problems.join("\n"));
  process.exit(1);
} else console.log(`${used.size} texts have English`);
