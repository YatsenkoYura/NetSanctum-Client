<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { t, tm } from "../../lib/i18n";
  import type { ModuleHost } from "../types";
  import DeviceCard from "./DeviceCard.svelte";
  import MirrorView from "./MirrorView.svelte";
  import {
    devicesAdd,
    devicesConfirm,
    devicesConnect,
    devicesNeeds,
    devicesRefuse,
    devicesRename,
    devicesStart,
    devicesStatus,
    devicesStop,
    type Device,
    type Needs,
    type RemoteTab,
  } from "./api";
  import { devicesState } from "./state";

  export let host: ModuleHost;

  let root: HTMLElement;
  let error = "";
  let busy = false;
  let timer: number | undefined;
  let closed = false;
  let needs: Needs = { titles: false, battery: false, senses: false };
  let name = "";
  let renaming = false;

  $: status = $devicesState;

  let looking: { device: Device; tab: RemoteTab } | null = null;
  $: if (!status?.on) looking = null;

  /** The section stays mounted behind the others; only one in sight asks devices. */
  let visible = false;

  async function refresh() {
    window.clearTimeout(timer);
    visible = !document.hidden && root?.offsetParent !== null;
    try {
      const next = await devicesStatus();
      if (closed) return;
      devicesState.set(next);
      if (visible && host.mobile && next.on) needs = await devicesNeeds();
    } catch {
      // The module is being switched off.
    }
    if (!closed) timer = window.setTimeout(refresh, visible ? 1000 : 5000);
  }

  async function run(action: () => Promise<unknown>) {
    error = "";
    busy = true;
    try {
      await action();
    } catch (cause) {
      error = host.describeError(cause);
    }
    busy = false;
    await refresh();
  }

  async function rename() {
    const next = name.trim();
    renaming = false;
    if (next && next !== status?.name) await run(() => devicesRename(next));
  }

  // Shown again after another section or program: at once, not at the next turn.
  let watcher: IntersectionObserver | undefined;
  const wake = () => void refresh();

  onMount(() => {
    void refresh();
    watcher = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting) && !visible) wake();
    });
    watcher.observe(root);
    document.addEventListener("visibilitychange", wake);
  });

  onDestroy(() => {
    closed = true;
    window.clearTimeout(timer);
    watcher?.disconnect();
    document.removeEventListener("visibilitychange", wake);
  });
</script>

<div bind:this={root}>
  <div class="head"><h1>{$t("Мои устройства")}</h1></div>
  {#if looking}
    <div class="section">
      <MirrorView device={looking.device} tab={looking.tab} {host} {visible} onClose={() => (looking = null)} />
    </div>
  {:else}
  <div class="section cards">
    {#if error}
      <div class="alert" role="alert">{error}</div>
    {/if}

    {#if !status?.on}
      <article class="card">
        <div class="card-head">
          <div class="card-title">
            <b>{$t("Связь выключена")}</b>
            <small>{$t("Включите её на каждом своём устройстве")}</small>
          </div>
          <button type="button" class="btn pri sm" disabled={busy} on:click={() => run(devicesStart)}>{$t("Включить связь")}</button>
        </div>
        <div class="card-body small muted">
          {$t("Устройства знакомятся один раз, по одинаковому коду на двух экранах, и дальше находят друг друга сами, пока они в одной сети. Что можно делать с устройством, решаете на нём самом, для каждого отдельно. Связь зашифрована и включается вместе с клиентом.")}
        </div>
      </article>
    {:else}
      <article class="card">
        <div class="card-head">
          {#if renaming}
            <form class="inline-form rename" on:submit|preventDefault={rename}>
              <!-- svelte-ignore a11y_autofocus -->
              <input bind:value={name} maxlength="40" autofocus aria-label={$t("Имя этого устройства")} />
              <button type="submit" class="btn sm">{$t("Сохранить")}</button>
            </form>
          {:else}
            <div class="card-title">
              <b>{status.name}</b>
              <small>{$t("это устройство, связь включена")}</small>
            </div>
            <div class="row-actions">
              <button type="button" class="btn sm" disabled={busy} on:click={() => { name = status?.name ?? ""; renaming = true; }}>{$t("Переименовать")}</button>
              <button type="button" class="btn sm" disabled={busy} on:click={() => run(devicesStop)}>{$t("Выключить")}</button>
            </div>
          {/if}
        </div>
        {#if needs.battery}
          <div class="card-row">
            <div class="card-title">
              <b>{$t("Android экономит батарею")}</b>
              <small>{$t("Чтобы связь не пропадала с выключенным экраном, найдите в списке клиент и снимите ограничение")}</small>
            </div>
            <button type="button" class="btn sm" on:click={() => run(() => devicesNeeds("battery"))}>{$t("Открыть настройки")}</button>
          </div>
        {/if}
        {#if needs.senses}
          <div class="card-row">
            <div class="card-title">
              <b>{$t("Микрофон и камера не наготове")}</b>
              <small>{$t("Вы разрешили их другому устройству, но Android их не даёт или вы остановили их в уведомлении. Нужен доступ к ним")}</small>
            </div>
            <button type="button" class="btn sm" on:click={() => run(() => devicesNeeds("senses"))}>{$t("Включить")}</button>
          </div>
        {/if}
        {#if needs.titles}
          <div class="card-row">
            <div class="card-title">
              <b>{$t("Названия треков из других приложений")}</b>
              <small>{$t("Android даёт их только вместе с доступом к уведомлениям. Сами уведомления клиент не читает. Без этого пауза и треки всё равно работают")}</small>
            </div>
            <button type="button" class="btn sm" on:click={() => run(() => devicesNeeds("titles"))}>{$t("Открыть настройки")}</button>
          </div>
        {/if}
      </article>

      {#if status.pairing}
        <article class="card">
          <div class="card-head">
            <div class="card-title">
              <b>{$t("Сверьте код с «{name}»", { name: status.pairing.name })}</b>
              <small>{$t("Подтверждайте, только если цифры на обоих экранах одинаковые")}</small>
            </div>
          </div>
          <div class="card-body">
            <div class="pair-code">{status.pairing.code}</div>
            <div class="two">
              <button type="button" class="btn pri" disabled={busy || status.pairing.confirmed} on:click={() => run(devicesConfirm)}>
                {status.pairing.confirmed ? $t("Жду второе устройство…") : $t("Коды совпадают")}
              </button>
              <button type="button" class="btn bad" on:click={() => run(devicesRefuse)}>{$t("Не совпадают")}</button>
            </div>
          </div>
        </article>
      {/if}

      {#each status.devices as device (device.id)}
        <DeviceCard {device} {host} {visible} onChange={refresh} onLook={(tab) => (looking = { device, tab })} />
      {/each}

      {#if !status.pairing}
        <article class="card">
          <div class="card-head">
            <div class="card-title">
              <b>{$t("Добавить устройство")}</b>
              <small>
                {status.adding
                  ? $t("ищу… Нажмите «Добавить устройство» и на втором, в той же сети")
                  : $t("Нажмите здесь и на втором устройстве, затем сверьте код")}
              </small>
            </div>
            <button type="button" class="btn sm" class:pri={!status.adding} disabled={busy} on:click={() => run(() => devicesAdd(!status?.adding))}>
              {status.adding ? $t("Отмена") : $t("Добавить устройство")}
            </button>
          </div>
          {#each status.nearby as peer (peer.id)}
            <div class="card-row">
              <div class="card-title"><b>{peer.name}</b></div>
              <button type="button" class="btn sm" disabled={busy} on:click={() => run(() => devicesConnect(peer.id))}>{$t("Подключиться")}</button>
            </div>
          {/each}
          {#if status.notice}
            <div class="card-body small" role="status">{$tm(status.notice)}</div>
          {/if}
        </article>
      {/if}
    {/if}
  </div>
  {/if}
</div>

<style>
  .rename {
    display: grid;
    flex: 1;
    gap: 8px;
  }
</style>
