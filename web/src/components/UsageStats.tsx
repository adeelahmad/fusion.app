// Anonymous usage statistics (ADR-107): off until the user says yes. The question shows once, on first run, as a
// banner under the header; Settings › Privacy changes the answer later and shows exactly what is sent.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {Link} from '@react-spectrum/s2/Link';
import {Switch} from '@react-spectrum/s2/Switch';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {put, useApi} from '../api';
import {dateTime} from '../format';

export interface UsageStatus {
  choice: boolean | null;
  on: boolean;
  available: boolean;
  forced_off: string | null;
  ask: boolean;
  install_id: string | null;
  last_sent: number | null;
  endpoint: string;
  features: string[];
  preview: unknown;
}

export const PRIVACY_ID = 'privacy';
const DOCS = 'https://fusion.app.adeelahmad.net/docs/usage-stats.html';

const WHAT = 'Once a day: a random install id, Fusion’s version, the system (macOS, Linux or Windows) and processor kind, '
  + 'whether it’s a new install or an update, and how many times each part of the app (flows, search, faces…) was used. '
  + 'Never file names, paths, text, people, faces, voices, settings or anything in your library.';

async function choose(yes: boolean) {
  return put<UsageStatus>('/api/usage-stats', {choice: yes});
}

/** The first-run question, under the header, until it's answered. */
export function UsageConsent() {
  let res = useApi<UsageStatus>('/api/usage-stats');
  let [busy, setBusy] = useState<'' | 'yes' | 'no'>('');
  if (!res.data?.ask) {
    return null;
  }
  let answer = async (yes: boolean) => {
    setBusy(yes ? 'yes' : 'no');
    try {
      res.setData(await choose(yes));
      ToastQueue.info(yes ? 'Thank you. You can turn this off in Settings › Privacy.' : 'Nothing will be sent. You can change this in Settings › Privacy.', {timeout: 5000});
    } catch (e) {
      ToastQueue.negative(`The answer wasn't saved: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy('');
    }
  };
  return (
    <div role="region" aria-label="Usage statistics" className={style({display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap', paddingX: 24, paddingY: 12,
      backgroundColor: 'informative-subtle', font: 'body-sm'})}>
      <span className={style({flexGrow: 1, minWidth: 240})}>
        <strong>Help improve Fusion?</strong> Send anonymous usage statistics. {WHAT} Off unless you say yes. <a href={DOCS} target="_blank" rel="noreferrer">What exactly is sent</a>
      </span>
      <div style={{display: 'flex', gap: 8}}>
        <Button variant="accent" size="S" isPending={busy === 'yes'} onPress={() => answer(true)}>Send anonymous statistics</Button>
        <Button variant="secondary" size="S" isPending={busy === 'no'} onPress={() => answer(false)}>No thanks</Button>
      </div>
    </div>
  );
}

/** Settings › Privacy: the switch, why it can't be on when it can't, and the exact next send. */
export function PrivacyCard() {
  let res = useApi<UsageStatus>('/api/usage-stats');
  let [busy, setBusy] = useState(false);
  let st = res.data;
  if (!st) {
    return null;
  }
  let set = async (yes: boolean) => {
    setBusy(true);
    try {
      res.setData(await choose(yes));
    } catch (e) {
      ToastQueue.negative(`The choice wasn't saved: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  let muted = style({font: 'body-sm', color: 'neutral-subdued'});
  return (
    <section id={PRIVACY_ID} className="fu-section" data-attn="medium" aria-label="Privacy" style={{gap: 12, scrollMarginTop: 80}}>
      <h2 className={style({font: 'heading', margin: 0})}>Privacy</h2>
      <Switch isSelected={st.choice === true} isDisabled={busy || !st.available} onChange={set}>Send anonymous usage statistics</Switch>
      <span className={muted}>{WHAT} It goes to Google Analytics; when this computer is offline nothing is sent and nothing is said.
        Turning it off throws the install id and any waiting counts away. <a href={DOCS} target="_blank" rel="noreferrer">More</a></span>
      {st.forced_off && (
        <InlineAlert variant="informative">
          <Heading>Off on this computer</Heading>
          <Content>{st.forced_off} is set, so nothing is sent whatever is chosen here.</Content>
        </InlineAlert>
      )}
      {!st.available && <span className={muted}>This build of Fusion has no analytics key, so it can’t send anything.</span>}
      <span className={muted}>What you use is also counted for your own eyes, on this computer only: <Link href="/settings/use">What you use</Link>.</span>
      {st.on && <span className={muted}>On. {st.last_sent ? `Last sent ${dateTime(st.last_sent)}.` : 'Nothing sent yet.'}</span>}
      <Disclosure>
        <DisclosureTitle>Exactly what the next send would be</DisclosureTitle>
        <DisclosurePanel>
          <pre className={style({font: 'code-sm', overflowX: 'auto', margin: 0})}>{JSON.stringify(st.preview, null, 2)}</pre>
          <span className={muted}>Sent to {st.endpoint}. Parts of the app counted: {st.features.join(', ')}, and other.</span>
        </DisclosurePanel>
      </Disclosure>
    </section>
  );
}
