// A second note, or anything else of Fusion's (a recording to play, a document to read), open beside the note you're
// writing: ?beside=x15 in the address, so a reload and a link keep it. A note there is written in as usual.
import {useEffect, useState} from 'react';
import {useApi} from '../api';
import {ErrorNote} from '../components/Page';
import {type About, UNTITLED} from './model';
import {pageOf} from '../mention/refs';
import {navigate, setParams} from '../router';
import {Line} from '../shell/icons';
import {Embed} from './Embed';
import {openBeside} from './openBeside';
import {NotesPage} from './NotesPage';
import {Face} from './Tree';

export function BesidePane({of}: {of: string}) {
  let note = useApi<{note?: boolean}>(of.startsWith('x') ? `/api/pages/${of}` : null);
  let n = useApi<About>(note.data?.note ? `/api/my-notes/${of}` : null);
  let [box, setBox] = useState<HTMLElement | null>(null);
  useEffect(() => () => setBox(null), [of]);
  let href = note.data?.note ? `/notes/${of}` : pageOf(of) || '/';
  let close = () => setParams({beside: null});
  return (
    <aside className="fu-notebeside" aria-label={n.data ? n.data.title : 'Beside the note'}>
      <header>
        {n.data && <b><Face n={n.data} size={18} />{n.data.title}</b>}
        <span />
        <button type="button" className="fu-btn fu-sm" onClick={() => navigate(href)}>Open on its own</button>
        <button type="button" className="fu-iconbtn" aria-label="Close" title="Close" onClick={close}><Line name="close" size={18} /></button>
      </header>
      <ErrorNote error={note.error || n.error} />
      {n.data ? <NotesPage key={of} target={of} title={n.data.title === UNTITLED ? '' : n.data.title} note height="max(420px, calc(100dvh - 250px))" onBeside={openBeside} />
        : (!of.startsWith('x') || (note.data && !note.data.note)) && (
          <div ref={setBox}>{box && <Embed b={{box, id: `beside-${of}`, ref: of, url: window.location.origin + href, title: '', fixed: false}} />}</div>
        )}
    </aside>
  );
}
