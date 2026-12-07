<script lang="ts">
  import { onMount } from "svelte";
  import { type HistoryRow, play, showInFolder, videoClips } from "./api";
  import { canPlay, clipState } from "./history";
  import { formatLength } from "./library";

  let { videoKey }: { videoKey: string } = $props();

  let clips = $state<HistoryRow[]>([]);
  let error = $state("");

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

<div class="clips" role="dialog" aria-label="Clips from this video">
  {#each clips as clip (clip.id)}
    {@const state = clipState(clip)}
    <div class="clip">
      {#if canPlay(clip)}
        <button
          class="play"
          aria-label="Play in your video player"
          title="Play in your video player"
          onclick={() => run(() => play(clip.id))}
        >
          <svg aria-hidden="true" width="11" height="11" viewBox="0 0 24 24" fill="currentColor"
            ><path d="M7 4.5v15l12-7.5z" /></svg
          >
        </button>
      {:else}
        <span class="slot"></span>
      {/if}
      <span class="text">
        <span class="title">{clip.title || clip.file_name}</span>
        <span class="line">
          <span class="length">{formatLength(clip.kept_s)}</span>
          <span class="state {state.tone}">{state.words}</span>
        </span>
      </span>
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

  .clip:hover {
    background: var(--raised-2);
  }

  .play,
  .slot {
    flex: none;
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: 50%;
  }

  .play {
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
