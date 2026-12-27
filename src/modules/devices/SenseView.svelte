<script lang="ts">
  import { onDestroy } from "svelte";
  import { t } from "../../lib/i18n";
  import type { ModuleHost } from "../types";
  import { deviceSense, deviceVoice, type Device, type Picture, type Right, type Senses, type Sound } from "./api";
  import { speak, type Speech } from "./speech";

  export let device: Device;
  export let host: ModuleHost;
  export let visible: boolean;
  /** What this one is allowed there, and what of it is ready. */
  export let allows: Right[];
  export let senses: Senses;

  const RING = 30_000;

  /** Seconds of sound kept ahead, against an uneven network. */
  const AHEAD = 0.25;
  const TOO_FAR = 1.2;

  let error = "";
  let audio: AudioContext | null = null;
  let gain: GainNode | null = null;
  let loudness = 3;
  let looking = false;
  let front = false;
  let seen = false;
  let canvas: HTMLCanvasElement;
  /** A turn of asking ends when its number is no longer the current one. */
  let ringing: number | undefined;
  let speech: Speech | null = null;
  let opening = false;
  let hearing = 0;
  let watching = 0;

  $: if (gain) gain.gain.value = loudness;
  // Out of sight nothing goes on over there.
  $: if (!visible) {
    stopListening();
    stopLooking();
    stopSpeaking();
    stopRinging();
  }

  const pause = (ms: number) => new Promise((done) => window.setTimeout(done, ms));
  const bytes = (text: string) => Uint8Array.from(atob(text), (char) => char.charCodeAt(0));

  async function listen() {
    error = "";
    const turn = ++hearing;
    // Made in the press itself, or the engine keeps it silent.
    const context = new AudioContext();
    audio = context;
    gain = context.createGain();
    const limiter = context.createDynamicsCompressor();
    gain.connect(limiter).connect(context.destination);
    void context.resume();
    let after: number | null = null;
    let next = 0;
    try {
      while (turn === hearing) {
        const answer: Sound = await deviceSense<Sound>(device.id, { sense: "listen", after });
        if (turn !== hearing) break;
        after = answer.next;
        const raw = bytes(answer.sound);
        const samples = new DataView(raw.buffer);
        const length = raw.length >> 1;
        // Behind by too much, it lets a piece go rather than lag for ever.
        if (length && next - context.currentTime < TOO_FAR) {
          const buffer = context.createBuffer(1, length, answer.rate);
          const channel = buffer.getChannelData(0);
          for (let i = 0; i < length; i++) channel[i] = samples.getInt16(i * 2, true) / 32768;
          const source = context.createBufferSource();
          source.buffer = buffer;
          source.connect(gain);
          if (next < context.currentTime) next = context.currentTime + AHEAD;
          source.start(next);
          next += buffer.duration;
        }
        await pause(200);
      }
    } catch (cause) {
      if (turn === hearing) {
        error = host.describeError(cause);
        stopListening();
      }
    }
  }

  function stopListening() {
    if (!audio) return;
    hearing += 1;
    void audio.close();
    audio = null;
    gain = null;
    void deviceSense(device.id, { sense: "listen", stop: true }).catch(() => {});
  }

  async function look() {
    error = "";
    looking = true;
    seen = false;
    const turn = ++watching;
    let after = 0;
    try {
      while (turn === watching) {
        const answer: Picture = await deviceSense<Picture>(device.id, { sense: "look", front, after });
        if (turn !== watching) break;
        after = answer.next;
        if (answer.picture) await draw(answer.picture, answer.turn ?? 0, turn);
        await pause(200);
      }
    } catch (cause) {
      if (turn === watching) {
        error = host.describeError(cause);
        stopLooking();
      }
    }
  }

  async function draw(picture: string, angle: number, turn: number) {
    const image = new Image();
    image.src = `data:image/jpeg;base64,${picture}`;
    await image.decode();
    const paper = canvas?.getContext("2d");
    if (!paper || turn !== watching) return;
    const lying = angle % 180 !== 0;
    canvas.width = lying ? image.height : image.width;
    canvas.height = lying ? image.width : image.height;
    paper.translate(canvas.width / 2, canvas.height / 2);
    paper.rotate((angle * Math.PI) / 180);
    paper.drawImage(image, -image.width / 2, -image.height / 2);
    seen = true;
  }

  function stopLooking() {
    if (!looking) return;
    watching += 1;
    looking = false;
    void deviceSense(device.id, { sense: "look", stop: true }).catch(() => {});
  }

  function turnAround() {
    front = !front;
    void look();
  }

  const hush = () => void deviceVoice(device.id, { voice: "stop" }).catch(() => {});

  async function ring() {
    error = "";
    stopSpeaking();
    try {
      await deviceVoice(device.id, { voice: "ring" });
      window.clearTimeout(ringing);
      ringing = window.setTimeout(() => (ringing = undefined), RING);
    } catch (cause) {
      error = host.describeError(cause);
    }
  }

  function stopRinging() {
    if (ringing === undefined) return;
    window.clearTimeout(ringing);
    ringing = undefined;
    hush();
  }

  async function startSpeaking() {
    error = "";
    window.clearTimeout(ringing);
    ringing = undefined;
    opening = true;
    try {
      const started = await speak(
        (sound) => deviceVoice(device.id, { voice: "say", sound }),
        (cause) => {
          error = host.describeError(cause);
          stopSpeaking();
        },
      );
      // Left while the system was asking for the microphone.
      if (gone || !visible) started.stop();
      else speech = started;
    } catch {
      error = $t("Нет доступа к микрофону этого устройства");
    }
    opening = false;
  }

  function stopSpeaking() {
    if (!speech) return;
    speech.stop();
    speech = null;
    // What was said is heard to its end: the other side falls silent by itself.
  }

  let gone = false;
  onDestroy(() => {
    gone = true;
    stopListening();
    stopLooking();
    stopSpeaking();
    stopRinging();
  });
</script>

<div class="card-body">
  <div class="card-title">
    <b>{$t("Найти устройство")}</b>
    <small>{$t("С него можно позвонить, поговорить, послушать и посмотреть")}</small>
  </div>
  {#if (allows.includes("microphone") && !senses.microphone) || (allows.includes("camera") && !senses.camera)}
    <div class="small muted">{$t("Не всё там наготове: откройте на «{name}» клиент, Android включает микрофон и камеру только с экрана", { name: device.name })}</div>
  {/if}
  <div class="row-actions">
    {#if senses.speaker}
      {#if ringing !== undefined}
        <button type="button" class="btn sm" on:click={stopRinging}>{$t("Не звонить")}</button>
      {:else}
        <button type="button" class="btn sm" on:click={ring}>{$t("Позвонить")}</button>
      {/if}
      {#if speech}
        <button type="button" class="btn pri sm" on:click={stopSpeaking}>{$t("Замолчать")}</button>
      {:else}
        <button type="button" class="btn sm" disabled={opening} on:click={startSpeaking}>{$t("Говорить")}</button>
      {/if}
    {/if}
    {#if audio}
      <button type="button" class="btn sm" on:click={stopListening}>{$t("Не слушать")}</button>
    {:else if senses.microphone}
      <button type="button" class="btn sm" on:click={listen}>{$t("Слушать")}</button>
    {/if}
    {#if looking}
      <button type="button" class="btn sm" on:click={stopLooking}>{$t("Закрыть камеру")}</button>
      <button type="button" class="btn sm" on:click={turnAround}>{front ? $t("Задняя камера") : $t("Передняя камера")}</button>
    {:else if senses.camera}
      <button type="button" class="btn sm" on:click={look}>{$t("Камера")}</button>
    {/if}
  </div>
  {#if speech}
    <div class="small muted" role="status">{$t("Говорите: вас слышно там вслух")}</div>
  {/if}
  {#if audio}
    <label class="loudness">
      <span>{$t("Громкость")}</span>
      <input type="range" min="1" max="12" step="0.5" bind:value={loudness} />
    </label>
  {/if}
  {#if looking}
    {#if !seen}<div class="small muted">{$t("Включаю камеру…")}</div>{/if}
    <canvas bind:this={canvas} class:hidden={!seen} aria-label={$t("Что видит камера")}></canvas>
  {/if}
  {#if error}<div class="small" role="alert">{error}</div>{/if}
</div>

<style>
  .loudness {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--muted);
    font-size: 12px;
  }

  .loudness input {
    flex: 1;
    min-width: 0;
    accent-color: var(--accent);
  }

  canvas {
    max-width: 100%;
    max-height: 70vh;
    justify-self: center;
  }

  .hidden {
    display: none;
  }
</style>
