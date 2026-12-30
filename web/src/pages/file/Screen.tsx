// The screen on a video recording's page: its picture (the app's one media element, moved here while this recording
// plays, so it plays on as you come and go), its poster before that, captions from the transcript (CC) and
// fullscreen. While a copy the browser can play is made, the sound plays and the screen says so.
import {useCallback, useEffect} from 'react';
import type {ReactNode} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {ToggleButton} from '@react-spectrum/s2/ToggleButton';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import CloseCaptions from '@react-spectrum/s2/icons/CloseCaptions';
import FullScreen from '@react-spectrum/s2/icons/FullScreen';
import {Icon} from '../../ui/fusion';
import {usePlayer} from '../../player';

/** `captionQuery`: what the captions are made from (the page's edits, its Translation switch); `onPlay`: play it
 * from where the page is. */
export function Screen({fileId, captionQuery, onPlay}: {fileId: number; captionQuery: string; onPlay: () => void}) {
  let p = usePlayer();
  let {peek, watch, screen, setCaptionQuery} = p;
  let playing = p.track?.id === fileId;
  let here = playing && !!p.track?.video;
  // what would play its picture, asked before it plays (the copy isn't started by looking)
  useEffect(() => {
    peek(fileId);
  }, [fileId, peek]);
  // its sound was playing (from a list) when the page opened: its picture too
  useEffect(() => {
    if (playing && !here) {
      watch();
    }
  }, [playing, here, watch]);
  useEffect(() => {
    if (here) {
      setCaptionQuery(captionQuery);
    }
  }, [here, captionQuery, setCaptionQuery]);
  let slot = useCallback((node: HTMLDivElement | null) => (node ? screen(fileId, node) : undefined), [fileId, screen]);

  let pic = here ? p.picture : null;
  let note: ReactNode = null;
  if (here && p.pictureBroken) {
    note = "This browser doesn't play the video: the sound plays.";
  } else if (pic?.error && !pic.streams) {
    note = (
      <>
        {`The video couldn't be prepared: ${pic.error}. `}
        <button type="button" className="fu-screen-retry" onClick={p.retryPicture}>Try again</button>
      </>
    );
  } else if (pic && pic.plays === 'copy' && !pic.ready && !pic.streams) {
    note = `Preparing video…${pic.progress ? ` ${Math.round(pic.progress * 100)}%` : ''} The sound plays meanwhile.`;
  }
  return (
    <section aria-label="Video" className={style({display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0})}>
      <div className="fu-screen">
        {here ? (
          <div className="fu-screen-slot" ref={slot}
            onClick={() => !document.fullscreenElement && p.toggle()} onDoubleClick={p.fullscreen} />
        ) : (
          <button type="button" className="fu-screen-poster" aria-label="Play the video" onClick={onPlay}>
            <img src={`/api/files/${fileId}/poster.jpg`} alt="" onError={e => {
              e.currentTarget.style.visibility = 'hidden';  // (no poster: ffmpeg missing, or no frame)
            }} />
            <span className="fu-screen-play"><Icon name="play" size={28} /></span>
          </button>
        )}
        {note && <div className="fu-screen-note" role="status">{note}</div>}
      </div>
      <div className={style({display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap'})}>
        <span className={style({font: 'ui-sm', color: 'neutral-subdued', flexGrow: 1, minWidth: 0})}>
          {here && pic?.streams && !p.pictureBroken ? 'As sharp as the connection allows (1080p at most)' : here && pic?.ready && !p.pictureBroken ? (pic.plays === 'copy' ? 'A copy made for the browser (720p at most)' : 'The original') : ''}
        </span>
        <ToggleButton size="S" isQuiet isSelected={p.captions} onChange={p.setCaptions} aria-label="CC captions">
          <CloseCaptions /><Text>CC</Text>
        </ToggleButton>
        <ActionButton size="S" isQuiet aria-label="Fullscreen" isDisabled={!here} onPress={p.fullscreen}>
          <FullScreen />
        </ActionButton>
      </div>
    </section>
  );
}
