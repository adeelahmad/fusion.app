// How search answers (ADR-141): when AI writes an answer over the results and which model, and results from the web by
// a SearXNG server. Saved with Ask's settings (ask.json; the password with the other keys, never shown back).
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, useApi} from '../api';
import {AskOptions, saveAskSettings} from '../ask';
import {ErrorNote} from './Page';

export const SEARCH_ID = 'search-answers';

export function SearchSettings() {
  let data = useApi<any>('/api/ask/settings');
  let opts = useApi<AskOptions>('/api/ask/options');
  let [s, setS] = useState<any>(null);
  let [password, setPassword] = useState('');
  let [busy, setBusy] = useState('');
  let [error, setError] = useState('');
  let [tried, setTried] = useState('');
  useEffect(() => {
    if (data.data) {
      setS(JSON.parse(JSON.stringify(data.data.settings)));
    }
  }, [data.data]);
  let search = {answers: 'questions', web: false, model: null, ...(s?.search || {})};
  let searxng = {url: '', user: '', ...(s?.web?.searxng || {})};
  let endpoints: any[] = [{id: 'main', label: `Settings › Models${opts.data ? ` (${opts.data.ai.provider} ${opts.data.ai.model})` : ''}`}, ...(s?.models?.endpoints || [])];
  let save = async () => {
    setBusy('save');
    setError('');
    setTried('');
    try {
      await saveAskSettings({settings: {...s, search}, secrets: password ? {searxng_password: password} : {}} as any);
      setPassword('');
      data.reload();
      ToastQueue.positive('Search settings saved', {timeout: 3000});
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy('');
    }
  };
  let test = async () => {
    setBusy('test');
    setError('');
    try {
      let r = await get<{state: string; message: string; results: any[]}>('/api/search/web?q=weather');
      setTried(r.message || (r.results.length ? `It works: ${r.results.length} results came back.` : 'It answered, with no results.'));
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy('');
    }
  };
  let row = style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'});
  return (
    <section id={SEARCH_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">Search answers and the web</h2>
        <span className="fu-muted">What the search results show besides your files.</span>
      </div>
      <ErrorNote error={error || data.error} />
      {s && (
        <>
          <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'start'})}>
            <Picker label="AI answers" value={search.answers} onChange={k => setS({...s, search: {...search, answers: String(k)}})} styles={style({width: 260})}>
              <PickerItem id="questions">When you ask a question</PickerItem>
              <PickerItem id="always">For every search</PickerItem>
              <PickerItem id="off">Never</PickerItem>
            </Picker>
            <Picker label="Written by" value={search.model?.endpoint || 'auto'} onChange={k => setS({...s, search: {...search, model: k === 'auto' ? null : {endpoint: String(k), model: ''}}})} styles={style({width: 320})}
              description={search.model ? 'Parts of the files found go to this model.' : 'Nothing leaves this computer or your network.'}>
              {[{id: 'auto', label: 'A model on this computer'}, ...endpoints].map(e => <PickerItem key={e.id} id={e.id}>{e.label || e.id}</PickerItem>)}
            </Picker>
          </div>
          <Switch isSelected={!!search.web} onChange={v => setS({...s, search: {...search, web: v}})}>Show results from the web too</Switch>
          <span className="fu-muted">They come from a SearXNG server, at an address you give. Only the words you type are sent, never people, folders, tags or collections. Whoever runs the server can see the words. It has to allow json under search: formats: in its settings.yml.</span>
          <div className={row}>
            <TextField label="SearXNG address" value={searxng.url} onChange={v => setS({...s, web: {...s.web, searxng: {...searxng, url: v}}})} placeholder="https://search.example.com" styles={style({width: 320})} />
            <TextField label="User name (if it asks)" value={searxng.user} onChange={v => setS({...s, web: {...s.web, searxng: {...searxng, user: v}}})} autoComplete="off" styles={style({width: 200})} />
            <TextField label="Password" type="password" value={password} onChange={setPassword} autoComplete="new-password"
              placeholder={data.data?.secrets?.searxng_password ? 'saved (type to change)' : ''} styles={style({width: 200})} />
          </div>
          <div className={row}>
            <Button variant="accent" onPress={save} isPending={busy === 'save'}>Save search settings</Button>
            {data.data?.settings?.search?.web && searxng.url && <Button variant="secondary" onPress={test} isPending={busy === 'test'}>Try it</Button>}
            {tried && <span role="status" className="fu-muted">{tried}</span>}
          </div>
        </>
      )}
    </section>
  );
}
