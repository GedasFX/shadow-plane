import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, UserAttentionType } from "@tauri-apps/api/window";
import {
  cancelUpload,
  type Ended,
  type Host,
  type Privacy,
  retryUpload,
  share,
  shareYoutube,
  UPLOAD_ENDED,
  UPLOAD_PROGRESS,
  UPLOADS_CHANGED,
  type Upload,
  type UploadProgress,
  uploads,
  type Youtube,
  youtube,
  youtubeCancelSignIn,
  youtubeSignIn,
  youtubeSignOut,
  type Zipline,
  zipline,
  ziplineSignIn,
  ziplineSignOut,
} from "./api";

// The uploads and the hosts' sign-ins, shared by History's panel: both outlive the picked clip.
export const store = $state<{
  uploads: Upload[];
  zipline: Zipline;
  youtube: Youtube;
  signingIn: boolean;
  youtubeSigningIn: boolean;
  // The clip whose panel shows "Finish in your browser".
  browser: number | null;
  // The clip whose failed upload goes again once the YouTube sign-in is done.
  retrying: number | null;
  // Why the address form's sign-in failed.
  signInError: string;
  // The last link put on the clipboard.
  copied: string | null;
  // The last refused action, for History's error line.
  error: string;
}>({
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

let loads = 0;

export async function refresh() {
  const turn = ++loads;
  const latest = await uploads();
  if (turn === loads) store.uploads = latest;
}

async function loadZipline() {
  store.zipline = await zipline();
}

async function loadYoutube() {
  store.youtube = await youtube();
}

async function run(action: () => Promise<void>) {
  store.error = "";
  try {
    await action();
  } catch (e) {
    store.error = String(e);
  }
}

export async function copyLink(url: string) {
  await run(() => navigator.clipboard.writeText(url));
  if (!store.error) store.copied = url;
  else if (store.copied === url) store.copied = null;

  return !store.error;
}

export const upload = (id: number) => run(() => share(id));
export const cancel = (id: number) => run(() => cancelUpload(id));
export const retry = (id: number) => run(() => retryUpload(id));

export const signOut = () =>
  run(async () => {
    await ziplineSignOut();
    await loadZipline();
  });

export const signOutYoutube = () =>
  run(async () => {
    await youtubeSignOut();
    await loadYoutube();
  });

export const cancelYoutubeSignIn = () => run(youtubeCancelSignIn);

async function openYoutubeSignIn() {
  store.error = "";
  store.youtubeSigningIn = true;
  try {
    const done = await youtubeSignIn();
    if (done) await loadYoutube();

    return done;
  } catch (e) {
    store.error = String(e);
    return false;
  } finally {
    store.youtubeSigningIn = false;
  }
}

let youtubeWaiting: Promise<boolean> | null = null;

// True once signed in. `clip`'s panel says to finish in the browser meanwhile; a sign-in that already
// waits is joined, not started twice.
export function signInYoutube(clip: number) {
  store.browser = clip;
  youtubeWaiting ??= openYoutubeSignIn().finally(() => {
    youtubeWaiting = null;
  });

  return youtubeWaiting;
}

// Gives the refusal back, for the form.
export async function uploadYoutube(id: number, title: string, privacy: Privacy) {
  try {
    await shareYoutube(id, title, privacy);
    return "";
  } catch (e) {
    return String(e);
  }
}

// One at a time: the button stays disabled while the server's login window is open.
async function openSignIn(server: string) {
  store.signingIn = true;
  try {
    const done = await ziplineSignIn(server);
    if (done) await loadZipline();

    return done;
  } finally {
    store.signingIn = false;
  }
}

// The address form's sign-in. It uploads `clip` from here: the form may be gone by then.
export async function signIn(server: string, clip: number | null) {
  store.signInError = "";
  try {
    if (!(await openSignIn(server))) return false;
  } catch (e) {
    store.signInError = String(e);
    return false;
  }
  if (clip !== null) await upload(clip);

  return true;
}

export const failedOnYoutube = (id: number) =>
  store.uploads.some((u) => u.id === id && u.host === "youtube" && u.state === "failed");

// For a refused sign-in: sign in, then the failed upload again.
export async function signInAgain(id: number, host: Host) {
  if (host === "youtube") {
    // Sign in, marked as one that retries this clip
    store.retrying = id;
    const done = await signInYoutube(id);
    store.retrying = null;
    // Rust retries by clip alone, whatever replaced the upload.
    if (done && failedOnYoutube(id)) await retry(id);
    return;
  }

  await run(async () => {
    const { server } = store.zipline;
    if (server && (await openSignIn(server))) await retryUpload(id);
  });
}

function progressed({ id, sent, total, left_s }: UploadProgress) {
  const found = store.uploads.find((u) => u.id === id);
  if (found) Object.assign(found, { sent, total, left_s });
}

// Gives `tell` the uploads that ended, once the window has the focus; until then the taskbar button
// flashes. The page's own focus is asked: Tauri's `isFocused` is false while the webview has it.
async function followEnded(tell: (ended: Ended[]) => void) {
  let untold: Ended[] = [];

  function tellAll() {
    if (!untold.length) return;
    tell(untold);
    untold = [];
  }

  const stop = await listen<Ended>(UPLOAD_ENDED, (e) => {
    untold.push(e.payload);
    if (document.hasFocus()) return tellAll();
    getCurrentWindow().requestUserAttention(UserAttentionType.Informational).catch(console.error);
  });
  window.addEventListener("focus", tellAll);

  return () => {
    stop();
    window.removeEventListener("focus", tellAll);
  };
}

// Loads them all and follows the uploads' events; returns the stop.
export async function follow(onended: (ended: Ended[]) => void) {
  const stops = await Promise.all([
    listen(UPLOADS_CHANGED, () => refresh().catch(console.error)),
    listen<UploadProgress>(UPLOAD_PROGRESS, (e) => progressed(e.payload)),
    followEnded(onended),
  ]);
  await Promise.all([refresh(), loadZipline(), loadYoutube()]);

  return () => {
    for (const stop of stops) stop();
  };
}
