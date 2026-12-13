// The reading page (/file/12/page): title, details, summary, chapters and the transcript as paragraphs, plain
// enough to print or save as PDF. With embed (/embed/12): just a player and the transcript, for an iframe.
import {useEffect, useMemo} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Play from '@react-spectrum/s2/icons/Play';
import Pause from '@react-spectrum/s2/icons/Pause';
import Print from '@react-spectrum/s2/icons/Print';
import {useApi, FileDoc} from '../api';
import {clock, dateTime, language, plural, stem} from '../format';
import {navigate, useLocation} from '../router';
import {usePlayer} from '../player';
import {speakerSlots} from '../theme';
import {ErrorNote, Loading} from '../components/Page';
import {Reading} from './file/Reading';
import {Chapters} from './file/Chapters';
import {parseSummary} from './file/Side';

export default function ReadPage({id, embed}: {id: number; embed?: boolean}) {
  let {params} = useLocation();
  let res = useApi<FileDoc>(`/api/files/${id}`);
  let chapters = useApi<Chapters>(`/api/files/${id}/chapters`);
  let doc = res.data;
  let summaryDoc = doc?.ai_docs.find(d => d.workflow === 'summary');
  let summary = useApi<{content: string}>(!embed && summaryDoc ? `/api/docs/${summaryDoc.id}` : null);
  let parsed = useMemo(() => (summary.data ? parseSummary(summary.data.content) : null), [summary.data]);
  let player = usePlayer();
  let slots = useMemo(() => speakerSlots(doc ? doc.segments.map(s => s.speaker) : []), [doc]);
  let names = useMemo(() => new Map((doc?.speakers || []).map(s => [s.label, s.voice || s.label])), [doc]);
  let track = useMemo(() => (doc ? {id, name: doc.media.name, duration: doc.media.duration} : null), [doc, id]);
  useEffect(() => {
    let t = params.get('t');
    if (embed && track && t != null && player.track?.id !== id) {
      player.play(track, Number(t));
      player.pause();
    }
  }, [track]);
  if (res.error) {
    return <div className={style({padding: 24})}><ErrorNote error={res.error} onRetry={res.reload} /></div>;
  }
  if (!doc || !track) {
    return <Loading />;
  }
  let here = player.track?.id === id;
  let time = here ? player.time : 0;
  let seek = (t: number) => (here ? player.seek(t) : player.play(track!, t));
  let m = doc.media;
  let items = chapters.data?.items || [];
  return (
    <article className={style({maxWidth: 820, marginX: 'auto', padding: 24, display: 'flex', flexDirection: 'column', gap: 24})}>
      <header className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <h1 className={style({font: 'title-2xl', fontFamily: 'serif', margin: 0})}>{m.title || stem(m.name)}</h1>
        <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>
          {[dateTime(m.dated), clock(m.duration), language(m.language), plural(doc.speakers.length, 'speaker')].filter(Boolean).join(' · ')}
        </span>
        <div className={style({display: 'flex', gap: 8, alignItems: 'center'})} data-noprint>
          <Button variant="accent" size="S" onPress={() => (here ? player.toggle() : player.play(track!, 0))} isDisabled={!m.playable}>
            {here && player.playing ? <Pause /> : <Play />}<Text>{here && player.playing ? 'Pause' : 'Play'}</Text>
          </Button>
          {!embed && <ActionButton size="S" onPress={() => window.print()}><Print /><Text>Print or save as PDF</Text></ActionButton>}
          {!embed && <ActionButton size="S" isQuiet onPress={() => navigate(`/file/${id}`)}><Text>Back to the recording</Text></ActionButton>}
          {embed && <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{clock(time)} / {clock(m.duration)}</span>}
        </div>
      </header>
      {!embed && parsed?.tldr && (
        <section className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <h2 className={style({font: 'title', margin: 0})}>Summary</h2>
          <p className={style({font: 'body-lg', fontFamily: 'serif', margin: 0})}>{parsed.tldr.replace(/\*\*/g, '')}</p>
        </section>
      )}
      {!embed && items.length > 1 && (
        <section className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <h2 className={style({font: 'title', margin: 0})}>Chapters</h2>
          <ol className={style({margin: 0, paddingStart: 24, display: 'flex', flexDirection: 'column', gap: 4, font: 'body'})}>
            {items.map((c, i) => <li key={i}><button type="button" onClick={() => seek(c.t)} className={style({font: 'body', backgroundColor: 'transparent', borderWidth: 0, padding: 0, cursor: 'pointer', textAlign: 'start'})}>{clock(c.t)} {c.title}{c.text ? ` — ${c.text}` : ''}</button></li>)}
          </ol>
        </section>
      )}
      <Reading doc={doc} slots={slots} names={names} lines={new Map()} matches={null} chapters={items} time={time}
        playing={here && player.playing} follow={!!embed} find="" findAt={0} tags={false} translation={false}
        onSeek={seek} onSpeaker={() => {}} onNote={() => {}} />
    </article>
  );
}
