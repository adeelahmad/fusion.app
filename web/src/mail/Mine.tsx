// The person's own way with their email (ADR-204): rules for what comes, templates and the searches kept beside the
// folders, in one window.
import {useState} from 'react';
import {Button, ButtonGroup, Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, put, useApi} from '../api';
import {plural} from '../format';
import {Loading} from '../components/Page';
import {runInBackground} from '../jobs';
import {about, does, oops, Own, Rule, Search, Template} from './model';
import {RuleForm} from './RuleForm';
import {Tap} from './bits';

const NEW: Rule = {name: '', q: '', read: false, star: false, put: '', folder: '', on: true};

export function Mine({begin, folders, onClose, onChange}: {begin?: Partial<Rule>; folders: string[]; onClose: () => void; onChange: () => void}) {
  let res = useApi<Own>('/api/mail/own');
  let [rule, setRule] = useState<Rule | null>(begin ? {...NEW, ...begin} : null);
  let [letter, setLetter] = useState<Template | null>(null);
  let [renaming, setRenaming] = useState<Search | null>(null);
  let own = res.data;
  let save = async (what: Partial<Own>) => {
    try {
      res.setData(await put<Own>('/api/mail/own', what));
      onChange();
      return true;
    } catch (e) {
      oops(e);
      return false;
    }
  };
  let changed = <T extends {id?: number}>(list: T[], x: T) => (x.id ? list.map(y => (y.id === x.id ? x : y)) : [...list, x]);
  // a search is done at once; a model reads each email, so that goes on in the background
  let ran = (r: Rule, v: Started) => {
    if (!v.job) {
      said(v as Ran, onChange);
      return;
    }
    runInBackground({
      title: `Going through your inbox for “${r.name || r.ask || about(r)}”`,
      request: async () => ({job: v.job!}),
      done: job => ({text: outcome(job.result), ...(job.result?.done ? {action: {label: 'Undo', run: () => { post('/api/mail/act', {undo: job.result.undo}).then(onChange, oops); }}} : {})}),
      onEnd: () => {
        onChange();
        res.reload();
      }
    });
  };
  let run = async (r: Rule) => {
    try {
      ran(r, await post<Started>(`/api/mail/rules/${r.id}/run`));
    } catch (e) {
      oops(e);
    }
  };
  return (
    <DialogContainer onDismiss={onClose}>
      <Dialog size="L">
        {({close}) => (
          <>
            <Heading slot="title">Rules and templates</Heading>
            <Content>
              {!own ? <Loading label="Opening them" /> : (
                <div className="fu-mailmine">
                  <section aria-labelledby="fu-mine-rules">
                    <h3 id="fu-mine-rules">Rules</h3>
                    <p>What Fusion does with new email as it comes. No rule sends or forwards anything.</p>
                    {own.rules.length > 0 && (
                      <ul>
                        {own.rules.map(r => (
                          <li key={r.id} data-off={!r.on || undefined}>
                            <label className="fu-mailpick" title={r.on ? 'On' : 'Off'}><input type="checkbox" checked={r.on} aria-label={`${r.name || about(r)}: on`} onChange={() => save({rules: changed(own!.rules, {...r, on: !r.on})})} /></label>
                            <div><b>{r.name || about(r)}</b><small>{r.name ? `${about(r)}: ${does(r).toLowerCase()}` : does(r)}</small>{own!.trouble?.[r.id!] && <small data-bad>It couldn’t be asked last time, so the email stayed in your inbox: {own!.trouble[r.id!]}</small>}</div>
                            <Tap icon="play" label={`Do it to what’s in your inbox now: ${r.name || about(r)}`} onPress={() => run(r)} />
                            <Tap icon="pen" label={`Change the rule ${r.name || about(r)}`} onPress={() => setRule(r)} />
                            <Tap icon="bin" label={`Delete the rule ${r.name || about(r)}`} onPress={() => del(`/api/mail/rules/${r.id}`).then(res.reload, oops)} />
                          </li>
                        ))}
                      </ul>
                    )}
                    {!rule && <button type="button" className="fu-btn fu-sm" onClick={() => setRule(NEW)}>Add a rule</button>}
                  </section>
                  {rule && <RuleForm key={rule.id || 'new'} rule={rule} folders={folders} onCancel={() => setRule(null)} onSave={async (r, now) => {
                    try {
                      if (r.id) {
                        if (await save({rules: changed(own!.rules, r)})) {
                          setRule(null);
                          if (now) {
                            await run(r);
                          }
                        }
                        return;
                      }
                      let v = await post<{rule: Rule; ran?: Ran; job?: string}>('/api/mail/rules', {...r, now});
                      setRule(null);
                      res.reload();
                      if (v.ran || v.job) {
                        ran(v.rule, v.ran || {job: v.job});
                      } else {
                        ToastQueue.neutral('It’s done to new email from now on.', {timeout: 3000});
                      }
                    } catch (e) {
                      oops(e);
                    }
                  }} />}

                  <section aria-labelledby="fu-mine-letters">
                    <h3 id="fu-mine-letters">Templates</h3>
                    <p>Letters to begin from. Pick one with the note button as you write; {'{name}'} becomes who it’s to.</p>
                    {own.templates.length > 0 && (
                      <ul>
                        {own.templates.map(t => (
                          <li key={t.id}>
                            <div><b>{t.name}</b>{t.subject && <small>{t.subject}</small>}</div>
                            <Tap icon="pen" label={`Change the template ${t.name}`} onPress={() => setLetter(t)} />
                            <Tap icon="bin" label={`Delete the template ${t.name}`} onPress={() => save({templates: own!.templates.filter(x => x.id !== t.id)})} />
                          </li>
                        ))}
                      </ul>
                    )}
                    {!letter && <button type="button" className="fu-btn fu-sm" onClick={() => setLetter({name: '', subject: '', html: ''})}>Add a template</button>}
                  </section>
                  {letter && <LetterForm key={letter.id || 'new'} letter={letter} onCancel={() => setLetter(null)} onSave={async t => { if (await save({templates: changed(own!.templates, t)})) { setLetter(null); } }} />}

                  {own.searches.length > 0 && (
                    <section aria-labelledby="fu-mine-searches">
                      <h3 id="fu-mine-searches">Searches</h3>
                      <ul>
                        {own.searches.map(s => (
                          <li key={s.id}>
                            <div>{renaming?.id === s.id
                              ? <form onSubmit={async e => { e.preventDefault(); if (await save({searches: changed(own!.searches, renaming!)})) { setRenaming(null); } }}><input aria-label="The search’s name" autoFocus value={renaming!.name} onChange={e => setRenaming({...renaming!, name: e.target.value})} /></form>
                              : <><b>{s.name}</b>{s.name !== s.q && <small>{s.q}</small>}</>}</div>
                            <Tap icon={renaming?.id === s.id ? 'check' : 'pen'} label={renaming?.id === s.id ? 'Save the name' : `Rename the search ${s.name}`} onPress={async () => {
                              if (renaming?.id !== s.id) {
                                setRenaming(s);
                              } else if (await save({searches: changed(own!.searches, renaming!)})) {
                                setRenaming(null);
                              }
                            }} />
                            <Tap icon="bin" label={`Delete the search ${s.name}`} onPress={() => save({searches: own!.searches.filter(x => x.id !== s.id)})} />
                          </li>
                        ))}
                      </ul>
                    </section>
                  )}
                </div>
              )}
            </Content>
            <ButtonGroup><Button variant="secondary" onPress={close}>Done</Button></ButtonGroup>
          </>
        )}
      </Dialog>
    </DialogContainer>
  );
}

interface Ran {done: number; undo: unknown}
type Started = Partial<Ran> & {job?: string};
const outcome = (r: Ran) => (r?.done ? `Done to ${plural(r.done, 'email')} in your inbox, and to new ones from now on` : 'Nothing in your inbox matches. It’s done to new email from now on.');
function said(r: Ran, onChange: () => void) {
  onChange();
  ToastQueue.neutral(outcome(r), {
    timeout: 6000,
    ...(r.done ? {actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => { post('/api/mail/act', {undo: r.undo}).then(onChange, oops); }} : {})
  });
}

/** Its words as lines, for the box; what's written with more than lines (bold, links) stays as it was unless changed. */
function lines(html: string) {
  let x = new DOMParser().parseFromString(html.replace(/<\/(div|p|li|h\d)>|<br\s*\/?>/gi, '$&\n'), 'text/html');
  return (x.body.textContent || '').replace(/\n+$/, '');
}
function written(text: string) {
  let x = document.createElement('div');
  return text.split('\n').map(l => {
    x.textContent = l;
    return `<div>${x.innerHTML || '<br>'}</div>`;
  }).join('');
}

function LetterForm({letter, onSave, onCancel}: {letter: Template; onSave: (t: Template) => Promise<void>; onCancel: () => void}) {
  let [t, setT] = useState(letter);
  let [first] = useState(() => lines(letter.html));
  let [words, setWords] = useState(first);
  return (
    <form className="fu-mailform" onSubmit={e => {
      e.preventDefault();
      onSave({...t, html: words === first ? letter.html : written(words)});
    }}>
      <label>Name<input value={t.name} autoFocus required maxLength={120} autoComplete="off" onChange={e => setT({...t, name: e.target.value})} /></label>
      <label>Subject<input value={t.subject} maxLength={500} autoComplete="off" onChange={e => setT({...t, subject: e.target.value})} /></label>
      <label>What it says<textarea rows={7} required value={words} onChange={e => setWords(e.target.value)} /></label>
      <div>
        <button type="submit" className="fu-btn fu-primary fu-sm" disabled={!t.name.trim() || !words.trim()}>Save the template</button>
        <button type="button" className="fu-btn fu-sm" onClick={onCancel}>Cancel</button>
      </div>
    </form>
  );
}
