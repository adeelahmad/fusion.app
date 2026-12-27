// /more - a phone's last tab: the places that have no tab of their own, then everything in Settings.
import {Page, PageHeader, Section} from '../components/Page';
import {PauseControl} from '../components/Pause';
import {Line} from './icons';
import {PLACES} from './places';
import {go} from './Shell';

function Item({href, label, about, icon, place}: {href: string; label: string; about?: string; icon: Parameters<typeof Line>[0]['name']; place?: boolean}) {
  return (
    <a href={href} className="fu-moreitem" data-place={place || undefined} onClick={e => go(e, href)}>
      <span className="fu-moreicon"><Line name={icon} /></span>
      <span><b>{label}</b>{about && <span>{about}</span>}</span>
    </a>
  );
}

export default function MorePage() {
  let settings = PLACES.find(p => p.id === 'settings')!;
  return (
    <Page width="reading">
      <PageHeader title="More" actions={<PauseControl />} />
      <div className="fu-more">
        {PLACES.filter(p => p.id === 'teach' || p.id === 'automate').map(p => <Item key={p.id} href={p.href} label={p.label} about={p.about} icon={p.icon} place />)}
      </div>
      {settings.groups.map(g => (
        <Section key={g.label} title={g.label} attn="low">
          <div className="fu-more">
            {g.sections.map(s => <Item key={s.href} href={s.href} label={s.label} about={s.about} icon={s.icon || 'settings'} />)}
          </div>
        </Section>
      ))}
    </Page>
  );
}
