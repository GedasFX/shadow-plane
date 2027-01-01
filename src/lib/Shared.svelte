<script lang="ts">
  import { clipLinks, type Link } from "./api";
  import { whenText } from "./history";
  import { failureActions, failureText, HOSTS, percentOf, uploadText } from "./share";
  import { cancel, copyLink, retry, signInAgain, store } from "./shares.svelte";

  type Props = {
    // The clip's job.
    id: number;
    deleted: boolean;
    // A link went to the clipboard.
    oncopied: () => void;
  };

  let { id, deleted, oncopied }: Props = $props();

  let links = $state<Link[]>([]);

  const current = $derived(store.uploads.find((u) => u.id === id));

  let loads = 0;

  // Loads can overlap: only the latest one's answer counts.
  async function load() {
    const turn = ++loads;
    try {
      const latest = await clipLinks(id);
      if (turn === loads) links = latest;
    } catch (e) {
      if (turn === loads) store.error = String(e);
    }
  }

  async function copy(url: string) {
    if (await copyLink(url)) oncopied();
  }

  // A finished upload leaves the list with its link stored, so a changed list loads the links again.
  $effect(() => {
    void store.uploads;
    load();
  });
</script>

{#snippet act(label: string, d: string, onclick: () => void, done = false)}
  <button class="act" class:done aria-label={label} title={label} {onclick}>
    <svg
      aria-hidden="true"
      width="15"
      height="15"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2.2"
      stroke-linecap="round"
      stroke-linejoin="round"><path {d} /></svg
    >
  </button>
{/snippet}

{#snippet remove(label: string)}
  {@render act(label, "M6 6l12 12M18 6L6 18", () => cancel(id))}
{/snippet}

{#if current || links.length}
  <section aria-label="Shared">
    {#if current?.state === "failed"}
      {@const error = current.error ?? ""}
      {@const actions = failureActions(error, deleted)}
      <div class="line">
        <span class="what">
          <span class="host">{HOSTS[current.host]}</span>
          <span class="error">{failureText(error)}</span>
        </span>
        {#if actions.signIn}
          {@const host = current.host}
          {@const waiting = host === "youtube" ? store.youtubeSigningIn : store.signingIn}
          <button class="again" disabled={waiting} onclick={() => signInAgain(id, host)}>Sign in again</button>
        {/if}
        {#if actions.retry}
          {@render act("Try again", "M20 12a8 8 0 1 1-2.3-5.7M20 4v5h-5", () => retry(id))}
        {/if}
        {@render remove("Remove")}
      </div>
    {:else if current}
      <div class="upload">
        <div class="line">
          <span class="what">
            <span class="host">{HOSTS[current.host]}</span>
            <span class="mono">{uploadText(current)}</span>
          </span>
          {@render remove("Cancel the upload")}
        </div>
        {#if current.state === "uploading"}
          {@const percent = percentOf(current)}
          <div class="bar" role="progressbar" aria-label="Upload" aria-valuenow={percent}>
            <div style="width: {percent}%"></div>
          </div>
        {/if}
      </div>
    {/if}
    {#each links as link (link.url)}
      {@const copied = store.copied === link.url}
      <div class="line">
        <span class="what">
          <span class="host"
            >{HOSTS[link.host]} <span class="when">· {whenText(link.created_at, new Date())}</span></span
          >
          <a class="mono url" href={link.url} target="_blank" rel="noreferrer">{link.url}</a>
        </span>
        {#if copied}
          {@render act("Copied", "M5 12.5l4.5 4.5L19 7", () => copy(link.url), true)}
        {:else}
          {@render act(
            "Copy the link",
            "M11 9h7a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-7a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2zM5 15H4V4h11v1",
            () => copy(link.url),
          )}
        {/if}
      </div>
    {/each}
  </section>
{/if}

<style>
  section {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding-top: 14px;
    border-top: 1px solid var(--line);
  }

  .upload {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .line {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 32px;
  }

  .what {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .host {
    font-size: 13px;
  }

  .when {
    color: var(--dim);
    font-size: 12px;
  }

  .mono {
    color: var(--dim);
    font-family: var(--mono);
    font-size: 12px;
  }

  .url {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    text-decoration: none;
  }

  .url:hover {
    color: var(--text);
    text-decoration: underline;
  }

  .url:focus-visible {
    outline: 2px solid var(--green);
    outline-offset: -2px;
  }

  .error {
    color: var(--red-text);
    font-size: 12px;
  }

  .act {
    flex: none;
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    border-radius: 6px;
    background: var(--raised-2);
  }

  .act.done {
    color: var(--green-light);
  }

  .again {
    padding: 8px 12px;
    border-radius: 6px;
    background: var(--raised-2);
    font-size: 13px;
  }

  .again:disabled {
    color: var(--dim);
    cursor: default;
    filter: none;
  }

  .bar {
    height: 4px;
    border-radius: 2px;
    background: var(--raised-2);
  }

  .bar div {
    height: 4px;
    border-radius: 2px;
    background: var(--green);
  }
</style>
