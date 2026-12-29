// Pausing the clipboard history (ADR-138), from its page and from its card on Capture.
import {post} from '../api';
import {countsChanged} from '../shell/counts';

/** For so many minutes, or until it's resumed. */
export const pauseClips = (minutes?: number) => post('/api/clips/pause', minutes ? {minutes} : {}).finally(countsChanged);
export const resumeClips = () => post('/api/clips/resume').finally(countsChanged);

/** `Paused until 14:30`, with the day when that isn't today; `until` is in ms, -1 for a pause without an end. */
export function pausedUntil(until: number, now = new Date()): string {
  if (until <= 0) {
    return 'Paused until you resume';
  }
  let at = new Date(until);
  let time = at.toLocaleTimeString([], {hour: '2-digit', minute: '2-digit', hourCycle: 'h23'});
  return at.toDateString() === now.toDateString()
    ? `Paused until ${time}`
    : `Paused until ${at.toLocaleDateString([], {weekday: 'long'})} ${time}`;
}
