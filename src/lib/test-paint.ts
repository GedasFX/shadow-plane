import { tick } from "svelte";

// happy-dom has no `requestVideoFrameCallback`: a test installs this, then paints frames by hand.
const callbacks = new Map<HTMLVideoElement, VideoFrameRequestCallback>();

export function mockVideoFrames() {
  HTMLVideoElement.prototype.requestVideoFrameCallback = function (this: HTMLVideoElement, callback) {
    callbacks.set(this, callback);

    return 1;
  };
  HTMLVideoElement.prototype.cancelVideoFrameCallback = function (this: HTMLVideoElement) {
    callbacks.delete(this);
  };
}

export async function paint(video: HTMLVideoElement, mediaTime: number) {
  callbacks.get(video)?.(0, { mediaTime } as VideoFrameCallbackMetadata);
  await tick();
}
