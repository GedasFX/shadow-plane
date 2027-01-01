import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, expect, test, vi } from "vitest";
import ShareMenu from "./ShareMenu.svelte";
import { signInAgain, store } from "./shares.svelte";

afterEach(() => {
  cleanup();
  clearMocks();
  Object.assign(store, {
    uploads: [],
    zipline: { server: null, signed_in: false },
    youtube: { available: true, signed_in: false },
    signingIn: false,
    youtubeSigningIn: false,
    browser: null,
    retrying: null,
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
    if (cmd === "youtube") return { available: true, signed_in: true };

    return answers[cmd]?.();
  });

  return calls;
}

const show = (props: { shown?: boolean; onopen?: () => void } = {}) =>
  render(ShareMenu, { id: 3, title: "Photo finish", shown: true, onopen: () => {}, ...props });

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
  expect(button(/YouTube Already uploading/).disabled).toBe(true);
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
  await rerender({ id: 3, title: "Photo finish", shown: false, onopen });
  expect(menu()).toBeNull();
});

const signedIn = () => (store.youtube = { available: true, signed_in: true });
const title = () => screen.getByLabelText("Title") as HTMLInputElement;
const radio = (name: string) => screen.getByRole("radio", { name }) as HTMLInputElement;

// A YouTube sign-in that waits until `finish`.
function waitingSignIn() {
  let finish: (done: boolean) => void = () => {};
  const calls = app({ youtube_sign_in: () => new Promise((done) => (finish = done)) });

  return { calls, finish: (done: boolean) => finish(done) };
}

const browserNote = () => screen.queryByRole("group", { name: "Sign in to YouTube" });

test("signed out, YouTube's row opens Google's sign-in, then the upload form", async () => {
  const { finish } = waitingSignIn();
  show();
  await open();
  expect(screen.queryByRole("button", { name: "YouTube options" })).toBeNull();

  await fireEvent.click(button("YouTube Sign in with Google"));
  expect(screen.getByText("Finish in your browser")).toBeTruthy();
  finish(true);

  expect(await screen.findByRole("form", { name: "Upload to YouTube" })).toBeTruthy();
  expect(title().value).toBe("Photo finish");
});

test("the browser note cancels the sign-in and goes back to the hosts", async () => {
  const { calls, finish } = waitingSignIn();
  show();
  await open();
  await fireEvent.click(button("YouTube Sign in with Google"));

  await fireEvent.click(button("Cancel"));
  finish(false);

  expect(calls.map(([cmd]) => cmd)).toEqual(["youtube_sign_in", "youtube_cancel_sign_in"]);
  expect(browserNote()).toBeNull();
  expect(screen.getByRole("group", { name: "Share to" })).toBeTruthy();
});

test("a sign-in outlives the closed menu, and the row shows it again without asking twice", async () => {
  const { calls, finish } = waitingSignIn();
  show();
  await open();
  await fireEvent.click(button("YouTube Sign in with Google"));

  await fireEvent.keyDown(window, { key: "Escape" });
  expect(browserNote()).toBeNull();
  await open();
  await fireEvent.click(button("YouTube Sign in with Google"));
  expect(browserNote()).toBeTruthy();
  await fireEvent.click(document.body);
  finish(true);

  await vi.waitFor(() => expect(store.youtube.signed_in).toBe(true));
  expect(screen.queryByRole("form")).toBeNull();
  expect(calls.filter(([cmd]) => cmd === "youtube_sign_in")).toHaveLength(1);
});

test.each([3, 4])("a waiting sign-in picked from clip %i's new menu ends in its form", async (id) => {
  const { calls, finish } = waitingSignIn();
  const first = show();
  await open();
  await fireEvent.click(button("YouTube Sign in with Google"));
  first.unmount();

  render(ShareMenu, { id, title: "Big jump", shown: true, onopen: () => {} });
  await open();
  await fireEvent.click(button("YouTube Sign in with Google"));
  expect(browserNote()).toBeTruthy();
  finish(true);

  expect(await screen.findByRole("form", { name: "Upload to YouTube" })).toBeTruthy();
  expect(title().value).toBe("Big jump");
  expect(calls.filter(([cmd]) => cmd === "youtube_sign_in")).toHaveLength(1);
});

const failedOn = (host: "zipline" | "youtube") =>
  ({ id: 3, host, state: "failed", error: `${host}.sign_in.missing`, sent: 0, total: 0, left_s: null }) as const;

test.each([
  ["removed before the pick", [], []],
  ["replaced before the pick", [failedOn("zipline")], [failedOn("zipline")]],
  ["removed after the pick", [failedOn("youtube")], []],
  ["replaced after the pick", [failedOn("youtube")], [failedOn("zipline")]],
])("a retry's upload %s: the sign-in ends in the form, with no retry", async (_, atPick, atEnd) => {
  const { calls, finish } = waitingSignIn();
  signedIn();
  store.uploads = [failedOn("youtube")];
  show();
  const again = signInAgain(3, "youtube");
  await fireEvent.click(document.body);

  store.uploads = atPick;
  await open();
  await fireEvent.click(button("YouTube Signed in"));
  store.uploads = atEnd;
  finish(true);
  await again;

  expect(await screen.findByRole("form", { name: "Upload to YouTube" })).toBeTruthy();
  expect(calls.map(([cmd]) => cmd)).not.toContain("retry_upload");
});

test("a sign-in that will retry the clip's upload ends in no form", async () => {
  const { calls, finish } = waitingSignIn();
  signedIn();
  store.uploads = [failedOn("youtube")];
  show();
  const again = signInAgain(3, "youtube");

  await fireEvent.click(document.body);
  await open();
  await fireEvent.click(button("YouTube Signed in"));
  expect(browserNote()).toBeTruthy();
  finish(true);
  await again;

  expect(screen.queryByRole("form")).toBeNull();
  expect(screen.queryByRole("group")).toBeNull();
  expect(calls.map(([cmd]) => cmd)).toEqual(["youtube_sign_in", "youtube", "retry_upload"]);
});

test("signed in, the form uploads with the typed title and who can watch, which starts on Public", async () => {
  const calls = app();
  signedIn();
  show();
  await open();
  await fireEvent.click(button("YouTube Signed in"));
  expect(radio("Public").checked).toBe(true);
  expect(screen.getByText("Anyone can find it")).toBeTruthy();

  await fireEvent.input(title(), { target: { value: "Close one" } });
  await fireEvent.click(radio("Unlisted"));
  expect(screen.getByText("Anyone with the link")).toBeTruthy();
  await fireEvent.click(button("Upload"));

  await vi.waitFor(() => expect(screen.queryByRole("form")).toBeNull());
  expect(calls).toEqual([
    ["sends_original", { id: 3 }],
    ["share_youtube", { id: 3, title: "Close one", privacy: "unlisted" }],
  ]);
  await open();
  await fireEvent.click(button("YouTube Signed in"));
  expect(radio("Public").checked).toBe(true);
  expect(title().value).toBe("Photo finish");
});

test.each([
  [true, "Sends the original, trimmed"],
  [false, "Sends the finished clip"],
])("the form says which file is sent: original %s", async (original, line) => {
  app({ sends_original: () => original });
  signedIn();
  show();
  await open();

  await fireEvent.click(button("YouTube Signed in"));

  expect(await screen.findByText(line)).toBeTruthy();
});

test("a refused title says why in the form", async () => {
  app({
    share_youtube: () => {
      throw "youtube.title.characters";
    },
  });
  signedIn();
  show();
  await open();
  await fireEvent.click(button("YouTube Signed in"));

  await fireEvent.click(button("Upload"));

  expect((await screen.findByRole("alert")).textContent).toBe("The title can't have < or >");
  await fireEvent.click(button("Back"));
  await fireEvent.click(button("YouTube Signed in"));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("YouTube's options sign out", async () => {
  const calls = app();
  signedIn();
  show();
  await open();
  await fireEvent.click(button("YouTube options"));
  await fireEvent.click(button("Back"));
  await fireEvent.click(button("YouTube options"));

  await fireEvent.click(button("Sign out"));

  expect(calls[0][0]).toBe("youtube_sign_out");
});

test("a build without Google's secret says so when YouTube is picked", async () => {
  const calls = app();
  store.youtube = { available: false, signed_in: false };
  show();
  await open();

  await fireEvent.click(button("YouTube Sign in with Google"));

  expect(store.error).toBe("youtube.secret.missing");
  expect(screen.queryByRole("group")).toBeNull();
  expect(calls).toEqual([]);
});
