// The versions of a page of notes: one is kept as you write (at most one every ten minutes), each can be read, and put
// back. Putting one back keeps how the page was first.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {ago, dateTime, plural} from '../format';
import {failed, type Version} from './model';

export function NoteHistory({target}: {target: string}) {
  let list = useApi<{versions: Version[]}>(`/api/pages/${target}/versions`);
  let [picked, setPicked] = useState<number | null>(null);
  let [busy, setBusy] = useState(false);
  let versions = list.data?.versions || [];
  let at = picked ?? versions[0]?.id ?? null;
  let one = useApi<{at: number; title: string; markdown: string}>(at == null ? null : `/api/pages/${target}/versions/${at}`);
  return (
    <Dialog size="XL">
      {({close}) => (
        <>
          <Heading slot="title">Version history</Heading>
          <Content>
            <ErrorNote error={list.error || one.error} onRetry={list.reload} />
            {!list.data && !list.error && <Loading />}
            {list.data && !versions.length && <p>No earlier version yet. Fusion keeps one as you write, at most every ten minutes.</p>}
            {!!versions.length && (
              <div className="fu-noteversions">
                <ul aria-label="Versions">
                  {versions.map(v => (
                    <li key={v.id}><button type="button" aria-pressed={v.id === at} onClick={() => setPicked(v.id)} title={dateTime(v.at)}><b>{ago(v.at)}</b><span>{plural(v.words, 'word')}</span></button></li>
                  ))}
                </ul>
                <article aria-label="This version" aria-busy={one.loading} tabIndex={0}>
                  <h3>{one.data?.title}</h3>
                  <pre>{one.data?.markdown || (one.data ? 'Nothing was written yet.' : '')}</pre>
                </article>
              </div>
            )}
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
            {versions.length ? <Button variant="accent" isPending={busy} isDisabled={at == null} onPress={async () => {
              setBusy(true);
              try {
                await post(`/api/pages/${target}/versions/${at}/restore`);
                ToastQueue.positive('Put back. How it was a moment ago is in the history too.', {timeout: 5000});
                close();
              } catch (e) {
                failed(e);
              } finally {
                setBusy(false);
              }
            }}>Put this version back</Button> : null}
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
