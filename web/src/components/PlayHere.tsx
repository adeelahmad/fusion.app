// A page's own player for a file that isn't a recording in the catalogue: a video or a sound nobody transcribed, or
// one Fusion made. It plays in the app's one player, so it goes on in the floating player when you leave the page or
// scroll away, and the media keys work it.
import {useCallback, useState} from 'react';
import {clock} from '../format';
import {usePlayer, type Track} from '../player';
import {Icon} from '../ui/fusion';
import '../floating.css';

/** `track`: from `fileTrack`. `duration`: when it's known already. */
export function PlayHere({track, duration}: {track: Track; duration?: number | null}) {
  let p = usePlayer();
  let {screen, controls} = p;
  let {id, name, src} = track;
  let here = p.track?.id === id;
  let [found, setFound] = useState(0);
  let slot = useCallback((n: HTMLElement | null) => (n ? screen(id, n) : undefined), [id, screen]);
  let bar = useCallback((n: HTMLElement | null) => (n ? controls(id, n) : undefined), [id, controls]);
  let error = here && p.error ? <p className="fu-muted" role="alert">{p.error}</p> : null;
  if (track.video) {
    return (
      <section className="fu-playhere" aria-label={`Video: ${name}`}>
        <div className="fu-screen">
          {here ? <div className="fu-screen-slot" ref={slot} /> : (
            <button type="button" className="fu-screen-poster" aria-label={`Play ${name}`} onClick={() => p.play(track)}>
              {/* (its first picture) */}
              <video src={`${src}#t=0.1`} preload="metadata" muted playsInline tabIndex={-1} aria-hidden />
              <span className="fu-screen-play"><Icon name="play" size={28} /></span>
            </button>
          )}
        </div>
        {error}
      </section>
    );
  }
  let long = (here && p.duration) || duration || found;
  let time = here ? p.time : 0;
  let playing = here && p.playing;
  return (
    <section className="fu-playhere" aria-label={`Sound: ${name}`} ref={bar}>
      <div className="fu-playbar">
        <button type="button" className="fu-play fu-play-sm" aria-label={`${playing ? 'Pause' : 'Play'} ${name}`} onClick={() => (here ? p.toggle() : p.play(track))}>
          <Icon name={playing ? 'pause' : 'play'} size={18} />
        </button>
        <input type="range" min={0} max={Math.max(1, long)} step={0.1} value={Math.min(time, Math.max(1, long))} disabled={!long}
          aria-label={`Where in ${name}`} aria-valuetext={`${clock(time)} of ${clock(long)}`}
          onChange={e => {
            let t = Number(e.target.value);
            here ? p.seek(t) : p.play(track, t);
          }} />
        <span>{`${clock(time)} / ${clock(long)}`}</span>
      </div>
      {!duration && !here && <audio hidden preload="metadata" src={src} onLoadedMetadata={e => isFinite(e.currentTarget.duration) && setFound(e.currentTarget.duration)} />}
      {error}
    </section>
  );
}
