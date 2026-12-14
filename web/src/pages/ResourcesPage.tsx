// /resources - every file Fusion has, recordings among them (newest first, by kind), and search over what the
// nodes found in them (plan P16). Each row is one click from its page. "Look at my pictures" runs the pictures
// workflow over the pictures already here.
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Text} from '@react-spectrum/s2/Text';
import {useApi} from '../api';
import {date, size} from '../format';
import {navigate, setParams, useLocation} from '../router';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {lookAtPictures, lookAtVideos} from '../components/PictureSearch';
import {Pills} from '../ui/fusion';
import {ResultsSearch} from '../resources/ResultsSearch';
import {resourceHref} from '../resources/model';
import '../resources/resources.css';

interface Row {ref: string; kind: string; name: string | null; title: string | null; dated: number | null; size: number | null; origin: string; language?: string | null}
interface Language {tag: string; name: string; resources: number; recordings: number}

export default function ResourcesPage() {
  let {params} = useLocation();
  let tab = params.get('tab') === 'all' ? 'all' : 'found';
  let kind = params.get('kind') || '';
  let q = params.get('q') || '';
  let language = params.get('language') || '';
  let languages = useApi<{languages: Language[]}>(tab === 'all' ? '/api/languages' : null);
  let langList = (languages.data?.languages || []).filter(l => l.resources + l.recordings > 0);
  let nameOf = (tag: string) => langList.find(l => l.tag === tag)?.name || tag;
  let kinds = useApi<{kinds: {kind: string; count: number}[]} | {kind: string; count: number}[]>('/api/resources/kinds');
  let list = useApi<{resources: Row[]; next: string | null}>(tab === 'all' ? `/api/resources?limit=200${kind ? `&kind=${encodeURIComponent(kind)}` : ''}${language ? `&language=${encodeURIComponent(language)}` : ''}` : null);
  let kindList = Array.isArray(kinds.data) ? kinds.data : (kinds.data as any)?.kinds || [];
  return (
    <Page width="wide">
      <PageHeader title="Files" description="Everything Fusion has taken in or made, and what its nodes found in it."
        actions={<>
          <ActionButton onPress={lookAtPictures}><Text>Look at my pictures</Text></ActionButton>
          <ActionButton onPress={lookAtVideos}><Text>Look at my videos</Text></ActionButton>
        </>} />
      <Pills label="Show" value={tab} onChange={v => setParams({tab: v === 'all' ? 'all' : null})}
        options={[['found', 'What the nodes found'], ['all', 'All files']]} />
      {tab === 'found' && (
        <Section>
          <ResultsSearch q={q} onQ={v => setParams({q: v || null}, {replace: true})} />
        </Section>
      )}
      {tab === 'all' && (
        <Section>
          {kindList.length > 0 && (
            <Pills label="Kind" small value={kind} onChange={v => setParams({kind: v || null})}
              options={[['', 'All'], ...kindList.map((k: {kind: string; count: number}) => [k.kind, `${k.kind} (${k.count})`] as [string, string])]} />
          )}
          {langList.length > 0 && (
            <Pills label="Language" small value={language} onChange={v => setParams({language: v || null})}
              options={[['', 'All'], ...langList.map(l => [l.tag, `${l.name} (${l.resources + l.recordings})`] as [string, string])]} />
          )}
          {list.error && <ErrorNote error={list.error} />}
          {!list.data && !list.error && <Loading />}
          <ul className="fu-hits" aria-label="Files">
            {(list.data?.resources || []).map(r => (
              <li key={r.ref} className="fu-hit">
                <a href={resourceHref(r.ref)} onClick={e => {
                  if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
                    e.preventDefault();
                    navigate(resourceHref(r.ref));
                  }
                }}>{r.title || r.name || r.ref}</a>
                <span className="fu-muted">{r.kind}{r.language ? ` · ${nameOf(r.language)}` : ''}</span>
                <span className="fu-muted">{r.dated ? date(r.dated) : ''}</span>
                <span className="fu-n fu-muted">{r.size != null ? size(r.size) : ''}</span>
              </li>
            ))}
          </ul>
        </Section>
      )}
    </Page>
  );
}
