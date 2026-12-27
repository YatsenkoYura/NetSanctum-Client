<script lang="ts">
  import { onDestroy } from "svelte";
  import { t, tm } from "../../lib/i18n";
  import type { ModuleHost } from "../types";
  import SenseView from "./SenseView.svelte";
  import {
    deviceMedia,
    deviceState,
    deviceTab,
    devicesAllow,
    devicesForget,
    devicesLook,
    type Device,
    type MediaCommand,
    type RemoteState,
    type RemoteTab,
    type Right,
  } from "./api";

  export let device: Device;
  export let host: ModuleHost;
  export let visible: boolean;
  export let onChange: () => void;
  export let onLook: (tab: RemoteTab) => void;

  $: rights = all.filter((right) => !right.phone || host.mobile);

  const all: { id: Right; title: string; detail: string; phone?: boolean }[] = [
    { id: "media", title: "Управлять музыкой и видео", detail: "Видеть, что здесь играет, ставить на паузу, переключать, менять громкость" },
    { id: "tabs", title: "Видеть вкладки и управлять ими", detail: "Всё, что в них открыто, включая пакеты с паролем, и нажимать там за вас. Пароли в полях не передаются" },
    { id: "speaker", phone: true, title: "Звонить и говорить отсюда вслух", detail: "Громко, даже в беззвучном режиме и с наушниками. В уведомлении видно, кто зовёт, и есть кнопка «Тихо»" },
    { id: "microphone", phone: true, title: "Слушать микрофон", detail: "Чтобы найти это устройство по звукам вокруг. Уведомление о готовности висит всё время" },
    { id: "camera", phone: true, title: "Смотреть через камеру", detail: "Чтобы увидеть, где оно лежит. Уведомление такое же" },
    { id: "info", title: "Видеть состояние", detail: "Модель, заряд и свободное место" },
  ];

  let state: RemoteState | null = null;
  let error = "";
  let opened = false;
  let forgetting = false;
  let timer: number | undefined;
  let closed = false;
  let asking = false;
  /** While a slider is held, an answer must not move it. */
  let held = false;

  $: media = state?.media ?? null;
  $: watch(device.online && visible);

  function watch(on: boolean) {
    window.clearTimeout(timer);
    if (on) void ask();
    if (!device.online) state = null;
  }

  async function ask() {
    window.clearTimeout(timer);
    if (asking || closed) return;
    asking = true;
    try {
      const next = await deviceState(device.id);
      if (!held) state = next;
      error = "";
    } catch (cause) {
      if (device.online) error = host.describeError(cause);
    }
    asking = false;
    if (!closed && device.online && visible) timer = window.setTimeout(ask, 2000);
  }

  async function control(command: MediaCommand) {
    error = "";
    try {
      await deviceMedia(device.id, command);
    } catch (cause) {
      error = host.describeError(cause);
      return;
    }
    // The player takes a moment to change.
    window.clearTimeout(timer);
    timer = window.setTimeout(ask, 350);
  }

  async function run(action: () => Promise<unknown>) {
    error = "";
    try {
      await action();
    } catch (cause) {
      error = host.describeError(cause);
    }
    onChange();
  }

  async function tabDo(tab: RemoteTab, command: "show" | "close", look = false) {
    error = "";
    try {
      await deviceTab(device.id, tab.id, command);
      if (look) onLook(tab);
      else await ask();
    } catch (cause) {
      error = host.describeError(cause);
    }
  }

  function slide(act: "seek" | "volume", input: HTMLInputElement) {
    held = false;
    void control({ act, value: Math.round(Number(input.value)) });
  }

  function clock(seconds: number): string {
    const whole = Math.max(0, Math.floor(seconds));
    const minutes = Math.floor(whole / 60);
    const rest = String(whole % 60).padStart(2, "0");
    return minutes >= 60 ? `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, "0")}:${rest}` : `${minutes}:${rest}`;
  }

  $: about = state?.info
    ? [
        state.info.model,
        state.info.battery === null ? null : $t(state.info.charging ? "заряд {n}%, заряжается" : "заряд {n}%", { n: state.info.battery }),
        state.info.storage_free === null ? null : $t("свободно {size}", { size: host.formatSize(state.info.storage_free) }),
      ].filter(Boolean).join(" · ")
    : "";

  onDestroy(() => {
    closed = true;
    window.clearTimeout(timer);
  });
</script>

<article class="card">
  <div class="card-head">
    <div class="card-title">
      <b>{device.name}</b>
      <small>{device.online ? about || $t("на связи") : !device.heard ? $t("не на связи, ищу…") : device.trouble ? $t("видно в сети, но не подключается") : $t("нашлось, подключаюсь…")}</small>
    </div>
    <button type="button" class="btn sm" aria-expanded={opened} on:click={() => { opened = !opened; forgetting = false; }}>{$t("Доступ")}</button>
  </div>

  {#if error}
    <div class="card-body small" role="alert">{error}</div>
  {/if}

  {#if !device.online && (device.trouble || !device.heard)}
    <div class="card-row">
      <div class="card-title">
        <small role="status">
          {device.heard && device.trouble
            ? $tm(device.trouble)
            : $t("Откройте клиент на «{name}» и проверьте, что связь там включена и сеть та же. Подключится само", { name: device.name })}
        </small>
      </div>
      <button type="button" class="btn sm" on:click={() => run(devicesLook)}>{$t("Искать сейчас")}</button>
    </div>
  {/if}

  {#if device.online && state}
    {#if !state.allows.includes("media")}
      <div class="card-body small muted">
        {$t("Чтобы управлять музыкой отсюда, откройте этот раздел на «{name}», нажмите «Доступ» и разрешите.", { name: device.name })}
      </div>
    {:else if !media}
      <div class="card-body small muted">{$t("Там ничего не играет")}</div>
    {:else}
      <div class="card-body">
        <div class="card-title">
          <b>{media.title ?? (media.playing ? $t("Что-то играет") : $t("Ничего не играет"))}</b>
          <small>{[media.artist, media.app].filter(Boolean).join(" · ")}</small>
        </div>
        {#if media.duration && media.position !== null}
          <div class="line">
            <span>{clock(media.position)}</span>
            <input
              type="range"
              min="0"
              max={media.duration}
              value={media.position}
              aria-label={$t("Место в записи")}
              on:input={() => (held = true)}
              on:change={(event) => slide("seek", event.currentTarget)}
            />
            <span>{clock(media.duration)}</span>
          </div>
        {/if}
        <div class="keys">
          <button type="button" class="btn" aria-label={$t("Предыдущий")} on:click={() => control({ act: "previous" })}>
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 5v14M19 5 9 12l10 7z" /></svg>
          </button>
          <button type="button" class="btn pri" aria-label={media.playing ? $t("Пауза") : $t("Играть")} on:click={() => control({ act: media?.playing ? "pause" : "play" })}>
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d={media.playing ? "M8 5v14M16 5v14" : "M7 4l13 8-13 8z"} /></svg>
          </button>
          <button type="button" class="btn" aria-label={$t("Следующий")} on:click={() => control({ act: "next" })}>
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M18 5v14M5 5l10 7-10 7z" /></svg>
          </button>
        </div>
        {#if media.volume !== null}
          <div class="line">
            <span>{$t("Громкость")}</span>
            <input
              type="range"
              min="0"
              max="100"
              value={media.volume}
              aria-label={$t("Громкость")}
              on:input={() => (held = true)}
              on:change={(event) => slide("volume", event.currentTarget)}
            />
            <span>{media.volume}%</span>
          </div>
        {/if}
      </div>
    {/if}
  {/if}

  {#if device.online && state?.senses}
    <SenseView {device} senses={state.senses} allows={state.allows} {host} {visible} />
  {/if}

  {#if device.online && state?.tabs}
    {#each state.tabs as tab (tab.id)}
      <div class="card-row">
        <div class="card-title">
          <b>{tab.title}</b>
          <small>{tab.kind}{tab.shown ? ` · ${$t("на экране")}` : tab.asleep ? ` · ${$t("спит")}` : ""}</small>
        </div>
        <div class="row-actions">
          <!-- One asleep has no page to look at until it is shown there. -->
          <button type="button" class="btn sm" on:click={() => (tab.asleep ? tabDo(tab, "show", true) : onLook(tab))}>{$t("Открыть здесь")}</button>
          {#if !tab.shown}<button type="button" class="btn sm" on:click={() => tabDo(tab, "show")}>{$t("Показать там")}</button>{/if}
          <button type="button" class="btn sm" on:click={() => tabDo(tab, "close")}>{$t("Закрыть")}</button>
        </div>
      </div>
    {:else}
      <div class="card-body small muted">{$t("Открытых вкладок там нет")}</div>
    {/each}
  {/if}

  {#if opened}
    <div class="card-body small muted">{$t("Что «{name}» может делать с этим устройством:", { name: device.name })}</div>
    {#each rights as right (right.id)}
      <div class="card-row">
        <div class="card-title"><b>{$t(right.title)}</b><small>{$t(right.detail)}</small></div>
        <label class="check">
          <input
            class="switch"
            type="checkbox"
            role="switch"
            aria-label={$t(right.title)}
            checked={device.allows.includes(right.id)}
            on:change={(event) => run(() => devicesAllow(device.id, right.id, event.currentTarget.checked))}
          />
        </label>
      </div>
    {/each}
    <div class="card-row actions">
      {#if forgetting}
        <div class="card-title"><small>{$t("Чтобы связать их снова, понадобится новый код")}</small></div>
        <button type="button" class="btn bad sm" on:click={() => run(() => devicesForget(device.id))}>{$t("Да, забыть")}</button>
        <button type="button" class="btn sm" on:click={() => (forgetting = false)}>{$t("Отмена")}</button>
      {:else}
        <button type="button" class="btn sm" on:click={() => (forgetting = true)}>{$t("Забыть устройство")}</button>
      {/if}
    </div>
  {/if}
</article>

<style>
  .line {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--muted);
    font-size: 12px;
    font-variant-numeric: tabular-nums;
  }

  .line input {
    flex: 1;
    min-width: 0;
    accent-color: var(--accent);
  }

  .keys {
    display: flex;
    justify-content: center;
    gap: 10px;
  }

  .keys .btn {
    min-width: 56px;
    min-height: 44px;
    justify-content: center;
  }

  .keys svg {
    width: 20px;
    height: 20px;
    fill: currentColor;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linejoin: round;
    stroke-linecap: round;
  }
</style>
