// Suggestions on a person's page (people are the hub): the speakers that sound like them, in recordings and in files
// workflows listened to, but aren't theirs yet (faces are in FaceEditor). Listen to a short clip or look at the face, then say "It's them" or
// "Not them"; each can be undone from its toast. "Not them" is remembered: that voice or face is never suggested for
// them again. Nothing is judged about the person beyond whose voice or face it is.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Link} from '@react-spectrum/s2/Link';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, qs, useApi} from '../api';
import {date, duration, stem} from '../format';
import {PlayFrom} from '../components/bits';
import {ErrorNote, Loading, Section} from '../components/Page';

export interface Clip {
  t0: number;
  t1: number;
}

/** A speaker of a recording (`id`, `media_id`), or one a workflow found in a file (`print`, `ref`). */
interface VoiceSuggestion {
  id?: number;
  media_id?: number;
  print?: number;
  ref?: string;
  file: string | null;
  duration?: number | null;
  dated: number | null;
  label: string;
  seconds: number | null;
  person: string | null;
  named: boolean;
  clip: Clip | null;
  similarity: number;
}

const row = style({display: 'flex', alignItems: 'center', gap: 12, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1', flexWrap: 'wrap'});
const pct = (s: number | null | undefined) => (s == null ? '' : `${Math.round(s * 100)}% alike`);

async function act(fn: () => Promise<unknown>, said: string, undo: (() => Promise<unknown>) | null, reload: () => void) {
  try {
    await fn();
    reload();
    ToastQueue.positive(said, undo ? {
      timeout: 6000, actionLabel: 'Undo', shouldCloseOnAction: true,
      onAction: () => {
        undo().then(reload, (e: any) => ToastQueue.negative(e.message));
      }
    } : {timeout: 4000});
  } catch (e: any) {
    ToastQueue.negative(e.message);
  }
}

/** A clip of a speaker to listen to: from the start of their longest turn. */
export function ListenTo({media, file, length, clip, who}: {media: number; file: string; length?: number | null; clip: Clip | null | undefined; who: string}) {
  if (!clip) {
    return <span className={style({font: 'body-xs', color: 'neutral-subdued', width: 64})}>No clip</span>;
  }
  return <PlayFrom track={{id: media, name: file, duration: length}} at={clip.t0} label={`${who} in ${file}`} isQuiet={false} />;
}

/** The same for a file a workflow listened to: its own sound, from the start of the clip to its end. */
function ListenToFile({file, clip, who}: {file: string; clip: Clip | null; who: string}) {
  if (!clip) {
    return <span className={style({font: 'body-xs', color: 'neutral-subdued', width: 64})}>No clip</span>;
  }
  return <audio controls preload="none" aria-label={who} src={`/api/resources/${file}/file#t=${clip.t0},${clip.t1}`} style={{height: 32, width: 220}} />;
}

/** Speakers in recordings, and in files workflows listened to, that sound like `name` and aren't theirs. */
export function VoiceSuggestions({name, onChange}: {name: string; onChange: () => void}) {
  let res = useApi<{suggestions: VoiceSuggestion[]}>(`/api/voices/${encodeURIComponent(name)}/suggestions${qs({limit: 24})}`);
  let [more, setMore] = useState(false);
  let reload = () => {
    res.reload();
    onChange();
  };
  let enc = encodeURIComponent(name);
  let list = res.data?.suggestions || [];
  let shown = more ? list : list.slice(0, 8);
  return (
    <Section title="Sounds like them" description={`Speakers in other recordings and files whose voices are close to ${name}'s. Listen, then say whether it's them. "Not ${name}" is remembered.`}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!res.data && !res.error && <Loading />}
      {res.data && !list.length && <p className={style({font: 'body', color: 'neutral-subdued', margin: 0})}>No other voice sounds like {name}.</p>}
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        {shown.map(s => {
          let flow = s.print != null;
          let is = flow ? {prints: [s.print]} : {ids: [s.id]};
          let file = s.file || s.ref || '';
          let naming = () => flow ? post(`/api/voices/${enc}/prints`, is) : post('/api/speakers/name', {...is, name});
          let unnaming = () => flow ? post(`/api/voices/${enc}/prints`, {...is, undo: true, was: s.person || undefined}) :
            s.person ? post('/api/speakers/name', {...is, name: s.person}) : post('/api/speakers/unname', is);
          let who = s.person ? (s.named ? s.person : `${s.person} (unnamed voice)`) : `speaker ${s.label}`;
          return (
            <div key={flow ? `p${s.print}` : s.id} className={row} data-testid="voice-suggestion">
              {flow ? <ListenToFile file={s.ref!} clip={s.clip} who={`${who} in ${file}`} /> :
                <ListenTo media={s.media_id!} file={file} length={s.duration} clip={s.clip} who={who} />}
              <div className={style({flexGrow: 1, minWidth: 200})}>
                <Link href={flow ? `/resource/${s.ref}` : `/file/${s.media_id}`} isQuiet><span className={style({font: 'title'})}>{stem(file)}</span></Link>
                <div className={style({font: 'body-sm', color: 'gray-700'})}>
                  {s.person && s.named ? `Now ${s.person}` : s.person ? 'An unnamed voice' : 'Nobody yet'}, speaker {s.label}
                  {s.seconds ? `, talks for ${duration(s.seconds)}` : ''}{s.dated ? `, ${date(s.dated)}` : ''}{flow ? ', found by a workflow' : ''}. {pct(s.similarity)}
                </div>
              </div>
              <Button variant="accent" onPress={() => act(naming, flow ? `It's ${name}: the file is on their Resources tab` : `It's ${name}: added to their voice`, unnaming, reload)}>
                It's {name}
              </Button>
              <Button variant="secondary" onPress={() => act(() => post(`/api/voices/${enc}/reject`, is), `Not ${name}: won't be suggested again`,
                () => post(`/api/voices/${enc}/unreject`, is), reload)}>
                Not {name}
              </Button>
            </div>
          );
        })}
      </div>
      {list.length > shown.length && <Button variant="secondary" onPress={() => setMore(true)}>Show {list.length - shown.length} more</Button>}
    </Section>
  );
}
