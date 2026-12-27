// The results page's Tools: one menu a tool (time, kind, person, language, length…), each showing what's picked. What
// the choices are comes from the search itself (/api/search/language); names come from the archive as the menu opens.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Popover} from '@react-spectrum/s2/Popover';
import {Text} from '@react-spectrum/s2/Text';
import ChevronDown from '@react-spectrum/s2/icons/ChevronDown';
import {get} from '../api';
import {setParams} from '../router';
import {go} from '../shell/Shell';
import {Language, Suggestion, Tool} from './model';

const ANY: Record<string, string> = {when: 'Any time', type: 'Any kind', person: 'Anyone', lang: 'Any language', length: 'Any length', collection: 'Any collection', tag: 'Any tag', folder: 'Any folder'};

/** What an operator can be here (`person:` gives the people), as the box's suggestions have it. */
export function useValues(complete: string | undefined, on: boolean, typed = ''): string[] | null {
  let [list, setList] = useState<string[] | null>(null);
  useEffect(() => {
    if (!complete || !on) {
      return;
    }
    let ctl = new AbortController();
    get<{suggestions: Suggestion[]}>(`/api/search/complete?q=${encodeURIComponent(complete + typed)}&limit=20`, ctl.signal)
      .then(r => setList(r.suggestions.filter(s => s.kind === 'value').map(s => s.text.slice(complete!.length))), () => setList([]));
    return () => ctl.abort();
  }, [complete, on, typed]);
  return list;
}

function change(p: Record<string, string | null>) {
  setParams({...p, page: null}, {replace: false});
}

function ToolMenu({tool, params}: {tool: Tool; params: URLSearchParams}) {
  let [open, setOpen] = useState(false);
  let names = useValues(tool.complete, open);
  let sets = tool.choices?.some(c => c.set);
  let now = sets
    ? tool.choices!.find(c => c.set && ['min', 'max'].every(k => (c.set![k] || '') === (params.get(k) || '')))?.id || (params.get('min') || params.get('max') ? 'other' : '')
    : params.get(tool.param) || '';
  let label = tool.choices?.find(c => c.id === now)?.label || (now === 'other' ? `${params.get('min') || 0} to ${params.get('max') || 'any'} minutes` : now) || ANY[tool.param] || tool.label;
  let options = tool.choices
    ? tool.choices.filter(c => !c.params).map(c => [c.id, c.label] as [string, string])
    : [['', ANY[tool.param] || `Any ${tool.label.toLowerCase()}`] as [string, string], ...(names || []).map(n => [n, n] as [string, string])];
  return (
    <MenuTrigger isOpen={open} onOpenChange={setOpen}>
      <ActionButton isQuiet UNSAFE_className={'fu-tooldrop' + (now ? ' fu-on' : '')} aria-label={`${tool.label}: ${label}`}><Text>{label}</Text><ChevronDown /></ActionButton>
      <Menu aria-label={tool.label} selectionMode="single" selectedKeys={[now || '_any']} onAction={k => {
        let id = k === '_any' ? '' : String(k);
        if (sets) {
          let set = tool.choices!.find(c => c.id === id)?.set || {};
          change({min: set.min || null, max: set.max || null});
        } else {
          change(tool.param === 'when' ? {when: id || null, from: null, to: null} : {[tool.param]: id || null});
        }
      }}>
        {options.map(([id, text]) => <MenuItem key={id || '_any'} id={id || '_any'} textValue={text}><Text>{text}</Text></MenuItem>)}
        {tool.complete && names && !names.length ? [<MenuItem key="_none" id="_none" isDisabled textValue="None yet"><Text>{`No ${tool.label.toLowerCase()} here yet`}</Text></MenuItem>] : []}
      </Menu>
    </MenuTrigger>
  );
}

/** Between two days (the time tool's Custom range). */
function Between({params}: {params: URLSearchParams}) {
  let [from, setFrom] = useState(params.get('from') || '');
  let [to, setTo] = useState(params.get('to') || '');
  let on = !!(params.get('from') || params.get('to'));
  let [open, setOpen] = useState(false);
  return (
    <DialogTrigger isOpen={open} onOpenChange={setOpen}>
      <ActionButton isQuiet UNSAFE_className={'fu-tooldrop' + (on ? ' fu-on' : '')}>
        <Text>{on ? `${params.get('from') || 'start'} to ${params.get('to') || 'now'}` : 'Dates'}</Text><ChevronDown />
      </ActionButton>
      <Popover placement="bottom start">
        <form className="fu-between" aria-label="Between two dates" onSubmit={e => {
          e.preventDefault();
          change({from: from || null, to: to || null, when: null});
          setOpen(false);
        }}>
          <label>From<input type="date" value={from} onChange={e => setFrom(e.target.value)} /></label>
          <label>To<input type="date" value={to} onChange={e => setTo(e.target.value)} /></label>
          <Button type="submit" variant="accent">Show</Button>
        </form>
      </Popover>
    </DialogTrigger>
  );
}

const ORDER = ['when', 'between', 'type', 'person', 'lang', 'length', 'tag', 'collection', 'folder', 'exact', 'sort'];

export function Tools({language, params, advanced}: {language: Language | null; params: URLSearchParams; advanced: string}) {
  let tools = language?.tools || [];
  return (
    <div className="fu-toolrow" role="group" aria-label="Tools">
      {ORDER.map(id => {
        if (id === 'between') {
          return tools.length ? <Between key={id + (params.get('from') || '') + (params.get('to') || '')} params={params} /> : null;
        }
        let t = tools.find(x => x.param === id);
        // (where it is: in Advanced search, and here once one is picked)
        return t && (!['collection', 'folder'].includes(id) || params.get(id)) ? <ToolMenu key={id} tool={t} params={params} /> : null;
      })}
      <a href={advanced} className="fu-tooladvanced" onClick={e => go(e, advanced)}>Advanced search</a>
    </div>
  );
}
