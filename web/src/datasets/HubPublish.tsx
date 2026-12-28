// A finished version put on Hugging Face as Parquet with a card. Private unless you say otherwise; the card and what
// goes with it are shown first, because it's your own text that leaves this computer.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, put, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {plural, size} from '../format';

const enc = encodeURIComponent;

interface Preview {card: string; files: {name: string; rows: number; bytes: number}[]; rows: number; masked: number; pictures: number}

export default function HubPublish({slug, version}: {slug: string; version: number}) {
  let hub = useApi<{token_set: boolean; user: string}>('/api/tune/hub');
  let look = useApi<Preview>(`/api/datasets/${enc(slug)}/versions/${version}/card`);
  let [token, setToken] = useState('');
  let [repo, setRepo] = useState('');
  let [open, setOpen] = useState(false);
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  let name = repo || (hub.data?.user ? `${hub.data.user}/${slug}` : '');
  let save = async () => {
    setBusy(true);
    setError('');
    try {
      await put('/api/tune/hub', {token});
      setToken('');
      hub.reload();
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  let p = look.data;
  return (
    <Dialog size="L" isDismissible>
      {({close}) => (
        <>
          <Heading slot="title">Publish to Hugging Face</Heading>
          <Content>
            <div className="fu-dslist">
              {hub.error || look.error || error ? <ErrorNote error={error || look.error || hub.error} /> : null}
              {(hub.loading || look.loading) && !p && <Loading />}
              {p && (
                <span>{`${plural(p.rows, 'row')} go up, ${size(p.files.reduce((a, f) => a + f.bytes, 0))}${p.pictures ? `, ${plural(p.pictures, 'picture')} with them` : ''}. `}
                  {p.masked ? `${plural(p.masked, 'row')} have personal details masked. Anything not masked goes as it is.` : 'None of them has anything masked: names and other personal details go as they are.'}</span>
              )}
              {hub.data && !hub.data.token_set && (
                <form className="fu-exbar" onSubmit={e => { e.preventDefault(); save(); }}>
                  <TextField label="Hugging Face write token" type="password" value={token} onChange={setToken}
                    description="huggingface.co › Settings › Access Tokens. It’s kept on this computer." />
                  <Button type="submit" variant="secondary" isPending={busy} isDisabled={!token.trim()}>Save</Button>
                </form>
              )}
              {hub.data?.token_set && (
                <>
                  <TextField label="Repository" value={name} onChange={setRepo} description="Your account or organisation, a slash, and a name" />
                  <Checkbox isSelected={open} onChange={setOpen}>Anyone can see it</Checkbox>
                </>
              )}
              {p && <details><summary>Its card</summary><pre className="fu-exraw">{name ? p.card.split(`you/${slug}`).join(name) : p.card}</pre></details>}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" slot="close">Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!hub.data?.token_set || !p || !name.includes('/')} onPress={async () => {
              setBusy(true);
              setError('');
              try {
                let r = await post<{repo: string; url: string; private: boolean}>(`/api/datasets/${enc(slug)}/versions/${version}/publish`, {repo: name, private: !open});
                ToastQueue.positive(`Version ${version} is on Hugging Face at ${r.repo}, ${r.private ? 'private' : 'open to anyone'}`,
                  {timeout: 8000, actionLabel: 'Open', onAction: () => window.open(r.url, '_blank', 'noopener')});
                close();
              } catch (e: any) {
                setError(e.message);
              } finally {
                setBusy(false);
              }
            }}><Text>{open ? 'Publish for anyone' : 'Publish privately'}</Text></Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
