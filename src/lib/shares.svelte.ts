import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, UserAttentionType } from "@tauri-apps/api/window";
import {
  cancelUpload,
  type Ended,
  retryUpload,
  share,
  UPLOAD_ENDED,
  UPLOAD_PROGRESS,
  UPLOADS_CHANGED,
  type Upload,
  type UploadProgress,
  uploads,
  type Zipline,
  zipline,
  ziplineSignIn,
  ziplineSignOut,
} from "./api";

// The uploads and the Zipline sign-in, shared by History's panel: both outlive the picked clip.
export const store = $state<{
  uploads: Upload[];
  zipline: Zipline;
  signingIn: boolean;
  // Why the address form's sign-in failed.
  signInError: string;
  // The last link put on the clipboard.
  copied: string | null;
  // The last refused action, for History's error line.
  error: string;
}>({
  uploads: [],
  zipline: { server: null, signed_in: false },
  signingIn: false,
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

// For a refused token: the stored address, then the failed upload again.
export const signInAgain = (id: number) =>
  run(async () => {
    const { server } = store.zipline;
    if (server && (await openSignIn(server))) await retryUpload(id);
  });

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

// Loads both and follows the uploads' events; returns the stop.
export async function follow(onended: (ended: Ended[]) => void) {
  const stops = await Promise.all([
    listen(UPLOADS_CHANGED, () => refresh().catch(console.error)),
    listen<UploadProgress>(UPLOAD_PROGRESS, (e) => progressed(e.payload)),
    followEnded(onended),
  ]);
  await Promise.all([refresh(), loadZipline()]);

  return () => {
    for (const stop of stops) stop();
  };
}
