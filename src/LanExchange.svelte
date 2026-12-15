<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import {
    lanAnswer,
    lanConfirm,
    lanConnect,
    lanDisconnect,
    lanSend,
    lanStart,
    lanStatus,
    lanStop,
    type LanStatus,
    type NspPackage,
  } from "./lib/api";

  export let packages: NspPackage[];
  export let title: (item: NspPackage) => string;
  export let size: (bytes: number) => string;
  export let describe: (cause: unknown) => string;
  export let onClose: () => void;
  export let onReceived: () => void;

  let status: LanStatus | null = null;
  let error = "";
  let address = "";
  let connecting = false;
  let timer: number | undefined;
  let closed = false;
  let lastNotice: string | null = null;

  $: session = status?.session ?? null;
  $: busy = Boolean(session?.transfer || session?.waiting_title || session?.incoming_offer);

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

  async function connect(target: string) {
    connecting = true;
    await run(() => lanConnect(target));
    connecting = false;
  }

  onMount(() => {
    // Listening starts with this window and ends with it.
    void run(lanStart).then(() => {
      // Closed while it was starting: the stop sent then came too early.
      if (closed) void lanStop();
      else void refresh();
    });
  });

  onDestroy(() => {
    closed = true;
    window.clearTimeout(timer);
    void lanStop();
  });
</script>

<div class="library-manager" role="dialog" aria-modal="true" aria-labelledby="lan-title">
  <header>
    <div>
      <p class="eyebrow">LOCAL NETWORK</p>
      <h2 id="lan-title">Обмен по локальной сети</h2>
      {#if status?.enabled}
        <p class="lan-hint">
          Это устройство: <strong>{status.device_name}</strong>{status.address ? ` · ${status.address}` : ""}.
          Его видно другим, пока открыто это окно.
        </p>
      {/if}
    </div>
    <button type="button" on:click={onClose}>ЗАКРЫТЬ</button>
  </header>

  {#if error}
    <div class="error-message" role="alert">{error}</div>
  {/if}

  <div class="library-manager-list">
    {#if !status?.enabled}
      <article><p>Включаю обмен…</p></article>
    {:else if !session}
      {#if status.notice}
        <article role="status"><p>{status.notice}</p></article>
      {/if}
      <article>
        <h3>Устройства рядом</h3>
        {#if status.peers.length === 0}
          <p>
            {status.discovery ? "Ищу… " : "Автопоиск недоступен. "}Откройте это окно на втором устройстве в той же сети.
          </p>
        {/if}
        {#each status.peers as peer (peer.id)}
          <div class="library-manager-item">
            <div><strong>{peer.name}</strong><small>{peer.address}</small></div>
            <div class="library-manager-actions">
              <button type="button" disabled={connecting} on:click={() => connect(`${peer.address}:${peer.port}`)}>
                ПОДКЛЮЧИТЬСЯ
              </button>
            </div>
          </div>
        {/each}
      </article>
      <article>
        <h3>По адресу</h3>
        <p>Если устройство не нашлось, введите адрес, который оно показывает.</p>
        <form class="lan-address" on:submit|preventDefault={() => connect(address)}>
          <input bind:value={address} placeholder="192.168.1.10:40123" autocomplete="off" aria-label="Адрес устройства" />
          <button type="submit" disabled={connecting || !address.trim()}>
            {connecting ? "…" : "ПОДКЛЮЧИТЬСЯ"}
          </button>
        </form>
      </article>
    {:else if !session.code}
      <article>
        <p>Соединяюсь…</p>
        <button type="button" on:click={() => run(lanDisconnect)}>ОТМЕНА</button>
      </article>
    {:else if !session.paired}
      <article>
        <h3>Сверьте код с устройством «{session.peer_name}»</h3>
        <p class="lan-code">{session.code}</p>
        <p>Подтверждайте, только если на обоих экранах одни и те же цифры.</p>
        <div class="lan-buttons">
          <button type="button" disabled={session.confirmed} on:click={() => run(lanConfirm)}>
            {session.confirmed ? "ЖДУ ВТОРОЕ УСТРОЙСТВО…" : "КОДЫ СОВПАДАЮТ"}
          </button>
          <button type="button" on:click={() => run(lanDisconnect)}>НЕ СОВПАДАЮТ</button>
        </div>
      </article>
    {:else}
      <article>
        <div class="library-manager-module-heading">
          <div>
            <h3>Соединено с «{session.peer_name}»</h3>
            <p>Передача зашифрована.</p>
          </div>
          <button type="button" on:click={() => run(lanDisconnect)}>ОТКЛЮЧИТЬСЯ</button>
        </div>
        {#if session.incoming_offer}
          <div class="library-manager-item" role="alert">
            <div>
              <strong>Вам передают «{session.incoming_offer.title}»</strong>
              <small>{size(session.incoming_offer.size)}{session.incoming_offer.sealed ? " · с паролем" : ""}</small>
            </div>
            <div class="library-manager-actions">
              <button type="button" on:click={() => run(() => lanAnswer(true))}>ПРИНЯТЬ</button>
              <button type="button" on:click={() => run(() => lanAnswer(false))}>ОТКЛОНИТЬ</button>
            </div>
          </div>
        {/if}
        {#if session.waiting_title}
          <p role="status">Жду согласия на «{session.waiting_title}»…</p>
        {/if}
        {#if session.transfer}
          <p role="status">
            {session.transfer.incoming ? "Принимаю" : "Отправляю"} «{session.transfer.title}»:
            {size(session.transfer.done)} из {size(session.transfer.total)}
          </p>
          <progress max={session.transfer.total} value={session.transfer.done}></progress>
        {/if}
        {#if session.notice}
          <p role="status">{session.notice}</p>
        {/if}
      </article>
      <article>
        <h3>Отправить пакет</h3>
        {#if packages.length === 0}
          <p>На этом устройстве пока нет сохранённых пакетов.</p>
        {/if}
        {#each packages as item (item.container_id)}
          <div class="library-manager-item">
            <div>
              <strong>{title(item)}</strong>
              <small>{item.module_title ?? (item.is_sealed ? "с паролем" : "")} · {size(item.file_size)}</small>
            </div>
            <div class="library-manager-actions">
              <button type="button" disabled={busy} on:click={() => run(() => lanSend(item.container_id))}>ОТПРАВИТЬ</button>
            </div>
          </div>
        {/each}
      </article>
    {/if}
  </div>
</div>

<style>
  .lan-hint { margin-top: 8px; color: rgb(var(--ns-zinc-500, 104 118 109)); font-size: 10px; overflow-wrap: anywhere; }
  .lan-code { margin: 18px 0; font-size: 34px; letter-spacing: 0.12em; color: rgb(var(--ns-teal-400, 45 212 191)); }
  .lan-buttons, .lan-address { display: flex; flex-wrap: wrap; gap: 10px; margin-top: 14px; }
  .lan-address input { flex: 1; min-width: 180px; padding: 9px 12px; border: 1px solid rgb(var(--ns-zinc-600, 61 87 72)); color: inherit; background: rgb(var(--ns-zinc-950, 10 17 13)); }
  article button { padding: 9px 12px; border: 1px solid rgb(var(--ns-zinc-600, 61 87 72)); color: rgb(var(--ns-teal-400, 45 212 191)); background: rgb(var(--ns-zinc-950, 10 17 13)); font-size: 9px; letter-spacing: 0.1em; }
  article button:disabled { opacity: 0.5; }
  progress { width: 100%; margin-top: 8px; accent-color: rgb(var(--ns-teal-400, 45 212 191)); }
</style>
