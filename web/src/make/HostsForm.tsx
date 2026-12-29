// Who talks in an episode: one to four hosts, each a name and a voice. Kept in this browser for the next one.
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextField} from '@react-spectrum/s2/TextField';
import {language} from '../format';
import {Act} from '../place/parts';

export interface Host {id: number; name: string; voice: string}
interface Voice {id: string; name: string; language: string}
const KEPT = 'fusion.hosts';
const NAMES = ['Sam', 'Alex', 'Maya', 'Leo'];
const MOST = 4;
/** No voice picked: one that speaks the language, unlike the other hosts'. */
export const AUTO = 'auto';
let last = 0;
const host = (name: string, voice = AUTO): Host => ({id: ++last, name, voice});

export function keptHosts(): Host[] {
  try {
    let l = JSON.parse(localStorage.getItem(KEPT) || '[]');
    if (Array.isArray(l) && l.length) {
      return l.slice(0, MOST).map(h => host(String(h.name || ''), String(h.voice || AUTO)));
    }
  } catch {
    // (nothing kept that can be read)
  }
  return [host(NAMES[0]), host(NAMES[1])];
}

export function keepHosts(hosts: Host[]) {
  try {
    localStorage.setItem(KEPT, JSON.stringify(hosts.map(({name, voice}) => ({name, voice}))));
  } catch {
    // (a full or closed store: they stay on the page)
  }
}

export const hostsAsk = (hosts: Host[]) => hosts.map(h => ({name: h.name.trim(), voice: h.voice === AUTO ? '' : h.voice}));

export function VoicePicker({label, voice, set, voices, auto = true}: {label: string; voice: string; set: (v: string) => void; voices: Voice[]; auto?: boolean}) {
  let items = [...(auto ? [{id: AUTO, name: 'Picked for the language', language: 'mul'}] : []), ...voices];
  return (
    <Picker label={label} value={voice} onChange={k => set(String(k))}>
      {items.map(v => <PickerItem key={v.id} id={v.id} textValue={v.name}>{v.language === 'mul' ? v.name : `${v.name}, ${language(v.language)}`}</PickerItem>)}
    </Picker>
  );
}

export function HostsForm({hosts, set, voices}: {hosts: Host[]; set: (h: Host[]) => void; voices: Voice[]}) {
  let change = (id: number, v: Partial<Host>) => set(hosts.map(h => (h.id === id ? {...h, ...v} : h)));
  return (
    <fieldset className="fu-makehosts">
      <legend>Hosts</legend>
      {hosts.map((h, i) => (
        <div key={h.id} className="fu-makerow">
          <TextField label={`Host ${i + 1}`} value={h.name} maxLength={24} onChange={name => change(h.id, {name})} />
          <VoicePicker label="Voice" voice={h.voice} set={voice => change(h.id, {voice})} voices={voices} />
          {hosts.length > 1 && <Act icon="close" onPress={() => set(hosts.filter(x => x.id !== h.id))}>{`Take out ${h.name || `host ${i + 1}`}`}</Act>}
        </div>
      ))}
      {hosts.length < MOST && (
        <div><Act onPress={() => set([...hosts, host(NAMES.find(n => !hosts.some(h => h.name === n)) || '')])}>Add a host</Act></div>
      )}
    </fieldset>
  );
}
