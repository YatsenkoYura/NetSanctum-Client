import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { mount } from "svelte";
import App from "./App.svelte";
import PassphraseWindow from "./PassphraseWindow.svelte";
import { loadLanguage } from "./lib/i18n";
import "./styles.css";

// The passphrase dialog is a separate native window that loads this same
// bundle; the query string picks which root to mount.
const view = new URLSearchParams(window.location.search).get("view");

void loadLanguage(view !== "passphrase").then(() =>
  mount(view === "passphrase" ? PassphraseWindow : App, {
    target: document.getElementById("app")!,
  }),
);

// The window around the node wears the theme the last connected node reported.
// Only the colour variables the stylesheet reads are ever set; with no report,
// or a node on the default theme, the stylesheet's own palette stands.
interface NodeTheme {
  id: string;
  vars: Record<string, string>;
}

let appliedVars: string[] = [];

function applyTheme(theme: NodeTheme): void {
  const style = document.documentElement.style;
  for (const name of appliedVars) style.removeProperty(name);
  appliedVars = Object.keys(theme.vars);
  for (const [name, value] of Object.entries(theme.vars)) style.setProperty(name, value);
}

invoke<NodeTheme>("get_theme").then(applyTheme, () => {});
listen<NodeTheme>("theme-changed", (event) => applyTheme(event.payload));

// Android shows the node in a native view with no IPC of its own: the plugin
// hands the page's theme to this webview, and Rust checks it like any report.
(window as { __NETSANCTUM_THEME__?: (vars: Record<string, string>) => void }).__NETSANCTUM_THEME__ = (vars) => {
  void invoke("report_theme", { vars });
};
