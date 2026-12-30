// The chats with these words in them, under the files a search finds (ADR-220): Fusion's own and those brought in.
import {qs, useApi} from '../api';
import {appName, ChatHead} from '../chats/history';
import {plainly} from '../mention/ask';
import {ago} from '../format';
import {go} from '../shell/Shell';

const SHOWN = 4;

export function InChats({q}: {q: string}) {
  // (a filter such as speaker:Anna is about files)
  let res = useApi<{chats: ChatHead[]; total: number}>(/\w:\S/.test(q) ? null : `/api/ask/history${qs({q: q.replace(/["()]/g, ' ').trim(), own: 1, limit: SHOWN})}`);
  let chats = res.data?.chats || [];
  if (!chats.length) {
    return null;
  }
  return (
    <section className="fu-web" aria-label="In your chats">
      <h2>In your chats</h2>
      <ul>
        {chats.map(c => (
          <li key={c.id}>
            <span className="fu-website">{`${c.source === 'fusion' ? 'Chat' : `From ${appName(c.source)}`} · ${ago(c.updated)}`}</span>
            <a href={`/chats/${c.id}`} onClick={e => go(e, `/chats/${c.id}`)}>{plainly(c.title)}</a>
            {c.snippet && <p>{plainly(c.snippet)}</p>}
          </li>
        ))}
      </ul>
      {res.data!.total > SHOWN && <p><a href={`/chats${qs({find: q})}`} onClick={e => go(e, `/chats${qs({find: q})}`)}>{`All ${res.data!.total.toLocaleString()} chats`}</a></p>}
    </section>
  );
}
