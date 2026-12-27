// /settings - every topic, in four groups, and a box that finds any setting by its words.
import {useState} from 'react';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi} from '../api';
import {List, PlacePage, Row} from '../place/parts';
import {go} from '../shell/Shell';
import {GROUPS, TOPICS} from './topics';
import './settings.css';

interface Setting {key: string; label: string; help?: string; group: string; hidden?: boolean}

export default function SettingsHome() {
  let [q, setQ] = useState('');
  let all = useApi<{schema: Setting[]}>('/api/settings');
  let words = q.toLowerCase().split(/\s+/).filter(Boolean);
  let has = (text: string) => words.every(w => text.toLowerCase().includes(w));
  let topics = TOPICS.filter(t => has(`${t.label} ${t.about} ${t.also || ''}`));
  let settings = words.length ? (all.data?.schema || []).filter(s => !s.hidden && has(`${s.label} ${s.key} ${s.help || ''}`)) : [];
  // the ones with the words in their name first
  settings.sort((a, b) => Number(has(b.label)) - Number(has(a.label)));
  return (
    <PlacePage title="All settings">
      <SearchField aria-label="Find a setting" placeholder="Find a setting" value={q} onChange={setQ} styles={style({width: 'full'})} />
      {words.length > 0 ? (
        <>
          {topics.length > 0 && <List title="Pages">{topics.map(t => <Row key={t.id} icon={t.icon} title={t.label} href={t.href || `/settings/${t.id}`} meta={t.about} />)}</List>}
          {(settings.length > 0 || !topics.length) && (
            <List title="Settings" note={settings.length || undefined} empty={settings.length ? undefined : <p>{`No setting has “${q.trim()}” in it.`}</p>}>
              {settings.slice(0, 40).map(s => <Row key={s.key} icon="tune" title={s.label} href={`/settings/all?q=${encodeURIComponent(s.key)}`} meta={s.help || s.group} />)}
            </List>
          )}
        </>
      ) : (
        <div className="fu-setgroups">
          {GROUPS.map(g => (
            <List key={g} title={g}>{TOPICS.filter(t => t.group === g).map(t => <Row key={t.id} icon={t.icon} title={t.label} href={t.href || `/settings/${t.id}`} meta={t.about} />)}</List>
          ))}
        </div>
      )}
      <p><a className="fu-link" href="/settings/all" onClick={e => go(e, '/settings/all')}>Every setting on one page</a></p>
    </PlacePage>
  );
}
