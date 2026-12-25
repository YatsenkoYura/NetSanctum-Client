// The texts in the code are Russian, and each is the key of its translation in
// `en.json`, as in gettext. `scripts/i18n-check.mjs` fails when one is missing.
import { invoke } from "@tauri-apps/api/core";
import { derived, get, writable } from "svelte/store";
import en from "./en.json";

export type Lang = "ru" | "en";
type Params = Record<string, string | number>;

const dictionary = en as Record<string, string>;
const PLACEHOLDER = /\{([^{}]*)\}/g;

export const lang = writable<Lang>("ru");

function fill(text: string, params?: Params): string {
  if (!params) return text;
  return text.replace(PLACEHOLDER, (whole, name: string) => (name in params ? String(params[name]) : whole));
}

function translate(language: Lang, text: string, params?: Params): string {
  return fill(language === "en" ? (dictionary[text] ?? text) : text, params);
}

// The core's messages arrive already filled in, so they are matched against the
// keys that have placeholders. `{#}` stands for a number only.
interface Pattern {
  match: RegExp;
  names: string[];
  /** Whether the value stands in quotes, so it is somebody's name for something. */
  quoted: boolean[];
  english: string;
}

const patterns: Pattern[] = Object.entries(dictionary)
  .filter(([key]) => /\{[^{}]*\}/.test(key))
  // "{a} из {b}" would match any sentence.
  .filter(([key]) => key.includes("{#}") || key.replace(PLACEHOLDER, "").trim().length > 5)
  .sort(([a], [b]) => b.replace(PLACEHOLDER, "").length - a.replace(PLACEHOLDER, "").length)
  .map(([key, english]) => {
    const names: string[] = [];
    const quoted: boolean[] = [];
    const source = key
      .split(/(\{[^{}]*\})/)
      .map((part, index, parts) => {
        if (!/^\{[^{}]*\}$/.test(part)) return part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        names.push(part.slice(1, -1));
        quoted.push(parts[index - 1].endsWith("«"));
        return part === "{#}" ? "(\\d+)" : "([\\s\\S]*?)";
      })
      .join("");
    return { match: new RegExp(`^${source}$`), names, quoted, english };
  });

function translateMessage(language: Lang, message: string, depth = 0): string {
  if (language !== "en" || !/[А-Яа-яЁё]/.test(message)) return message;
  if (dictionary[message] !== undefined) return dictionary[message];
  for (const { match, names, quoted, english } of patterns) {
    const found = match.exec(message);
    if (!found) continue;
    // An error often carries another one.
    const values = found.slice(1).map((value, index) => {
      if (quoted[index]) return translateTitle(language, value);
      return depth < 2 ? translateMessage(language, value, depth + 1) : value;
    });
    let next = 0;
    return english.replace(PLACEHOLDER, (_, name: string) => {
      const index = name === "" ? names.indexOf("", next) : names.indexOf(name);
      if (name === "") next = index + 1;
      return values[index] ?? "";
    });
  }
  return message;
}

/** A title is somebody's own, unless the core made it up for want of one. */
function translateTitle(language: Lang, title: string): string {
  return /^(\d+ файл(а|ов)?|Запечатанный пакет|Пакет)$/.test(title) ? translateMessage(language, title) : title;
}

/** A text of the interface. */
export const t = derived(lang, ($lang) => (text: string, params?: Params) => translate($lang, text, params));
/** A finished message from the core. Unknown ones, such as the node's own, stay as they are. */
export const tm = derived(lang, ($lang) => (message: string) => translateMessage($lang, message));

/** The title of something sent or received. */
export const tt = derived(lang, ($lang) => (title: string) => translateTitle($lang, title));

/** The language chosen before, or the system's. `store` tells the core as well. */
export async function loadLanguage(store: boolean): Promise<void> {
  const saved = await invoke<string | null>("get_language").catch(() => null);
  const chosen: Lang = saved === "ru" || saved === "en" ? saved : navigator.language.toLowerCase().startsWith("ru") ? "ru" : "en";
  apply(chosen);
  if (store) await invoke("set_language", { language: chosen }).catch(() => {});
}

export async function switchLanguage(): Promise<void> {
  const next: Lang = get(lang) === "ru" ? "en" : "ru";
  await invoke("set_language", { language: next });
  apply(next);
}

function apply(language: Lang): void {
  lang.set(language);
  document.documentElement.lang = language;
}
