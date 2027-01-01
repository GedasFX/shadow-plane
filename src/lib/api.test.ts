import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, expect, test } from "vitest";
import {
  cancelUpload,
  clipLinks,
  clipThumbUrl,
  retryUpload,
  sendsOriginal,
  share,
  shareYoutube,
  thumbUrl,
  uploads,
  videoUrl,
  youtube,
  youtubeCancelSignIn,
  youtubeSignIn,
  youtubeSignOut,
} from "./api";

afterEach(() => clearMocks());

test("a video's URL goes through the media protocol", () => {
  mockConvertFileSrc("windows");
  expect(videoUrl("PEAK/a b.mp4")).toBe("http://media.localhost/video%2FPEAK%2Fa%20b.mp4");
});

test("a thumbnail's URL goes through the media protocol", () => {
  mockConvertFileSrc("windows");
  expect(thumbUrl("loose.mp4")).toBe("http://media.localhost/thumb%2Floose.mp4");
});

test("a clip's thumbnail URL names its job", () => {
  mockConvertFileSrc("windows");
  expect(clipThumbUrl(12)).toBe("http://media.localhost/clip-thumb%2F12");
});

test("the upload wrappers call their commands", async () => {
  const calls: [string, unknown][] = [];
  mockIPC((command, args) => {
    calls.push([command, args]);
  });

  await share(1);
  await uploads();
  await clipLinks(2);
  await cancelUpload(3);
  await retryUpload(4);

  expect(calls).toEqual([
    ["share", { id: 1 }],
    ["uploads", {}],
    ["clip_links", { id: 2 }],
    ["cancel_upload", { id: 3 }],
    ["retry_upload", { id: 4 }],
  ]);
});

test("the YouTube wrappers call their commands", async () => {
  const calls: [string, unknown][] = [];
  mockIPC((command, args) => {
    calls.push([command, args]);
  });

  await youtube();
  await youtubeSignIn();
  await youtubeCancelSignIn();
  await youtubeSignOut();
  await shareYoutube(1, "Photo finish", "unlisted");
  await sendsOriginal(1);

  expect(calls).toEqual([
    ["youtube", {}],
    ["youtube_sign_in", {}],
    ["youtube_cancel_sign_in", {}],
    ["youtube_sign_out", {}],
    ["share_youtube", { id: 1, title: "Photo finish", privacy: "unlisted" }],
    ["sends_original", { id: 1 }],
  ]);
});
