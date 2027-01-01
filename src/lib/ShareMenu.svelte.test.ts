import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, expect, test, vi } from "vitest";
import ShareMenu from "./ShareMenu.svelte";
import { store } from "./shares.svelte";

afterEach(() => {
  cleanup();
  clearMocks();
  Object.assign(store, {
    uploads: [],
    zipline: { server: null, signed_in: false },
    signingIn: false,
    signInError: "",
    error: "",
  });
});

const server = "https://files.example.com";

function app(answers: Record<string, () => unknown> = {}) {
  const calls: [string, unknown][] = [];
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === "zipline") return { server, signed_in: true };

    return answers[cmd]?.();
  });

  return calls;
}

const show = (props: { shown?: boolean; onopen?: () => void } = {}) =>
  render(ShareMenu, { id: 3, shown: true, onopen: () => {}, ...props });

const button = (name: string | RegExp) => screen.getByRole("button", { name }) as HTMLButtonElement;
const open = () => fireEvent.click(button("Share"));
const address = () => screen.getByLabelText("Address") as HTMLInputElement;
const type = (value: string) => fireEvent.input(address(), { target: { value } });

test("signed in, the host's row uploads the clip and closes the menu", async () => {
  const calls = app();
  store.zipline = { server, signed_in: true };
  show();
  await open();

  await fireEvent.click(button(/Zipline files\.example\.com/));

  expect(calls).toEqual([["share", { id: 3 }]]);
  expect(screen.queryByRole("group")).toBeNull();
});

test("signed out, the row asks for the address, then signs in and uploads", async () => {
  const calls = app({ zipline_sign_in: () => true });
  show();
  await open();

  await fireEvent.click(button(/Zipline Your own server/));
  expect(button("Sign in").disabled).toBe(true);
  expect(address().value).toBe("");

  await type("files.example.com");
  await fireEvent.click(button("Sign in"));

  await vi.waitFor(() => expect(screen.queryByRole("form")).toBeNull());
  expect(calls).toEqual([
    ["zipline_sign_in", { server: "files.example.com" }],
    ["zipline", {}],
    ["share", { id: 3 }],
  ]);
});

test("a bad address says so under the field, and reopening the form forgets it", async () => {
  app({
    zipline_sign_in: () => {
      throw "zipline.server.invalid";
    },
  });
  show();
  await open();
  await fireEvent.click(button(/Zipline/));
  await type("a b");

  await fireEvent.click(button("Sign in"));

  expect((await screen.findByRole("alert")).textContent).toBe("That isn't a server's address");
  await fireEvent.click(button("Back"));
  await fireEvent.click(button(/Zipline/));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("while the server's window is open the button waits, and a closed window leaves the form", async () => {
  let finish: (done: boolean) => void = () => {};
  app({ zipline_sign_in: () => new Promise((done) => (finish = done)) });
  show();
  await open();
  await fireEvent.click(button(/Zipline/));
  await type("files.example.com");

  await fireEvent.click(button("Sign in"));
  expect(button("Signing in").disabled).toBe(true);
  finish(false);

  await vi.waitFor(() => expect(button("Sign in").disabled).toBe(false));
  expect(address().value).toBe("files.example.com");
  expect(screen.queryByRole("alert")).toBeNull();
});

test("the options change the server without uploading", async () => {
  const calls = app({ zipline_sign_in: () => true });
  store.zipline = { server, signed_in: true };
  show();
  await open();
  await fireEvent.click(button("Zipline options"));

  await fireEvent.click(button("Change server"));
  expect(address().value).toBe(server);
  await fireEvent.click(button("Sign in"));

  await vi.waitFor(() => expect(button("Zipline options")).toBeTruthy());
  expect(calls.map(([cmd]) => cmd)).toEqual(["zipline_sign_in", "zipline"]);
});

test("the options sign out, and Back returns to the hosts", async () => {
  const calls = app();
  store.zipline = { server, signed_in: true };
  show();
  await open();
  await fireEvent.click(button("Zipline options"));
  await fireEvent.click(button("Back"));
  await fireEvent.click(button("Zipline options"));

  await fireEvent.click(button("Sign out"));

  expect(calls[0][0]).toBe("zipline_sign_out");
});

test("signed out there are no options, and a clip being uploaded can't be again", async () => {
  app();
  show();
  await open();
  expect(screen.queryByRole("button", { name: "Zipline options" })).toBeNull();

  store.uploads = [{ id: 3, host: "zipline", state: "waiting", error: null, sent: 0, total: 0, left_s: null }];

  await vi.waitFor(() => expect(button(/Zipline Already uploading/).disabled).toBe(true));
});

test("Escape, a click outside and leaving the tab close the menu", async () => {
  app();
  const onopen = vi.fn();
  const { rerender } = show({ onopen });
  const menu = () => screen.queryByRole("group", { name: "Share to" });

  await open();
  expect(onopen).toHaveBeenCalled();
  await fireEvent.keyDown(window, { key: "Escape" });
  expect(menu()).toBeNull();

  await open();
  await fireEvent.click(document.body);
  expect(menu()).toBeNull();

  await open();
  await rerender({ id: 3, shown: false, onopen });
  expect(menu()).toBeNull();
});
