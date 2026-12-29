// Formatting: times, dates, sizes, durations, plural words.
export function clock(seconds: number | null | undefined, withHours?: boolean): string {
  if (seconds == null || !isFinite(seconds)) {
    return '--:--';
  }
  let s = Math.max(0, Math.floor(seconds));
  let h = Math.floor(s / 3600);
  let m = Math.floor((s % 3600) / 60);
  let r = s % 60;
  let two = (n: number) => String(n).padStart(2, '0');
  return h || withHours ? `${h}:${two(m)}:${two(r)}` : `${m}:${two(r)}`;
}

/** 00:01:23 - the form transcripts and AI citations use. */
export function stamp(seconds: number | null | undefined): string {
  if (seconds == null || !isFinite(seconds)) {
    return '';
  }
  let s = Math.max(0, Math.floor(seconds));
  let two = (n: number) => String(n).padStart(2, '0');
  return `${two(Math.floor(s / 3600))}:${two(Math.floor((s % 3600) / 60))}:${two(s % 60)}`;
}

export function parseStamp(t: string): number | null {
  let parts = t.trim().split(':').map(Number);
  if (!parts.length || parts.some(n => !isFinite(n))) {
    return null;
  }
  return parts.reduce((acc, n) => acc * 60 + n, 0);
}

export function duration(seconds: number | null | undefined): string {
  if (seconds == null || !isFinite(seconds)) {
    return '';
  }
  if (seconds < 60) {
    return `${Math.round(seconds)} s`;
  }
  let m = Math.round(seconds / 60);
  if (m < 60) {
    return `${m} min`;
  }
  let h = Math.floor(m / 60);
  let r = m % 60;
  return r ? `${h} h ${r} min` : `${h} h`;
}

export function hours(seconds: number | null | undefined): string {
  if (!seconds) {
    return '0 h';
  }
  let h = seconds / 3600;
  return h < 10 ? `${h.toFixed(1)} h` : `${Math.round(h).toLocaleString()} h`;
}

const dateFmt = new Intl.DateTimeFormat(undefined, {year: 'numeric', month: 'short', day: 'numeric'});
// Times are on the 24-hour clock everywhere (docs/CONTENT_GUIDE.md): 21:30, never 9:30 pm.
const dateTimeFmt = new Intl.DateTimeFormat(undefined, {year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23'});
const timeFmt = new Intl.DateTimeFormat(undefined, {hour: '2-digit', minute: '2-digit', hourCycle: 'h23'});
const dayFmt = new Intl.DateTimeFormat(undefined, {month: 'short', day: 'numeric'});

/** Seconds since 1970 from what the API sends: a number, or an ISO date ("2026-11-27T09:10:00+1100"). */
function seconds(t: number | string | null | undefined): number | null {
  if (t == null || t === '') {
    return null;
  }
  if (typeof t === 'number') {
    return isFinite(t) ? t : null;
  }
  let n = Number(t);
  if (isFinite(n)) {
    return n;
  }
  let iso = String(t).replace(/([+-]\d{2})(\d{2})$/, '$1:$2');  // +1100 -> +11:00
  let ms = Date.parse(iso);
  return isFinite(ms) ? ms / 1000 : null;
}

// Intl throws "RangeError: Invalid time value" on a date it can't place (NaN, or past year 275760 - a time in
// micro- or nanoseconds); a page must never fall over on one bad timestamp, so those show as nothing.
function format(fmt: Intl.DateTimeFormat, epoch: number | string | null | undefined): string {
  let s = seconds(epoch);
  if (!s) {
    return '';
  }
  let d = new Date(s * 1000);
  return isNaN(d.getTime()) ? '' : fmt.format(d);
}

export function date(epoch: number | string | null | undefined): string {
  return format(dateFmt, epoch);
}

export function dateTime(epoch: number | string | null | undefined): string {
  return format(dateTimeFmt, epoch);
}

/** The time of day, 24-hour: "07:05". */
export function timeOfDay(epoch: number | string | null | undefined): string {
  return format(timeFmt, epoch);
}

/** Month and day without the year: "14 Dec". */
export function day(epoch: number | string | null | undefined): string {
  return format(dayFmt, epoch);
}

export function ago(when: number | string | null | undefined): string {
  let epoch = seconds(when);
  if (!epoch) {
    return '';
  }
  let s = Date.now() / 1000 - epoch;
  if (s < 60) {
    return 'just now';
  }
  if (s < 3600) {
    return `${Math.floor(s / 60)} min ago`;
  }
  if (s < 86400) {
    return `${Math.floor(s / 3600)} h ago`;
  }
  if (s < 86400 * 7) {
    let d = Math.floor(s / 86400);
    return d === 1 ? 'yesterday' : `${d} days ago`;
  }
  return date(epoch);
}

export function size(bytes: number | null | undefined): string {
  if (bytes == null) {
    return '';
  }
  let units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  let n = bytes;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n < 10 && i ? n.toFixed(1) : Math.round(n)} ${units[i]}`;
}

export function plural(n: number, word: string, many?: string) {
  return `${n.toLocaleString()} ${n === 1 ? word : many || word + 's'}`;
}

export function title(s: string) {
  return s ? s[0].toUpperCase() + s.slice(1) : s;
}

export function language(code: string | null | undefined) {
  if (!code) {
    return '';
  }
  return ({'roman-urdu': 'Roman Urdu', english: 'English', urdu: 'Urdu', mixed: 'Mixed'} as Record<string, string>)[code] || tagged(code) || title(code.replace(/-/g, ' '));
}

/** A language written as a BCP-47 tag (documents and emails have those): `ur-Latn` is Urdu (Latin). */
function tagged(code: string) {
  try {
    return /^[a-z]{2,3}(-|$)/.test(code) ? new Intl.DisplayNames(['en'], {type: 'language', fallback: 'none'}).of(code) : '';
  } catch {
    return '';
  }
}

/** Remove the extension for display. */
export function stem(name: string) {
  let i = name.lastIndexOf('.');
  return i > 0 ? name.slice(0, i) : name;
}

const ENTITIES: Record<string, string> = {'&amp;': '&', '&lt;': '<', '&gt;': '>', '&quot;': '"', '&#39;': "'", '&#x27;': "'"};
export function unescape(s: string) {
  return s.replace(/&(amp|lt|gt|quot|#39|#x27);/g, m => ENTITIES[m] || m);
}
