// Signing in: the access token `fusion serve` prints (its link signs in by itself), kept as a cookie.
import {useState} from 'react';
import {Form} from '@react-spectrum/s2/Form';
import {TextField} from '@react-spectrum/s2/TextField';
import {Button} from '@react-spectrum/s2/Button';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post} from '../api';
import {FusionMark} from '../ui/FusionMark';

export function LoginPage({note, onSignedIn}: {note?: string; onSignedIn: () => void}) {
  let [token, setToken] = useState('');
  let [error, setError] = useState(note || '');
  let [busy, setBusy] = useState(false);
  return (
    <div className={style({display: 'flex', alignItems: 'center', justifyContent: 'center', minHeight: 'screen', padding: 24, backgroundColor: 'layer-1'})}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 16, width: 'full', maxWidth: 420, backgroundColor: 'base', borderRadius: 'xl', padding: 32, boxShadow: 'elevated'})}>
        <div className={style({display: 'flex', alignItems: 'center', gap: 12})}>
          <FusionMark size={48} />
          <h1 className={style({font: 'title-lg', margin: 0})}>Sign in to Fusion</h1>
        </div>
        <p className={style({font: 'body', margin: 0, color: 'neutral-subdued'})}>
          Open the link <code>fusion serve</code> printed, or paste the access token. It's kept in <code>web.token</code> in Fusion's folder (<code>fusion config</code> shows where).
        </p>
        {error && (
          <InlineAlert variant="negative">
            <Heading>Not signed in</Heading>
            <Content>{error}</Content>
          </InlineAlert>
        )}
        <Form onSubmit={async e => {
          e.preventDefault();
          setBusy(true);
          setError('');
          try {
            await post('/api/login', {token: token.trim()});
            onSignedIn();
          } catch (err: any) {
            setError(err?.status === 401 || err?.status === 403 ? "That token isn't right." : err?.message || 'Sign-in failed');
          } finally {
            setBusy(false);
          }
        }}>
          <TextField label="Access token" type="password" autoFocus value={token} onChange={setToken} isRequired autoComplete="current-password" />
          <Button type="submit" variant="accent" isPending={busy}>Sign in</Button>
        </Form>
      </div>
    </div>
  );
}
