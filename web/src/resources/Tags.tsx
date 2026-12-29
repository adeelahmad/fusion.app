// Tags (ADR-066): short texts kept in a resource's own metadata (the `tags` key). Added here, by a flow's Add tags
// node or by a plugin; a tag new to a resource is announced (tag.added), so a flow can start on it.
import {useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {MentionedIn} from '../mention/Said';
import {post, qs, useApi} from '../api';
import {plural} from '../format';
import {navigate} from '../router';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {resourceHref} from './model';

interface TagCount {
  tag: string;
  resources: number;
}

function go(href: string) {
  return (e: React.MouseEvent) => {
    if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      navigate(href);
    }
  };
}

const tagHref = (t: string) => `/tags/${encodeURIComponent(t)}`;

/** A resource's tags: type one and press Enter to add it (commas add several), × takes one off. */
export function TagsEditor({target}: {target: string}) {
  let meta = useApi<{tags: string[]}>(`/api/resources/${target}/metadata`);
  let [text, setText] = useState('');
  let known = useApi<{tags: TagCount[]}>(`/api/tags${qs({q: text.trim(), limit: 20})}`);
  let tags = meta.data?.tags || [];
  let change = async (body: {add?: string[]; remove?: string[]}) => {
    try {
      await post(`/api/resources/${target}/tags`, body);
      meta.reload();
      known.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let add = () => {
    let wanted = text.split(',').map(t => t.trim()).filter(Boolean);
    if (wanted.length) {
      setText('');
      change({add: wanted});
    }
  };
  let list = `fu-tags-${target}`;
  return (
    <div>
      <ErrorNote error={meta.error} onRetry={meta.reload} />
      <div style={{display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center'}}>
        {tags.map(t => (
          <span key={t} className="fu-tag" style={{gap: 4}}>
            <a href={tagHref(t)} onClick={go(tagHref(t))}>{t}</a>
            <button type="button" aria-label={`Take off ${t}`} title={`Take off ${t}`} onClick={() => change({remove: [t]})}
              style={{border: 0, background: 'none', cursor: 'pointer', padding: 0, color: 'inherit'}}>×</button>
          </span>
        ))}
        <form onSubmit={e => {
          e.preventDefault();
          add();
        }}>
          <input aria-label="Add a tag" placeholder={tags.length ? 'Add a tag' : 'Add a tag (Enter)'} value={text} list={list}
            onChange={e => setText(e.target.value)} style={{font: 'inherit', padding: '2px 8px', minWidth: 160}} />
          <datalist id={list}>
            {(known.data?.tags || []).filter(t => !tags.includes(t.tag)).map(t => <option key={t.tag} value={t.tag} />)}
          </datalist>
        </form>
      </div>
    </div>
  );
}

/** /tags: every tag in use; /tags/:tag: the resources with it. */
export function TagsPage({tag}: {tag?: string}) {
  let [q, setQ] = useState('');
  let all = useApi<{tags: TagCount[]}>(tag ? null : `/api/tags${qs({q: q.trim(), limit: 500})}`);
  let tagged = useApi<{resources: {ref: string; kind: string; name: string | null; tags: string[]}[]}>(
    tag ? `/api/tags/resources${qs({tag, limit: 500})}` : null);
  if (tag) {
    let rs = tagged.data?.resources;
    return (
      <Page>
        <PageHeader title={`Tagged ${tag}`} description={rs ? plural(rs.length, 'file') : undefined}
          before={<a href="/tags" onClick={go('/tags')}>‹ All tags</a>} />
        <ErrorNote error={tagged.error} onRetry={tagged.reload} />
        {!rs ? <Loading /> : rs.length === 0 ? <Empty title="Nothing has this tag now" /> : (
          <ul className="fu-hits">
            {rs.map(r => (
              <li key={r.ref} className="fu-hit" style={{gridTemplateColumns: '1fr auto'}}>
                <a href={resourceHref(r.ref)} onClick={go(resourceHref(r.ref))}>{r.name || r.ref}</a>
                <span className="fu-muted">{r.tags.filter(t => t !== tag).join(', ')}</span>
              </li>
            ))}
          </ul>
        )}
        <MentionedIn of={`tag:${tag}`} />
      </Page>
    );
  }
  let ts = all.data?.tags;
  return (
    <Page>
      <PageHeader title="Tags" description="Tags you, your flows and plugins put on files. A flow can start when a tag is added." />
      <Section>
        <input aria-label="Find a tag" placeholder="Find a tag" value={q} onChange={e => setQ(e.target.value)} autoFocus
          style={{font: 'inherit', padding: '4px 8px', minWidth: 240, marginBottom: 12}} />
        <ErrorNote error={all.error} onRetry={all.reload} />
        {!ts ? <Loading /> : ts.length === 0 ? <Empty title="No tags yet">Add one on a file’s page, or with an Add tags node in a flow.</Empty> : (
          <div style={{display: 'flex', flexWrap: 'wrap', gap: 8}}>
            {ts.map(t => (
              <a key={t.tag} className="fu-tag" href={tagHref(t.tag)} onClick={go(tagHref(t.tag))}>{`${t.tag} · ${t.resources}`}</a>
            ))}
          </div>
        )}
      </Section>
    </Page>
  );
}
