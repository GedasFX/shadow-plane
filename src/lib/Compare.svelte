<script lang="ts">
  import { onMount } from "svelte";
  import { type Compare, clipUrl, compare, type HistoryRow, videoUrl } from "./api";
  import { clipFrame, clipLength, drifted, fractionAt, joins, originalTime, seekTime, stepFrame } from "./compare";
  import { canCompare, gradeOf, scoresText, whenText } from "./history";
  import { withFrames } from "./timeline";

  type Props = { row: HistoryRow; compared?: boolean; onclose: () => void };

  let { row, compared = false, onclose }: Props = $props();

  // The encode's frame rate is the cap until `compare` says what it was.
  const FPS = 60;

  let clip: HTMLVideoElement;
  let original = $state<HTMLVideoElement>();
  let found = $state<Compare>();
  let comparing = $state(false);
  let error = $state("");
  let playing = $state(false);
  // The frame on screen, counted from the clip's first painted frame.
  let frame = $state(0);
  let at = $state(0.5);
  let aspect = $state("16 / 9");
  let asked = false;
  // The time of the first painted frame, known once the load's probe seek has painted; nothing moves before.
  let start = $state<number>();
  let probing = false;
  // The frame last asked for, so a held arrow key steps on before the picture catches up.
  let aimed = 0;

  const fps = $derived(found?.fps ?? FPS);
  const length = $derived(found ? clipLength(found.pieces) : row.kept_s);
  const time = $derived(frame / fps);
  const grade = $derived(gradeOf(row));
  const scores = $derived(scoresText(row));

  onMount(() => {
    let id = 0;
    const watch = () => {
      id = clip.requestVideoFrameCallback((_, meta) => {
        if (probing) {
          probing = false;
          start = meta.mediaTime;
        }
        shown(meta.mediaTime);
        watch();
      });
    };
    watch();
    comparing = compared;
    if (canCompare(row)) ask();

    return () => {
      clip.cancelVideoFrameCallback(id);
      clip.pause();
      original?.pause();
    };
  });

  function ask() {
    if (asked) return;

    asked = true;
    compare(row.id)
      .then((data) => {
        found = data;
        follow(true);
      })
      .catch((e) => (error = `Couldn't compare: ${e}`));
  }

  // A seek always paints a frame, even paused: the one for this seek is the clip's first.
  function probe() {
    probing = true;
    clip.currentTime = 0;
  }

  // The frame on screen: `mediaTime` is what is painted, even while a seek is still settling.
  function shown(mediaTime: number) {
    if (start === undefined) return;

    frame = Math.max(0, clipFrame(mediaTime, fps, start));
    aimed = frame;
    follow(clip.paused);
  }

  // The original goes to the frame the clip shows: always when paused, and while playing only once it
  // has drifted past the slack.
  function follow(exact: boolean) {
    if (!found || !original) return;

    const want = originalTime(found.pieces, found.fps, found.source_fps, frame);
    if (exact || drifted(original.currentTime, want, found.fps)) original.currentTime = want;
  }

  // A pause paints no new frame, and a paused clip's `currentTime` trails the frame on screen by a frame
  // or two (measured in Edge): the original goes to the last painted frame, not where it drifted to.
  function settle() {
    playing = false;
    original?.pause();
    if (start === undefined || clip.seeking) return;

    aimed = frame;
    follow(true);
  }

  const pause = () => {
    clip.pause();
    original?.pause();
  };

  function play() {
    if (start === undefined) return;

    follow(true);
    clip.play()?.catch(() => {});
    original?.play()?.catch(() => {});
  }

  const toggle = () => (playing ? pause() : play());

  function goTo(target: number) {
    aimed = target;
    clip.currentTime = seekTime(target, fps, start ?? 0);
  }

  function seek(t: number) {
    if (start === undefined) return;

    pause();
    goTo(stepFrame(Math.floor(t * fps), 0, fps, length));
  }

  function step(dir: number) {
    if (start === undefined) return;

    pause();
    goTo(stepFrame(aimed, dir, fps, length));
  }

  function onkey(e: KeyboardEvent) {
    if ((e.target instanceof Element && e.target.closest("input, textarea")) || e.ctrlKey || e.metaKey || e.altKey)
      return;

    const actions: Record<string, () => void> = {
      " ": toggle,
      ArrowLeft: () => step(-1),
      ArrowRight: () => step(1),
      Escape: onclose,
    };
    const action = actions[e.key];
    if (!action) return;

    e.preventDefault();
    action();
  }

  // Dragging from anywhere on a surface moves what it sets; the pointer stays with it past its edge.
  function drag(e: PointerEvent, set: (x: number, box: DOMRect) => void) {
    const surface = e.currentTarget as HTMLElement;
    surface.setPointerCapture?.(e.pointerId);
    set(e.clientX, surface.getBoundingClientRect());
    const move = (m: PointerEvent) => set(m.clientX, surface.getBoundingClientRect());
    const stop = () => {
      surface.removeEventListener("pointermove", move);
      surface.removeEventListener("pointerup", stop);
      surface.removeEventListener("pointercancel", stop);
    };
    surface.addEventListener("pointermove", move);
    surface.addEventListener("pointerup", stop);
    surface.addEventListener("pointercancel", stop);
  }

  const moveDivider = (x: number, box: DOMRect) => (at = fractionAt(x, box));
  const moveBar = (x: number, box: DOMRect) => seek(fractionAt(x, box) * length);

  function sized() {
    if (clip.videoWidth) aspect = `${clip.videoWidth} / ${clip.videoHeight}`;
  }
</script>

<svelte:window onkeydown={onkey} />

<section aria-label="Clip viewer">
  <header>
    <button class="ctl" onclick={onclose} aria-label="Close" title="Close (Esc)">
      <svg
        aria-hidden="true"
        width="15"
        height="15"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2.2"
        stroke-linecap="round"><path d="M6 6l12 12M18 6L6 18" /></svg
      >
    </button>
    <span class="what">
      <span class="title">{row.title || row.file_name}</span>
      <span class="sub">{row.game} · {whenText(row.finished_at, new Date())}</span>
    </span>
    <span class="gap"></span>
    {#if canCompare(row)}
      <button
        class="ctl"
        aria-pressed={comparing}
        aria-label="Compare with the original"
        title="Compare with the original"
        onclick={() => (comparing = !comparing)}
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
    <span class="grade {grade.tone}" title={grade.tip}>{grade.words}</span>
    {#if scores}
      <span class="mono dim">{scores}</span>
    {/if}
  </header>

  <div class="stage">
    {#if error}
      <p class="error" role="alert">{error}</p>
    {/if}
    <!-- The pointer is the divider's only input: dragging anywhere moves it, so no aiming at a line. -->
    <div
      class="picture"
      role="presentation"
      style="aspect-ratio: {aspect}"
      onpointerdown={(e) => found && comparing && drag(e, moveDivider)}
    >
      <!-- svelte-ignore a11y_media_has_caption -->
      <video
        bind:this={clip}
        src={clipUrl(row.id)}
        preload="auto"
        onloadedmetadata={sized}
        onloadeddata={probe}
        onplay={() => (playing = true)}
        onpause={settle}
      ></video>
      {#if found && comparing}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video
          bind:this={original}
          src={videoUrl(found.key)}
          preload="auto"
          muted
          style="clip-path: inset(0 0 0 {at * 100}%)"
          onloadedmetadata={() => {
            follow(true);
            if (!clip.paused) original?.play()?.catch(() => {});
          }}
        ></video>
        <span class="tag left">Encoded</span>
        <span class="tag right">Original</span>
        <span class="line" style="left: {at * 100}%"></span>
        <span
          class="handle"
          role="slider"
          tabindex="0"
          aria-label="Move the divider"
          aria-valuemin="0"
          aria-valuemax="100"
          aria-valuenow={Math.round(at * 100)}
          title="Drag anywhere on the picture"
          style="left: {at * 100}%"
        >
          <svg
            aria-hidden="true"
            width="16"
            height="16"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2.6"
            stroke-linecap="round"
            stroke-linejoin="round"><path d="M9 6l-6 6 6 6M15 6l6 6-6 6" /></svg
          >
        </span>
      {/if}
    </div>
  </div>

  <div class="controls">
    <button
      class="ctl"
      disabled={start === undefined}
      onclick={() => step(-1)}
      aria-label="Back a frame"
      title="Back a frame (Left)"
    >
      <svg
        aria-hidden="true"
        width="20"
        height="20"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="1.8"
        stroke-linecap="round"
        stroke-linejoin="round"><rect x="11" y="6" width="9" height="12" rx="1.5" /><path d="M8 9l-4 3 4 3" /></svg
      >
    </button>
    <button
      class="ctl play"
      disabled={start === undefined}
      onclick={toggle}
      aria-label={playing ? "Pause" : "Play"}
      title="{playing ? 'Pause' : 'Play'} (Space)"
    >
      {#if playing}
        <svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="currentColor"
          ><rect x="6.5" y="5" width="3.5" height="14" rx="1" /><rect
            x="14"
            y="5"
            width="3.5"
            height="14"
            rx="1"
          /></svg
        >
      {:else}
        <svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="currentColor"
          ><path d="M7 5v14l11-7z" /></svg
        >
      {/if}
    </button>
    <button
      class="ctl"
      disabled={start === undefined}
      onclick={() => step(1)}
      aria-label="Forward a frame"
      title="Forward a frame (Right)"
    >
      <svg
        aria-hidden="true"
        width="20"
        height="20"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="1.8"
        stroke-linecap="round"
        stroke-linejoin="round"><rect x="4" y="6" width="9" height="12" rx="1.5" /><path d="M16 9l4 3-4 3" /></svg
      >
    </button>
    <span class="time" aria-label="Time"
      >{withFrames(time, fps)} <span class="dim">/ {withFrames(length, fps)}</span></span
    >
    <!-- Dragging anywhere on the bar seeks; the keys step. -->
    <div class="bar" role="presentation" aria-label="The clip" onpointerdown={(e) => drag(e, moveBar)}>
      <span class="done" style="width: {(length ? time / length : 0) * 100}%"></span>
      {#each found ? joins(found.pieces) : [] as join (join)}
        <span class="join" title="A piece starts" style="left: {join * 100}%"></span>
      {/each}
      <span class="knob" style="left: {(length ? time / length : 0) * 100}%"></span>
    </div>
  </div>
</section>

<style>
  section {
    position: absolute;
    inset: 0;
    z-index: 20;
    display: flex;
    flex-direction: column;
    background: var(--bg);
  }

  header {
    flex: none;
    display: flex;
    align-items: center;
    gap: 14px;
    height: 56px;
    box-sizing: border-box;
    padding: 0 16px;
    border-bottom: 1px solid var(--line);
    background: var(--panel);
  }

  .what {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .title {
    overflow: hidden;
    font-size: 14px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .sub {
    color: var(--dim);
    font-size: 12px;
  }

  .gap {
    flex: 1;
  }

  .grade {
    font-size: 13px;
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

  .mono,
  .time {
    font-family: var(--mono);
  }

  .mono {
    font-size: 12px;
  }

  .dim {
    color: var(--dim);
  }

  .stage {
    flex: 1;
    min-height: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
  }

  .picture {
    position: relative;
    height: 100%;
    max-width: 100%;
    overflow: hidden;
    border-radius: 6px;
    background: #000;
    cursor: ew-resize;
    touch-action: none;
  }

  video {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }

  .tag {
    position: absolute;
    top: 12px;
    padding: 3px 9px;
    border-radius: 999px;
    background: rgba(0, 0, 0, 0.6);
    font-size: 12px;
    font-weight: 600;
    pointer-events: none;
  }

  .tag.left {
    left: 12px;
  }

  .tag.right {
    right: 12px;
  }

  .line {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px;
    margin-left: -1px;
    background: var(--text);
    box-shadow: 0 0 6px rgba(0, 0, 0, 0.6);
    pointer-events: none;
  }

  .handle {
    position: absolute;
    top: 50%;
    display: grid;
    place-items: center;
    width: 34px;
    height: 34px;
    transform: translate(-50%, -50%);
    border-radius: 50%;
    background: var(--text);
    color: var(--bg);
    box-shadow: 0 4px 12px rgba(0, 0, 0, 0.5);
    pointer-events: none;
  }

  .error {
    color: var(--red-text);
  }

  .controls {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    height: 60px;
    box-sizing: border-box;
    padding: 0 16px;
    border-top: 1px solid var(--line);
    background: var(--panel);
  }

  .ctl {
    display: grid;
    place-items: center;
    width: 34px;
    height: 34px;
    border-radius: 8px;
    background: var(--raised);
    color: var(--text);
  }

  .ctl.play,
  .ctl[aria-pressed="true"] {
    background: var(--raised-2);
  }

  .ctl[aria-pressed="true"] {
    color: var(--green-light);
  }

  .time {
    padding: 0 8px;
    font-size: 12px;
    white-space: nowrap;
  }

  .bar {
    position: relative;
    flex: 1;
    height: 8px;
    border-radius: 4px;
    background: var(--green-line);
    cursor: pointer;
    touch-action: none;
  }

  .bar::before {
    content: "";
    position: absolute;
    inset: -10px 0;
  }

  .done {
    position: absolute;
    top: 0;
    bottom: 0;
    left: 0;
    border-radius: 4px;
    background: var(--green);
    pointer-events: none;
  }

  .join {
    position: absolute;
    top: -4px;
    bottom: -4px;
    width: 2px;
    background: var(--bg);
    pointer-events: none;
  }

  .knob {
    position: absolute;
    top: 50%;
    width: 14px;
    height: 14px;
    margin: -7px 0 0 -7px;
    border-radius: 50%;
    background: var(--text);
    pointer-events: none;
  }
</style>
