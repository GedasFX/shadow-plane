<script lang="ts">
  import { onMount } from "svelte";
  import { type HistoryRow, showInFolder, videoClips } from "./api";
  import { canPlay, clipState } from "./history";
  import { formatLength } from "./library";

  let { videoKey, onclip }: { videoKey: string; onclip: (id: number) => void } = $props();

  let clips = $state<HistoryRow[]>([]);
  let error = $state("");

  // History lists what is finished or has a file; a job never encoded isn't there yet.
  const listed = (clip: HistoryRow) => clip.output !== null || ["done", "failed"].includes(clip.status);

  async function run(action: () => Promise<void>) {
    error = "";
    try {
      await action();
    } catch (e) {
      error = String(e);
    }
  }

  onMount(() => run(async () => void (clips = await videoClips(videoKey))));
</script>

{#snippet line(clip: HistoryRow)}
  {@const state = clipState(clip)}
  <span class="title">{clip.title || clip.file_name}</span>
  <span class="line">
    <span class="length">{formatLength(clip.kept_s)}</span>
    <span class="state {state.tone}">{state.words}</span>
  </span>
{/snippet}

<div class="clips" role="dialog" aria-label="Clips from this video">
  {#each clips as clip (clip.id)}
    <div class="clip" class:listed={listed(clip)}>
      {#if listed(clip)}
        <button
          class="text"
          aria-label="Open in History: {clip.title || clip.file_name}"
          onclick={() => onclip(clip.id)}
        >
          {@render line(clip)}
        </button>
      {:else}
        <span class="text">{@render line(clip)}</span>
      {/if}
      {#if canPlay(clip)}
        <button
          class="folder"
          aria-label="Show in folder"
          title="Show in folder"
          onclick={() => run(() => showInFolder(clip.id))}
        >
          <svg
            aria-hidden="true"
            width="14"
            height="14"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linejoin="round"><path d="M3 6h6l2 2h10v11H3z" /></svg
          >
        </button>
      {/if}
    </div>
  {/each}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

<style>
  .clips {
    position: absolute;
    left: 0;
    top: 36px;
    z-index: 8;
    display: flex;
    flex-direction: column;
    width: 300px;
    padding: 4px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--raised);
    box-shadow: 0 16px 40px rgba(0, 0, 0, 0.55);
  }

  .clip {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px;
    border-radius: 6px;
  }

  .clip.listed:hover {
    background: var(--raised-2);
  }

  .folder {
    flex: none;
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: 6px;
    color: var(--dim);
  }

  .text {
    flex: 1;
    text-align: left;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .title {
    overflow: hidden;
    font-size: 13px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .line {
    display: flex;
    gap: 8px;
    font-size: 12px;
  }

  .length {
    color: var(--dim);
    font-family: var(--mono);
  }

  .state {
    font-weight: 600;
  }

  .state.ok {
    color: var(--green-light);
  }

  .state.amber {
    color: var(--amber);
  }

  .state.blue {
    color: var(--blue);
  }

  .state.fail {
    color: var(--red-text);
  }

  .state.dim {
    color: var(--dim);
  }

  .state.faint {
    color: var(--faint);
  }

  .error {
    margin: 4px 8px;
    color: var(--red-text);
    font-size: 12px;
  }
</style>
