// The Export panel's Video (MP4): frames the viewer draws one at a time, and
// the program's sound, encoded by the browser (WebCodecs) and written by mp4.js.
//
// Nothing here runs against the clock. Each frame is drawn at its own time and
// the next waits for it, so a slow document takes longer and drops nothing.

import { muxMp4 } from "./mp4.js";

// The viewer's own clock runs at most this fast.
export const VIDEO_FPS = 30;

const KEY_FRAME_SECONDS = 2;
// Every frame is encoded at one quality (H.264's quantizer, 0 to 51, lower is
// better) where the browser can. Held to a bitrate instead, the encoder starves
// the first frame, and a video that loops shows it each time round.
const QUANTIZER = 18;
// Without that, the bits a pixel gets in each frame. A shaded part on a flat
// background takes fewer; contour lines and fine relief use it.
const BITS_PER_PIXEL = 0.15;
const MIN_BITRATE = 2e6;
const AUDIO_BITRATE = 192000;
// H.264 High, Main and Baseline, at the level that holds a 4096 x 2304 frame
// 30 times a second, then at 5.2.
const VIDEO_CODECS = ["avc1.640033", "avc1.640034", "avc1.4d0033", "avc1.42e033"];
const QUEUED_FRAMES = 4;

async function videoConfig(width, height) {
  if (typeof VideoEncoder === "undefined") throw new Error("this browser cannot encode video (it has no WebCodecs)");
  const bitrate = Math.max(MIN_BITRATE, Math.round(width * height * VIDEO_FPS * BITS_PER_PIXEL));
  for (const rate of [{ bitrateMode: "quantizer" }, { bitrate }]) {
    for (const codec of VIDEO_CODECS) {
      const config = { codec, width, height, framerate: VIDEO_FPS, latencyMode: "quality", ...rate };
      if ((await VideoEncoder.isConfigSupported(config).catch(() => null))?.supported) return config;
    }
  }
  throw new Error(`this browser cannot encode H.264 at ${width}×${height}; pick a smaller size`);
}

const bytesOf = (chunk) => {
  const data = new Uint8Array(chunk.byteLength);
  chunk.copyTo(data);
  return data;
};
const descriptionOf = (d) => (ArrayBuffer.isView(d) ? new Uint8Array(d.buffer, d.byteOffset, d.byteLength) : new Uint8Array(d)).slice();

// encodeAac encodes per-channel float samples, and returns the packets with the
// decoder's config.
async function encodeAac(config, channels) {
  const packets = [];
  let decoder = null, failed = null;
  const encoder = new AudioEncoder({
    output: (chunk, meta) => {
      if (meta?.decoderConfig) decoder = meta.decoderConfig;
      packets.push(chunk);
    },
    error: (e) => { failed = e; },
  });
  encoder.configure(config);
  const total = channels[0].length;
  for (let at = 0; at < total && !failed; at += config.sampleRate) {
    const n = Math.min(config.sampleRate, total - at);
    const data = new Float32Array(n * channels.length);
    channels.forEach((c, i) => data.set(c.subarray(at, at + n), i * n));
    const block = new AudioData({
      format: "f32-planar", sampleRate: config.sampleRate, numberOfFrames: n, numberOfChannels: channels.length,
      timestamp: Math.round(at / config.sampleRate * 1e6), data,
    });
    encoder.encode(block);
    block.close();
  }
  if (!failed) await encoder.flush();
  if (failed) throw failed;
  encoder.close();
  if (!decoder?.description) throw new Error("the AAC encoder gave no description");
  return { packets, decoder };
}

// aacLeadIn is how many samples of lead-in this browser's AAC encoder puts ahead
// of the sound (2112 for Apple's): a click is encoded and decoded, and how late
// it comes out is the answer. WebCodecs does not report it.
async function aacLeadIn(config) {
  const click = new Float32Array(config.sampleRate / 2);
  const at = click.length / 2;
  for (let i = -16; i <= 16; i++) click[at + i] = 0.9 * Math.cos((i / 32) * Math.PI);
  const { packets, decoder: decoderConfig } = await encodeAac(config, Array(config.numberOfChannels).fill(click));
  let seen = 0, peak = 0, peakAt = at, failed = null;
  const decoder = new AudioDecoder({
    output: (block) => {
      const samples = new Float32Array(block.numberOfFrames);
      block.copyTo(samples, { planeIndex: 0, format: "f32-planar" });
      samples.forEach((v, i) => {
        if (Math.abs(v) > peak) {
          peak = Math.abs(v);
          peakAt = seen + i;
        }
      });
      seen += block.numberOfFrames;
      block.close();
    },
    error: (e) => { failed = e; },
  });
  decoder.configure(decoderConfig);
  for (const p of packets) decoder.decode(p);
  await decoder.flush();
  if (failed) throw failed;
  decoder.close();
  return Math.max(0, peakAt - at);
}

// encodeSound returns an AudioBuffer as muxMp4's audio track, or null when this
// browser cannot encode AAC.
async function encodeSound(buffer) {
  if (typeof AudioEncoder === "undefined" || typeof AudioDecoder === "undefined") return null;
  const channels = Array.from({ length: buffer.numberOfChannels }, (_, i) => buffer.getChannelData(i));
  const config = { codec: "mp4a.40.2", sampleRate: buffer.sampleRate, numberOfChannels: channels.length, bitrate: AUDIO_BITRATE };
  if (!(await AudioEncoder.isConfigSupported(config).catch(() => null))?.supported) return null;
  const skip = await aacLeadIn(config);
  const { packets, decoder } = await encodeAac(config, channels);
  return {
    sampleRate: buffer.sampleRate,
    channels: channels.length,
    description: descriptionOf(decoder.description),
    skip,
    samples: packets.map((p) => ({ data: bytesOf(p) })),
  };
}

// encodeVideo draws and encodes count frames and resolves with {blob, silent}:
// silent is true when there was sound and this browser could not encode it.
//   width, height   even, as H.264 needs
//   drawFrame(i)    resolves with the canvas holding frame i; throwing ends the
//                   export
//   sound           optional AudioBuffer, from time 0
export async function encodeVideo({ width, height, count, drawFrame, sound }) {
  const config = await videoConfig(width, height);
  const audio = sound ? await encodeSound(sound) : null;

  const samples = [];
  let decoder = null, failed = null;
  const encoder = new VideoEncoder({
    output: (chunk, meta) => {
      if (meta?.decoderConfig) decoder = meta.decoderConfig;
      samples.push({ data: bytesOf(chunk), key: chunk.type === "key", frame: Math.round(chunk.timestamp * VIDEO_FPS / 1e6) });
    },
    error: (e) => { failed = e; },
  });
  try {
    encoder.configure(config);
    for (let i = 0; i < count; i++) {
      const canvas = await drawFrame(i);
      if (failed) throw failed;
      const frame = new VideoFrame(canvas, {
        timestamp: Math.round(i * 1e6 / VIDEO_FPS), duration: Math.round(1e6 / VIDEO_FPS),
      });
      encoder.encode(frame, {
        keyFrame: i % (KEY_FRAME_SECONDS * VIDEO_FPS) === 0,
        ...(config.bitrateMode === "quantizer" ? { avc: { quantizer: QUANTIZER } } : {}),
      });
      frame.close();
      while (encoder.encodeQueueSize > QUEUED_FRAMES && !failed) {
        await new Promise((resolve) => {
          const timer = setTimeout(resolve, 50);
          encoder.addEventListener("dequeue", () => { clearTimeout(timer); resolve(); }, { once: true });
        });
      }
    }
    if (!failed) await encoder.flush();
    if (failed) throw failed;
  } finally {
    if (encoder.state !== "closed") encoder.close();
  }
  if (samples.length !== count || !decoder?.description) throw new Error(`the encoder returned ${samples.length} of ${count} frames`);
  const blob = muxMp4({
    video: {
      width, height, fps: VIDEO_FPS, samples,
      description: descriptionOf(decoder.description), colorSpace: decoder.colorSpace,
    },
    audio,
  });
  return { blob, silent: !!sound && !audio };
}
