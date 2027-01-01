import { expect, test } from "vitest";
import type { Upload } from "./api";
import { endedNotice, failureActions, failureText, hostText, percentOf, uploadText } from "./share";

const upload = (extra: Partial<Upload> = {}): Upload => ({
  id: 1,
  host: "zipline",
  state: "uploading",
  error: null,
  sent: 42,
  total: 100,
  left_s: 37.2,
  ...extra,
});

test("an upload's line: waiting, how far and how long, then the link", () => {
  expect(uploadText(upload({ state: "waiting", sent: 0, total: 0 }))).toBe("Waiting");
  expect(uploadText(upload())).toBe("42% · 0:38 left");
  expect(uploadText(upload({ left_s: null }))).toBe("42%");
  expect(uploadText(upload({ sent: 0, total: 0, left_s: null }))).toBe("Getting the clip ready");
  expect(uploadText(upload({ sent: 100, left_s: 0 }))).toBe("Getting the link ready");
});

test("the percent is whole and not rounded up", () => {
  expect(percentOf(upload({ sent: 999, total: 1000 }))).toBe(99);
  expect(percentOf(upload({ sent: 0, total: 0 }))).toBe(0);
});

test.each([
  ["zipline.token.refused", "You were signed out"],
  ["zipline.sign_in.missing", "You were signed out"],
  ["zipline.server.invalid", "That isn't a server's address"],
  ["zipline.server.login", "Another login is in front of the server"],
  ["zipline.server.unreachable", "The server can't be reached"],
  ["zipline.file.too_big", "Too big for the server"],
  ["zipline.link.unopened", "The link didn't open"],
  ["upload.file.gone", "The clip's file is gone"],
  ["upload.file.changed", "The clip was encoded again"],
  ["upload.trim.failed", "The original couldn't be trimmed"],
  ["zipline.sign_in.open", "The sign-in window is already open"],
  ["upload.clip.active", "Already uploading"],
  ["youtube.secret.missing", "This build can't upload to YouTube"],
  ["youtube.sign_in.missing", "You were signed out"],
  ["youtube.sign_in.refused", "You were signed out"],
  ["youtube.sign_in.open", "The sign-in is already open in your browser"],
  ["youtube.channel.missing", "No YouTube channel on this account"],
  ["youtube.upload.limit", "YouTube takes no more uploads today"],
  ["youtube.server.unreachable", "YouTube can't be reached"],
  ["youtube.title.length", "The title needs 1 to 100 characters"],
  ["youtube.title.characters", "The title can't have < or >"],
  ["Quota exceeded", "Quota exceeded"],
])("%s reads %s", (code, words) => {
  expect(failureText(code)).toBe(words);
});

test("a signed-out failure offers the sign-in, any other another try, a deleted clip's neither", () => {
  expect(failureActions("zipline.token.refused", false)).toEqual({ signIn: true, retry: false });
  expect(failureActions("zipline.sign_in.missing", false)).toEqual({ signIn: true, retry: false });
  expect(failureActions("youtube.sign_in.refused", false)).toEqual({ signIn: true, retry: false });
  expect(failureActions("youtube.sign_in.missing", false)).toEqual({ signIn: true, retry: false });
  expect(failureActions("youtube.channel.missing", false)).toEqual({ signIn: true, retry: false });
  expect(failureActions("youtube.upload.limit", false)).toEqual({ signIn: false, retry: true });
  expect(failureActions("upload.file.gone", false)).toEqual({ signIn: false, retry: true });
  expect(failureActions("zipline.token.refused", true)).toEqual({ signIn: false, retry: false });
  expect(failureActions("upload.file.gone", true)).toEqual({ signIn: false, retry: false });
});

test("the host is the server's, or the user's own before the first sign-in", () => {
  expect(hostText("https://files.example.com")).toBe("files.example.com");
  expect(hostText("http://192.168.1.2:3000")).toBe("192.168.1.2:3000");
  expect(hostText(null)).toBe("Your own server");
});

test("the toast names the one upload that ended, and counts several", () => {
  const done = { name: "Photo finish", host: "zipline", failed: false } as const;
  const failed = { name: "Photo finish", host: "zipline", failed: true } as const;

  expect(endedNotice([done])).toEqual({ kind: "saved", text: "“Photo finish” uploaded to Zipline" });
  expect(endedNotice([failed])).toEqual({ kind: "error", text: "Couldn't upload “Photo finish” to Zipline" });
  expect(endedNotice([done, done, done])).toEqual({ kind: "saved", text: "3 clips uploaded to Zipline" });
  expect(endedNotice([done, failed, done])).toEqual({ kind: "saved", text: "2 clips uploaded to Zipline, 1 failed" });
  expect(endedNotice([failed, done])).toEqual({ kind: "saved", text: "1 clip uploaded to Zipline, 1 failed" });
  expect(endedNotice([failed, failed])).toEqual({ kind: "error", text: "Couldn't upload 2 clips to Zipline" });
});

test("the toast names the host the uploads went to, and none when they went to both", () => {
  const youtube = { name: "Photo finish", host: "youtube", failed: false } as const;
  const zipline = { name: "Big jump", host: "zipline", failed: false } as const;

  expect(endedNotice([youtube]).text).toBe("“Photo finish” uploaded to YouTube");
  expect(endedNotice([youtube, youtube]).text).toBe("2 clips uploaded to YouTube");
  expect(endedNotice([youtube, zipline]).text).toBe("2 clips uploaded");
  expect(endedNotice([youtube, { ...zipline, failed: true }]).text).toBe("1 clip uploaded, 1 failed");
  expect(
    endedNotice([
      { ...youtube, failed: true },
      { ...zipline, failed: true },
    ]).text,
  ).toBe("Couldn't upload 2 clips");
});
