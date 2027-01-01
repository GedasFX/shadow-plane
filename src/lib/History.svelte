<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { onMount, tick } from "svelte";
  import { clipThumbUrl, deleteClip, type HistoryRow, history, QUEUE_CHANGED, reencode, showInFolder } from "./api";
  import Compare from "./Compare.svelte";
  import GamesFilter from "./GamesFilter.svelte";
  import {
    bandText,
    canCompare,
    canPlay,
    encodedText,
    filterHistory,
    gradeOf,
    groupByDay,
    type HistoryFilter,
    historyFilters,
    historyGameCounts,
    saving,
    scoresText,
    sizesText,
    clockTime,
    whenText,
  } from "./history";
  import { AGAIN, encodingAgain } from "./jobs";
  import { failureText } from "./share";
  import Shared from "./Shared.svelte";
  import ShareMenu from "./ShareMenu.svelte";
  import { store as shares } from "./shares.svelte";
  import { store } from "./videos.svelte";
  import { fileName, formatLength } from "./library";

  let rows = $state<HistoryRow[]>([]);
  let error = $state("");
  let filter = $state<HistoryFilter>("all");
  let search = $state("");
  let games = $state<string[]>([]);
  let pickedId = $state<number | null>(null);
  let confirmingId = $state<number | null>(null);
  let viewing = $state<{ id: number; compared: boolean } | null>(null);
  let root: HTMLElement;

  // `shown`: this tab is the one on screen. `reveal`: a clip to pick, from the Library (a new object each time).
  type Props = { shown?: boolean; reveal?: { id: number } | null; oncopied?: () => void };

  let { shown: onscreen = true, reveal = null, oncopied = () => {} }: Props = $props();

  const listed = $derived(filterHistory(rows, { filter, search, games }));
  const groups = $derived(groupByDay(listed, new Date()));
  const picked = $derived(listed.find((r) => r.id === pickedId));
  const viewed = $derived(rows.find((r) => r.id === viewing?.id));
  const name = (r: HistoryRow) => r.title || r.file_name;

  let loads = 0;

  // Loads can overlap during a scan: only the latest one's answer counts.
  async function load() {
    const turn = ++loads;
    try {
      const latest = await history();
      if (turn !== loads) return;

      rows = latest;
      error = "";
    } catch (e) {
      if (turn === loads) error = `Couldn't load history: ${e}`;
    }
  }

  // The row's own buttons (play, show in folder) act alone; the stretched pick button is the keyboard's way in.
  const inButton = (e: MouseEvent) => (e.target as Element).closest("button:not(.pick)") !== null;

  function pickRow(id: number) {
    pickedId = id === pickedId ? null : id;
    confirmingId = null;
  }

  async function run(action: () => Promise<void>) {
    error = "";
    shares.error = "";
    try {
      await action();
    } catch (e) {
      error = String(e);
    }
  }

  $effect(() => {
    if (!onscreen) viewing = null;
  });

  // Show the clip: clear what could hide it, pick it, and bring its row into view.
  $effect(() => {
    if (!reveal) return;

    const id = reveal.id;
    filter = "all";
    search = "";
    games = [];
    confirmingId = null;
    pickedId = id;
    tick().then(() => root.querySelector(`[data-id="${id}"]`)?.scrollIntoView?.({ block: "center" }));
  });

  // A scan changes which originals are there, so a refreshed index loads the rows again.
  $effect(() => {
    void store.videos;
    load();
  });

  onMount(() => {
    const following = listen(QUEUE_CHANGED, load);
    following.catch(console.error);

    return () => {
      following.then((stop) => stop()).catch(() => {});
    };
  });
</script>

{#snippet shot(r: HistoryRow, large: boolean)}
  <button
    class="shot"
    class:large
    aria-label={canPlay(r) ? "Play" : "No file to play"}
    title={canPlay(r) ? "Play" : "No file to play"}
    disabled={!canPlay(r)}
    onclick={() => (viewing = { id: r.id, compared: false })}
  >
    {#if canPlay(r)}
      <img src={clipThumbUrl(r.id)} alt="" loading="lazy" />
      <span class="play">
        <svg aria-hidden="true" width="12" height="12" viewBox="0 0 24 24" fill="currentColor"
          ><path d="M7 4.5v15l12-7.5z" /></svg
        >
      </span>
    {/if}
    <span class="length">{formatLength(r.kept_s)}</span>
  </button>
{/snippet}

{#snippet again(r: HistoryRow, size: number)}
  {#if r.reencoding}
    <svg
      role="img"
      aria-label="Encoding again"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="var(--dim)"
      stroke-width="2.2"
      stroke-linecap="round"
      stroke-linejoin="round"
      style="flex: none"><title>{encodingAgain(r)}</title><path d={AGAIN[0]} /><path d={AGAIN[1]} /></svg
    >
  {/if}
{/snippet}

{#snippet folder(r: HistoryRow, size: string)}
  <button
    class="act {size}"
    aria-label="Show in folder"
    title="Show in folder"
    onclick={() => run(() => showInFolder(r.id))}
  >
    <svg
      aria-hidden="true"
      width="15"
      height="15"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linejoin="round"><path d="M3 6h6l2 2h10v11H3z" /></svg
    >
  </button>
{/snippet}

<div class="history" bind:this={root}>
  <main>
    <div class="body">
      <div class="toolbar">
        <label class="search">
          <svg
            aria-hidden="true"
            width="15"
            height="15"
            viewBox="0 0 24 24"
            fill="none"
            stroke="var(--dim)"
            stroke-width="2"
            stroke-linecap="round"><circle cx="11" cy="11" r="7" /><path d="M20 20l-3.5-3.5" /></svg
          >
          <input aria-label="Find a clip" placeholder="Find a clip" bind:value={search} />
        </label>
        <div class="filters" role="group" aria-label="Show">
          {#each historyFilters as f (f.id)}
            <button aria-pressed={filter === f.id} onclick={() => (filter = f.id)}>{f.name}</button>
          {/each}
        </div>
        <GamesFilter games={historyGameCounts(rows, filter, search)} bind:selected={games} />
      </div>
      {#if error || shares.error}
        <p class="note error" role="alert">{error || failureText(shares.error)}</p>
      {/if}
      {#each groups as group (group.day)}
        <h2>{group.day}</h2>
        <ul>
          {#each group.rows as r (r.id)}
            {@const grade = gradeOf(r)}
            {@const gain = saving(r)}
            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
            <li
              class="row"
              data-id={r.id}
              class:picked={r.id === pickedId}
              class:gone={r.deleted}
              onclick={(e) => !inButton(e) && pickRow(r.id)}
            >
              <button class="pick" aria-label="Details: {name(r)}" aria-pressed={r.id === pickedId}></button>
              {@render shot(r, false)}
              <span class="what">
                <span class="title">{@render again(r, 13)}<span class="name">{name(r)}</span></span>
                <span class="sub">{r.game} · {clockTime(r.finished_at)}</span>
              </span>
              <span class="mono" class:lost={sizesText(r) === "File not found"}>{sizesText(r)}</span>
              <span class="mono" class:green={gain?.tone === "green"}>{gain?.text ?? ""}</span>
              <span class="grade {grade.tone}" title={grade.tip}>{grade.words}</span>
              <span class="acts">
                {#if r.size !== null && !r.deleted}
                  {@render folder(r, "small")}
                {/if}
              </span>
            </li>
          {/each}
        </ul>
      {:else}
        {#if !error}
          <p class="note">Nothing here</p>
        {/if}
      {/each}
    </div>
  </main>
  {#if picked}
    {@const grade = gradeOf(picked)}
    {@const gain = saving(picked)}
    {@const scores = scoresText(picked)}
    {@const encoded = encodedText(picked)}
    {@const sizes = sizesText(picked)}
    <aside aria-label={name(picked)}>
      <div class="details">
        {@render shot(picked, true)}
        <span class="head">
          <span class="title big">{@render again(picked, 15)}<span class="name">{name(picked)}</span></span>
          <span class="sub">{picked.game} · {whenText(picked.finished_at, new Date())}</span>
        </span>
        <span class="verdict">
          <span class="grade {grade.tone}" title={grade.tip}>{grade.words}</span>
          {#if gain}
            <span class="mono" class:green={gain.tone === "green"}>{gain.text}</span>
          {/if}
        </span>
        {#if picked.status === "failed" && picked.error}
          <p class="note error">{picked.error}</p>
        {/if}
        <dl>
          {#if scores && picked.status !== "failed"}
            <dt>Quality</dt>
            <dd class="mono">{scores}</dd>
            <dt>Band</dt>
            <dd class="mono">{bandText(picked.band)}</dd>
          {/if}
          {#if encoded}
            <dt>Encoded</dt>
            <dd>{encoded}</dd>
          {/if}
          {#if sizes}
            <dt>Size</dt>
            <dd class="mono">{sizes}</dd>
          {/if}
          <dt>From</dt>
          <dd class="from">{fileName(picked.key)}</dd>
        </dl>
        {#key picked.id}
          <Shared id={picked.id} deleted={picked.deleted} {oncopied} />
        {/key}
      </div>
      <div class="foot">
        {#if canPlay(picked)}
          {#key picked.id}
            <ShareMenu
              id={picked.id}
              title={picked.title || picked.file_name.replace(/\.mp4$/i, "")}
              shown={onscreen}
              onopen={() => (confirmingId = null)}
            />
          {/key}
        {/if}
        {#if picked.size !== null && !picked.deleted}
          {@render folder(picked, "large")}
        {/if}
        {#if canCompare(picked)}
          {@const id = picked.id}
          <button
            class="act large"
            aria-label="Compare with the original"
            title="Compare with the original"
            onclick={() => (viewing = { id, compared: true })}
          >
            <svg
              aria-hidden="true"
              width="17"
              height="17"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linejoin="round"><rect x="3" y="5" width="18" height="14" rx="2" /><path d="M12 3v18" /></svg
            >
          </button>
        {/if}
        {#if grade.again}
          {@const id = picked.id}
          <button
            class="act large redo"
            aria-label={grade.again}
            title={grade.again}
            onclick={() => run(() => reencode(id))}
          >
            <svg
              aria-hidden="true"
              width="17"
              height="17"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2.2"
              stroke-linecap="round"
              stroke-linejoin="round"><path d={AGAIN[0]} /><path d={AGAIN[1]} /></svg
            >
          </button>
        {/if}
        {#if picked.status === "done" && !picked.deleted && !picked.reencoding}
          {@const id = picked.id}
          <button
            class="act large bin"
            class:open={confirmingId === id}
            aria-label="Delete this clip"
            title="Delete this clip"
            aria-expanded={confirmingId === id}
            onclick={() => (confirmingId = confirmingId === id ? null : id)}
          >
            <svg
              aria-hidden="true"
              width="17"
              height="17"
              viewBox="0 0 24 24"
              fill="none"
              stroke="var(--red-text)"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13" /></svg
            >
          </button>
          {#if confirmingId === id}
            <div class="confirm" role="alertdialog" aria-label="Delete this clip">
              <div class="ask">
                <span class="ask-head">Delete this clip?</span>
                <span class="note">Its file is deleted; its scores stay.</span>
              </div>
              <div class="buttons">
                <button class="cancel" onclick={() => (confirmingId = null)}>Cancel</button>
                <button
                  class="yes"
                  onclick={() => {
                    confirmingId = null;
                    run(() => deleteClip(id));
                  }}>Delete</button
                >
              </div>
            </div>
          {/if}
        {/if}
      </div>
    </aside>
  {/if}
  {#if viewed}
    <Compare row={viewed} compared={viewing?.compared} onclose={() => (viewing = null)} />
  {/if}
</div>

<style>
  .history {
    position: relative;
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
  }

  main {
    flex: 1;
    min-width: 0;
    display: flex;
    justify-content: center;
    padding: 20px 24px 40px;
    overflow: auto;
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: 6px;
    width: 100%;
    max-width: 1040px;
  }

  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
    margin-bottom: 10px;
  }

  .search {
    flex: 1;
    min-width: 220px;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 9px 12px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--panel);
  }

  .search input {
    flex: 1;
    min-width: 0;
    font-size: 14px;
  }

  .filters {
    display: flex;
    padding: 3px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--panel);
  }

  .filters button {
    padding: 6px 12px;
    border-radius: 6px;
    color: var(--dim);
    font-size: 13px;
  }

  .filters button[aria-pressed="true"] {
    background: var(--raised-2);
    color: var(--text);
    font-weight: 600;
  }

  h2 {
    margin: 0;
    padding: 14px 4px 6px;
    color: var(--dim);
    font-size: 11px;
    font-weight: 400;
    letter-spacing: 0.06em;
    text-transform: uppercase;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .row {
    position: relative;
    cursor: pointer;
    display: grid;
    grid-template-columns: 112px minmax(0, 1fr) 130px 100px 140px 72px;
    gap: 16px;
    align-items: center;
    padding: 8px 10px;
    border-radius: 8px;
  }

  .row:hover {
    background: var(--raised);
  }

  .row.picked {
    background: var(--green-dark);
    box-shadow: inset 3px 0 0 var(--green);
  }

  .pick {
    position: absolute;
    inset: 0;
    border-radius: 8px;
  }

  .pick:hover {
    filter: none;
  }

  .row > :not(.pick) {
    position: relative;
  }

  .shot {
    position: relative;
    display: block;
    width: 112px;
    height: 63px;
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: 5px;
    background: var(--panel);
  }

  .shot.large {
    flex: none;
    width: 100%;
    height: auto;
    aspect-ratio: 16 / 9;
    border-radius: 8px;
  }

  .shot:disabled {
    filter: none;
  }

  .shot img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .play {
    position: absolute;
    left: 50%;
    top: 50%;
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: 50%;
    background: rgba(0, 0, 0, 0.6);
    color: #fff;
    transform: translate(-50%, -50%);
  }

  .large .play {
    width: 44px;
    height: 44px;
  }

  .length {
    position: absolute;
    right: 4px;
    bottom: 4px;
    padding: 1px 4px;
    border-radius: 3px;
    background: rgba(0, 0, 0, 0.65);
    font-family: var(--mono);
    font-size: 10px;
  }

  .large .length {
    right: 6px;
    bottom: 6px;
    font-size: 11px;
  }

  .what,
  .head {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .title {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    font-size: 14px;
  }

  .title.big {
    font-size: 17px;
    font-weight: 600;
  }

  .name {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .sub {
    overflow: hidden;
    color: var(--dim);
    font-size: 12px;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .mono {
    color: var(--dim);
    font-family: var(--mono);
    font-size: 12px;
    white-space: nowrap;
  }

  .mono.green {
    color: var(--green-light);
    font-weight: 600;
  }

  .mono.lost {
    color: var(--amber);
  }

  .grade {
    font-size: 12px;
    font-weight: 600;
    white-space: nowrap;
  }

  .grade.ok {
    color: var(--green-light);
  }

  .grade.amber {
    color: var(--amber);
  }

  .grade.blue {
    color: var(--blue);
  }

  .grade.fail {
    color: var(--red-text);
  }

  .grade.dim {
    color: var(--dim);
  }

  .grade.faint {
    color: var(--faint);
  }

  .row.gone {
    color: var(--dim);
  }

  .row.gone .name {
    text-decoration: line-through;
  }

  .row.gone .shot {
    opacity: 0.5;
  }

  .acts {
    display: flex;
    justify-content: flex-end;
    opacity: 0;
  }

  .row:hover .acts,
  .row.picked .acts,
  .acts:focus-within {
    opacity: 1;
  }

  .act {
    display: grid;
    place-items: center;
    border-radius: 6px;
    background: var(--raised-2);
  }

  .act.small {
    width: 32px;
    height: 32px;
  }

  .act.large {
    width: 38px;
    height: 38px;
    border-radius: 7px;
  }

  .redo {
    color: var(--amber);
  }

  .bin {
    margin-left: auto;
  }

  .confirm {
    position: absolute;
    right: 0;
    bottom: calc(100% + 8px);
    z-index: 8;
    display: flex;
    flex-direction: column;
    gap: 12px;
    width: 248px;
    padding: 14px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--raised);
    box-shadow: 0 16px 40px rgba(0, 0, 0, 0.55);
  }

  .ask {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .ask-head {
    font-size: 14px;
    font-weight: 600;
  }

  .buttons {
    display: flex;
    gap: 8px;
    justify-content: flex-end;
  }

  .cancel,
  .yes {
    padding: 8px 12px;
    border-radius: 6px;
    font-size: 13px;
  }

  .cancel {
    background: var(--raised-2);
  }

  .yes {
    background: var(--red);
    color: #1a0507;
    font-weight: 700;
  }

  aside {
    flex: none;
    box-sizing: border-box;
    width: 380px;
    display: flex;
    flex-direction: column;
    border-left: 1px solid var(--line);
    background: var(--panel);
  }

  /* Scrolls by itself, so the foot stays in view. */
  .details {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding: 16px;
    overflow: auto;
  }

  .verdict {
    display: flex;
    align-items: baseline;
    gap: 10px;
  }

  .verdict .grade {
    font-size: 13px;
  }

  dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: 8px 16px;
    margin: 0;
    font-size: 13px;
  }

  dt {
    color: var(--dim);
  }

  dd {
    margin: 0;
  }

  dd.mono {
    color: var(--text);
  }

  .from {
    overflow-wrap: anywhere;
  }

  .foot {
    position: relative;
    display: flex;
    gap: 6px;
    margin: 0 16px;
    padding: 12px 0 16px;
    border-top: 1px solid var(--line);
  }

  .note {
    margin: 0;
    color: var(--dim);
  }

  .error {
    color: var(--red-text);
  }
</style>
