// A recording made with several cameras, microphones and screens at once (ADR-158): its other pictures beside the
// main one, or any one alone, and any one of its sounds in place of all of them. They follow the app's one player.
import {ReactNode, useEffect, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, useApi} from '../../api';
import {usePlayer} from '../../player';
import {Btn, Pills} from '../../ui/fusion';
import '../../capture/recorder.css';

interface Track {index: number; kind: string; name: string; picture: boolean; ready: boolean}
interface Heard {microphones: {index: number; name: string; speakers: {speaker: string; name: string; lines: number; share: number}[]}[] | null}

/** One track of its own, kept in step with the player. */
function Follow({fileId, track, sound}: {fileId: number; track: Track; sound?: boolean}) {
  let p = usePlayer();
  let el = useRef<HTMLVideoElement>(null);
  let [ready, setReady] = useState(track.ready);
  let [error, setError] = useState('');
  let here = p.track?.id === fileId;
  useEffect(() => {
    if (!track.ready) {
      let stale = false;
      post(`/api/files/${fileId}/tracks/${track.index}`).then(() => !stale && setReady(true), e => !stale && setError(e.message));
      return () => {
        stale = true;
      };
    }
  }, [fileId, track]);
  let {audio, playing, rate} = p;
  useEffect(() => {
    let v = el.current;
    if (!v || !ready) {
      return;
    }
    let step = () => {
      let at = here && audio ? audio.currentTime : 0;
      let off = v!.currentTime - at;
      // (far off: jump; a little off: catch up without a jump anyone sees or hears)
      if (Math.abs(off) > 0.35 || !(here && playing)) {
        if (Math.abs(off) > 0.05) {
          v!.currentTime = at;
        }
        v!.playbackRate = rate;
      } else {
        v!.playbackRate = Math.abs(off) > 0.04 ? rate * (off > 0 ? 0.95 : 1.05) : rate;
      }
      if (here && playing && v!.paused) {
        v!.play().catch(() => {});
      } else if (!(here && playing) && !v!.paused) {
        v!.pause();
      }
    };
    step();
    let t = setInterval(step, 250);
    audio?.addEventListener('seeked', step);
    return () => {
      clearInterval(t);
      audio?.removeEventListener('seeked', step);
    };
  }, [ready, here, audio, playing, rate]);
  let src = ready ? `/api/files/${fileId}/tracks/${track.index}` : undefined;
  if (sound) {
    return error ? <p className="fu-recbad" role="alert">{track.name}: {error}</p>
      : <video ref={el} src={src} preload="auto" hidden playsInline />;
  }
  return (
    <figure className="fu-trackpic">
      <video ref={el} src={src} preload="auto" muted playsInline aria-label={track.name} onClick={() => here && p.toggle()} />
      <figcaption>{error || (ready ? track.name : `${track.name}: preparing…`)}</figcaption>
    </figure>
  );
}

function Who({fileId, speakers}: {fileId: number; speakers: boolean}) {
  let r = useApi<Heard>(`/api/files/${fileId}/voices-by-microphone`);
  let [busy, setBusy] = useState(false);
  if (!speakers || !r.data || r.data.microphones?.length === 0) {
    return null;
  }
  let mics = r.data.microphones;
  if (!mics) {
    return <div><Btn small disabled={busy} onPress={() => {
      setBusy(true);
      post<Heard>(`/api/files/${fileId}/voices-by-microphone`).then(r.setData, e => {
        ToastQueue.negative(e.message);
      }).finally(() => setBusy(false));
    }}>{busy ? 'Listening to each microphone…' : 'Who spoke at which microphone?'}</Btn></div>;
  }
  return <ul className="fu-trackwho" aria-label="Who spoke at which microphone">{mics.map(m => (
    <li key={m.index}><b>{m.name}</b>: {m.speakers.length ? m.speakers.map(x => `${x.name || x.speaker} (${Math.round(x.share * 100)}% of their lines)`).join(', ') : 'no one mostly here'}</li>
  ))}</ul>;
}

/** `main`: the recording's own screen (its main picture, which plays all the sound). `speakers`: it has them. */
export function Tracks({fileId, main, speakers}: {fileId: number; main: ReactNode; speakers: boolean}) {
  let r = useApi<{tracks: Track[]}>(`/api/files/${fileId}/tracks`);
  let p = usePlayer();
  let [show, setShow] = useState('all');
  let [hear, setHear] = useState('all');
  let all = r.data?.tracks || [];
  let pictures = all.filter(t => t.picture);
  let sounds = all.filter(t => !t.picture && t.kind !== 'mix');
  let one = sounds.find(t => String(t.index) === hear);
  let here = p.track?.id === fileId;
  // one sound alone: the player's own is silent meanwhile
  useEffect(() => {
    let a = p.audio;
    if (!a || !one || !here) {
      return;
    }
    a.muted = true;
    return () => {
      a!.muted = false;
    };
  }, [p.audio, !!one, here]);
  if (pictures.length < 2 && sounds.length < 2) {
    return <>{main}</>;
  }
  return (
    <section aria-label="Tracks" className="fu-tracks">
      <div className="fu-trackgrid" data-one={show !== 'all' || pictures.length < 2 || undefined}>
        <div hidden={show !== 'all' && show !== String(pictures[0]?.index)}>{main}{pictures.length > 1 && <span className="fu-muted">{pictures[0].name}</span>}</div>
        {pictures.slice(1).filter(t => show === 'all' || show === String(t.index)).map(t => <Follow key={t.index} fileId={fileId} track={t} />)}
      </div>
      {pictures.length > 1 && <div className="fu-trackrow"><span aria-hidden>Picture</span>
        <Pills label="Picture" small value={show} onChange={setShow} options={[['all', 'Side by side'], ...pictures.map(t => [String(t.index), t.name] as [string, string])]} /></div>}
      {sounds.length > 1 && <div className="fu-trackrow"><span aria-hidden>Sound</span>
        <Pills label="Sound" small value={hear} onChange={setHear} options={[['all', 'Everything'], ...sounds.map(t => [String(t.index), t.name] as [string, string])]} /></div>}
      {one && <Follow key={one.index} fileId={fileId} track={one} sound />}
      <Who fileId={fileId} speakers={speakers} />
    </section>
  );
}
