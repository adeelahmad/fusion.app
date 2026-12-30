// /more - All features: everything Fusion can do, place by place, with what each part is for, what can be done there and
// what it was called before; a box finds any of them. On a phone it is the last tab, with the places that have no tab
// first.
import {useState} from 'react';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {CollectionsSidebar} from '../components/CollectionsSidebar';
import {MonitorMeter} from '../components/MonitorMeter';
import {Page, PageHeader, Section} from '../components/Page';
import {PauseControl} from '../components/Pause';
import {plural} from '../format';
import {Act} from '../place/parts';
import {Line} from './icons';
import {changeBar, useBar} from './bar';
import {Feature, FEATURES, findFeatures, placeOf, PLACES, TOP} from './places';
import {go, PHONE, TABS, useMedia} from './Shell';

function One({f, why}: {f: Feature; why?: string}) {
  let was = f.was && !f.was.endsWith(`› ${f.label}`) || f.was && !f.was.startsWith(f.place.label) ? f.was : '';
  return (
    <li>
      <a href={f.href} className="fu-feature" onClick={e => go(e, f.href)}>
        <span className="fu-moreicon"><Line name={f.icon || f.place.icon} size={22} /></span>
        <span>
          <b>{f.label}</b>
          {f.about && <span>{f.about}</span>}
          {(why ? [why] : f.can)?.length ? <span className="fu-featurecan">{(why ? [why] : f.can!).join(' · ')}</span> : null}
          {was && <span className="fu-featurewas">{`Was ${was}`}</span>}
        </span>
      </a>
    </li>
  );
}

export default function MorePage() {
  let phone = useMedia(PHONE);
  let [q, setQ] = useState('');
  let found = findFeatures(q);
  let bar = useBar();
  return (
    <Page width="wide">
      <PageHeader title="All features" description="Everything Fusion can do, and where it is. Old names work here too."
        actions={<><Act icon="tune" onPress={() => changeBar()}>Change the bar</Act>{phone && <><PauseControl /><MonitorMeter current="/more" /></>}</>} />
      <SearchField aria-label="Find a feature" placeholder="Find a feature, such as merge or word cloud" value={q} onChange={setQ} styles={style({width: 'full'})} />
      {q.trim() ? (
        <Section title={found.length ? `${plural(found.length, 'feature')} found` : 'Nothing by that name'} attn="high">
          {found.length ? <ul className="fu-features">{found.map(f => <One key={f.href} f={f} why={f.why} />)}</ul>
            : <p>Try another word, or ask the assistant where it is.</p>}
        </Section>
      ) : (
        <>
          {phone && (
            <nav className="fu-more" aria-label="Places without a tab">
              {[...bar.slice(TABS).filter(i => i.place).map(i => i.place!), ...TOP.filter(p => p.id !== 'home' && p.id !== 'settings' && !bar.some(i => i.key === p.id)), placeOf('settings')].map(p => (
                <a key={p.id} href={p.href} className="fu-moreitem" data-place onClick={e => go(e, p.href)}>
                  <span className="fu-moreicon"><Line name={p.icon} /></span>
                  <span><b>{p.label}</b><span>{p.about}</span></span>
                </a>
              ))}
            </nav>
          )}
          {phone && <Section title="Your collections" attn="low"><div className="fu-morecolls"><CollectionsSidebar /></div></Section>}
          {PLACES.map(p => (
            <Section key={p.id} title={p.label} description={p.about} attn="low">
              <ul className="fu-features">{FEATURES.filter(f => f.place.id === p.id).map(f => <One key={f.href} f={f} />)}</ul>
            </Section>
          ))}
        </>
      )}
    </Page>
  );
}
