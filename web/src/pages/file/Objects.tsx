// The Objects tab of a recording's, video's or picture's page: the things found in it (a dog, two cups), where they
// are in the picture and when they're seen in the video, and what else in the library has the same thing. They're
// found by the workflows that look at every new picture and video; a file nobody looked at yet can be looked at from
// here (GET /api/resources/{id}/objects, GET /api/resources/objects?label=…).
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Link} from '@react-spectrum/s2/Link';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useEffect, useState} from 'react';
import {get, post, qs, useApi} from '../../api';
import {clock, plural} from '../../format';
import {fileTrack, usePlayer} from '../../player';
import {navigate} from '../../router';
import {kindColour, pct, resourceHref} from '../../resources/model';
import '../../resources/resources.css';

type Box = [number, number, number, number];
interface Moment {t0: number | null; page: number | null; frame: number | null; boxes: {box: Box | null; confidence: number | null}[]}
interface Thing {label: string; most: number; moments: number; confidence: number | null; at: Moment[]}
interface Objects {resource: string; looked: boolean; objects: Thing[]; frames: {id: number; url: string | null}[]; more: boolean}
interface Others {
  label: string; total: number;
  files: {ref: string; kind: string; name: string | null; title: string | null; t0: number | null; moments: number; count: number; image: string | null}[];
}
interface Run {run: {state: string; error?: string | null}}

const muted = style({font: 'body-sm', color: 'neutral-subdued', margin: 0});
const column = style({display: 'flex', flexDirection: 'column', gap: 12});
const card = style({display: 'flex', flexDirection: 'column', gap: 8, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1'});
const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const tiles = style({display: 'flex', gap: 8, flexWrap: 'wrap'});
const name = style({font: 'title-sm', margin: 0});
const time = style({font: 'detail-sm', color: 'accent'});
const OVER = ['done', 'failed', 'cancelled'];
/** Moments shown before "Show all". */
const FIRST = 12;

const capital = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** A picture with the boxes of some things drawn on it. */
function Boxed({src, instead, alt, things, small}: {src: string; instead?: string; alt: string; things: {label: string; boxes: Moment['boxes']}[]; small?: boolean}) {
  let [bad, setBad] = useState(false);
  let from = bad && instead ? instead : src;
  return (
    <span className="fu-objpic" data-small={small || undefined}>
      <img src={from} alt={alt} loading="lazy" onError={() => setBad(true)} />
      {things.flatMap(t => t.boxes.map((b, i) => b.box && (
        <span key={`${t.label}${i}`} className="fu-box" aria-hidden
          style={{left: `${b.box[0] * 100}%`, top: `${b.box[1] * 100}%`, width: `${b.box[2] * 100}%`, height: `${b.box[3] * 100}%`, borderColor: kindColour(t.label)}}>
          {!small && <span style={{background: kindColour(t.label, 25)}}>{t.label}</span>}
        </span>
      )))}
    </span>
  );
}

/** The other files that have this thing, the newest first. */
function Elsewhere({label, not}: {label: string; not: string}) {
  let [limit, setLimit] = useState(24);
  let res = useApi<Others>(`/api/resources/objects${qs({label, not, limit})}`);
  if (res.error) {
    return <p className={muted}>{`The other files couldn’t be read: ${res.error.message}`}</p>;
  }
  if (!res.data) {
    return <p className={muted}>Looking through your library…</p>;
  }
  let {files, total} = res.data;
  if (!files.length) {
    return <p className={muted}>{`Nothing else in your library has “${label}” in it yet.`}</p>;
  }
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <p className={muted} role="status">{`${plural(total, 'other file')} with “${label}”, newest first.`}</p>
      <ul className="fu-objfiles" aria-label={`Other files with ${label}`}>
        {files.map(f => {
          let called = f.title || f.name || f.ref;
          let video = f.kind === 'video' || f.kind === 'audio';
          return (
            <li key={f.ref}>
              <Link href={resourceHref(f.ref) + (video && f.t0 != null ? `?t=${Math.floor(f.t0)}` : '')} isQuiet variant="secondary">
                {f.image ? <img src={f.image} alt="" loading="lazy" onError={e => {
                  e.currentTarget.style.visibility = 'hidden';
                }} /> : <span className="fu-objnone" />}
                <span className="fu-objname">{called}</span>
              </Link>
              <span className={muted}>{video ? [plural(f.moments, 'moment'), f.t0 != null ? `first at ${clock(f.t0)}` : ''].filter(Boolean).join(', ') : f.count > 1 ? `${f.count} of them` : 'Picture'}</span>
            </li>
          );
        })}
      </ul>
      {files.length < total && limit < 200 && <div><ActionButton size="S" onPress={() => setLimit(200)}>Show more</ActionButton></div>}
    </div>
  );
}

function ThingCard({t, target, video, urls, picked, onPick, onSeek}: {
  t: Thing; target: string; video: boolean; urls: Map<number, string>; picked: boolean; onPick: () => void; onSeek?: (t: number) => void;
}) {
  let [all, setAll] = useState(false);
  let [others, setOthers] = useState(false);
  let shown = all ? t.at : t.at.slice(0, FIRST);
  let first = t.at.find(m => m.t0 != null)?.t0;
  let said = video
    ? [`${plural(t.moments, 'moment')}`, first != null ? `first at ${clock(first)}` : '', t.most > 1 ? `up to ${t.most} at once` : ''].filter(Boolean).join(' · ')
    : [t.most > 1 ? `${t.most} of them` : '1', t.confidence != null ? `${t.most > 1 ? 'up to ' : ''}${pct(t.confidence)} sure` : ''].filter(Boolean).join(' · ');
  return (
    <section className={card} aria-label={t.label}>
      <div className={row}>
        <i className="fu-objdot" style={{background: kindColour(t.label)}} aria-hidden />
        <h3 className={name}>{capital(t.label)}</h3>
        <span className={muted}>{said}</span>
        <span className={style({flexGrow: 1})} />
        {!video && <ActionButton size="S" isQuiet aria-pressed={picked} onPress={onPick}>{picked ? 'Show everything' : 'Show where'}</ActionButton>}
        <ActionButton size="S" isQuiet aria-expanded={others} onPress={() => setOthers(!others)}>{others ? 'Hide other files' : 'What else has it'}</ActionButton>
      </div>
      {video && (
        <div className={tiles}>
          {shown.map((m, i) => {
            let url = m.frame != null ? urls.get(m.frame) : undefined;
            let when = m.t0 != null ? clock(m.t0) : m.page != null ? `Page ${m.page}` : '';
            let inside = (
              <>
                {url && <Boxed small src={url} alt="" things={[{label: t.label, boxes: m.boxes}]} />}
                <span className={time}>{when}</span>
              </>
            );
            return m.t0 != null && onSeek
              ? <button key={i} type="button" className="fu-objtile" aria-label={`Play from ${when}`} title={`Play from ${when}`} onClick={() => onSeek(m.t0!)}>{inside}</button>
              : <span key={i} className="fu-objtile">{inside}</span>;
          })}
          {!all && t.at.length > FIRST && <ActionButton size="S" onPress={() => setAll(true)}>{`Show all ${t.at.length}`}</ActionButton>}
          {all && t.moments > t.at.length && <span className={muted}>{`and ${t.moments - t.at.length} more moments`}</span>}
        </div>
      )}
      {others && <Elsewhere label={t.label} not={target} />}
    </section>
  );
}

/** What was found in a file: `target` is `m<recording>` or `x<file>`; `kind` what it is (`audio` has no picture to
 * look at). A picture is shown with its boxes; a video's moments play with `onSeek`. */
export function ObjectsPanel({target, kind, tick = 0, onSeek}: {
  target: string; kind: 'image' | 'video' | 'audio'; tick?: number; onSeek?: (t: number) => void;
}) {
  let doc = useApi<Objects>(kind === 'audio' ? null : `/api/resources/${target}/objects?v=${tick}`);
  let [picked, setPicked] = useState<string | null>(null);
  let [run, setRun] = useState<string | null>(null);
  let video = kind === 'video';
  // looking now: the page follows the run until it's over
  useEffect(() => {
    if (!run) {
      return;
    }
    let stop = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let look = async () => {
      try {
        let {run: r} = await get<Run>(`/api/flows/runs/${encodeURIComponent(run)}`);
        if (stop) {
          return;
        }
        doc.reload();
        if (OVER.includes(r.state)) {
          setRun(null);
          if (r.state !== 'cancelled' && !(await get<Objects>(`/api/resources/${target}/objects`)).looked) {
            ToastQueue.negative(r.error || 'It couldn’t be looked at. The run says why.', {
              actionLabel: 'Open the run', shouldCloseOnAction: true, onAction: () => navigate(`/workflows/runs/${encodeURIComponent(run)}`)
            });
          }
          return;
        }
      } catch {
        // (asked again below: Fusion may be restarting)
      }
      if (!stop) {
        timer = setTimeout(look, 2000);
      }
    };
    timer = setTimeout(look, 1000);
    return () => {
      stop = true;
      clearTimeout(timer);
    };
  }, [run]); // eslint-disable-line react-hooks/exhaustive-deps
  if (kind === 'audio') {
    return <p className={muted}>This recording has sound only, so there’s no picture to find things in.</p>;
  }
  if (doc.error && !doc.data) {
    return <p className={muted}>{`The objects couldn’t be read: ${doc.error.message}`}</p>;
  }
  if (!doc.data) {
    return <p className={muted}>Loading…</p>;
  }
  let d = doc.data;
  let start = async () => {
    try {
      let r = await post<{run: string}>(`/api/flows/${video ? 'video-frames' : 'pictures'}/runs`, {scope: {by: 'ids', ids: [target]}});
      setRun(r.run);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  if (!d.objects.length) {
    let what = video ? 'video' : 'picture';
    return (
      <div className={column}>
        <p className={muted} role="status">
          {run && !d.looked ? `Looking at the ${what}… The first time, the models it looks with download first.`
            : d.looked ? `Looked, and found none of the 80 everyday things it knows in this ${what}.`
            : `This ${what} hasn’t been looked at yet. New ones are looked at by themselves.`}
        </p>
        {!d.looked && <div><Button size="S" variant="secondary" isPending={!!run} onPress={start}>{`Look at this ${what}`}</Button></div>}
      </div>
    );
  }
  let urls = new Map(d.frames.filter(f => f.url).map(f => [f.id, f.url!] as [number, string]));
  let shown = d.objects.filter(t => picked == null || t.label === picked);
  return (
    <div className={column}>
      <p className={muted}>
        {`${plural(d.objects.length, 'kind')} of thing found by a model on this computer${video ? ', on the video’s key moments. Press one to play from there' : ''}.`}
        {d.more ? ' Only the surest are shown.' : ''}
      </p>
      {!video && (
        <Boxed src={`/api/resources/${target}/file`} instead={`/api/gallery/small/${target}?side=1280`}
          alt={`The picture, with a box around ${shown.map(t => t.label).join(', ')}`}
          things={shown.map(t => ({label: t.label, boxes: t.at.flatMap(m => m.boxes)}))} />
      )}
      {d.objects.map(t => (
        <ThingCard key={t.label} t={t} target={target} video={video} urls={urls} onSeek={onSeek}
          picked={picked === t.label} onPick={() => setPicked(picked === t.label ? null : t.label)} />
      ))}
    </div>
  );
}

/** The Objects of a file that isn't a recording in the catalogue: a video plays in the app's one player. */
export function ObjectsOf({target, kind, name: called}: {target: string; kind: 'image' | 'video'; name: string}) {
  let player = usePlayer();
  let track = fileTrack(target, called, `/api/resources/${target}/file`, true);
  return (
    <ObjectsPanel target={target} kind={kind}
      onSeek={kind === 'video' ? t => (player.track?.id === track.id ? player.seek(t) : player.play(track, t)) : undefined} />
  );
}
