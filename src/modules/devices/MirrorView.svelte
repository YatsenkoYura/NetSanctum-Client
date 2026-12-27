<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { t } from "../../lib/i18n";
  import type { ModuleHost } from "../types";
  import { deviceMirror, type Device, type RemoteTab } from "./api";
  import { MirrorPage, type Act } from "./mirror";

  export let device: Device;
  export let tab: RemoteTab;
  export let host: ModuleHost;
  export let visible: boolean;
  export let onClose: () => void;

  /** The text field pressed on the page: typed into here, then sent there. */
  interface Field { id: number; label: string; text: string; long: boolean; secret: boolean }

  const viewer = crypto.randomUUID();
  let frame: HTMLIFrameElement;
  let cover: HTMLElement;
  let page: MirrorPage | null = null;
  let title = tab.title;
  let error = "";
  let ready = false;
  let field: Field | null = null;
  let choice: { id: number; options: string[]; selected: number } | null = null;
  let acts: Act[] = [];
  let timer: number | undefined;
  let asking = false;
  let closed = false;

  $: if (visible && page) void ask();

  async function ask() {
    window.clearTimeout(timer);
    if (asking || closed || !page || !visible) return;
    asking = true;
    const sending = acts;
    acts = [];
    let pause = 400;
    try {
      const answer = await deviceMirror(device.id, tab.id, {
        viewer,
        epoch: page.epoch,
        seq: page.seq,
        acts: sending,
        want: [...page.want].slice(0, 40),
      });
      if (closed) return;
      page.apply(answer);
      title = answer.title || tab.title;
      ready = true;
      error = "";
      if (sending.length || answer.changes || answer.waiting || page.want.size) pause = 120;
    } catch (cause) {
      // What was lost is not known: the whole page next time.
      if (page) page.epoch = "";
      error = host.describeError(cause);
      pause = 2000;
    } finally {
      asking = false;
    }
    if (!closed) timer = window.setTimeout(ask, acts.length ? 0 : pause);
  }

  function act(one: Act) {
    // Of a row of scrolls only the last matters.
    if (one.k === "scroll") acts = acts.filter((other) => other.k !== "scroll" || other.i !== one.i);
    acts = [...acts, one];
    void ask();
  }

  // The frame gets no events: WebKit does not give those of a frame without
  // scripts to anyone. A cover above it takes them and looks up what is under.
  function point(event: MouseEvent) {
    const box = cover.getBoundingClientRect();
    return page?.at(event.clientX - box.left, event.clientY - box.top) ?? null;
  }

  function press(event: MouseEvent) {
    const hit = point(event);
    field = null;
    choice = null;
    if (!hit) return;
    const { element, id } = hit;
    if (element.localName === "select") {
      const select = element as HTMLSelectElement;
      choice = { id, options: [...select.options].map((option) => option.text), selected: select.selectedIndex };
      return;
    }
    if (element.localName === "textarea" || (element.localName === "input" && isText(element as HTMLInputElement))) {
      const input = element as HTMLInputElement;
      field = {
        id,
        label: input.placeholder || input.getAttribute("aria-label") || $t("Текст для поля"),
        text: input.value,
        long: element.localName === "textarea",
        secret: input.type === "password",
      };
    }
    if (element.localName === "input" && (element as HTMLInputElement).type === "range") {
      const range = element as HTMLInputElement;
      const [min, max] = [Number(range.min || 0), Number(range.max || 100)];
      act({ k: "value", i: id, v: min + (max - min) * hit.x });
      return;
    }
    act({ k: "click", i: id, x: hit.x, y: hit.y });
  }

  const isText = (input: HTMLInputElement) =>
    !["button", "submit", "reset", "checkbox", "radio", "range", "file", "image", "color", "hidden"].includes(input.type);

  let scrollTimer: number | undefined;
  function wheel(event: WheelEvent) {
    const unit = event.deltaMode === 1 ? 20 : event.deltaMode === 2 ? 400 : 1;
    scroll(point(event)?.element ?? null, event.deltaY * unit, event.deltaX * unit);
  }

  function scroll(from: Element | null, down: number, right: number) {
    const document = frame.contentDocument;
    if (!document || !page) return;
    let target: Element = document.scrollingElement ?? document.documentElement;
    for (let one = from; one && one !== document.body && one !== document.documentElement; one = one.parentElement) {
      const style = document.defaultView?.getComputedStyle(one);
      const down_ = one.scrollHeight > one.clientHeight + 1 && /auto|scroll/.test(style?.overflowY ?? "");
      const right_ = one.scrollWidth > one.clientWidth + 1 && /auto|scroll/.test(style?.overflowX ?? "");
      if ((down && down_) || (right && right_)) {
        target = one;
        break;
      }
    }
    target.scrollBy(right, down);
    // The page there follows, so what loads on scrolling loads.
    window.clearTimeout(scrollTimer);
    scrollTimer = window.setTimeout(() => {
      const room = target.scrollHeight - target.clientHeight;
      if (page && room > 0) act({ k: "scroll", i: page.idOf(target), v: target.scrollTop / room });
    }, 150);
  }

  // A finger drags the page; a tap comes as an ordinary click.
  let finger: { x: number; y: number; from: Element | null } | null = null;
  function touch(event: TouchEvent) {
    const one = event.touches[0];
    const box = cover.getBoundingClientRect();
    finger = one ? { x: one.clientX, y: one.clientY, from: page?.at(one.clientX - box.left, one.clientY - box.top)?.element ?? null } : null;
  }
  function drag(event: TouchEvent) {
    const one = event.touches[0];
    if (!finger || !one) return;
    event.preventDefault();
    scroll(finger.from, finger.y - one.clientY, finger.x - one.clientX);
    finger = { ...finger, x: one.clientX, y: one.clientY };
  }

  function sendField(enter: boolean) {
    if (!field) return;
    act({ k: "value", i: field.id, v: field.text });
    if (enter) act({ k: "enter", i: field.id });
    field = null;
  }

  function choose(index: number) {
    if (choice) act({ k: "value", i: choice.id, v: index });
    choice = null;
  }

  onMount(() => {
    const document = frame.contentDocument;
    if (!document) {
      error = $t("Не удалось открыть копию страницы");
      return;
    }
    // Without a doctype a page is laid out by the rules of the nineties.
    document.open();
    document.write("<!doctype html><html><head></head><body></body></html>");
    document.close();
    page = new MirrorPage(document);
    cover.addEventListener("wheel", (event) => { event.preventDefault(); wheel(event); }, { passive: false });
    cover.addEventListener("touchmove", drag, { passive: false });
  });

  onDestroy(() => {
    closed = true;
    window.clearTimeout(timer);
    window.clearTimeout(scrollTimer);
  });
</script>

<div class="mirror">
  <div class="strip">
    <button type="button" class="btn sm" on:click={onClose}>← {$t("К устройствам")}</button>
    <div class="card-title"><b>{title}</b><small>{$t("вкладка на «{name}»", { name: device.name })}</small></div>
  </div>
  {#if error}<div class="alert" role="alert">{error}</div>{/if}
  {#if field}
    <form class="strip" on:submit|preventDefault={() => sendField(!field?.long)}>
      <!-- svelte-ignore a11y_autofocus -->
      {#if field.long}<textarea bind:value={field.text} rows="3" autofocus aria-label={field.label} placeholder={field.label}></textarea>
      {:else if field.secret}<input type="password" bind:value={field.text} autofocus autocomplete="off" aria-label={field.label} placeholder={field.label} />
      {:else}<input bind:value={field.text} autofocus autocomplete="off" aria-label={field.label} placeholder={field.label} />{/if}
      <button type="button" class="btn sm" on:click={() => sendField(false)}>{$t("Вписать")}</button>
      {#if !field.long}<button type="submit" class="btn pri sm">{$t("Вписать и Enter")}</button>{/if}
    </form>
  {/if}
  {#if choice}
    <div class="strip">
      {#each choice.options as option, index}
        <button type="button" class="btn sm" class:pri={index === choice.selected} on:click={() => choose(index)}>{option}</button>
      {/each}
    </div>
  {/if}
  <div class="screen">
    <iframe bind:this={frame} sandbox="allow-same-origin" title={title} tabindex="-1"></iframe>
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div bind:this={cover} class="cover" on:click={press} on:touchstart={touch}></div>
    {#if !ready && !error}<div class="wait muted small">{$t("Получаю страницу…")}</div>{/if}
  </div>
</div>

<style>
  .mirror {
    display: flex;
    flex-direction: column;
    gap: 10px;
    height: calc(100vh - 160px);
    min-height: 320px;
  }

  .strip {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
  }

  .strip input,
  .strip textarea {
    flex: 1 1 220px;
    min-width: 0;
  }

  .screen {
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: #fff;
  }

  iframe,
  .cover {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    border: 0;
  }

  .cover {
    cursor: pointer;
    touch-action: none;
  }

  .wait {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    background: var(--surface);
  }
</style>
