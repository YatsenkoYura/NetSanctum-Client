/** The microphone of this device, in pieces for another one to say out loud. */

const RATE = 16_000;
/** Samples in one message, half a second at most. */
const PIECE = RATE / 5;
const MOST = RATE / 2;
/** Behind by more than this, the oldest is let go rather than said late. */
const BEHIND = RATE * 1.5;

export interface Speech { stop(): void }

/** Lower the rate by averaging: enough for a voice, and with no filter to load. */
export function resample(input: Float32Array, from: number, to: number): Int16Array {
  const step = from / to;
  const out = new Int16Array(Math.floor(input.length / step));
  for (let i = 0; i < out.length; i++) {
    const start = Math.floor(i * step);
    const end = Math.max(start + 1, Math.min(input.length, Math.floor((i + 1) * step)));
    let sum = 0;
    for (let at = start; at < end; at++) sum += input[at];
    out[i] = Math.round(Math.max(-1, Math.min(1, sum / (end - start))) * 32767);
  }
  return out;
}

function encode(samples: number[]): string {
  const bytes = new DataView(new ArrayBuffer(samples.length * 2));
  samples.forEach((sample, i) => bytes.setInt16(i * 2, sample, true));
  let text = "";
  for (let i = 0; i < bytes.byteLength; i++) text += String.fromCharCode(bytes.getUint8(i));
  return btoa(text);
}

/** `send` is called with one piece at a time. After `failed` nothing more is sent. */
export async function speak(send: (sound: string) => Promise<void>, failed: (cause: unknown) => void): Promise<Speech> {
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true },
  });
  const context = new AudioContext();
  let stopped = false;
  let sending = false;
  let waiting: number[] = [];

  async function flush(least: number) {
    if (sending) return;
    sending = true;
    try {
      while (waiting.length >= least && waiting.length) await send(encode(waiting.splice(0, MOST)));
    } catch (cause) {
      waiting = [];
      if (!stopped) failed(cause);
    }
    sending = false;
  }

  const source = context.createMediaStreamSource(stream);
  // Deprecated, but in every engine, and a worklet would need a file of its own.
  const tap = context.createScriptProcessor(4096, 1, 1);
  tap.onaudioprocess = (event) => {
    if (stopped) return;
    waiting.push(...resample(event.inputBuffer.getChannelData(0), context.sampleRate, RATE));
    if (waiting.length > BEHIND) waiting = waiting.slice(-MOST);
    void flush(PIECE);
  };
  // It runs only when connected; what it puts out is silence.
  source.connect(tap).connect(context.destination);
  void context.resume();

  return {
    stop() {
      if (stopped) return;
      stopped = true;
      tap.disconnect();
      source.disconnect();
      stream.getTracks().forEach((track) => track.stop());
      void context.close();
      void flush(1);
    },
  };
}
