// muxMp4 writes encoded H.264 video, and AAC sound if there is any, as an MP4
// file. WebCodecs hands back encoded frames and no container to put them in.
//
// The index (moov) goes ahead of the media (mdat), so a page can play the file
// as it downloads. The two tracks alternate every half second.

const VIDEO_TICKS = 512; // ticks of the video's clock a frame lasts

const u8 = (...v) => Uint8Array.from(v);
const u16 = (...v) => ints(2, v);
const u32 = (...v) => ints(4, v);
const ascii = (s) => Uint8Array.from(s, (c) => c.charCodeAt(0));
const zeros = (n) => new Uint8Array(n);

function ints(size, values) {
  const view = new DataView(new ArrayBuffer(size * values.length));
  values.forEach((v, i) => (size === 2 ? view.setUint16(i * 2, v) : view.setUint32(i * 4, v)));
  return new Uint8Array(view.buffer);
}

function concat(parts) {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

const box = (type, ...parts) => {
  const body = concat(parts);
  return concat([u32(body.length + 8), ascii(type), body]);
};
const fullBox = (type, version, flags, ...parts) => box(type, u32((version << 24) | flags), ...parts);

// runs packs a list as [count, value] pairs of equal neighbours.
function runs(values) {
  const out = [];
  for (const v of values) {
    const last = out[out.length - 1];
    if (last && last[1] === v) last[0]++;
    else out.push([1, v]);
  }
  return out;
}

const MATRIX = u32(0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000);

// colorBox says which YUV the encoder turned the frames into. Players guess
// from the size without it, and the colours shift.
const PRIMARIES = { bt709: 1, bt470bg: 5, smpte170m: 6, bt2020: 9, smpte432: 12 };
const TRANSFER = { bt709: 1, smpte170m: 6, linear: 8, "iec61966-2-1": 13, pq: 16, hlg: 18 };
const MATRICES = { rgb: 0, bt709: 1, bt470bg: 5, smpte170m: 6, "bt2020-ncl": 9 };
function colorBox(c) {
  if (!c || !(c.primaries in PRIMARIES) || !(c.transfer in TRANSFER) || !(c.matrix in MATRICES)) return zeros(0);
  return box("colr", ascii("nclx"), u16(PRIMARIES[c.primaries], TRANSFER[c.transfer], MATRICES[c.matrix]),
    u8(c.fullRange ? 0x80 : 0));
}

function videoEntry({ width, height, description, colorSpace }) {
  return box("avc1", zeros(6), u16(1), zeros(16), u16(width, height), u32(0x480000, 0x480000, 0), u16(1),
    zeros(32), u16(0x18, 0xffff), box("avcC", description), colorBox(colorSpace));
}

function audioEntry({ sampleRate, channels, description }) {
  const descriptor = (tag, ...parts) => {
    const body = concat(parts);
    return concat([u8(tag, body.length), body]);
  };
  const esds = fullBox("esds", 0, 0, descriptor(3, u16(0), u8(0),
    descriptor(4, u8(0x40, 0x15, 0, 0, 0), u32(0, 0), descriptor(5, description)),
    descriptor(6, u8(2))));
  return box("mp4a", zeros(6), u16(1), zeros(8), u16(channels, 16, 0, 0), u32(sampleRate * 65536), esds);
}

// trackBox is one track's index. chunks are its [first sample, count, offset]
// runs in the file.
function trackBox(track, id, movieTicks, chunks) {
  const { samples, timescale } = track;
  const audio = track.kind === "audio";
  const ticks = samples.reduce((n, s) => n + s.ticks, 0);
  // Decode times count up by each sample's length; a frame the encoder sent
  // out of order is shown off its decode time by the difference.
  let dts = 0;
  const shifts = samples.map((s) => {
    const shift = (s.pts ?? dts) - dts;
    dts += s.ticks;
    return shift;
  });
  const keys = samples.flatMap((s, i) => (s.key ? [i + 1] : []));
  const perChunk = [];
  chunks.forEach(([, count], i) => {
    if (i === 0 || chunks[i - 1][1] !== count) perChunk.push(i + 1, count, 1);
  });
  const stbl = box("stbl",
    fullBox("stsd", 0, 0, u32(1), audio ? audioEntry(track) : videoEntry(track)),
    table("stts", 0, runs(samples.map((s) => s.ticks))),
    shifts.some((s) => s !== 0) ? table("ctts", 1, runs(shifts)) : zeros(0),
    keys.length < samples.length ? fullBox("stss", 0, 0, u32(keys.length, ...keys)) : zeros(0),
    fullBox("stsc", 0, 0, u32(perChunk.length / 3, ...perChunk)),
    fullBox("stsz", 0, 0, u32(0, samples.length, ...samples.map((s) => s.data.length))),
    fullBox("stco", 0, 0, u32(chunks.length, ...chunks.map((c) => c[2]))));
  return box("trak",
    fullBox("tkhd", 0, 3, u32(0, 0, id, 0, movieTicks), zeros(8), u16(0, 0, audio ? 0x100 : 0, 0), MATRIX,
      u32((track.width || 0) * 65536, (track.height || 0) * 65536)),
    // The edit plays the movie's length from past the encoder's lead-in.
    box("edts", fullBox("elst", 0, 0, u32(1, movieTicks, track.skip || 0, 0x10000))),
    box("mdia",
      fullBox("mdhd", 0, 0, u32(0, 0, timescale, ticks), u16(0x55c4, 0)),
      fullBox("hdlr", 0, 0, u32(0), ascii(audio ? "soun" : "vide"), zeros(12), ascii(audio ? "Sound\0" : "Video\0")),
      box("minf",
        audio ? fullBox("smhd", 0, 0, zeros(4)) : fullBox("vmhd", 0, 1, zeros(8)),
        box("dinf", fullBox("dref", 0, 0, u32(1), fullBox("url ", 0, 1))),
        stbl)));
}

const table = (type, version, pairs) => fullBox(type, version, 0, u32(pairs.length, ...pairs.flat()));

// muxMp4 returns the file as a Blob.
//   video  {width, height, fps, description, colorSpace, samples}: the
//          encoder's decoderConfig.description (an avcC record) and colorSpace,
//          and its frames in the order it sent them, each {data, key, frame}
//          with frame the one it shows
//   audio  optional; {sampleRate, channels, description, skip, samples}: the
//          AudioSpecificConfig, how many samples of lead-in to skip, and the
//          AAC packets in order, each {data}
export function muxMp4({ video, audio }) {
  const timescale = video.fps * VIDEO_TICKS;
  const tracks = [{
    ...video,
    kind: "video",
    timescale,
    samples: video.samples.map((s) => ({ data: s.data, key: s.key, ticks: VIDEO_TICKS, pts: s.frame * VIDEO_TICKS })),
  }];
  if (audio) {
    tracks.push({
      ...audio,
      kind: "audio",
      timescale: audio.sampleRate,
      samples: audio.samples.map((s) => ({ data: s.data, key: true, ticks: 1024 })),
    });
  }
  const movieTicks = video.samples.length * VIDEO_TICKS;

  // The order the media goes in the file: half a second of each track in turn.
  const layout = [];
  const at = tracks.map(() => ({ sample: 0, ticks: 0 }));
  for (let end = 0.5; tracks.some((t, i) => at[i].sample < t.samples.length); end += 0.5) {
    tracks.forEach((t, i) => {
      const first = at[i].sample;
      while (at[i].sample < t.samples.length && at[i].ticks < end * t.timescale) {
        at[i].ticks += t.samples[at[i].sample++].ticks;
      }
      if (at[i].sample > first) layout.push([i, first, at[i].sample - first]);
    });
  }

  const ftyp = box("ftyp", ascii("isom"), u32(0x200), ascii("isomiso2avc1mp41"));
  const moov = (base) => {
    const chunks = tracks.map(() => []);
    let offset = base;
    for (const [i, first, count] of layout) {
      chunks[i].push([first, count, offset]);
      for (let s = first; s < first + count; s++) offset += tracks[i].samples[s].data.length;
    }
    if (offset > 0xffffffff) throw new Error("the video is over 4 GB");
    return box("moov",
      fullBox("mvhd", 0, 0, u32(0, 0, timescale, movieTicks, 0x10000), u16(0x100), zeros(10), MATRIX, zeros(24), u32(tracks.length + 1)),
      ...tracks.map((t, i) => trackBox(t, i + 1, movieTicks, chunks[i])));
  };
  // The offsets do not change the index's size, so a first pass measures it.
  const index = moov(ftyp.length + moov(0).length + 8);
  const media = layout.flatMap(([i, first, count]) => tracks[i].samples.slice(first, first + count).map((s) => s.data));
  const mdat = concat([u32(media.reduce((n, d) => n + d.length, 8)), ascii("mdat")]);
  return new Blob([ftyp, index, mdat, ...media], { type: "video/mp4" });
}
