// Settings > Music: the recordings that are music (the music check found them so, or you marked them). They're
// kept out of the library, search, people, the graph and the dashboard; from here one goes back to the
// conversations (transcribed then, if it was skipped as music) or is marked mixed.

import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {MenuTrigger, Menu, MenuItem} from '@react-spectrum/s2/Menu';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Text} from '@react-spectrum/s2/Text';
import {Link} from '@react-spectrum/s2/Link';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import More from '@react-spectrum/s2/icons/More';
import MusicNote from '@react-spectrum/s2/illustrations/linear/MusicNote';
import {put, useApi} from '../api';
import {date, duration, stem} from '../format';
import {navigate} from '../router';
import {useJob} from '../jobs';
import {JobProgress} from '../components/bits';
import {Empty, ErrorNote, Page, PageHeader} from '../components/Page';
import {CLASS_HELP, CLASS_LABEL, ClassBadge, RecordingClass} from '../components/ClassBadge';

interface MusicRow {
  id: number;
  path: string;
  name: string;
  title: string | null;
  dir: string;
  ext: string;
  duration: number | null;
  dated: number | null;
  size: number | null;
  kind: string | null;
  status: string | null;
  class: RecordingClass;
  auto: RecordingClass | null;
  chosen: RecordingClass | null;
  category: string | null;
  skipped_as_music: boolean;
  tags: {title?: string; artist?: string; album?: string};
}

const PER = 50;

export default function MusicPage() {
  let [q, setQ] = useState('');
  let [page, setPage] = useState(1);
  let [tick, setTick] = useState(0);
  let res = useApi<{total: number; page: number; per_page: number; results: MusicRow[]}>(
    `/api/music?q=${encodeURIComponent(q)}&page=${page}&per=${PER}&v=${tick}`);
  let work = useJob(() => setTick(t => t + 1));
  let move = async (r: MusicRow, to: RecordingClass) => {
    try {
      let out = await put<{class: string; job?: string}>(`/api/files/${r.id}/class`, {class: to});
      if (out.job) {
        work.follow(out.job);
        ToastQueue.info(`${r.tags.title || stem(r.name)}: back with the conversations, and transcribing it now.`, {timeout: 6000});
      } else {
        ToastQueue.positive(`${r.tags.title || stem(r.name)}: back in the library as ${CLASS_LABEL[to].toLowerCase()}.`, {timeout: 4000});
      }
      setTick(t => t + 1);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let data = res.data;
  let pages = data ? Math.max(1, Math.ceil(data.total / PER)) : 1;
  return (
    <Page>
      <PageHeader title="Music"
        description={<>Recordings that are music: the music check found them so, or you marked them. They’re kept out of the library, search, people, the graph and the dashboard. Move one back and it’s with the conversations again (transcribed, if it was skipped as music).</>}
        before={<Link href="/settings" isQuiet variant="secondary">Settings</Link>}
        actions={<SearchField aria-label="Find music" placeholder="Title, artist, album, file" value={q} onChange={v => {
          setQ(v);
          setPage(1);
        }} styles={style({width: 280})} />} />
      <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'center', font: 'ui-sm', color: 'neutral-subdued'})}>
        {(['conversation', 'mixed', 'music'] as RecordingClass[]).map(k => (
          <span key={k} className={style({display: 'inline-flex', gap: 8, alignItems: 'center'})} title={CLASS_HELP[k]}>
            <ClassBadge value={k} />
            <span>{k === 'conversation' ? 'in the library' : k === 'mixed' ? 'in the library, marked' : 'only here'}</span>
          </span>
        ))}
      </div>
      <JobProgress job={work} title="Transcribing" onCancel={work.cancel} />
      <ErrorNote error={res.error} onRetry={res.reload} />
      {data && !data.results.length ? (
        <Empty title={q ? 'No music matches that' : 'No music'} illustration={<MusicNote />}>
          {q ? 'Try other words: the title, the artist, the album or the file’s name.'
            : 'Recordings the music check finds to be music, and ones you mark as music on their page, are listed here.'}
        </Empty>
      ) : (
        <section className="fu-section" data-attn="medium" aria-label="Music" style={{gap: 0, padding: 0}}>
          <ul className={style({listStyleType: 'none', margin: 0, padding: 0})}>
            {(data?.results || []).map(r => (
              <li key={r.id} className={style({display: 'flex', gap: 16, alignItems: 'center', paddingX: 16, paddingY: 12,
                borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
                <span className="fu-classbar" data-class={r.class} aria-hidden />
                <Thumb id={r.id} />
                <div className={style({display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0, flexGrow: 1})}>
                  <Link href={`/file/${r.id}`} isQuiet>
                    <span className={style({font: 'ui', fontWeight: 'bold', overflowWrap: 'anywhere'})}>{r.tags.title || r.title || stem(r.name)}</span>
                  </Link>
                  <span className={style({font: 'ui-sm', color: 'neutral-subdued', overflowWrap: 'anywhere'})}>
                    {[r.tags.artist, r.tags.album, r.name].filter(Boolean).join(' · ')}
                  </span>
                  <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>
                    {[date(r.dated), duration(r.duration), r.chosen ? 'marked music by you' : 'the music check heard music'].filter(Boolean).join(' · ')}
                  </span>
                </div>
                <ActionButton size="S" onPress={() => move(r, 'conversation')}><Text>Move to conversations</Text></ActionButton>
                <MenuTrigger>
                  <ActionButton size="S" isQuiet aria-label={`More for ${r.tags.title || stem(r.name)}`}><More /></ActionButton>
                  <Menu onAction={k => (k === 'open' ? navigate(`/file/${r.id}`) : move(r, k as RecordingClass))}>
                    <MenuItem id="mixed"><Text>Mark mixed (speech and music)</Text></MenuItem>
                    <MenuItem id="open"><Text>Open its page</Text></MenuItem>
                  </Menu>
                </MenuTrigger>
              </li>
            ))}
          </ul>
        </section>
      )}
      {data && pages > 1 && (
        <div className={style({display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'center'})}>
          <ActionButton isDisabled={page <= 1} onPress={() => setPage(p => p - 1)}><Text>Previous</Text></ActionButton>
          <span className={style({font: 'ui-sm'})}>{`Page ${page} of ${pages} (${data.total.toLocaleString()})`}</span>
          <ActionButton isDisabled={page >= pages} onPress={() => setPage(p => p + 1)}><Text>Next</Text></ActionButton>
        </div>
      )}
    </Page>
  );
}

function Thumb({id}: {id: number}) {
  let [gone, setGone] = useState(false);
  return (
    <span className={style({width: 48, height: 48, borderRadius: 'default', overflow: 'hidden', flexShrink: 0, display: 'flex',
      alignItems: 'center', justifyContent: 'center', backgroundColor: 'gray-100'})} aria-hidden>
      {!gone && <img src={`/api/files/${id}/cover`} alt="" width={48} height={48} loading="lazy" style={{objectFit: 'cover'}}
        onError={() => setGone(true)} />}
    </span>
  );
}
