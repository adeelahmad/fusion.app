// Colour maths for Appearance: OKLab/OKLCH (perceptual lightness, chroma, hue), sRGB gamut mapping and WCAG
// contrast. An accent is applied by re-tinting S2's blues: each keeps its lightness (so text on it stays as
// readable as Spectrum made it) and takes the accent's hue and colourfulness.

export type Lch = [number, number, number];

function hexRgb(hex: string): [number, number, number] {
  let h = hex.replace('#', '').trim();
  if (h.length === 3) {
    h = h.split('').map(c => c + c).join('');
  }
  let v = parseInt(h.slice(0, 6), 16);
  return [((v >> 16) & 255) / 255, ((v >> 8) & 255) / 255, (v & 255) / 255];
}

const toLinear = (c: number) => (c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4));
const toGamma = (c: number) => (c <= 0.0031308 ? 12.92 * c : 1.055 * Math.pow(c, 1 / 2.4) - 0.055);

export function isHex(s: string) {
  return /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.test(s.trim());
}

export function hexToOklch(hex: string): Lch {
  let [r, g, b] = hexRgb(hex).map(toLinear);
  let l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  let m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  let s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  let L = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
  let A = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
  let B = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
  let C = Math.sqrt(A * A + B * B);
  let H = (Math.atan2(B, A) * 180) / Math.PI;
  return [L, C, H < 0 ? H + 360 : H];
}

function oklchToLinear([L, C, H]: Lch): [number, number, number] {
  let a = C * Math.cos((H * Math.PI) / 180);
  let b = C * Math.sin((H * Math.PI) / 180);
  let l = Math.pow(L + 0.3963377774 * a + 0.2158037573 * b, 3);
  let m = Math.pow(L - 0.1055613458 * a - 0.0638541728 * b, 3);
  let s = Math.pow(L - 0.0894841775 * a - 1.2914855480 * b, 3);
  return [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s
  ];
}

const inGamut = (rgb: number[]) => rgb.every(c => c >= -0.0005 && c <= 1.0005);

/** OKLCH to #rrggbb, lowering the chroma until it fits sRGB (the hue and lightness stay). */
export function oklchToHex([L, C, H]: Lch): string {
  L = Math.min(1, Math.max(0, L));
  let lo = 0;
  let hi = C;
  let rgb = oklchToLinear([L, C, H]);
  if (!inGamut(rgb)) {
    for (let i = 0; i < 24; i++) {
      let mid = (lo + hi) / 2;
      if (inGamut(oklchToLinear([L, mid, H]))) {
        lo = mid;
      } else {
        hi = mid;
      }
    }
    rgb = oklchToLinear([L, lo, H]);
  }
  return '#' + rgb.map(c => Math.round(Math.min(1, Math.max(0, toGamma(Math.min(1, Math.max(0, c))))) * 255)
    .toString(16).padStart(2, '0')).join('');
}

function luminance(hex: string) {
  let [r, g, b] = hexRgb(hex).map(toLinear);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** WCAG contrast ratio, 1 to 21. */
export function contrast(a: string, b: string) {
  let [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

/** Spectrum 2's blues, as its compiled CSS has them (light and dark steps). */
export const S2_BLUES = ['0f1c52', '243054', '0c2175', '1a3ac3', '2549e5', '274dea', '345bf8', '3b63fb', '4069fd', '4b75ff',
  '5681ff', '6995fe', 'c8d3fe', 'dee4fe', 'e2e8fe', 'ebeeff', 'ebefff'];
export const S2_ACCENT = '#3b63fb';  // the step buttons are filled with (light); white text on it is 4.6:1

/** Each S2 blue re-tinted to the accent: its own lightness (nudged by how much the accent's lightness had to
 * move so white text on a button still reads 4.5:1), the accent's hue and colourfulness. */
export function accentRamp(accent: string): Record<string, string> {
  let [Lb, Cb, Hb] = hexToOklch(S2_ACCENT);
  let [, Ca, Ha] = hexToOklch(accent);
  let main = buttonFill(accent);
  let dL = Math.max(-0.12, Math.min(0.06, hexToOklch(main)[0] - Lb));
  let k = Cb > 0 ? Ca / Cb : 1;
  let out: Record<string, string> = {};
  for (let hex of S2_BLUES) {
    let [L, C, H] = hexToOklch('#' + hex);
    let light = L > 0.8;  // tints (selected rows, subtle fills) keep their lightness exactly
    out[hex] = oklchToHex([light ? L : L + dL, Math.min(0.37, C * k), Ha + (H - Hb)]);
  }
  out[S2_ACCENT.slice(1)] = main;
  return out;
}

/** The accent made dark enough for white text on it (4.5:1), else as given. */
export function buttonFill(accent: string): string {
  let [L, C, H] = hexToOklch(accent);
  let hex = oklchToHex([L, C, H]);
  for (let i = 0; i < 40 && contrast(hex, '#ffffff') < 4.5; i++) {
    L -= 0.01;
    hex = oklchToHex([L, C, H]);
  }
  return hex;
}
