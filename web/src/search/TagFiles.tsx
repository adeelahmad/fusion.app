// Tag the files picked (one, or everything a search found), or take tags off them, with Undo.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, qs, useApi} from '../api';
import {ErrorNote} from '../components/Page';
import {plural} from '../format';

const words = (t: string) => t.split(',').map(x => x.trim()).filter(Boolean);

export function TagFiles({refs, title, onDone}: {refs: () => Promise<string[]>; title: string; onDone?: () => void}) {
  let [text, setText] = useState('');
  let [busy, setBusy] = useState<'add' | 'remove' | null>(null);
  let [error, setError] = useState('');
  let last = text.split(',').pop()!.trim();
  let known = useApi<{tags: {tag: string; resources: number}[]}>(`/api/tags${qs({q: last, limit: 12})}`);
  let tags = words(text);
  let shown = (known.data?.tags || []).filter(t => !tags.includes(t.tag));
  return (
    <Dialog size="S">
      {({close}) => {
        let run = async (how: 'add' | 'remove') => {
          setBusy(how);
          setError('');
          try {
            let files = await refs();
            let r = await post<{changed: string[]}>('/api/tags/files', {files, [how]: tags});
            let back = how === 'add' ? 'remove' : 'add';
            if (r.changed.length) {
              ToastQueue.positive(`${how === 'add' ? 'Tagged' : 'Tag taken off'} ${plural(r.changed.length, 'file')}`, {
                timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
                onAction: () => post('/api/tags/files', {files: r.changed, [back]: tags}).then(() => onDone?.(), (e: any) => ToastQueue.negative(e.message))
              });
            } else {
              ToastQueue.info(how === 'add' ? 'They all had that tag already' : 'None of them had that tag', {timeout: 4000});
            }
            onDone?.();
            close();
          } catch (e: any) {
            setError(e.message);
          } finally {
            setBusy(null);
          }
        };
        return (
          <>
            <Heading slot="title">Tag files</Heading>
            <Content>
              <p style={{marginTop: 0}}>{title}</p>
              <form onSubmit={e => {
                e.preventDefault();
                if (tags.length) {
                  void run('add');
                }
              }}>
                <TextField label="Tags" value={text} onChange={setText} autoFocus description="Several with commas between them." />
              </form>
              {shown.length > 0 && (
                <div role="group" aria-label="Tags you use" style={{display: 'flex', flexWrap: 'wrap', gap: 6, marginTop: 12}}>
                  {shown.map(t => <button key={t.tag} type="button" className="fu-tag" onClick={() => setText([...text.split(',').slice(0, -1).map(x => x.trim()).filter(Boolean), t.tag].join(', ') + ', ')}>{t.tag}</button>)}
                </div>
              )}
              <ErrorNote error={error} />
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="secondary" isDisabled={!tags.length || !!busy} isPending={busy === 'remove'} onPress={() => run('remove')}>Take off</Button>
              <Button variant="accent" isDisabled={!tags.length || !!busy} isPending={busy === 'add'} onPress={() => run('add')}>Add</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}
