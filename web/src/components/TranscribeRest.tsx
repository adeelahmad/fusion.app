// "Transcribe the rest" (ADR-133): recordings voice rules transcribed in part (only known voices, or some voices
// left out) get the parts their lines don't cover transcribed and merged in. The lines already there and their
// corrections stay. One recording, some, or every partly transcribed one, always as a background job.
import {Button} from '@react-spectrum/s2/Button';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, useApi} from '../api';
import {runInBackground} from '../jobs';
import {plural} from '../format';
import {navigate} from '../router';

/** What a finished job did, in words. */
function said(n: number) {
  return `Transcribed the rest of ${plural(n, 'recording')}. Their new lines are merged in; the lines already there are as they were.`;
}

/** Transcribe the rest of one recording. */
export function transcribeRest(id: number, name: string, onEnd?: () => void) {
  return runInBackground({
    title: `Transcribe the rest of ${name}`,
    request: () => post(`/api/files/${id}/transcribe-rest`),
    done: () => said(1),
    onEnd: () => onEnd?.()
  });
}

/** Transcribe the rest of some recordings (ids), or of every partly transcribed one (all). */
export function transcribeRestOf(target: {ids: number[]} | {all: true}, onEnd?: () => void) {
  let n = 'ids' in target ? target.ids.length : 0;
  return runInBackground({
    title: 'ids' in target ? `Transcribe the rest of ${plural(n, 'recording')}` : 'Transcribe the rest of every partly transcribed recording',
    request: () => post('/api/files/transcribe-rest', target),
    done: j => said(j.result?.files ?? n),
    onEnd: () => onEnd?.()
  });
}

/** A notice with how many recordings are transcribed in part, a link to them and a button that fills them all in.
 * Nothing when there are none. */
export function PartialNotice() {
  let partial = useApi<{count: number}>('/api/files/partial?limit=1');
  let n = partial.data?.count || 0;
  if (!n) {
    return null;
  }
  return (
    <div role="status" className={style({display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 12, padding: 12, borderRadius: 'lg', backgroundColor: 'yellow-100', color: 'yellow-1100', font: 'ui'})}>
      <span className={style({flexGrow: 1, minWidth: 200})}>
        {plural(n, 'recording is', 'recordings are')} transcribed in part: voice rules left some speakers' parts out.
      </span>
      <Button variant="secondary" size="S" onPress={() => navigate('/search?q=is%3Apartial')}>Show them</Button>
      <Button variant="accent" size="S"
        onPress={() => transcribeRestOf({all: true}, partial.reload)}>
        Transcribe the rest of all
      </Button>
    </div>
  );
}
