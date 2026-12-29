// Settings › Notifications: what Fusion tells you, and how (on your phone and watch, in the bell, as pop-ups, both or
// not at all), which email is important, voices to follow, quiet hours, grouping, low space, and the collections and watched folders that have their own way.
import {useEffect, useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {Tag, TagGroup} from '@react-spectrum/s2/TagGroup';
import {TimeField} from '@react-spectrum/s2/TimeField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {Breadcrumbs, Breadcrumb} from '@react-spectrum/s2/Breadcrumbs';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {parseTime, Time} from '@internationalized/date';
import {post, useApi, Collection} from '../api';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {channel} from '../channel';
import {ImportantMail} from './ImportantMail';
import {PhoneNotices} from './PhoneNotices';
import {Level, LEVEL_LABEL, LEVELS, NotifySettings, popupPermission, saveSettings, useNotifySettings} from './notes';

function timeOf(hm: string): Time {
  try {
    return parseTime(hm);
  } catch {
    return parseTime('00:00');
  }
}

function hm(t: Time | null): string {
  return t ? `${String(t.hour).padStart(2, '0')}:${String(t.minute).padStart(2, '0')}` : '00:00';
}

export default function NotificationsPage() {
  let {data, error, setData} = useNotifySettings();
  let voices = useApi<{voices: {id: number; name: string; auto?: number}[]}>('/api/voices');
  let collections = useApi<Collection[]>('/api/collections');
  let notes = useApi<{desktop: boolean}>('/api/notifications?limit=1');
  let [permission, setPermission] = useState(popupPermission());
  let [pick, setPick] = useState('');
  useEffect(() => {
    let on = () => setPermission(popupPermission());
    window.addEventListener('focus', on);
    return () => window.removeEventListener('focus', on);
  }, []);
  let names = useMemo(() => new Map((collections.data || []).map(c => [String(c.id), c.name])), [collections.data]);
  if (error) {
    return <Page><ErrorNote error={error} /></Page>;
  }
  if (!data) {
    return <Loading />;
  }
  let s = data;
  let save = async (change: Record<string, unknown>) => {
    try {
      setData(await saveSettings(change));
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let named = (voices.data?.voices || []).filter(v => !v.auto).map(v => v.name).filter(n => !s.voices.includes(n));
  let own: {scope: 'collections' | 'folders'; id: string; label: string; level: Level}[] = [
    ...Object.entries(s.collections).map(([id, level]) => ({scope: 'collections' as const, id, level,
      label: names.has(id) ? `# ${channel(names.get(id)!)}` : `Collection ${id} (gone)`})),
    ...Object.entries(s.folders).map(([id, level]) => ({scope: 'folders' as const, id, level, label: id}))
  ];
  return (
    <Page>
      <PageHeader before={<Breadcrumbs><Breadcrumb href="/settings">Settings</Breadcrumb><Breadcrumb>Notifications</Breadcrumb></Breadcrumbs>}
        title="Notifications"
        description="What Fusion tells you, and how: on your phone and watch, in the bell at the top, and as pop-ups. A collection or a watched folder can have its own way (its bell button)." />
      <PhoneNotices />
      <ImportantMail />
      <Section title="Pop-ups" description={notes.data?.desktop
        ? 'The desktop app is showing pop-ups itself while it’s open; this browser leaves them to it.'
        : 'While Fusion is open in this browser: a note in the corner while you’re on the page, the system’s notification when you’re not. The desktop app shows them itself.'}>
        <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
          {permission === 'granted' && <span className="fu-ok">Allowed in this browser</span>}
          {permission === 'denied' && <span>Blocked in this browser: allow notifications for this site in the browser’s settings.</span>}
          {permission === 'unsupported' && <span>This browser doesn’t show notifications: the bell and the notes in the corner still do.</span>}
          {permission === 'default' && (
            <Button variant="accent" onPress={async () => setPermission(await Notification.requestPermission())}>Allow pop-ups in this browser</Button>
          )}
          <Button variant="secondary" onPress={() => post('/api/notifications/test').catch(e => ToastQueue.negative(e.message))}>Send a test</Button>
        </div>
      </Section>
      <Section title="What tells you" flush>
        <ul className="fu-notekinds">
          {s.kinds_info.map(k => (
            <li key={k.kind}>
              <div>
                <span className={style({font: 'ui', fontWeight: 'bold'})}>{k.label}</span>
                {k.help && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{k.help}</span>}
              </div>
              <Picker aria-label={k.label} selectedKey={s.kinds[k.kind]} onSelectionChange={v => save({kinds: {[k.kind]: v}})}
                styles={style({width: 230})}>
                {LEVELS.map(l => <PickerItem key={l} id={l}>{LEVEL_LABEL[l]}</PickerItem>)}
              </Picker>
            </li>
          ))}
        </ul>
      </Section>
      <Section title="Voices you follow" description="A newly transcribed recording where one of them speaks tells you (A voice you follow speaks).">
        <TagGroup aria-label="Voices you follow" onRemove={keys => save({voices: s.voices.filter(v => !keys.has(v))})}
          renderEmptyState={() => 'None yet'}>
          {s.voices.map(v => <Tag key={v} id={v}>{v}</Tag>)}
        </TagGroup>
        <ComboBox label="Follow" placeholder={named.length ? 'A person’s name' : 'Name voices on People first'} inputValue={pick}
          onInputChange={setPick} isDisabled={!named.length} styles={style({width: 280})}
          onSelectionChange={k => {
            if (k) {
              save({voices: [...s.voices, String(k)]});
              setPick('');
            }
          }}>
          {named.map(n => <ComboBoxItem key={n} id={n}>{n}</ComboBoxItem>)}
        </ComboBox>
      </Section>
      <Section title="Quiet hours" description={`No pop-ups between these times (they still go in the bell).${s.quiet_now ? ' It’s quiet hours now.' : ''}`}>
        <div className={style({display: 'flex', gap: 16, alignItems: 'end', flexWrap: 'wrap'})}>
          <Switch isSelected={s.quiet.on} onChange={on => save({quiet: {on}})}>Quiet hours</Switch>
          <TimeField label="From" isDisabled={!s.quiet.on} value={timeOf(s.quiet.from)} onChange={t => t && save({quiet: {from: hm(t)}})} />
          <TimeField label="To" isDisabled={!s.quiet.on} value={timeOf(s.quiet.to)} onChange={t => t && save({quiet: {to: hm(t)}})} />
        </div>
      </Section>
      <Section title="Grouping and space">
        <div className={style({display: 'flex', gap: 24, flexWrap: 'wrap'})}>
          <NumberField label="Group like ones within (minutes)" minValue={0} maxValue={240} value={s.group_minutes}
            description="12 recordings transcribed in a folder are one notification. 0: each its own."
            onChange={v => Number.isFinite(v) && save({group_minutes: v})} styles={style({width: 280})} />
          <NumberField label="Space is low below (GB)" minValue={0} maxValue={100000} value={s.low_disk_gb}
            description="Where the catalogue is, and each watched folder’s disk. 0: never."
            onChange={v => Number.isFinite(v) && save({low_disk_gb: v})} styles={style({width: 280})} />
        </div>
      </Section>
      <Section title="Their own way" description={own.length ? 'Collections and watched folders that don’t go with the settings above.'
        : 'None yet: a collection’s page, and each watched folder on Watch, have a bell button for their own way.'}>
        {own.length > 0 && (
          <ul className="fu-notekinds">
            {own.map(o => (
              <li key={`${o.scope}:${o.id}`}>
                <div>
                  <span className={style({font: 'ui', fontWeight: 'bold', overflowWrap: 'anywhere'})}>{o.label}</span>
                  <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{o.scope === 'collections' ? 'New recordings in it' : 'Transcribed, failed and voices you follow, in it'}</span>
                </div>
                <Picker aria-label={`${o.label}: notifications`} selectedKey={o.level}
                  onSelectionChange={v => save({[o.scope]: {[o.id]: v === 'default' ? null : v}})} styles={style({width: 230})}>
                  {[<PickerItem key="default" id="default">As usual</PickerItem>, ...LEVELS.map(l => <PickerItem key={l} id={l}>{LEVEL_LABEL[l]}</PickerItem>)]}
                </Picker>
              </li>
            ))}
          </ul>
        )}
      </Section>
    </Page>
  );
}

export type {NotifySettings};
