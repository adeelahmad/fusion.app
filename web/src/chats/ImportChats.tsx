// "Import chats": which app, how its export is had, and the file. It starts by itself once the file is there.
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, Heading} from '@react-spectrum/s2/Dialog';
import {TextField} from '@react-spectrum/s2/TextField';
import {useEffect, useState} from 'react';
import {filesOf, pickFiles} from '../capture/add';
import '../capture/capture.css';
import {dropSent, useSending} from '../capture/sendup';
import {ErrorNote} from '../components/Page';
import {ago, plural, size} from '../format';
import {navigate} from '../router';
import {Brought, bringFiles, bringPath, followBringing, lastBringing, stopBringing, undoBringing, useBringing, useLooking} from './bring';
import './chats.css';

const FROM: {key: string; name: string; link: string; steps: string[]; note?: string}[] = [
  {key: 'chatgpt', name: 'ChatGPT', link: 'https://chatgpt.com/#settings/DataControls', steps: [
    'In ChatGPT, open Settings › Data controls, press Export beside Export data, then Confirm export.',
    'OpenAI writes to you when it’s ready, which can take up to 7 days. The link works for 24 hours.',
    'Give Fusion the zip file as it came.'
  ]},
  {key: 'claude', name: 'Claude', link: 'https://claude.ai/settings/data-privacy-controls', steps: [
    'In Claude on the web or the desktop app, open Settings › Privacy and press Export data.',
    'Anthropic emails you a link when it’s ready. It works for 24 hours, and maybe only once.',
    'Give Fusion the zip file as it came. If there are two, give both.'
  ], note: 'Claude’s export has the words of files you attached, not the files or pictures themselves.'},
  {key: 'gemini', name: 'Gemini', link: 'https://takeout.google.com/settings/takeout/custom/my_activity', steps: [
    'In Google Takeout, press Deselect all, then tick My Activity only. (The one called Gemini has your Gems, not your chats.)',
    'Press All activity data included, then Deselect all, and tick Gemini Apps.',
    'Create the export, and give Fusion the zip file Google sends you.'
  ], note: 'Google often leaves out which chat a question was in. Then Fusion puts questions asked within 30 minutes of each other in one chat.'},
  {key: 'other', name: 'Another app', link: '', steps: [
    'Export your chats as JSON or JSON Lines: from Open WebUI, from another Fusion, or in the messages shape OpenAI’s tools use, or ShareGPT’s.',
    'Give Fusion the file, or a zip of several.'
  ]}
];

function Undo({r}: {r: Brought}) {
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  if (r.undone) {
    return <span className="fu-muted">Undone</span>;
  }
  return !r.added ? null : (
    <>
      <Button variant="secondary" isPending={busy} onPress={async () => {
        setBusy(true);
        setError('');
        try {
          await undoBringing(r.batch);
        } catch (e: any) {
          setError(e.message);
        } finally {
          setBusy(false);
        }
      }}>Undo</Button>
      <ErrorNote error={error} />
    </>
  );
}

function Left({r}: {r: Brought}) {
  return r.left.length ? (
    <>
      <p>{`${plural(r.left.length, 'file')} couldn’t be read:`}</p>
      <ul className="fu-plainlist">{r.left.slice(0, 20).map((x, i) => <li key={i}>{`${x.name}: ${x.why}`}</li>)}</ul>
    </>
  ) : null;
}

export function ImportChatsDialog({from: first = 'chatgpt'}: {from?: string}) {
  let b = useBringing();
  let sending = useSending('chats');
  let [from, setFrom] = useState(first);
  let [over, setOver] = useState(false);
  let [path, setPath] = useState('');
  let [last, setLast] = useState<Brought | null>(null);
  useLooking();
  useEffect(() => {
    lastBringing().then(r => {
      setLast(r.last);
      if (r.job) {
        void followBringing(r.job);
      }
    }).catch(() => {});
  }, []);
  let how = FROM.find(f => f.key === from)!;
  let working = b.state === 'sending' || b.state === 'reading';
  let r = b.state === 'done' ? b.result : null;
  let part = b.total ? Math.min(b.done / b.total, 1) : null;
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Import chats</Heading>
          <Content>
            <div className="fu-bring">
              {r && (
                <div role="status" className="fu-bringdone">
                  <h3>{r.says}</h3>
                  <Left r={r} />
                </div>
              )}
              {b.state === 'reading' && (
                <div className="fu-capwork" role="group" aria-label="Bringing your chats in">
                  <div><b>Bringing your chats in</b><span>{b.text}</span><button type="button" className="fu-link" onClick={() => void stopBringing()}>Stop</button></div>
                  <progress aria-label="Bringing your chats in" max={1} {...(part == null ? {} : {value: part})} />
                </div>
              )}
              {sending.map(s => (
                <div key={s.id} className="fu-capwork" role="group" aria-label={s.file.name}>
                  <div>
                    <b>{s.file.name}</b>
                    <span data-bad={s.state === 'failed' || undefined}>{s.state === 'failed' ? s.error : s.state === 'offline' ? `No connection. It goes on from ${size(s.sent)}.` : `${size(s.sent)} of ${size(s.file.size)}`}</span>
                    {s.state === 'failed' && <button type="button" className="fu-link" onClick={() => {
                      dropSent(s.id);
                      void bringFiles([s.file]);
                    }}>Try again</button>}
                    <button type="button" className="fu-link" onClick={() => dropSent(s.id)}>Leave it out</button>
                  </div>
                  <progress aria-label={s.file.name} max={1} value={s.file.size ? s.sent / s.file.size : 1} />
                </div>
              ))}
              {working && <p className="fu-muted">You can close this and go on with something else.</p>}
              {b.state === 'failed' && <ErrorNote error={b.error} />}
              {!working && !r && (
                <>
                  <div className="fu-bringapps" role="group" aria-label="Which app">
                    {FROM.map(f => <button key={f.key} type="button" className={`fu-btn${from === f.key ? ' fu-on' : ''}`} aria-pressed={from === f.key} onClick={() => setFrom(f.key)}>{f.name}</button>)}
                  </div>
                  <ol className="fu-placesteps">{how.steps.map(s => <li key={s}>{s}</li>)}</ol>
                  {how.link && <p><a href={how.link} target="_blank" rel="noreferrer">{`Open ${how.name === 'Gemini' ? 'Google Takeout' : `${how.name}’s settings`}`}</a></p>}
                  {how.note && <p className="fu-muted">{how.note}</p>}
                  <div className="fu-notesdrop" data-over={over || undefined}
                    onDragOver={e => {
                      e.preventDefault();
                      setOver(true);
                    }}
                    onDragLeave={() => setOver(false)}
                    onDrop={e => {
                      e.preventDefault();
                      setOver(false);
                      void filesOf(e.dataTransfer).then(bringFiles);
                    }}>
                    <Button variant="accent" onPress={() => pickFiles(bringFiles)}>Choose the file</Button>
                    <p className="fu-muted">Or drop it here. If it came in several parts, give them all together. Give Fusion a newer export any time: only what’s new comes.</p>
                  </div>
                  <form className="fu-photopath" onSubmit={e => {
                    e.preventDefault();
                    void bringPath(path.trim());
                  }}>
                    <TextField UNSAFE_style={{flex: '1 1 260px'}} label="Or a file or folder on the computer Fusion runs on" value={path} onChange={setPath} placeholder="~/Downloads/chatgpt-export.zip" />
                    <Button variant="secondary" type="submit" isDisabled={!path.trim()}>Import it</Button>
                  </form>
                  {last && (
                    <div className="fu-bringlast">
                      <p>{`Last time, ${ago(last.at)}: ${last.says}`}</p>
                      <Undo r={last} />
                    </div>
                  )}
                </>
              )}
            </div>
          </Content>
          <ButtonGroup>
            {r && <Undo r={r} />}
            {r?.chat && !r.undone ? <Button variant="accent" onPress={() => {
              close();
              navigate(`/chats/${r!.chat}`);
            }}>Open it</Button> : <Button variant={r ? 'accent' : 'secondary'} onPress={close}>{r ? 'Done' : 'Close'}</Button>}
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
