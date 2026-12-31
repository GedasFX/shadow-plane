import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, expect, test } from "vitest";
import GamePicker from "./GamePicker.svelte";

afterEach(clearMocks);

async function open() {
  mockIPC((cmd) => (cmd === "games" ? ["Make Way", "PEAK", "Portal 2"] : undefined));
  render(GamePicker, { game: "PEAK" });
  await fireEvent.click(screen.getByRole("button", { name: "Game: PEAK" }));
  await screen.findByRole("option", { name: "Portal 2" });

  return screen.getByLabelText("Find or add a game");
}

const options = () => screen.getAllByRole("option").map((o) => o.textContent);
const picked = () => screen.getByRole("button", { name: /^Game: / }).textContent?.trim();

test("lists every known game, the clip's own marked, and picks one", async () => {
  await open();
  expect(options()).toEqual(["Make Way", "PEAK", "Portal 2"]);
  expect(screen.getByRole("option", { name: "PEAK" }).getAttribute("aria-selected")).toBe("true");

  await fireEvent.click(screen.getByRole("option", { name: "Make Way" }));
  expect(picked()).toBe("Make Way");
  expect(screen.queryByRole("listbox")).toBeNull();
});

test("a name no game has is offered as a new one, below the games it matches", async () => {
  const input = await open();
  await fireEvent.input(input, { target: { value: " Portal " } });
  expect(options()).toEqual(["Portal 2", "Add “Portal”"]);

  await fireEvent.keyDown(input, { key: "Enter" });
  expect(picked()).toBe("Portal");
});

test("a known name typed in another case is that game, not a new one", async () => {
  const input = await open();
  await fireEvent.input(input, { target: { value: "make way" } });
  expect(options()).toEqual(["Make Way"]);

  await fireEvent.keyDown(input, { key: "Enter" });
  expect(picked()).toBe("Make Way");
});

test("Enter with nothing typed, and Escape, keep the game", async () => {
  const input = await open();
  await fireEvent.keyDown(input, { key: "Enter" });
  expect(screen.getByRole("listbox")).toBeTruthy();

  await fireEvent.keyDown(input, { key: "Escape" });
  expect(screen.queryByRole("listbox")).toBeNull();
  expect(picked()).toBe("PEAK");
});
