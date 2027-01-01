<script lang="ts">
  import { failureText, HOST, hostText } from "./share";
  import { signIn, signOut, store, upload } from "./shares.svelte";

  type Props = {
    // The clip's job.
    id: number;
    // Its tab is the one on screen.
    shown: boolean;
    onopen: () => void;
  };

  let { id, shown, onopen }: Props = $props();

  let view = $state<"hosts" | "options" | "address" | null>(null);
  let typed = $state("");
  // The address form came from Change server, so nothing is uploaded.
  let changing = $state(false);
  let root: HTMLElement;

  const busy = $derived(store.uploads.some((u) => u.id === id && u.state !== "failed"));

  function toggle() {
    view = view ? null : "hosts";
    if (view) onopen();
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

  function leave() {
    view = null;
    signOut();
  }

  $effect(() => {
    if (!shown) view = null;
  });
</script>

<svelte:window
  onclick={(e) => {
    // The path, not `contains`: a click that swaps the popover's content has already left the page.
    if (view && !e.composedPath().includes(root)) view = null;
  }}
  onkeydown={(e) => {
    if (e.key === "Escape") view = null;
  }}
/>

<div class="share" bind:this={root}>
  <button class="trigger" aria-label="Share" title="Share" aria-expanded={view !== null} onclick={toggle}>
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
  {#if view === "hosts"}
    <div class="popover list" role="group" aria-label="Share to">
      <div class="host">
        <button class="item" disabled={busy} onclick={pickZipline}>
          <span class="name">{HOST}</span>
          <span class="sub">{busy ? "Already uploading" : hostText(store.zipline.server)}</span>
        </button>
        {#if store.zipline.signed_in}
          <button class="more" aria-label="Zipline options" title="Zipline options" onclick={() => (view = "options")}
            >⋯</button
          >
        {/if}
      </div>
    </div>
  {:else if view === "options"}
    <div class="popover list" role="group" aria-label="Zipline options">
      <button class="item" onclick={() => askAddress(true)}>Change server</button>
      <button class="item" onclick={leave}>Sign out</button>
      <button class="item" onclick={() => (view = "hosts")}>Back</button>
    </div>
  {:else if view === "address"}
    <form class="popover address" aria-label="Sign in to Zipline" onsubmit={submit}>
      <span class="head">Your Zipline server</span>
      <label>
        Address
        <input placeholder="files.example.com" bind:value={typed} />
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

  .address {
    gap: 12px;
    padding: 14px;
  }

  .head {
    font-size: 14px;
    font-weight: 600;
  }

  label {
    display: flex;
    flex-direction: column;
    gap: 6px;
    color: var(--dim);
    font-size: 12px;
  }

  input {
    box-sizing: border-box;
    width: 100%;
    padding: 9px 10px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--bg);
    color: var(--text);
    font-size: 13px;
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
