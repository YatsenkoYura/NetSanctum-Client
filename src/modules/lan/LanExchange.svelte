<script lang="ts">
  import { open as pickPaths } from "@tauri-apps/plugin-dialog";
  import { onDestroy, onMount } from "svelte";
  import {
    lanAnswer,
    lanConfirm,
    lanConnect,
    lanDisconnect,
    lanSend,
    lanSendDeviceFiles,
    lanSendFiles,
    lanStart,
    lanStatus,
    lanStop,
    type LanStatus,
  } from "./api";
  import type { NspPackage } from "../../lib/api";

  export let packages: NspPackage[];
  export let title: (item: NspPackage) => string;
  export let subtitle: (item: NspPackage) => string;
  export let size: (bytes: number) => string;
  export let describe: (cause: unknown) => string;
  export let onReceived: () => void;
  export let onStatus: (status: LanStatus | null) => void = () => {};
  export let onStop: () => void;
  export let mobile = false;

  let status: LanStatus | null = null;
  let error = "";
  let address = "";
  let connecting = false;
  let timer: number | undefined;
  let closed = false;
  let lastNotice: string | null = null;

  $: session = status?.session ?? null;
  $: busy = Boolean(session?.transfer || session?.waiting_title || session?.incoming_offer);
  $: onStatus(status);

  async function refresh() {
    try {
      const next = await lanStatus();
      // Every finished transfer leaves a notice; the library may have changed.
      const notice = next.session?.notice ?? next.notice;
      if (notice && notice !== lastNotice) onReceived();
      lastNotice = notice;
      status = next;
    } catch (cause) {
      error = describe(cause);
    }
    if (!closed) timer = window.setTimeout(refresh, 700);
  }

  async function run(action: () => Promise<unknown>) {
    error = "";
    try {
      await action();
    } catch (cause) {
      error = describe(cause);
    }
  }

  // Desktop: files or one folder from the system dialog; Android: documents
  // from the system picker, read in place.
  async function sendFiles(folder: boolean) {
    if (mobile) {
      await run(lanSendDeviceFiles);
      return;
    }
    const picked = await pickPaths({
      multiple: !folder,
      directory: folder,
      title: folder ? "Папка для отправки" : "Файлы для отправки",
    });
    const paths = Array.isArray(picked) ? picked : picked ? [picked] : [];
    if (paths.length) await run(() => lanSendFiles(paths));
  }

  async function acceptInto() {
    const folder = await pickPaths({ directory: true, multiple: false, title: "Куда сохранить файлы" });
    if (typeof folder === "string") await run(() => lanAnswer(true, folder));
  }

  async function connect(target: string) {
    connecting = true;
    await run(() => lanConnect(target));
    connecting = false;
  }

  // Refused when the whole module was switched off, which stopped it already.
  function stop() {
    lanStop().catch(() => {});
  }

  onMount(() => {
    // Listening starts with this panel and ends with it.
    void run(lanStart).then(() => {
      // Closed while it was starting: the stop sent then came too early.
      if (closed) stop();
      else void refresh();
    });
  });

  onDestroy(() => {
    closed = true;
    window.clearTimeout(timer);
    onStatus(null);
    stop();
  });
</script>

<div class="cards">
  <article class="card">
    <div class="card-head">
      <div class="card-title">
        <b>{status?.enabled ? "Это устройство видно в сети" : "Включаю обмен…"}</b>
        {#if status?.enabled}
          <small>{status.device_name}{status.address ? ` · ${status.address}` : ""}</small>
        {/if}
      </div>
      <button type="button" class="btn sm" on:click={onStop}>Выключить</button>
    </div>
  </article>

  {#if error}
    <div class="alert" role="alert">{error}</div>
  {/if}

  {#if status?.enabled}
    {#if !session}
      {#if status.notice}
        <div class="note-line" role="status">{status.notice}</div>
      {/if}
      <article class="card">
        <div class="card-head">
          <div class="card-title">
            <b>Устройства рядом</b>
            <small>
              {status.peers.length
                ? `нашлось: ${status.peers.length}`
                : status.discovery
                  ? "ищу… Откройте обмен на втором устройстве в той же сети"
                  : "автопоиск недоступен, подключитесь по адресу"}
            </small>
          </div>
        </div>
        {#each status.peers as peer (peer.id)}
          <div class="card-row">
            <div class="card-title"><b>{peer.name}</b><small>{peer.address}</small></div>
            <button type="button" class="btn sm" disabled={connecting} on:click={() => connect(`${peer.address}:${peer.port}`)}>
              Подключиться
            </button>
          </div>
        {/each}
      </article>
      <article class="card">
        <div class="card-head">
          <div class="card-title">
            <b>По адресу</b>
            <small>Если устройство не нашлось, введите адрес с его экрана</small>
          </div>
        </div>
        <form class="card-body inline-form" on:submit|preventDefault={() => connect(address)}>
          <input bind:value={address} placeholder="192.168.1.10:40123" autocomplete="off" aria-label="Адрес устройства" />
          <button type="submit" class="btn" disabled={connecting || !address.trim()}>
            {connecting ? "Соединяюсь…" : "Подключиться"}
          </button>
        </form>
      </article>
    {:else if !session.code}
      <article class="card">
        <div class="card-head">
          <div class="card-title"><b>Соединяюсь…</b></div>
          <button type="button" class="btn sm" on:click={() => run(lanDisconnect)}>Отмена</button>
        </div>
      </article>
    {:else if !session.paired}
      <article class="card">
        <div class="card-head">
          <div class="card-title">
            <b>Сверьте код с «{session.peer_name}»</b>
            <small>Подтверждайте, только если цифры на обоих экранах одинаковые</small>
          </div>
        </div>
        <div class="card-body">
          <div class="pair-code">{session.code}</div>
          <div class="two">
            <button type="button" class="btn pri" disabled={session.confirmed} on:click={() => run(lanConfirm)}>
              {session.confirmed ? "Жду второе устройство…" : "Коды совпадают"}
            </button>
            <button type="button" class="btn bad" on:click={() => run(lanDisconnect)}>Не совпадают</button>
          </div>
        </div>
      </article>
    {:else}
      <article class="card">
        <div class="card-head">
          <div class="card-title"><b>Соединено с «{session.peer_name}»</b><small>передача зашифрована</small></div>
          <button type="button" class="btn sm" on:click={() => run(lanDisconnect)}>Отключиться</button>
        </div>
        {#if session.incoming_offer}
          {@const offer = session.incoming_offer}
          <div class="card-body offer" role="alert">
            {#if offer.files > 0}
              <div>
                <b>Вам передают файлы: «{offer.title}»</b>
                <span class="muted small">{offer.files} шт. · {size(offer.size)}</span>
              </div>
              <ul class="file-sample">
                {#each offer.sample as path}<li>{path}</li>{/each}
                {#if offer.files > offer.sample.length}<li class="muted">и ещё {offer.files - offer.sample.length}</li>{/if}
              </ul>
              <div class="small muted">Сохранятся в «Загрузки/NetSanctum»{mobile ? "" : " или в папку, которую вы выберете"}. Существующие файлы не заменяются.</div>
              <div class="row-actions">
                <button type="button" class="btn pri" on:click={() => run(() => lanAnswer(true))}>Принять</button>
                {#if !mobile}<button type="button" class="btn" on:click={acceptInto}>Сохранить в…</button>{/if}
                <button type="button" class="btn" on:click={() => run(() => lanAnswer(false))}>Отклонить</button>
              </div>
            {:else}
              <div>
                <b>Вам передают «{offer.title}»</b>
                <span class="muted small">
                  {size(offer.size)}{offer.sealed ? " · с паролем" : ""}
                </span>
              </div>
              <div class="two">
                <button type="button" class="btn pri" on:click={() => run(() => lanAnswer(true))}>Принять</button>
                <button type="button" class="btn" on:click={() => run(() => lanAnswer(false))}>Отклонить</button>
              </div>
            {/if}
          </div>
        {/if}
        {#if session.waiting_title}
          <div class="card-body small" role="status">Жду согласия на «{session.waiting_title}»…</div>
        {/if}
        {#if session.transfer}
          <div class="card-body" role="status">
            <div class="small">
              {session.transfer.incoming ? "Принимаю" : "Отправляю"} «{session.transfer.title}»:
              {size(session.transfer.done)} из {size(session.transfer.total)}
            </div>
            {#if session.transfer.count > 0}
              <div class="small muted ellipsis">
                файл {session.transfer.index} из {session.transfer.count}{session.transfer.file ? ` · ${session.transfer.file}` : ""}
              </div>
            {/if}
            <div class="bar">
              <i style:width="{session.transfer.total ? (session.transfer.done / session.transfer.total) * 100 : 0}%"></i>
            </div>
          </div>
        {/if}
        {#if session.notice}
          <div class="card-body small accent" role="status">{session.notice}</div>
        {/if}
      </article>
      <article class="card">
        <div class="card-head">
          <div class="card-title">
            <b>Отправить файлы</b>
            <small>
              {session.peer_files
                ? mobile
                  ? "Любые файлы с этого устройства, сколько угодно за раз"
                  : "Любые файлы или папка целиком, с вложенными папками"
                : "На втором устройстве старая версия NetSanctum: обновите её, чтобы передавать файлы"}
            </small>
          </div>
          {#if session.peer_files}
            <div class="row-actions">
              <button type="button" class="btn sm" disabled={busy} on:click={() => sendFiles(false)}>{mobile ? "Выбрать файлы…" : "Файлы…"}</button>
              {#if !mobile}<button type="button" class="btn sm" disabled={busy} on:click={() => sendFiles(true)}>Папка…</button>{/if}
            </div>
          {/if}
        </div>
      </article>
      <article class="card">
        <div class="card-head">
          <div class="card-title">
            <b>Отправить пакет</b>
            <small>Получатель увидит название и размер и решит сам</small>
          </div>
        </div>
        {#if packages.length === 0}
          <div class="card-body small muted">На этом устройстве пока нет сохранённых пакетов.</div>
        {/if}
        {#each packages as item (item.container_id)}
          <div class="card-row">
            <div class="card-title">
              <b>{title(item)}</b>
              <small>{subtitle(item)} · {size(item.file_size)}{item.is_sealed ? " · с паролем" : ""}</small>
            </div>
            <button type="button" class="btn sm" disabled={busy} on:click={() => run(() => lanSend(item.container_id))}>
              Отправить
            </button>
          </div>
        {/each}
      </article>
    {/if}
  {/if}
</div>
