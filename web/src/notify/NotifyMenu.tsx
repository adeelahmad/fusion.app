// A collection's or a watched folder's own notifications: as everywhere else (the default), off, in the app,
// pop-ups, or both.
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import Bell from '@react-spectrum/s2/icons/Bell';
import {Level, LEVEL_LABEL, LEVELS, saveSettings, useNotifySettings} from './notes';

export function NotifyMenu({scope, id, kind, what, compact}: {scope: 'collections' | 'folders'; id: string; kind: string; what: string; compact?: boolean}) {
  let {data} = useNotifySettings();
  if (!data) {
    return null;
  }
  let own = data[scope][id] as Level | undefined;
  let usual = data.kinds[kind] as Level;
  let current = own ?? 'default';
  let label = own ? LEVEL_LABEL[own] : `As usual (${LEVEL_LABEL[usual].toLowerCase()})`;
  return (
    <MenuTrigger>
      <ActionButton isQuiet aria-label={`Notifications for ${what}: ${label}`}>
        <Bell />{!compact && <Text>{own ? LEVEL_LABEL[own] : 'Notifications'}</Text>}
      </ActionButton>
      <Menu selectionMode="single" selectedKeys={[current]} onAction={async k => {
        try {
          await saveSettings({[scope]: {[id]: k === 'default' ? null : k}});
          ToastQueue.positive(k === 'default' ? `${what}: notifications as usual` : `${what}: ${LEVEL_LABEL[k as Level].toLowerCase()}`, {timeout: 3000});
        } catch (e: any) {
          ToastQueue.negative(e.message);
        }
      }}>
        <MenuItem id="default" textValue="As usual"><Text slot="label">As usual</Text><Text slot="description">{LEVEL_LABEL[usual]}, as in Settings › Notifications</Text></MenuItem>
        {LEVELS.map(l => <MenuItem key={l} id={l} textValue={LEVEL_LABEL[l]}><Text slot="label">{LEVEL_LABEL[l]}</Text></MenuItem>)}
      </Menu>
    </MenuTrigger>
  );
}
