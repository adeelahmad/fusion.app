// Telegram: Fusion's alerts and failed-file warnings sent to your own Telegram bot, and questions asked of Fusion
// from Telegram. You make the bot with @BotFather; Fusion checks its token with Telegram and keeps it in
// secrets.yml, then links it to your account alone with a one-time link. fusion asks Telegram for the bot's
// messages (long polling): no port is opened and no public address is needed. Saved apart from the settings
// above (telegram.json; the token in secrets.yml, beside the AI key).
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Link} from '@react-spectrum/s2/Link';
import {LinkButton} from '@react-spectrum/s2/LinkButton';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Copy from '@react-spectrum/s2/icons/Copy';
import {del, post, useApi} from '../api';

type Send = 'popups' | 'all' | 'off';
interface TelegramView {
  token: boolean;
  bot: {username: string; name: string} | null;
  owner: {id: number; first_name: string; username: string; linked_at: number} | null;
  send: Send;
  enabled: boolean;
  polling: {state: string; error: string; since: number};
  pairing: {link: string; until: number} | null;
  host: string;
  problem: string;
}

const block = style({display: 'flex', flexDirection: 'column', gap: 12, paddingY: 8});
const row = style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'});
const sub = style({font: 'title', margin: 0});
const note = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});

const STATES: Record<string, [string, 'positive' | 'notice' | 'negative' | 'neutral']> = {
  off: ['Off', 'neutral'],
  starting: ['Starting…', 'notice'],
  polling: ['Listening for messages', 'positive'],
  retrying: ['Can’t reach Telegram: trying again', 'notice'],
  conflict: ['Another program takes this bot’s messages', 'negative'],
  refused: ['Telegram refused the token', 'negative'],
};

const SENDS: Record<Send, string> = {
  popups: 'Notifications that pop up in Fusion. Unless you changed them under Notifications, these are recordings that fail to transcribe, AI work that fails, low disk space and failed backups.',
  all: 'Every new notification, also those that only go in the bell (a recording transcribed, new recordings in a collection, and so on).',
  off: 'No alerts. Questions to the bot still work.',
};

async function copy(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    ToastQueue.info('Copied', {timeout: 2000});
  } catch {
    ToastQueue.negative('Copying was blocked: select it and copy');
  }
}

export function TelegramSettings() {
  let data = useApi<TelegramView>('/api/telegram');
  let v = data.data;
  let [token, setToken] = useState('');
  let [busy, setBusy] = useState('');
  let [problem, setProblem] = useState('');
  let [confirm, setConfirm] = useState<'' | 'unlink' | 'remove'>('');

  // while the link waits to be opened the page looks every 2 seconds until the account is linked; while the bot
  // starts or can't reach Telegram, every 3
  useEffect(() => {
    if (!v) {
      return;
    }
    let waiting = !!v.pairing && !v.owner;
    let moving = v.polling.state === 'starting' || v.polling.state === 'retrying';
    if (!waiting && !moving) {
      return;
    }
    let t = setTimeout(() => data.reload(), waiting ? 2000 : 3000);
    return () => clearTimeout(t);
  }, [v, data]);

  if (!v) {
    return <span className={note}>{data.error ? `The Telegram settings aren't available: ${data.error.message}` : 'Loading…'}</span>;
  }

  let act = async (what: string, run: () => Promise<TelegramView>, done?: string) => {
    setBusy(what);
    setProblem('');
    try {
      let next = await run();
      data.setData(next);
      if (done) {
        ToastQueue.positive(done, {timeout: 3000});
      }
      return next;
    } catch (e: any) {
      setProblem(e.message);
    } finally {
      setBusy('');
    }
  };
  let saveToken = () => act('token', async () => {
    let next = await post<TelegramView>('/api/telegram', {token: token.trim()});
    setToken('');
    return next;
  }, 'The token is saved');
  let [stateText, stateLight] = STATES[v.polling.state] ?? [v.polling.state, 'neutral'];
  let owner = v.owner;

  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      {v.problem && <InlineAlert variant="notice"><Heading>A settings file couldn't be read</Heading><Content>{v.problem}</Content></InlineAlert>}
      <p className={note}>
        Alerts and answers pass through Telegram’s servers, so Telegram can read them (a bot’s chats aren’t end-to-end encrypted).
        Fusion asks Telegram for the bot’s messages itself: it opens no port and needs no public address.
      </p>

      <div className={block}>
        <h3 className={sub}>1. Make a bot</h3>
        <p className={note}>
          In Telegram, open <Link href="https://t.me/BotFather" target="_blank" rel="noreferrer">@BotFather</Link>, send /newbot and
          follow its two questions (a name, then a username that ends in “bot”). It answers with the bot’s token.
        </p>
      </div>

      <div className={block}>
        <h3 className={sub}>2. Paste the token</h3>
        <div className={row}>
          <TextField label="Bot token" type="password" value={token} onChange={setToken} autoComplete="off"
            placeholder={v.token ? 'A token is saved (paste another to change it)' : '123456789:AA…'} styles={style({width: 360})} />
          <Button variant="accent" onPress={saveToken} isPending={busy === 'token'} isDisabled={!token.trim()}>Save the token</Button>
        </div>
        <span className={note}>Fusion checks it with Telegram first, then keeps it in secrets.yml (readable by you only). It isn’t shown again.</span>
        {v.token && (
          <div className={row}>
            {v.bot && <span className={style({font: 'body'})}>Bot: <strong>@{v.bot.username}</strong> ({v.bot.name})</span>}
            <StatusLight variant={stateLight}>{stateText}</StatusLight>
            <Switch isSelected={v.enabled} isDisabled={busy === 'enabled'}
              onChange={x => act('enabled', () => post<TelegramView>('/api/telegram', {enabled: x}))}>Turned on</Switch>
          </div>
        )}
        {v.token && v.polling.error && <span className={note}>{v.polling.error}</span>}
      </div>

      <div className={block}>
        <h3 className={sub}>3. Link your Telegram account</h3>
        {owner ? (
          <div className={row}>
            <StatusLight variant="positive">Linked to {owner.first_name}{owner.username ? ` (@${owner.username})` : ''}</StatusLight>
          </div>
        ) : v.pairing ? (
          <div className={block}>
            <div className={row}>
              <LinkButton variant="accent" href={v.pairing.link} target="_blank" rel="noreferrer">Open your bot and press Start</LinkButton>
              <ActionButton size="S" aria-label="Copy the link" onPress={() => copy(v!.pairing!.link)}><Copy /></ActionButton>
            </div>
            <span className={note}>
              The link works once, for 10 minutes. Open it on the phone or computer where you use Telegram (copy it there if
              it’s another one). This page shows it when the account is linked. Only that account can use the bot; anyone else gets one short reply.
            </span>
          </div>
        ) : (
          <div className={row}>
            <Button variant={v.token ? 'accent' : 'secondary'} onPress={() => act('pair', () => post<TelegramView>('/api/telegram/pair'))}
              isPending={busy === 'pair'} isDisabled={!v.token || !v.enabled}>Make a link</Button>
            <span className={note}>{v.token ? 'A link that opens your bot and links your account.' : 'Save the token first.'}</span>
          </div>
        )}
      </div>

      {owner && (
        <div className={block}>
          <h3 className={sub}>What goes to Telegram</h3>
          <div className={row}>
            <SegmentedControl aria-label="What to send" selectedKey={v.send}
              onSelectionChange={k => act('send', () => post<TelegramView>('/api/telegram', {send: k as Send}))}>
              <SegmentedControlItem id="popups">Pop-ups</SegmentedControlItem>
              <SegmentedControlItem id="all">Everything in the bell</SegmentedControlItem>
              <SegmentedControlItem id="off">Nothing</SegmentedControlItem>
            </SegmentedControl>
            <Button variant="secondary" onPress={() => act('test', () => post<TelegramView>('/api/telegram/test'), 'Sent: look in Telegram')}
              isPending={busy === 'test'}>Send a test</Button>
          </div>
          <span className={note}>{SENDS[v.send]} When more of the same comes within a few minutes, its message is updated instead of a new one sent.</span>
          <span className={note}>
            Send the bot a question and Fusion answers from your recordings, as the Ask page does; the next question continues the
            conversation. In the chat, /search finds recordings by their words, /status says what Fusion is doing, /new starts a new
            conversation.
          </span>
        </div>
      )}

      {problem && <InlineAlert variant="negative"><Heading>That didn’t work</Heading><Content>{problem}</Content></InlineAlert>}

      {(owner || v.token) && (
        <div className={row}>
          {owner && <Button variant="secondary" onPress={() => setConfirm('unlink')}>Unlink</Button>}
          {v.token && <Button variant="secondary" onPress={() => setConfirm('remove')}>Remove the bot</Button>}
        </div>
      )}
      {confirm === 'unlink' && owner && (
        <InlineAlert variant="notice">
          <Heading>Unlink {owner.first_name}?</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
              <span>The bot stops sending alerts there and stops answering that account. You can link an account again with a new link.</span>
              <div className={row}>
                <Button variant="negative" size="S" isPending={busy === 'unlink'}
                  onPress={() => act('unlink', () => post<TelegramView>('/api/telegram/unlink'), 'Unlinked').then(() => setConfirm(''))}>Unlink</Button>
                <Button variant="secondary" size="S" onPress={() => setConfirm('')}>Cancel</Button>
              </div>
            </div>
          </Content>
        </InlineAlert>
      )}
      {confirm === 'remove' && (
        <InlineAlert variant="notice">
          <Heading>Remove the bot?</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
              <span>Fusion forgets its token and the linked account, and stops using it. The bot itself stays in Telegram (delete it with @BotFather’s /deletebot).</span>
              <div className={row}>
                <Button variant="negative" size="S" isPending={busy === 'remove'}
                  onPress={() => act('remove', () => del<TelegramView>('/api/telegram/token'), 'The bot is removed').then(() => setConfirm(''))}>Remove</Button>
                <Button variant="secondary" size="S" onPress={() => setConfirm('')}>Cancel</Button>
              </div>
            </div>
          </Content>
        </InlineAlert>
      )}
    </div>
  );
}
