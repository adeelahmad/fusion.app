// Settings › Notifications › Important email (ADR-199): what counts, the senders and words of your own, and the last
// ones with why, each of which can be put right.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Switch} from '@react-spectrum/s2/Switch';
import {Tag, TagGroup} from '@react-spectrum/s2/TagGroup';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {put, useApi} from '../api';
import {Section} from '../components/Page';
import {dateTime} from '../format';
import {navigate} from '../router';

type Rule = 'people' | 'replies' | 'asks' | 'alerts';
type List = 'always' | 'never' | 'words';
interface Mail {
  id: number;
  subject: string | null;
  from: {address: string | null; name: string | null};
  dated: number | null;
  important_why: string[] | null;
}
interface View {
  settings: Record<Rule, boolean> & Record<List, string[]>;
  week: {important: number; all: number};
  last: Mail[];
}

const RULES: [Rule, string, string][] = [
  ['people', 'From someone you know', 'A person in Fusion, or someone you’ve written to.'],
  ['replies', 'An answer to you', 'In a conversation you wrote in.'],
  ['asks', 'Something is asked of you', 'By someone you know, or by a stranger with a day within a month (in English).'],
  ['alerts', 'A warning', 'A payment that failed, a new sign-in, a trip that changed, something about to stop. Only from a sender who wrote before and whose address checks out (in English).']
];
const LISTS: [List, string, string, string][] = [
  ['always', 'Always', 'Address, domain or name', 'Everything from them, newsletters too.'],
  ['never', 'Never', 'Address, domain or name', 'Whatever it says.'],
  ['words', 'Words to look out for', 'For example, boiler', 'In any email; in a newsletter, only in its subject.']
];
const small = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});

function Entries({name, label, hint, help, items, onChange}: {
  name: List; label: string; hint: string; help: string; items: string[]; onChange: (l: string[]) => void
}) {
  let [text, setText] = useState('');
  let add = () => {
    let t = text.trim();
    if (t) {
      onChange([...items, t]);
      setText('');
    }
  };
  return (
    <div className="fu-mailentries">
      <form onSubmit={e => { e.preventDefault(); add(); }} className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
        <TextField label={label} placeholder={hint} value={text} onChange={setText} name={name} styles={style({flexGrow: 1})} />
        <Button type="submit" variant="secondary" isDisabled={!text.trim()} aria-label={`Add to ${label}`}>Add</Button>
      </form>
      {items.length > 0 ? (
        <TagGroup aria-label={label} onRemove={keys => onChange(items.filter(i => !keys.has(i)))}>
          {items.map(i => <Tag key={i} id={i}>{i}</Tag>)}
        </TagGroup>
      ) : <span className={small}>{help}</span>}
    </div>
  );
}

export function ImportantMail() {
  let data = useApi<View>('/api/mail/important');
  let [changed, setChanged] = useState<View | null>(null);
  let v = changed || data.data;
  if (!v) {
    return data.error ? <Section title="Important email"><p className={small}>{data.error.message}</p></Section> : null;
  }
  let save = async (change: Partial<View['settings']>) => {
    try {
      setChanged(await put<View>('/api/mail/important', change));
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let notThis = async (m: Mail, sender: boolean) => {
    try {
      await put(`/api/mail/inbox/${m.id}/important`, {important: false, sender});
      setChanged(null);
      data.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <Section title="Important email" flush
      description="What tells you, and what’s marked in your Inbox. Decided on this computer by these rules, never by an AI. Newsletters, automatic mail, mail to many and copies are left alone.">
      <div className="fu-importantmail">
        <ul className="fu-notekinds" aria-label="What counts as important">
          {RULES.map(([k, label, help]) => (
            <li key={k}>
              <div>
                <span className={style({font: 'ui', fontWeight: 'bold'})}>{label}</span>
                <span className={small}>{help}</span>
              </div>
              <Switch aria-label={label} isSelected={v.settings[k]} onChange={on => save({[k]: on})} />
            </li>
          ))}
        </ul>
        <div className="fu-maillists">
          {LISTS.map(([k, label, hint, help]) => (
            <Entries key={k} name={k} label={label} hint={hint} help={help} items={v.settings[k]} onChange={l => save({[k]: l})} />
          ))}
        </div>
        {v.last.length > 0 ? (
          <div>
            <h3 className={style({font: 'title-sm', margin: 0, paddingX: 20})}>{`The last ones: ${v.week.important} of ${v.week.all} this week`}</h3>
            <ul className="fu-notekinds" aria-label="The last important email">
              {v.last.map(m => {
                let who = m.from.name || m.from.address || 'Unknown sender';
                return (
                  <li key={m.id}>
                    <div>
                      <a href={`/inbox?id=${m.id}`} className="fu-maillink" onClick={e => {
                        if (!e.metaKey && !e.ctrlKey) {
                          e.preventDefault();
                          navigate(`/inbox?id=${m.id}`);
                        }
                      }}>{`${who}: ${m.subject || '(no subject)'}`}</a>
                      <span className={small}>{`${(m.important_why || []).join('. ')}${m.dated ? ` · ${dateTime(m.dated)}` : ''}`}</span>
                    </div>
                    <MenuTrigger>
                      <ActionButton styles={style({flexShrink: 0})} aria-label={`Not important: ${m.subject || who}`}>Not important</ActionButton>
                      <Menu onAction={k => notThis(m, k === 'sender')}>
                        <MenuItem id="this">Just this one</MenuItem>
                        <MenuItem id="sender">{`Never from ${m.from.address || who}`}</MenuItem>
                      </Menu>
                    </MenuTrigger>
                  </li>
                );
              })}
            </ul>
          </div>
        ) : <p className={small} style={{padding: '0 20px 16px'}}>None yet. Email you’re told of shows here, with why.</p>}
      </div>
    </Section>
  );
}
