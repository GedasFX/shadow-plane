import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, expect, test, vi } from "vitest";
import type { Link, Upload } from "./api";
import Shared from "./Shared.svelte";
import { store } from "./shares.svelte";

afterEach(() => {
  cleanup();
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
    copied: null,
    error: "",
  });
});

const url = "https://files.example.com/u/a.mp4";

const link = (): Link => ({
  host: "zipline",
  url,
  created_at: new Date(new Date().setHours(20, 58, 0, 0)).toISOString(),
});

const upload = (extra: Partial<Upload> = {}): Upload => ({
  id: 3,
  host: "zipline",
  state: "uploading",
  error: null,
  sent: 42,
  total: 100,
  left_s: 38,
  ...extra,
});

const failed = (error: string) => upload({ state: "failed", error, left_s: null });

function app(links: () => Link[] = () => []) {
  const calls: [string, unknown][] = [];
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === "clip_links") return links();
    if (cmd === "zipline_sign_in" || cmd === "youtube_sign_in") return true;
    if (cmd === "youtube") return { available: true, signed_in: true };
    if (cmd === "zipline") return { server: "https://files.example.com", signed_in: true };
  });

  return calls;
}

const show = (deleted = false, oncopied = () => {}) => render(Shared, { id: 3, deleted, oncopied });
const button = (name: string) => screen.getByRole("button", { name });
const gone = (name: string) => expect(screen.queryByRole("button", { name })).toBeNull();

test("a clip never shared has no section", async () => {
  const calls = app();
  show();

  await vi.waitFor(() => expect(calls).toHaveLength(1));

  expect(screen.queryByRole("region")).toBeNull();
});

test("an upload shows how far it is, with a bar, and can be cancelled", async () => {
  const calls = app();
  store.uploads = [upload()];
  show();

  expect(screen.getByText("42% · 0:38 left")).toBeTruthy();
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("42");
  await fireEvent.click(button("Cancel the upload"));

  expect(calls).toContainEqual(["cancel_upload", { id: 3 }]);
});

test("a waiting upload has no bar", async () => {
  app();
  store.uploads = [upload({ state: "waiting", sent: 0, total: 0, left_s: null })];
  show();

  expect(screen.getByText("Waiting")).toBeTruthy();
  expect(screen.queryByRole("progressbar")).toBeNull();
  expect(button("Cancel the upload")).toBeTruthy();
});

test("the links load again as the uploads change, and copying one marks it", async () => {
  let links: Link[] = [];
  app(() => links);
  const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
  store.uploads = [upload()];
  show();

  links = [link()];
  store.uploads = [];

  expect(await screen.findByText(url)).toBeTruthy();
  expect(screen.getByText("· Today 20:58")).toBeTruthy();
  await fireEvent.click(button("Copy the link"));
  await vi.waitFor(() => expect(button("Copied")).toBeTruthy());
  expect(write).toHaveBeenCalledWith(url);
});

// The opener plugin takes a click on a `_blank` link to the browser.
test("a link opens outside the app", async () => {
  app(() => [link()]);
  show();

  const shown = (await screen.findByRole("link", { name: url })) as HTMLAnchorElement;

  expect(shown.href).toBe(url);
  expect(shown.target).toBe("_blank");
});

test("only the latest load of the links counts", async () => {
  const answers: ((links: Link[]) => void)[] = [];
  mockIPC((cmd) => (cmd === "clip_links" ? new Promise((done) => answers.push(done)) : undefined));
  show();
  await vi.waitFor(() => expect(answers).toHaveLength(1));
  store.uploads = [];
  await vi.waitFor(() => expect(answers).toHaveLength(2));

  answers[1]([link()]);
  answers[0]([]);
  await new Promise((done) => setTimeout(done));

  expect(screen.getByText(url)).toBeTruthy();
});

test("a failed upload says why, with another try and remove", async () => {
  const calls = app();
  store.uploads = [failed("upload.file.gone")];
  show();

  expect(screen.getByText("The clip's file is gone")).toBeTruthy();
  await fireEvent.click(button("Try again"));
  await fireEvent.click(button("Remove"));

  expect(calls).toContainEqual(["retry_upload", { id: 3 }]);
  expect(calls).toContainEqual(["cancel_upload", { id: 3 }]);
});

test("a refused token offers the sign-in again, then retries", async () => {
  const calls = app();
  store.zipline = { server: "https://files.example.com", signed_in: true };
  store.uploads = [failed("zipline.token.refused")];
  show();

  expect(screen.getByText("You were signed out")).toBeTruthy();
  gone("Try again");
  await fireEvent.click(button("Sign in again"));

  await vi.waitFor(() => expect(calls).toContainEqual(["retry_upload", { id: 3 }]));
});

test("a deleted clip keeps its links, and its failed upload only goes away", async () => {
  app(() => [link()]);
  store.uploads = [failed("zipline.token.refused")];
  show(true);

  expect(await screen.findByText(url)).toBeTruthy();
  expect(button("Copy the link")).toBeTruthy();
  expect(button("Remove")).toBeTruthy();
  gone("Try again");
  gone("Sign in again");
});

test("a copy is told of, a failed one isn't", async () => {
  app(() => [link()]);
  const write = vi.spyOn(navigator.clipboard, "writeText").mockRejectedValue("Clipboard busy");
  const oncopied = vi.fn();
  show(false, oncopied);
  await screen.findByText(url);

  await fireEvent.click(button("Copy the link"));
  await vi.waitFor(() => expect(store.error).toBe("Clipboard busy"));
  expect(oncopied).not.toHaveBeenCalled();

  write.mockResolvedValue();
  await fireEvent.click(button("Copy the link"));
  await vi.waitFor(() => expect(oncopied).toHaveBeenCalledOnce());
});

test("each line names its host", async () => {
  app(() => [{ ...link(), host: "youtube", url: "https://youtu.be/kT9" }, link()]);
  store.uploads = [upload({ host: "youtube" })];
  show();

  expect(await screen.findByText("https://youtu.be/kT9")).toBeTruthy();
  expect(screen.getAllByText("YouTube", { exact: false })).toHaveLength(2);
  expect(screen.getAllByText("Zipline", { exact: false })).toHaveLength(1);
});

test.each([
  ["youtube.sign_in.refused", "You were signed out"],
  ["youtube.channel.missing", "No YouTube channel on this account"],
])("%s offers YouTube's sign-in again, then retries", async (error, words) => {
  const calls = app();
  store.uploads = [{ ...failed(error), host: "youtube" }];
  show();

  expect(screen.getByText(words)).toBeTruthy();
  gone("Try again");
  await fireEvent.click(button("Sign in again"));

  await vi.waitFor(() => expect(calls).toContainEqual(["retry_upload", { id: 3 }]));
  expect(calls.map(([cmd]) => cmd)).not.toContain("zipline_sign_in");
});

test("YouTube's sign-in again waits while a sign-in is open, whatever Zipline's does", async () => {
  app();
  store.uploads = [{ ...failed("youtube.sign_in.refused"), host: "youtube" }];
  store.signingIn = true;
  show();
  const again = button("Sign in again") as HTMLButtonElement;
  expect(again.disabled).toBe(false);

  store.youtubeSigningIn = true;

  await vi.waitFor(() => expect(again.disabled).toBe(true));
});
