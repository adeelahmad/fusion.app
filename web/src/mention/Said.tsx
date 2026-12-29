// Text a person wrote with mentions in it (a comment, a to-do), its mentions as links. What links to a thing: Linked.tsx.
import {ReactNode} from 'react';
import {navigate} from '../router';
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
