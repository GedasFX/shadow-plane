<script lang="ts">
  import { tick } from "svelte";
  import { games as listGames } from "./api";

  let { game = $bindable() }: { game: string } = $props();

  let games = $state<string[]>([]);
  let open = $state(false);
  let search = $state("");
  let root = $state<HTMLElement>();
  let trigger = $state<HTMLButtonElement>();
  let input = $state<HTMLInputElement>();

  const typed = $derived(search.trim());
  const shown = $derived(games.filter((g) => g.toLowerCase().includes(typed.toLowerCase())));
  const known = $derived(games.find((g) => g.toLowerCase() === typed.toLowerCase()));

  async function show() {
    open = true;
    // Loaded at each opening: a Save may have added a name.
    listGames().then((found) => (games = found));

    await tick();
    input?.focus();
  }

  function close() {
    open = false;
    search = "";
  }

  function pick(name: string) {
    game = name;
    close();
    trigger?.focus();
  }
</script>

<svelte:window
  onclick={(e) => {
    if (open && !root?.contains(e.target as Node)) close();
  }}
  onkeydown={(e) => {
    if (open && e.key === "Escape") close();
  }}
/>

<div class="picker" bind:this={root}>
  <button
    class="trigger"
    class:amber={game === "Base Profile"}
    aria-label="Game: {game}"
    aria-haspopup="listbox"
    aria-expanded={open}
    bind:this={trigger}
    onclick={() => (open ? close() : show())}
  >
    <span class="name">{game}</span>
    <svg
      aria-hidden="true"
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="var(--dim)"
      stroke-width="2.2"
      stroke-linecap="round"
      stroke-linejoin="round"><path d="M6 9l6 6 6-6" /></svg
    >
  </button>
  {#if open}
    <div class="popover">
      <input
        aria-label="Find or add a game"
        placeholder="Find or add a game"
        bind:this={input}
        bind:value={search}
        onkeydown={(e) => {
          if (e.key === "Enter" && typed) pick(known ?? typed);
        }}
      />
      <div class="options" role="listbox" aria-label="Games">
        {#each shown as name (name)}
          <button class="option" role="option" aria-selected={name === game} onclick={() => pick(name)}>{name}</button>
        {/each}
        {#if typed && !known}
          <button class="option new" role="option" aria-selected="false" onclick={() => pick(typed)}
            >Add “{typed}”</button
          >
        {/if}
      </div>
    </div>
  {/if}
</div>

<style>
  .picker {
    position: relative;
  }

  .trigger {
    box-sizing: border-box;
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 9px 10px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--bg);
    font-size: 13px;
    text-align: left;
  }

  .trigger.amber {
    border-color: var(--amber);
    color: var(--amber);
  }

  .name {
    flex: 1;
  }

  .name,
  .option {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .popover {
    position: absolute;
    inset: calc(100% + 4px) 0 auto;
    z-index: 6;
    padding: 6px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--raised);
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.5);
  }

  input {
    box-sizing: border-box;
    width: 100%;
    padding: 7px 10px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--bg);
    font-size: 13px;
  }

  .options {
    max-height: 260px;
    margin-top: 6px;
    overflow: auto;
  }

  .option {
    display: block;
    width: 100%;
    padding: 8px 10px;
    border-radius: 5px;
    font-size: 13px;
    text-align: left;
  }

  .option:hover {
    background: var(--raised-2);
    filter: none;
  }

  .option[aria-selected="true"] {
    color: var(--green-light);
  }

  .new {
    color: var(--dim);
  }
</style>
