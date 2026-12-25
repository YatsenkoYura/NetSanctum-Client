<script lang="ts">
  import { t } from "../../lib/i18n";
  import type { ModuleHost } from "../types";
  import LanExchange from "./LanExchange.svelte";
  import { exchangeOn, lanState } from "./state";

  export let host: ModuleHost;
</script>

<div class="head"><h1>{$t("Обмен по сети")}</h1></div>
<div class="section">
  {#if $exchangeOn}
    <LanExchange
      packages={host.packages}
      title={host.packageTitle}
      subtitle={host.packageSubtitle}
      size={host.formatSize}
      describe={host.describeError}
      onReceived={host.reloadPackages}
      onStatus={(status) => lanState.set(status)}
      onStop={() => exchangeOn.set(false)}
      mobile={host.mobile}
    />
  {:else}
    <article class="card">
      <div class="card-head">
        <div class="card-title">
          <b>{$t("Обмен выключен")}</b>
          <small>{$t("Пока обмен включён, это устройство видно другим в той же сети")}</small>
        </div>
        <button type="button" class="btn pri sm" on:click={() => exchangeOn.set(true)}>{$t("Включить обмен")}</button>
      </div>
      <div class="card-body small muted">
        {$t("Передаются пакеты из библиотеки и любые файлы и папки. Передача шифруется, а каждое соединение подтверждается одинаковым кодом на обоих экранах. Пакеты с паролем передаются запечатанными.")}
      </div>
    </article>
  {/if}
</div>
