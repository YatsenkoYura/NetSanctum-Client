<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { onMount } from "svelte";
  import {
    passphrasePromptCancel,
    passphrasePromptSpec,
    passphrasePromptSubmit,
    type PassphrasePromptSpec,
  } from "./lib/api";
  import { t, tm } from "./lib/i18n";

  // `standalone`: the dedicated native window (own title bar to drag). Otherwise the
  // same card is shown as an overlay, which is how mobile gets it.
  export let standalone: boolean = true;

  let spec: PassphrasePromptSpec | null = null;
  let value = "";
  let again = "";
  let reveal = false;
  let capsLock = false;
  let busy = false;
  let problem = "";
  let first: HTMLInputElement | undefined;

  const length = (text: string) => [...text].length;

  $: tooShort = Boolean(spec?.min_len) && value.length > 0 && length(value) < (spec?.min_len ?? 0);
  $: mismatch = Boolean(spec?.confirm) && again.length > 0 && value !== again;
  $: ready =
    value.length > 0 &&
    !tooShort &&
    (!spec?.confirm || (again.length > 0 && value === again)) &&
    !busy;

  async function load() {
    value = "";
    again = "";
    reveal = false;
    problem = "";
    busy = false;
    spec = await passphrasePromptSpec();
    queueMicrotask(() => first?.focus());
  }

  async function submit() {
    if (!ready) return;
    busy = true;
    const answer = value;
    // The strings cannot be wiped from JS memory, but they do not outlive this.
    value = "";
    again = "";
    try {
      await passphrasePromptSubmit(answer);
    } catch (cause) {
      busy = false;
      problem = String(cause);
    }
  }

  async function cancel() {
    value = "";
    again = "";
    try {
      await passphrasePromptCancel();
    } catch {
      /* the request is already gone */
    }
  }

  function keydown(event: KeyboardEvent) {
    capsLock = event.getModifierState?.("CapsLock") ?? false;
    if (event.key === "Escape") {
      event.preventDefault();
      void cancel();
    } else if (event.key === "Enter") {
      event.preventDefault();
      void submit();
    }
  }

  onMount(() => {
    void load();
    const stop = listen("passphrase-prompt-changed", () => void load());
    return () => void stop.then((unlisten) => unlisten());
  });
</script>

<svelte:window on:keydown={keydown} on:keyup={keydown} />

<div class="pp-shell" class:pp-window={standalone} class:pp-overlay={!standalone}>
  <div class="pp-card" role="dialog" aria-modal="true" aria-labelledby="pp-title" aria-describedby="pp-sub">
    <header class="pp-head" data-tauri-drag-region={standalone ? "" : undefined}>
      <span class="pp-eyebrow" data-tauri-drag-region={standalone ? "" : undefined}>{$t("ПАРОЛЬНАЯ ФРАЗА")}</span>
      <button type="button" class="pp-x" aria-label={$t("Отмена")} on:click={cancel}>×</button>
    </header>

    {#if spec}
      <div class="pp-body">
        <div class="pp-lock" aria-hidden="true">
          <svg viewBox="0 0 24 24" width="26" height="26" fill="none" stroke="currentColor" stroke-width="1.6">
            <rect x="5" y="10.5" width="14" height="9.5" rx="1.5" />
            <path d="M8.5 10.5V8a3.5 3.5 0 0 1 7 0v2.5" />
            <circle cx="12" cy="15.2" r="1.1" fill="currentColor" stroke="none" />
          </svg>
        </div>
        <h1 id="pp-title">{$tm(spec.title)}</h1>
        <p id="pp-sub" class="pp-sub">{$tm(spec.subtitle)}</p>

        {#if spec.error}
          <div class="pp-error" role="alert">{$tm(spec.error)}</div>
        {/if}

        <label class="pp-field">
          <span>{spec.confirm ? $t("Новая парольная фраза") : $t("Парольная фраза")}</span>
          <div class="pp-input">
            {#if reveal}
              <input
                bind:this={first}
                bind:value
                type="text"
                autocomplete="off"
                autocapitalize="off"
                spellcheck="false"
                disabled={busy}
              />
            {:else}
              <input
                bind:this={first}
                bind:value
                type="password"
                autocomplete="off"
                autocapitalize="off"
                spellcheck="false"
                disabled={busy}
              />
            {/if}
            <button
              type="button"
              class="pp-eye"
              aria-pressed={reveal}
              aria-label={reveal ? $t("Скрыть") : $t("Показать")}
              on:click={() => (reveal = !reveal)}
              tabindex="-1">{reveal ? $t("СКРЫТЬ") : $t("ПОКАЗАТЬ")}</button
            >
          </div>
        </label>

        {#if spec.confirm}
          <label class="pp-field">
            <span>{$t("Повторите")}</span>
            <div class="pp-input">
              <input
                bind:value={again}
                type={reveal ? "text" : "password"}
                autocomplete="off"
                autocapitalize="off"
                spellcheck="false"
                disabled={busy}
              />
            </div>
          </label>
          <p class="pp-hint" data-bad={tooShort || mismatch}>
            {#if tooShort}
              {$t("Не короче {n} символов.", { n: spec.min_len ?? 0 })}
            {:else if mismatch}
              {$t("Фразы не совпадают.")}
            {:else if spec.min_len}
              {$t("Не короче {n} символов. Восстановить её нельзя.", { n: spec.min_len })}
            {/if}
          </p>
        {/if}

        {#if capsLock}
          <p class="pp-hint" data-bad="true">{$t("Включён Caps Lock.")}</p>
        {/if}
        {#if problem}
          <div class="pp-error" role="alert">{problem}</div>
        {/if}
      </div>

      <footer class="pp-actions">
        <button type="button" class="pp-btn" on:click={cancel} disabled={busy}>{$t("ОТМЕНА")}</button>
        <button type="button" class="pp-btn pp-primary" on:click={submit} disabled={!ready}>
          {busy ? "…" : $tm(spec.submit_label).toUpperCase()}
        </button>
      </footer>
    {:else}
      <div class="pp-body"><p class="pp-sub">{$t("Запрос уже закрыт.")}</p></div>
      <footer class="pp-actions">
        <button type="button" class="pp-btn" on:click={cancel}>{$t("ЗАКРЫТЬ")}</button>
      </footer>
    {/if}
  </div>
</div>

<style>
  .pp-shell {
    color: rgb(var(--ns-zinc-200, 233 238 232));
    font-family: "IBM Plex Mono", "Cascadia Code", "DejaVu Sans Mono", monospace;
  }
  .pp-window {
    min-height: 100vh;
    display: grid;
  }
  .pp-overlay {
    position: fixed;
    inset: 0;
    z-index: 20000;
    display: grid;
    place-items: center;
    padding: 20px;
    background: rgb(var(--ns-zinc-950, 2 5 4) / 0.9);
    backdrop-filter: blur(8px);
  }
  .pp-card {
    display: flex;
    flex-direction: column;
    width: 100%;
    max-width: 460px;
    background:
      radial-gradient(circle at 100% 0, rgb(var(--ns-teal-400, 45 212 191) / 0.08), transparent 45%), rgb(var(--ns-zinc-950, 12 16 13));
    border: 1px solid rgb(var(--ns-zinc-800, 40 51 44));
  }
  .pp-window .pp-card {
    min-height: 100vh;
    max-width: none;
    border: 0;
    border-top: 2px solid rgb(var(--ns-teal-400, 45 212 191));
  }
  .pp-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 12px 14px 0 20px;
    user-select: none;
  }
  .pp-eyebrow {
    color: rgb(var(--ns-teal-400, 45 212 191));
    font-size: 10px;
    letter-spacing: 0.18em;
  }
  .pp-x {
    width: 28px;
    height: 28px;
    border: 0;
    color: rgb(var(--ns-zinc-500, 127 139 131));
    background: transparent;
    font-size: 20px;
    line-height: 1;
    cursor: pointer;
  }
  .pp-x:hover {
    color: #ff9b9b;
  }
  .pp-body {
    flex: 1;
    padding: 14px 24px 8px;
  }
  .pp-lock {
    display: grid;
    place-items: center;
    width: 46px;
    height: 46px;
    margin-bottom: 14px;
    color: rgb(var(--ns-teal-400, 45 212 191));
    border: 1px solid rgb(var(--ns-zinc-700, 31 77 69));
    background: rgb(var(--ns-teal-400, 45 212 191) / 0.07);
  }
  h1 {
    margin: 0 0 8px;
    font-size: 17px;
    font-weight: 600;
    letter-spacing: 0.01em;
  }
  .pp-sub {
    margin: 0 0 16px;
    color: rgb(var(--ns-zinc-400, 154 168 159));
    font-family: system-ui, sans-serif;
    font-size: 12.5px;
    line-height: 1.55;
  }
  .pp-error {
    margin: 0 0 14px;
    padding: 10px 12px;
    border-left: 2px solid #ff6b6b;
    color: #ff9b9b;
    background: rgba(255, 107, 107, 0.07);
    font-family: system-ui, sans-serif;
    font-size: 12px;
    line-height: 1.45;
  }
  .pp-field {
    display: block;
    margin-bottom: 12px;
  }
  .pp-field > span {
    display: block;
    margin-bottom: 6px;
    color: rgb(var(--ns-zinc-400, 130 144 135));
    font-size: 9px;
    letter-spacing: 0.12em;
    text-transform: uppercase;
  }
  .pp-input {
    display: flex;
    border: 1px solid rgb(var(--ns-zinc-700, 52 68 58));
    background: rgb(var(--ns-zinc-950, 8 12 9));
  }
  .pp-input:focus-within {
    border-color: rgb(var(--ns-teal-400, 45 212 191));
    box-shadow: 0 0 0 1px rgb(var(--ns-teal-400, 45 212 191) / 0.35);
  }
  .pp-input input {
    flex: 1;
    min-width: 0;
    padding: 11px 12px;
    border: 0;
    outline: none;
    color: rgb(var(--ns-zinc-200, 233 238 232));
    background: transparent;
    font: inherit;
    font-size: 14px;
    letter-spacing: 0.04em;
  }
  .pp-eye {
    padding: 0 12px;
    border: 0;
    border-left: 1px solid rgb(var(--ns-zinc-800, 40 51 44));
    color: rgb(var(--ns-zinc-400, 130 144 135));
    background: transparent;
    font: inherit;
    font-size: 8px;
    letter-spacing: 0.1em;
    cursor: pointer;
  }
  .pp-eye:hover {
    color: rgb(var(--ns-teal-400, 45 212 191));
  }
  .pp-hint {
    min-height: 16px;
    margin: 0 0 8px;
    color: rgb(var(--ns-zinc-400, 130 144 135));
    font-family: system-ui, sans-serif;
    font-size: 11.5px;
  }
  .pp-hint[data-bad="true"] {
    color: #ffb86b;
  }
  .pp-actions {
    display: flex;
    justify-content: flex-end;
    gap: 10px;
    padding: 12px 24px 22px;
  }
  .pp-btn {
    padding: 10px 18px;
    border: 1px solid rgb(var(--ns-zinc-700, 52 68 58));
    color: rgb(var(--ns-zinc-400, 154 168 159));
    background: transparent;
    font: inherit;
    font-size: 10px;
    letter-spacing: 0.12em;
    cursor: pointer;
  }
  .pp-btn:hover:not(:disabled) {
    color: rgb(var(--ns-zinc-200, 233 238 232));
    border-color: rgb(var(--ns-zinc-600, 74 97 84));
  }
  .pp-primary {
    border-color: rgb(var(--ns-teal-400, 45 212 191));
    color: rgb(var(--ns-zinc-900, 6 35 31));
    background: rgb(var(--ns-teal-400, 45 212 191));
    font-weight: 700;
  }
  .pp-primary:hover:not(:disabled) {
    color: rgb(var(--ns-zinc-900, 6 35 31));
    background: rgb(var(--ns-teal-300, 94 234 212));
  }
  .pp-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }
</style>
