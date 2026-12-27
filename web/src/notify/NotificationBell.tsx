// The bell in the header: how many notifications are unread, and the list (unread ones bold; one opens what it's
// about and is read; Mark all read, Clear read, the settings).
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Popover} from '@react-spectrum/s2/Popover';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Bell from '@react-spectrum/s2/icons/Bell';
import {ago} from '../format';
import {navigate} from '../router';
import {Line} from '../shell/icons';
import {RailButton} from '../shell/RailButton';
import {useNotes} from './notes';

/** `rail`: the item in a computer's rail (its icon over the word Alerts). */
export function NotificationBell({rail}: {rail?: boolean}) {
  let [open, setOpen] = useState(false);
  let {list, unread, read, dismiss} = useNotes(open);
  let items = list?.items || [];
  return (
    <DialogTrigger isOpen={open} onOpenChange={setOpen}>
      {rail ? (
        <RailButton icon={<Line name="bell" />} count={unread} label={unread ? `Alerts, ${unread} unread` : 'Alerts'}>Alerts</RailButton>
      ) : <ActionButton isQuiet aria-label={unread ? `Notifications, ${unread} unread` : 'Notifications'} UNSAFE_className="fu-bellbtn">
        <Bell />
        {unread > 0 && <span className="fu-bellcount" aria-hidden>{unread > 99 ? '99+' : unread}</span>}
      </ActionButton>}
      <Popover placement={rail ? 'right bottom' : 'bottom end'}>
        <div className="fu-notes" role="region" aria-label="Notifications">
          <div className="fu-noteshead">
            <span className={style({font: 'title-sm'})}>Notifications</span>
            <span className={style({display: 'flex', gap: 4})}>
              {unread > 0 && <ActionButton size="S" isQuiet onPress={() => read('all')}><Text>Mark all read</Text></ActionButton>}
              {items.some(n => n.read) && <ActionButton size="S" isQuiet onPress={() => dismiss('read')}><Text>Clear read</Text></ActionButton>}
            </span>
          </div>
          {list?.quiet && <div className="fu-notesquiet">Quiet hours: no pop-ups till they end.</div>}
          {!items.length ? (
            <div className="fu-notesempty">
              {list ? 'Nothing yet. What Fusion tells you shows here: recordings transcribed or failed, new in your collections, and more.' : 'Loading…'}
            </div>
          ) : (
            <ul className="fu-noteslist">
              {items.map(n => (
                <li key={n.id} data-unread={!n.read || undefined}>
                  <button type="button" className="fu-note" onClick={() => {
                    if (!n.read) {
                      read([n.id]);
                    }
                    if (n.link) {
                      setOpen(false);
                      navigate(n.link);
                    }
                  }}>
                    <span className="fu-notetitle">{n.title}</span>
                    {n.body && <span className="fu-notebody">{n.body}</span>}
                    <span className="fu-notewhen">{ago(n.updated)}</span>
                  </button>
                  <button type="button" className="fu-notex" aria-label={`Clear ${n.title}`} title="Clear" onClick={() => dismiss([n.id])}>×</button>
                </li>
              ))}
            </ul>
          )}
          <div className="fu-notesfoot">
            <button type="button" className="fu-link" onClick={() => {
              setOpen(false);
              navigate('/settings/notifications');
            }}>Notification settings</button>
          </div>
        </div>
      </Popover>
    </DialogTrigger>
  );
}
