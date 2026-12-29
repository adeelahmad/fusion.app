// Sound as the models take it: 16 kHz, one channel, 16 bits.
export const RATE = 16000;

export function base64(bytes: Uint8Array): string {
  let text = '';
  for (let i = 0; i < bytes.length; i += 8192) {
    text += String.fromCharCode(...bytes.subarray(i, i + 8192));
  }
  return btoa(text);
}

/** Samples at `rate` as 16-bit ones at 16 kHz, each the mean of what falls in its step. */
export function pcm16(x: Float32Array, rate: number): Int16Array {
  let step = rate / RATE;
  let out = new Int16Array(Math.floor(x.length / step));
  for (let i = 0; i < out.length; i++) {
    let from = Math.floor(i * step);
    let to = Math.max(from + 1, Math.floor((i + 1) * step));
    let sum = 0;
    for (let j = from; j < to; j++) {
      sum += x[j];
    }
    out[i] = Math.max(-1, Math.min(1, sum / (to - from))) * 32767;
  }
  return out;
}

/** The first `most` seconds of a sound file, as a WAV data URL. */
export async function wavOf(file: Blob, most: number): Promise<string> {
  // (a context at 16 kHz resamples as it decodes)
  let ctx = new OfflineAudioContext(1, 1, RATE);
  let a = await ctx.decodeAudioData(await file.arrayBuffer());
  let n = Math.min(a.length, Math.round(most * a.sampleRate));
  let mono = new Float32Array(n);
  for (let c = 0; c < a.numberOfChannels; c++) {
    let x = a.getChannelData(c);
    for (let i = 0; i < n; i++) {
      mono[i] += x[i] / a.numberOfChannels;
    }
  }
  let pcm = pcm16(mono, a.sampleRate);
  let bytes = new Uint8Array(44 + pcm.byteLength);
  let v = new DataView(bytes.buffer);
  let tag = (at: number, s: string) => [...s].forEach((ch, i) => v.setUint8(at + i, ch.charCodeAt(0)));
  tag(0, 'RIFF');
  v.setUint32(4, 36 + pcm.byteLength, true);
  tag(8, 'WAVEfmt ');
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 1, true);
  v.setUint32(24, RATE, true);
  v.setUint32(28, RATE * 2, true);
  v.setUint16(32, 2, true);
  v.setUint16(34, 16, true);
  tag(36, 'data');
  v.setUint32(40, pcm.byteLength, true);
  bytes.set(new Uint8Array(pcm.buffer), 44);
  return `data:audio/wav;base64,${base64(bytes)}`;
}
