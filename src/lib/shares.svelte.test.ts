import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { afterEach, expect, test, vi } from "vitest";
import type { Upload } from "./api";
import {
  cancelYoutubeSignIn,
  copyLink,
  follow,
  signIn,
  signInAgain,
  signInYoutube,
  signOut,
  signOutYoutube,
  store,
  upload,
  uploadYoutube,
} from "./shares.svelte";

afterEach(() => {
  clearMocks();
  vi.restoreAllMocks();
  Object.assign(store, {
    uploads: [],
    zipline: { server: null, signed_in: false },
    youtube: { available: true, signed_in: false },
    signingIn: false,
    youtubeSigningIn: false,
    browser: null,
    retrying: null,
    signInError: "",
    copied: null,
    error: "",
  });
});

const waiting = (id: number): Upload => ({
  id,
  host: "zipline",
  state: "waiting",
  error: null,
  sent: 0,
  total: 0,
  left_s: null,
});

// Answers by command; a thrown value rejects, as a command's error does.
function app(answers: Record<string, (args: unknown) => unknown> = {}) {
  const calls: [string, unknown][] = [];
  const defaults: Record<string, () => unknown> = {
    uploads: () => [],
    zipline: () => ({ server: "https://files.example.com", signed_in: true }),
    youtube: () => ({ available: true, signed_in: true }),
  };
  mockWindows("main");
  mockIPC(
    (cmd, args) => {
      calls.push([cmd, args]);

      return (answers[cmd] ?? defaults[cmd])?.(args);
    },
    { shouldMockEvents: true },
  );

  return calls;
}

const made = (calls: [string, unknown][]) => calls.filter(([cmd]) => !cmd.startsWith("plugin:"));

test("follow loads the uploads and the sign-in, then keeps them current", async () => {
  let current: Upload[] = [waiting(1)];
  app({ uploads: () => current });
  const stop = await follow(() => {});
  expect(store.uploads).toEqual([waiting(1)]);
  expect(store.zipline).toEqual({ server: "https://files.example.com", signed_in: true });
  expect(store.youtube).toEqual({ available: true, signed_in: true });

  await emit("upload-progress", { id: 1, sent: 5, total: 10, left_s: 3 });
  await vi.waitFor(() => expect(store.uploads[0]).toEqual({ ...waiting(1), sent: 5, total: 10, left_s: 3 }));

  current = [];
  await emit("uploads-changed");
  await vi.waitFor(() => expect(store.uploads).toEqual([]));
  stop();
});

test("only the latest load of the uploads counts", async () => {
  const answers: ((list: Upload[]) => void)[] = [];
  app({ uploads: () => new Promise((done) => answers.push(done)) });
  const following = follow(() => {});
  await vi.waitFor(() => expect(answers).toHaveLength(1));
  await emit("uploads-changed");
  await vi.waitFor(() => expect(answers).toHaveLength(2));

  answers[1]([waiting(2)]);
  answers[0]([waiting(1)]);
  const stop = await following;

  expect(store.uploads).toEqual([waiting(2)]);
  stop();
});

const done = { name: "Photo finish", host: "zipline", failed: false } as const;
const failed = { name: "Big jump", host: "zipline", failed: true } as const;

const focused = (has: boolean) => vi.spyOn(document, "hasFocus").mockReturnValue(has);
const flashes = (calls: [string, unknown][]) => calls.filter(([cmd]) => cmd === "plugin:window|request_user_attention");

test("an upload that ends while the window has the focus is told at once", async () => {
  const calls = app();
  focused(true);
  const tell = vi.fn();
  const stop = await follow(tell);

  await emit("upload-ended", done);
  await emit("upload-ended", failed);

  expect(tell.mock.calls).toEqual([[[done]], [[failed]]]);
  expect(flashes(calls)).toEqual([]);
  stop();
});

test("uploads that end while away flash the taskbar and are told together on return", async () => {
  const calls = app();
  const focus = focused(false);
  const tell = vi.fn();
  const stop = await follow(tell);

  await emit("upload-ended", done);
  expect(flashes(calls)).toEqual([
    ["plugin:window|request_user_attention", { label: "main", value: { type: "Informational" } }],
  ]);
  await emit("upload-ended", failed);
  expect(tell).not.toHaveBeenCalled();

  focus.mockReturnValue(true);
  window.dispatchEvent(new Event("focus"));
  window.dispatchEvent(new Event("focus"));

  expect(tell.mock.calls).toEqual([[[done, failed]]]);
  stop();
});

test("a return with nothing ended tells nothing, and the stop ends the watch", async () => {
  app();
  const focus = focused(true);
  const tell = vi.fn();
  const stop = await follow(tell);
  window.dispatchEvent(new Event("focus"));
  expect(tell).not.toHaveBeenCalled();

  focus.mockReturnValue(false);
  await emit("upload-ended", done);
  stop();
  window.dispatchEvent(new Event("focus"));

  expect(tell).not.toHaveBeenCalled();
});

test("a copied link is marked, and a failed copy says so", async () => {
  const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
  await copyLink("a");
  expect(write).toHaveBeenCalledWith("a");
  expect(store.copied).toBe("a");

  write.mockRejectedValue("Clipboard busy");
  await copyLink("b");
  expect(store.copied).toBe("a");
  expect(store.error).toBe("Clipboard busy");

  await copyLink("a");
  expect(store.copied).toBeNull();
});

test("a sign-in uploads the clip it was started from", async () => {
  let finish: (done: boolean) => void = () => {};
  const calls = app({ zipline_sign_in: () => new Promise((done) => (finish = done)) });
  const signing = signIn("files.example.com", 3);
  expect(store.signingIn).toBe(true);

  finish(true);

  expect(await signing).toBe(true);
  expect(store.signingIn).toBe(false);
  expect(store.zipline.signed_in).toBe(true);
  expect(made(calls)).toEqual([
    ["zipline_sign_in", { server: "files.example.com" }],
    ["zipline", {}],
    ["share", { id: 3 }],
  ]);
});

test("a sign-in given up says nothing, and one refused says why", async () => {
  let answer = () => false;
  const calls = app({ zipline_sign_in: () => answer() });

  expect(await signIn("a", 3)).toBe(false);
  expect(store.signInError).toBe("");
  expect(made(calls)).toHaveLength(1);

  answer = () => {
    throw "zipline.server.invalid";
  };
  expect(await signIn("b", 3)).toBe(false);
  expect(store.signInError).toBe("zipline.server.invalid");
  expect(store.signingIn).toBe(false);
});

test("signing in again uses the stored address and retries the upload", async () => {
  const calls = app({ zipline_sign_in: () => true });
  store.zipline = { server: "https://files.example.com", signed_in: true };

  await signInAgain(4, "zipline");

  expect(made(calls)).toEqual([
    ["zipline_sign_in", { server: "https://files.example.com" }],
    ["zipline", {}],
    ["retry_upload", { id: 4 }],
  ]);
});

test("signing out reads the sign-in again, and a refused action shows its error", async () => {
  app({
    zipline: () => ({ server: "https://files.example.com", signed_in: false }),
    share: () => {
      throw "job.clip.deleted";
    },
  });
  store.zipline = { server: "https://files.example.com", signed_in: true };

  await signOut();
  expect(store.zipline.signed_in).toBe(false);

  await upload(1);
  expect(store.error).toBe("job.clip.deleted");
});

test("a YouTube sign-in marks the clip's browser note while it waits", async () => {
  let finish: (done: boolean) => void = () => {};
  const calls = app({ youtube_sign_in: () => new Promise((done) => (finish = done)) });

  const signing = signInYoutube(3);
  expect(store.youtubeSigningIn).toBe(true);
  expect(store.browser).toBe(3);

  finish(true);

  expect(await signing).toBe(true);
  expect(store.youtubeSigningIn).toBe(false);
  expect(store.youtube.signed_in).toBe(true);
  expect(made(calls).map(([cmd]) => cmd)).toEqual(["youtube_sign_in", "youtube"]);
});

test("signing in to YouTube again retries the upload, unless the sign-in is given up", async () => {
  let done = false;
  const calls = app({ youtube_sign_in: () => done });
  store.uploads = [{ ...waiting(4), host: "youtube", state: "failed" }];

  await signInAgain(4, "youtube");
  expect(made(calls).map(([cmd]) => cmd)).toEqual(["youtube_sign_in"]);

  done = true;
  await signInAgain(4, "youtube");

  expect(made(calls).at(-1)).toEqual(["retry_upload", { id: 4 }]);
});

test.each([
  ["removed", []],
  ["replaced by Zipline's", [{ ...waiting(4), state: "failed" as const }]],
])("a failed upload %s during the sign-in isn't retried", async (_, uploads) => {
  let finish: (done: boolean) => void = () => {};
  const calls = app({ youtube_sign_in: () => new Promise((done) => (finish = done)) });
  store.uploads = [{ ...waiting(4), host: "youtube", state: "failed" }];
  const again = signInAgain(4, "youtube");

  store.uploads = uploads;
  finish(true);
  await again;

  expect(made(calls).map(([cmd]) => cmd)).toEqual(["youtube_sign_in", "youtube"]);
});

test("a refused YouTube sign-in goes to the error line", async () => {
  app({
    youtube_sign_in: () => {
      throw "youtube.server.unreachable";
    },
  });

  expect(await signInYoutube(3)).toBe(false);

  expect(store.error).toBe("youtube.server.unreachable");
  expect(store.youtubeSigningIn).toBe(false);
});

test("a YouTube upload gives its refusal back, and signing out reads the sign-in again", async () => {
  let refuse = true;
  const calls = app({
    youtube: () => ({ available: true, signed_in: false }),
    share_youtube: () => {
      if (refuse) throw "youtube.title.characters";
    },
  });

  expect(await uploadYoutube(1, "a < b", "public")).toBe("youtube.title.characters");
  expect(store.error).toBe("");
  refuse = false;
  expect(await uploadYoutube(1, "Photo finish", "unlisted")).toBe("");

  store.youtube = { available: true, signed_in: true };
  await signOutYoutube();
  await cancelYoutubeSignIn();

  expect(store.youtube.signed_in).toBe(false);
  expect(made(calls).map(([cmd]) => cmd)).toEqual([
    "share_youtube",
    "share_youtube",
    "youtube_sign_out",
    "youtube",
    "youtube_cancel_sign_in",
  ]);
});
