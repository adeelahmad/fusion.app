// Text a person wrote with mentions in it (a comment), its mentions as links; and what mentions a thing.
import {ReactNode} from 'react';
import {useApi} from '../api';
import {navigate} from '../router';
import {Line} from '../shell/icons';
import {MENTION} from './refs';
import './mention.css';

/** A link that opens in the app; with a modifier key it's the browser's. */
export function MentionLink({href, children, className}: {href: string; children: ReactNode; className?: string}) {
  return (
    <a href={href} className={className} onClick={e => {
      if (e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
        e.preventDefault();
        e.stopPropagation();
        navigate(href);
      }
    }}>{children}</a>
  );
}

export function Said({text}: {text: string}) {
  let out: ReactNode[] = [];
  let from = 0;
  for (let m of text.matchAll(MENTION)) {
    out.push(text.slice(from, m.index), <MentionLink key={m.index} href={m[2]} className="fu-mention">{m[1]}</MentionLink>);
    from = m.index + m[0].length;
  }
  return <>{out}{text.slice(from)}</>;
}

/** The same without its links, where a link can't be (inside a button). */
export const unlinked = (text: string) => text.replace(MENTION, '$1');

interface Mention {ref: string; name: string; href: string | null; page_title: string; what: 'note' | 'comment'}

/** The pages of notes and the comments that mention a thing; nothing when none does. */
export function MentionedIn({of}: {of: string}) {
  let res = useApi<{refs: Mention[]}>(`/api/refs?to=${encodeURIComponent(of)}`);
  let refs = res.data?.refs || [];
  if (!refs.length) {
    return null;
  }
  return (
    <section className="fu-mentionedin" aria-label="Mentioned in">
      <h3>Mentioned in</h3>
      <ul>
        {refs.map((r, i) => (
          <li key={i}>
            <Line name={r.what === 'comment' ? 'assistant' : 'doc'} size={18} />
            <MentionLink href={r.href || `/notes/${r.ref}`}>{r.what === 'comment' ? r.page_title : r.page_title || r.name}</MentionLink>
            <span>{r.what === 'comment' ? `Comment on ${r.name}` : r.page_title && r.page_title !== r.name ? `Notes on ${r.name}` : 'Notes'}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}
