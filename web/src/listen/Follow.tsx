// A recording Fusion made, with its words: the sentence being said is marked, and pressing one plays from there.
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {useApi} from '../api';
import {PlayHere} from '../components/PlayHere';
import {Act} from '../place/parts';
import {usePlayer, type Track} from '../player';
import {Sentences, SPEEDS} from './Sentences';

interface Line {who?: string; text: string; t0: number; t1: number}

export function Follow({id, track, duration, words}: {id: number; track: Track; duration?: number | null; words: boolean}) {
  let p = usePlayer();
  let s = useApi<{script: Line[]}>(words ? `/api/made/${id}/script` : null);
  let all = s.data?.script || [];
  let here = p.track?.id === track.id;
  let now = -1;
  for (let i = 0; here && i < all.length && all[i].t0 <= p.time + 0.05; i++) {
    now = i;
  }
  let to = (i: number) => all[i] && p.play(track, all[i].t0);
  return (
    <div className="fu-listen">
      <PlayHere track={track} duration={duration} />
      {all.length > 0 && (
        <>
          <div className="fu-listenbar" role="group" aria-label="Move in it">
            <Act disabled={now < 1} onPress={() => to(now - 1)}>Back a sentence</Act>
            <Act disabled={now >= all.length - 1} onPress={() => to(now + 1)}>Next sentence</Act>
            <Picker label="Speed" size="S" value={String(p.rate)} onChange={k => p.setRate(Number(k))}>
              {SPEEDS.map(x => <PickerItem key={x} id={String(x)}>{`${x}×`}</PickerItem>)}
            </Picker>
          </div>
          <Sentences all={all.map(l => ({text: l.text, who: l.who || undefined, para: l.who ? 0 : Math.floor(l.t0 / 30)}))} now={now} onPress={to} label="Its words. Press a sentence to hear it from there." />
        </>
      )}
    </div>
  );
}
