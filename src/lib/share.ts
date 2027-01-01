import type { Ended, Host, Upload } from "./api";
import { formatLength } from "./library";

export const percentOf = ({ sent, total }: Upload) => (total ? Math.floor((sent / total) * 100) : 0);

export function uploadText(upload: Upload) {
  if (upload.state === "waiting") return "Waiting";
  // No size yet: a trimmed original is still being written.
  if (upload.total === 0) return "Getting the clip ready";
  // The server answers before it has joined a file sent in parts.
  if (upload.sent === upload.total) return "Getting the link ready";

  const percent = `${percentOf(upload)}%`;

  return upload.left_s === null ? percent : `${percent} · ${formatLength(Math.ceil(upload.left_s))} left`;
}

const SIGNED_OUT = [
  "zipline.token.refused",
  "zipline.sign_in.missing",
  "youtube.sign_in.refused",
  "youtube.sign_in.missing",
];

const FAILURES: Record<string, string> = {
  "zipline.server.invalid": "That isn't a server's address",
  "zipline.server.login": "Another login is in front of the server",
  "zipline.server.unreachable": "The server can't be reached",
  "zipline.file.too_big": "Too big for the server",
  "zipline.link.unopened": "The link didn't open",
  "upload.file.gone": "The clip's file is gone",
  "upload.file.changed": "The clip was encoded again",
  "upload.trim.failed": "The original couldn't be trimmed",
  "upload.clip.active": "Already uploading",
  "zipline.sign_in.open": "The sign-in window is already open",
  "youtube.secret.missing": "This build can't upload to YouTube",
  "youtube.sign_in.open": "The sign-in is already open in your browser",
  "youtube.channel.missing": "No YouTube channel on this account",
  "youtube.upload.limit": "YouTube takes no more uploads today",
  "youtube.server.unreachable": "YouTube can't be reached",
  "youtube.title.length": "The title needs 1 to 100 characters",
  "youtube.title.characters": "The title can't have < or >",
};

// A code the app doesn't know, or the server's own message, is shown as it came.
export const failureText = (error: string) =>
  SIGNED_OUT.includes(error) ? "You were signed out" : (FAILURES[error] ?? error);

// A deleted clip has nothing left to upload.
export function failureActions(error: string, deleted: boolean) {
  // Another account may have a channel.
  const signIn = SIGNED_OUT.includes(error) || error === "youtube.channel.missing";

  return { signIn: !deleted && signIn, retry: !deleted && !signIn };
}

export const hostText = (server: string | null) => (server ? new URL(server).host : "Your own server");

export const HOSTS: Record<Host, string> = { zipline: "Zipline", youtube: "YouTube" };

const clips = (n: number) => (n === 1 ? "1 clip" : `${n} clips`);

// The toast for the uploads that ended; red only when all of them failed.
export function endedNotice(ended: Ended[]) {
  const failed = ended.filter((e) => e.failed).length;
  const shared = ended.length - failed;
  const kind: "saved" | "error" = shared ? "saved" : "error";
  // Uploads to both hosts name neither.
  const [{ name, host }] = ended;
  const to = ended.every((e) => e.host === host) ? ` to ${HOSTS[host]}` : "";

  if (ended.length === 1) {
    const text = failed ? `Couldn't upload “${name}”${to}` : `“${name}” uploaded${to}`;

    return { kind, text };
  }

  if (!failed) return { kind, text: `${clips(shared)} uploaded${to}` };
  if (!shared) return { kind, text: `Couldn't upload ${clips(failed)}${to}` };

  return { kind, text: `${clips(shared)} uploaded${to}, ${failed} failed` };
}
