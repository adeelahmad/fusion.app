// Over every page while Fusion's folder can't be used (ADR-188): its drive isn't connected, or the last of a move is
// being done. It looks again every few seconds, and the page loads again once Fusion is back.
import {useEffect, useRef, useState} from 'react';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {get, whenHomeAway, type HomeAway} from '../api';
import './home.css';

export function HomeAwayScreen() {
  let [away, setAway] = useState<HomeAway | null>(null);
  let box = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    whenHomeAway(setAway);
    return () => whenHomeAway(null);
  }, []);
  let on = !!away;
  useEffect(() => {
    if (!on) {
      return;
    }
    box.current?.showModal();
    let timer = 0;
    let look = async () => {
      try {
        await get('/api/home');
        location.reload();
        return;
      } catch {
        // still away (what it says now is set by whenHomeAway), or starting again
      }
      timer = window.setTimeout(look, 2000);
    };
    timer = window.setTimeout(look, 2000);
    return () => clearTimeout(timer);
  }, [on]);
  if (!away) {
    return null;
  }
  let moving = away.home === 'moving';
  return (
    <dialog ref={box} className="fu-homeaway" aria-labelledby="fu-homeaway" onCancel={e => e.preventDefault()}>
      <h1 id="fu-homeaway" tabIndex={-1}>{moving ? 'Moving Fusion’s folder' : 'Connect the drive Fusion is on'}</h1>
      <p role="status">{away.error}</p>
      {moving && away.total > 0 && <ProgressBar label="Copied and checked" value={Math.min(100, away.done / away.total * 100)} />}
    </dialog>
  );
}
