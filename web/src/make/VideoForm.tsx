// Make › Video: pictures and moments of videos in the order they're shown, and words read aloud over them. Found by
// their names or words, and by what they show (the picture and scene searches). Words with nothing picked: Fusion
// looks for the person's own pictures that fit.
import {useEffect, useState} from 'react';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {qs, useApi} from '../api';
import {clock} from '../format';
import {Act} from '../place/parts';
import type {Card} from '../search/model';

export interface Shot {id: number; ref: string; key?: string; name: string; image: string | null; video: boolean; start?: number; end?: number}
export interface Film {items: Shot[]; text: string; shape: string; each: number; sound: boolean}
export const NO_FILM: Film = {items: [], text: '', shape: 'wide', each: 4, sound: true};
export const filmAsk = (f: Film, voice: string) => ({
  items: f.items.map(s => ({ref: s.ref, ...(s.key ? {key: s.key} : {}), ...(s.video ? {start: s.start ?? 0, ...(s.end ? {end: s.end} : {})} : {})})),
  text: f.text.trim(), shape: f.shape, each_s: f.each, sound: f.sound, voice
});

interface Look {resource: string; key?: string; title?: string; name?: string; image?: string | null; kind?: string; start?: number | null; end?: number | null}
type Found = Omit<Shot, 'id'>;
let last = 0;

function useFound(q: string): Found[] | null {
  let on = !!q;
  let named = useApi<{results: Card[]}>(on ? `/api/search/all${qs({q, per: 40})}` : null);
  // (these two need their index: without one they find nothing, or say so, and the names still do)
  let seen = useApi<{pictures: Look[]}>(on ? `/api/pictures/search${qs({q, limit: 8})}` : null);
  let scenes = useApi<{scenes: Look[]}>(on ? `/api/scenes/search${qs({q, limit: 6, min: 0.2})}` : null);
  if (!on || (!named.data && !named.error)) {
    return null;
  }
  let out: Found[] = [];
  let add = (f: Found) => {
    if (!out.some(o => o.ref === f.ref && o.start === f.start)) {
      out.push(f);
    }
  };
  for (let c of named.data?.results || []) {
    if ((c.type === 'picture' || c.type === 'video') && /^[mx]\d+$/.test(c.ref)) {
      add({ref: c.ref, name: c.title || c.name, image: c.image || (c.type === 'picture' ? `/api/resources/${c.ref}/file` : null), video: c.type === 'video'});
    }
  }
  for (let s of scenes.data?.scenes || []) {
    add({ref: s.resource, name: s.title || s.name || s.resource, image: s.image || null, video: true, start: Math.floor((s.start || 0) * 10) / 10, end: s.end ? Math.ceil(s.end * 10) / 10 : undefined});
  }
  for (let p of seen.data?.pictures || []) {
    if (p.kind === 'image' && !p.key) {
      add({ref: p.resource, name: p.title || p.name || p.resource, image: p.image || `/api/resources/${p.resource}/file`, video: false});
    }
  }
  return out.slice(0, 18);
}

const Thumb = ({src}: {src: string | null}) => (src ? <img src={src} alt="" loading="lazy" /> : <span className="fu-nopic" aria-hidden />);
const span = (s: {video: boolean; start?: number; end?: number}) => (s.video && s.start != null && s.end ? `${clock(s.start)} to ${clock(s.end)}` : s.video ? 'Video' : 'Picture');

export function VideoForm({film, set, voice}: {film: Film; set: (f: Film) => void; voice: React.ReactNode}) {
  let [text, setText] = useState('');
  let [q, setQ] = useState('');
  useEffect(() => {
    let t = setTimeout(() => setQ(text.trim()), 350);
    return () => clearTimeout(t);
  }, [text]);
  let found = useFound(q);
  let items = film.items;
  let change = (id: number, v: Partial<Shot>) => set({...film, items: items.map(x => (x.id === id ? {...x, ...v} : x))});
  let move = (i: number, by: number) => {
    let next = [...items];
    let [one] = next.splice(i, 1);
    next.splice(i + by, 0, one);
    set({...film, items: next});
  };
  return (
    <>
      <SearchField label="Pictures and moments to show" description="Type what’s in them, or their name" value={text} onChange={setText} />
      {q && found && !found.length && <p className="fu-makenote">No picture or video of yours was found for this.</p>}
      {!!found?.length && (
        <ul className="fu-makepics" aria-label="Pictures and moments found">
          {found.map(f => (
            <li key={`${f.ref} ${f.start ?? ''}`}>
              <button type="button" onClick={() => set({...film, items: [...items, {...f, id: ++last, ...(f.video && f.start == null ? {start: 0, end: 10} : {})}]})} aria-label={`Add ${f.name}, ${span(f)}`}>
                <Thumb src={f.image} /><b>{f.name}</b><span>{span(f)}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
      {items.length > 0 && (
        <ol className="fu-makeshots" aria-label="In the video, in order">
          {items.map((s, i) => (
            <li key={s.id}>
              <Thumb src={s.image} />
              <div>
                <b>{s.name}</b>
                {s.video && (
                  <div className="fu-makerow">
                    <NumberField size="S" label="From (seconds)" value={s.start ?? 0} minValue={0} step={0.1} onChange={v => change(s.id, {start: v})} />
                    <NumberField size="S" label="To (seconds)" value={s.end ?? 10} minValue={0} step={0.1} onChange={v => change(s.id, {end: v})} />
                  </div>
                )}
              </div>
              <div className="fu-makerow">
                <Act disabled={i === 0} onPress={() => move(i, -1)}>Earlier</Act>
                <Act disabled={i === items.length - 1} onPress={() => move(i, 1)}>Later</Act>
                <Act icon="close" onPress={() => set({...film, items: items.filter(x => x.id !== s.id)})}>Take out</Act>
              </div>
            </li>
          ))}
        </ol>
      )}
      <TextArea label="Words read aloud over it" description={items.length ? 'Optional. The pictures share the time the words take.' : 'With nothing picked, Fusion looks for pictures of yours that fit these words.'} value={film.text} onChange={v => set({...film, text: v})} />
      <div className="fu-makerow">
        {voice}
        <Picker label="Shape" value={film.shape} onChange={k => set({...film, shape: String(k)})}>
          <PickerItem id="wide">Wide, for a screen</PickerItem>
          <PickerItem id="tall">Tall, for a phone</PickerItem>
          <PickerItem id="square">Square</PickerItem>
        </Picker>
        {!film.text.trim() && <NumberField label="Seconds for each picture" value={film.each} minValue={0.5} maxValue={60} step={0.5} onChange={v => set({...film, each: v})} />}
      </div>
      {items.some(s => s.video) && <Switch isSelected={film.sound} onChange={v => set({...film, sound: v})}>Keep the videos’ own sound</Switch>}
    </>
  );
}
