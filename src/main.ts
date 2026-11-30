import { mount } from "svelte";
import App from "./App.svelte";
import PassphraseWindow from "./PassphraseWindow.svelte";
import "./styles.css";

// The passphrase dialog is a separate native window that loads this same
// bundle; the query string picks which root to mount.
const view = new URLSearchParams(window.location.search).get("view");

mount(view === "passphrase" ? PassphraseWindow : App, {
  target: document.getElementById("app")!,
});
