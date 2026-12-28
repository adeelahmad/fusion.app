// The name review (ADR-096) on a page: fix one name (not a name, or its type) in two clicks, with Undo instead of a
// confirm; and "Clean up names", which shows what the review decided (each undoable), its two switches (on its own;
// with AI) and runs it now.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Popover} from '@react-spectrum/s2/Popover';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import More from '@react-spectrum/s2/icons/More';
import {post, put, useApi} from '../api';
import {followJob} from '../jobs';
import {TYPE_ONE} from '../graph/look';

/** The types a name can be set to, in the order the menu shows them. */
export const FIX_TYPES = ['Person', 'Location', 'Organization', 'Project', 'Event', 'Product', 'Concept'];

const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Fix one name of the graph: "Not a name" (hidden, never found again) or its type; both undoable. */
export async function fixName(eid: number, name: string, change: {not_a_name: true} | {type: string; was: string}, done: () => void) {
  try {
    if ('not_a_name' in change) {
      let r = await post<{key: string}>(`/api/graph/entities/${eid}/fix`, {not_a_name: true});
      done();
      ToastQueue.neutral(`${name} is hidden and won’t be picked out again`, {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post('/api/graph/review/undo', {key: r.key}).then(done, e => ToastQueue.negative(msg(e)))
      });
    } else {
      await post(`/api/graph/entities/${eid}/fix`, {type: change.type});
      done();
      ToastQueue.neutral(`${name} is now ${a(TYPE_ONE[change.type] || change.type)}`, {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post(`/api/graph/entities/${eid}/fix`, {type: change.was}).then(done, e => ToastQueue.negative(msg(e)))
      });
    }
  } catch (e) {
    ToastQueue.negative(msg(e));
  }
}

function a(word: string) {
  return `${/^[AEIOU]/.test(word) ? 'an' : 'a'} ${word.toLowerCase()}`;
}

/** A small ⋯ menu beside a name: Not a person/place…, or It's a … */
export function NameFix({eid, name, type, onDone, label}: {eid: number; name: string; type: string; onDone: () => void; label?: string}) {
  let one = (TYPE_ONE[type] || 'name').toLowerCase();
  return (
    <MenuTrigger>
      <ActionButton size="XS" isQuiet aria-label={label || `Fix ${name}`} UNSAFE_className="th-fix"><More /></ActionButton>
      <Menu aria-label={`Fix ${name}`} onAction={k => {
        let key = String(k);
        if (key === 'not') {
          fixName(eid, name, {not_a_name: true}, onDone);
        } else {
          fixName(eid, name, {type: key, was: type}, onDone);
        }
      }}>
        <MenuItem id="not" textValue={`Not a ${one}`}><Text>{`Not a ${one}: hide it`}</Text></MenuItem>
        {FIX_TYPES.filter(t => t !== type).map(t => (
          <MenuItem key={t} id={t} textValue={`It's ${a(TYPE_ONE[t])}`}><Text>{`It’s ${a(TYPE_ONE[t])}`}</Text></MenuItem>
        ))}
      </Menu>
    </MenuTrigger>
  );
}

interface Review {
  pending: number; dropped: number; kept: number; merged: number; auto: boolean; ai: boolean; small_model?: boolean;
  recent: {key: string; name: string; keep: number; type: string | null; same_as: number | null; by: string; why: string; into_name: string | null}[];
}

/** "Clean up names": what the review did and does, run now. */
export function CleanUpNames({onDone}: {onDone: () => void}) {
  let res = useApi<Review>('/api/graph/review');
  let [busy, setBusy] = useState('');
  let r = res.data;
  let run = async () => {
    setBusy('Starting…');
    try {
      let {job} = await post<{job: string}>('/api/graph/review', {ai: true});
      let j = await followJob(job, ev => {
        if (ev.type === 'progress' || ev.asked != null) {
          setBusy(`Checked ${ev.asked ?? 0} names…`);
        }
      });
      if (j.status === 'failed') {
        ToastQueue.negative(String(j.error || 'The clean-up stopped'));
      } else {
        let t = (j.result || {}) as Record<string, number>;
        let hidden = (t.words || 0) + (t.dropped || 0);
        ToastQueue.positive(`Hid ${hidden} words that aren’t names, fixed ${(t.retyped || 0) + (t.renamed || 0)}, merged ${(t.merged || 0) + (t.same || 0)}`, {timeout: 6000});
      }
    } catch (e) {
      ToastQueue.negative(msg(e));
    } finally {
      setBusy('');
      res.reload();
      onDone();
    }
  };
  let setOpt = (k: 'auto' | 'ai', v: boolean) => put('/api/graph/review', {[k]: v}).then(res.reload, e => ToastQueue.negative(msg(e)));
  return (
    <DialogTrigger>
      <ActionButton isQuiet aria-label="Clean up names">
        <Text>{r?.pending ? `Clean up names (${r.pending})` : 'Clean up names'}</Text>
      </ActionButton>
      <Popover placement="bottom end">
        <div className="th-review" role="region" aria-label="Clean up names">
          <b>Clean up names</b>
          <p className="th-muted">
            Everyday words that speech-to-text wrote with a capital (Hoon, Kaha, Ghar) are hidden for free. Then the AI model in
            Settings › Models checks the rest in batches, once per name: is it a name, what type, is it someone you know. Same
            names are merged into one.
          </p>
          {r?.small_model && r.ai && (
            <p>
              Fusion’s own model is too small to tell names from words, so it isn’t asked. Choose a larger model in Settings › Models to
              check the rest.
            </p>
          )}
          {r && (
            <p>{`${r.pending} waiting · ${r.dropped} hidden · ${r.kept} checked · ${r.merged} merged`}</p>
          )}
          <Switch isSelected={r?.auto ?? true} onChange={v => setOpt('auto', v)}>Clean up on its own as recordings come in</Switch>
          <Switch isSelected={r?.ai ?? true} onChange={v => setOpt('ai', v)}>Use AI (only when Settings › Models has a model)</Switch>
          <Button variant="accent" onPress={run} isPending={!!busy}>{busy || 'Clean up now'}</Button>
          {!!r?.recent.length && (
            <ul className="th-reviewlist" aria-label="What it decided">
              {r.recent.map(x => (
                <li key={x.key}>
                  <span>
                    <b>{x.name}</b>
                    <span className="th-muted">
                      {x.keep
                        ? x.into_name ? ` → ${x.into_name}` : ` · ${TYPE_ONE[x.type || ''] || x.type || 'kept'}`
                        : ` · hidden: ${x.why}`}
                      {` (${x.by})`}
                    </span>
                  </span>
                  {!x.keep && (
                    <ActionButton size="XS" isQuiet onPress={() => post('/api/graph/review/undo', {key: x.key}).then(() => {
                      res.reload();
                      onDone();
                    }, e => ToastQueue.negative(msg(e)))}>Undo</ActionButton>
                  )}
                </li>
              ))}
            </ul>
          )}
        </div>
      </Popover>
    </DialogTrigger>
  );
}
