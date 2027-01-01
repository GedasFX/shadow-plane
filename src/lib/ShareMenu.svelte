<script lang="ts">
  import { onDestroy } from "svelte";
  import { type Privacy, sendsOriginal } from "./api";
  import { failureText, HOSTS, hostText } from "./share";
  import {
    cancelYoutubeSignIn,
    failedOnYoutube,
    signIn,
    signInYoutube,
    signOut,
    signOutYoutube,
    store,
    upload,
    uploadYoutube,
  } from "./shares.svelte";

  type Props = {
    // The clip's job.
    id: number;
    // What YouTube's form starts with.
    title: string;
    // Its tab is the one on screen.
    shown: boolean;
    onopen: () => void;
  };

  const AUDIENCES: { value: Privacy; name: string; hint: string }[] = [
    { value: "public", name: "Public", hint: "Anyone can find it" },
    { value: "unlisted", name: "Unlisted", hint: "Anyone with the link" },
    { value: "private", name: "Private", hint: "Only you" },
  ];

  let { id, title, shown, onopen }: Props = $props();

  let view = $state<"hosts" | "zipline-options" | "youtube-options" | "address" | "form" | null>(null);
  let typed = $state("");
  // The address form came from Change server, so nothing is uploaded.
  let changing = $state(false);
  let typedTitle = $state("");
  let privacy = $state<Privacy>("public");
  // Whether the form's upload sends the original; null until Rust has said.
  let original = $state<boolean | null>(null);
  // Why the form's upload was refused.
  let refused = $state("");
  let root: HTMLElement;

  const busy = $derived(store.uploads.some((u) => u.id === id && u.state !== "failed"));
  const popover = $derived(store.youtubeSigningIn && store.browser === id ? "browser" : view);
  const hint = $derived(AUDIENCES.find((a) => a.value === privacy)?.hint);

  // A waiting sign-in goes on behind a closed menu.
  function close() {
    view = null;
    if (store.browser === id) store.browser = null;
  }

  function toggle() {
    if (popover) return close();

    view = "hosts";
    onopen();
  }

  function askAddress(change: boolean) {
    // Open the form afresh, with the last address
    changing = change;
    typed = store.zipline.server ?? "";
    store.signInError = "";
    view = "address";
  }

  function pickZipline() {
    if (!store.zipline.signed_in) return askAddress(false);

    view = null;
    upload(id);
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    const done = await signIn(typed.trim(), changing ? null : id);
    // The menu may have been closed while the server's window was open.
    if (done && view === "address") view = changing ? "hosts" : null;
  }

  async function askWhatIsSent() {
    try {
      original = await sendsOriginal(id);
    } catch (e) {
      store.error = String(e);
    }
  }

  function openForm() {
    // Start the form afresh
    typedTitle = title;
    privacy = "public";
    refused = "";
    original = null;
    askWhatIsSent();
    view = "form";
  }

  async function pickYoutube() {
    if (!store.youtube.available) {
      close();
      store.error = "youtube.secret.missing";
      return;
    }
    if (store.youtube.signed_in && !store.youtubeSigningIn) return openForm();

    const again = store.retrying === id;
    const done = await signInYoutube(id);
    // The menu may have been closed meanwhile.
    if (!done || store.browser !== id) return;
    // A retry uploads the clip itself, if its failed upload is still there.
    if (again && failedOnYoutube(id)) view = null;
    else openForm();
  }

  function cancelSignIn() {
    store.browser = null;
    view = "hosts";
    cancelYoutubeSignIn();
  }

  async function submitUpload(event: SubmitEvent) {
    event.preventDefault();
    refused = await uploadYoutube(id, typedTitle, privacy);
    if (!refused) view = null;
  }

  function leave(out: () => void) {
    view = null;
    out();
  }

  $effect(() => {
    if (!shown) close();
  });

  // Picking another clip closes the menu for good, its browser note too.
  onDestroy(() => {
    if (store.browser === id) store.browser = null;
  });
</script>

<!-- Capture: before a click's own handler, so one that opens this popover keeps it open. -->
<svelte:window
  onclickcapture={(e) => {
    if (popover && !e.composedPath().includes(root)) close();
  }}
  onkeydown={(e) => {
    if (e.key === "Escape") close();
  }}
/>

<div class="share" bind:this={root}>
  <button class="trigger" aria-label="Share" title="Share" aria-expanded={popover !== null} onclick={toggle}>
    <svg
      aria-hidden="true"
      width="17"
      height="17"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"><path d="M12 15V4M8 8l4-4 4 4" /><path d="M5 12v8h14v-8" /></svg
    >
  </button>
  {#if popover === "hosts"}
    <div class="popover list" role="group" aria-label="Share to">
      <div class="host">
        <button class="item" disabled={busy} onclick={pickZipline}>
          <span class="name">{HOSTS.zipline}</span>
          <span class="sub">{busy ? "Already uploading" : hostText(store.zipline.server)}</span>
        </button>
        {#if store.zipline.signed_in}
          <button
            class="more"
            aria-label="Zipline options"
            title="Zipline options"
            onclick={() => (view = "zipline-options")}>⋯</button
          >
        {/if}
      </div>
      <div class="host">
        <button class="item" disabled={busy} onclick={pickYoutube}>
          <span class="name">{HOSTS.youtube}</span>
          <span class="sub"
            >{busy ? "Already uploading" : store.youtube.signed_in ? "Signed in" : "Sign in with Google"}</span
          >
        </button>
        {#if store.youtube.signed_in}
          <button
            class="more"
            aria-label="YouTube options"
            title="YouTube options"
            onclick={() => (view = "youtube-options")}>⋯</button
          >
        {/if}
      </div>
    </div>
  {:else if popover === "zipline-options"}
    <div class="popover list" role="group" aria-label="Zipline options">
      <button class="item" onclick={() => askAddress(true)}>Change server</button>
      <button class="item" onclick={() => leave(signOut)}>Sign out</button>
      <button class="item" onclick={() => (view = "hosts")}>Back</button>
    </div>
  {:else if popover === "youtube-options"}
    <div class="popover list" role="group" aria-label="YouTube options">
      <button class="item" onclick={() => leave(signOutYoutube)}>Sign out</button>
      <button class="item" onclick={() => (view = "hosts")}>Back</button>
    </div>
  {:else if popover === "address"}
    <form class="popover panel" aria-label="Sign in to Zipline" onsubmit={submit}>
      <span class="head">Your Zipline server</span>
      <label>
        Address
        <input class="field" placeholder="files.example.com" bind:value={typed} />
      </label>
      {#if store.signInError}
        <span class="error" role="alert">{failureText(store.signInError)}</span>
      {/if}
      <div class="buttons">
        <button type="button" class="back" onclick={() => (view = "hosts")}>Back</button>
        <button type="submit" class="go" disabled={!typed.trim() || store.signingIn}>
          {store.signingIn ? "Signing in" : "Sign in"}
        </button>
      </div>
    </form>
  {:else if popover === "browser"}
    <div class="popover panel" role="group" aria-label="Sign in to YouTube">
      <span class="head">Finish in your browser</span>
      <span class="text"
        >Google’s sign-in is open there. It warns that it hasn’t verified this app: choose Advanced to go on.</span
      >
      <div class="buttons">
        <button class="back" onclick={cancelSignIn}>Cancel</button>
      </div>
    </div>
  {:else if popover === "form"}
    <form class="popover panel" aria-label="Upload to YouTube" onsubmit={submitUpload}>
      <span class="head">Upload to YouTube</span>
      {#if original !== null}
        <span class="text">{original ? "Sends the original, trimmed" : "Sends the finished clip"}</span>
      {/if}
      <label>
        Title
        <input class="field" maxlength="100" bind:value={typedTitle} />
      </label>
      <div class="audience">
        <span>Who can watch</span>
        <div class="choices" role="radiogroup" aria-label="Who can watch">
          {#each AUDIENCES as a (a.value)}
            <label class="choice">
              <input type="radio" name="privacy" value={a.value} bind:group={privacy} />
              <span>{a.name}</span>
            </label>
          {/each}
        </div>
        <span>{hint}</span>
      </div>
      {#if refused}
        <span class="error" role="alert">{failureText(refused)}</span>
      {/if}
      <div class="buttons">
        <button type="button" class="back" onclick={() => (view = "hosts")}>Back</button>
        <button type="submit" class="go">Upload</button>
      </div>
    </form>
  {/if}
</div>

<style>
  .share {
    display: contents;
  }

  .trigger {
    display: grid;
    place-items: center;
    width: 38px;
    height: 38px;
    border-radius: 7px;
    background: var(--raised-2);
  }

  .trigger[aria-expanded="true"] {
    background: var(--green-line);
  }

  /* Against the panel's foot, which is the positioned parent. */
  .popover {
    position: absolute;
    left: 0;
    right: 0;
    bottom: calc(100% + 8px);
    z-index: 8;
    display: flex;
    flex-direction: column;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--raised);
    box-shadow: 0 16px 40px rgba(0, 0, 0, 0.55);
  }

  .list {
    padding: 6px;
  }

  .host {
    display: flex;
    gap: 8px;
  }

  .item {
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 3px;
    width: 100%;
    padding: 9px 10px;
    border-radius: 6px;
    font-size: 13px;
    text-align: left;
  }

  .item:not(:disabled):hover {
    background: var(--raised-2);
    filter: none;
  }

  .item:disabled {
    color: var(--dim);
    cursor: default;
    filter: none;
  }

  .name {
    font-weight: 600;
  }

  .item:disabled .name {
    font-weight: 400;
  }

  /* One line, so that every host's row has the same height. */
  .sub {
    overflow: hidden;
    color: var(--dim);
    font-size: 12px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .more {
    flex: none;
    width: 32px;
    border-radius: 6px;
    background: var(--raised-2);
    color: var(--dim);
  }

  .panel {
    gap: 12px;
    padding: 14px;
  }

  .head {
    font-size: 14px;
    font-weight: 600;
  }

  .text {
    font-size: 13px;
    line-height: 1.45;
  }

  label,
  .audience {
    display: flex;
    flex-direction: column;
    gap: 6px;
    color: var(--dim);
    font-size: 12px;
  }

  .field {
    box-sizing: border-box;
    width: 100%;
    padding: 9px 10px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--bg);
    color: var(--text);
    font-size: 13px;
  }

  .choices {
    display: flex;
    gap: 4px;
    padding: 3px;
    border: 1px solid var(--line);
    border-radius: 7px;
    background: var(--bg);
  }

  .choice {
    position: relative;
    flex: 1;
    text-align: center;
    font-size: 13px;
    cursor: pointer;
  }

  /* Out of sight, still there for the keyboard. */
  .choice input {
    position: absolute;
    opacity: 0;
    pointer-events: none;
  }

  .choice span {
    display: block;
    padding: 7px 0;
    border-radius: 5px;
  }

  .choice input:checked + span {
    background: var(--raised-2);
    color: var(--text);
    font-weight: 600;
  }

  .choice input:focus-visible + span {
    outline: 2px solid var(--green);
    outline-offset: 1px;
  }

  .error {
    color: var(--red-text);
    font-size: 12px;
  }

  .buttons {
    display: flex;
    gap: 8px;
    justify-content: flex-end;
  }

  .back,
  .go {
    padding: 8px 12px;
    border-radius: 6px;
    font-size: 13px;
  }

  .back {
    background: var(--raised-2);
  }

  .go {
    background: var(--green);
    color: #07160a;
    font-weight: 700;
  }

  .go:disabled {
    cursor: default;
    filter: none;
    opacity: 0.5;
  }
</style>
