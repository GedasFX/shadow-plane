import type { Ended, Upload } from "./api";
import { formatLength } from "./library";

export const percentOf = ({ sent, total }: Upload) => (total ? Math.floor((sent / total) * 100) : 0);

export function uploadText(upload: Upload) {
  if (upload.state === "waiting") return "Waiting";
  // The server answers before it has joined a file sent in parts.
  if (upload.total > 0 && upload.sent === upload.total) return "Getting the link ready";

  const percent = `${percentOf(upload)}%`;

  return upload.left_s === null ? percent : `${percent} · ${formatLength(Math.ceil(upload.left_s))} left`;
}

const SIGNED_OUT = ["zipline.token.refused", "zipline.sign_in.missing"];

const FAILURES: Record<string, string> = {
  "zipline.server.invalid": "That isn't a server's address",
  "zipline.server.login": "Another login is in front of the server",
  "zipline.server.unreachable": "The server can't be reached",
  "zipline.file.too_big": "Too big for the server",
  "zipline.link.unopened": "The link didn't open",
  "upload.file.gone": "The clip's file is gone",
  "upload.file.changed": "The clip was encoded again",
  "upload.clip.active": "Already uploading",
  "zipline.sign_in.open": "The sign-in window is already open",
};

// A code the app doesn't know, or the server's own message, is shown as it came.
export const failureText = (error: string) =>
  SIGNED_OUT.includes(error) ? "You were signed out" : (FAILURES[error] ?? error);

// A deleted clip has nothing left to upload.
export function failureActions(error: string, deleted: boolean) {
  const signedOut = SIGNED_OUT.includes(error);

  return { signIn: !deleted && signedOut, retry: !deleted && !signedOut };
}

export const hostText = (server: string | null) => (server ? new URL(server).host : "Your own server");

// The one host so far.
export const HOST = "Zipline";

const clips = (n: number) => (n === 1 ? "1 clip" : `${n} clips`);

// The toast for the uploads that ended; red only when all of them failed.
export function endedNotice(ended: Ended[]) {
  const failed = ended.filter((e) => e.failed).length;
  const shared = ended.length - failed;
  const kind: "saved" | "error" = shared ? "saved" : "error";

  if (ended.length === 1) {
    const [{ name }] = ended;
    const text = failed ? `Couldn't upload “${name}” to ${HOST}` : `“${name}” uploaded to ${HOST}`;

    return { kind, text };
  }

  if (!failed) return { kind, text: `${clips(shared)} uploaded to ${HOST}` };
  if (!shared) return { kind, text: `Couldn't upload ${clips(failed)} to ${HOST}` };

  return { kind, text: `${clips(shared)} uploaded to ${HOST}, ${failed} failed` };
}
