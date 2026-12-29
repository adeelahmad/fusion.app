// A note that came from another app, among the others (GET /api/import/note): what it's part of, what's in it, what it
// links to and what links to it.
import {useApi} from '../../api';
import {Section} from '../../components/Page';

interface To {title: string; ref: string | null}
interface Note {app: string; name: string; title: string; above: To[]; inside: To[]; files: To[]; links: To[]; back: To[]; loose: number}

const One = ({t}: {t: To}) => (t.ref ? <a href={t.ref.startsWith('m') ? `/file/${t.ref.slice(1)}` : `/resource/${t.ref}`}>{t.title}</a> : <>{t.title}</>);

/** `short`: on the note's own page, which has where it is, what's in it and its links already. */
export function Among({target, short}: {target: string; short?: boolean}) {
  let note = useApi<{note: Note | null}>(`/api/import/note?resource=${target}`).data?.note;
  if (!note) {
    return null;
  }
  let groups: [string, To[]][] = [['In it', note.inside], ['Files with it', note.files], ['Links to', note.links], ['Linked from', note.back]];
  let shown = groups.filter(([name, l]) => l.length && !(short && ['In it', 'Links to'].includes(name)));
  let above = short ? [] : note.above;
  if (!shown.length && !above.length) {
    return null;
  }
  return (
    <Section title={`From ${note.name}`}>
      {!!above.length && <p>{above.map((t, i) => <span key={i}>{i > 0 && ' › '}<One t={t} /></span>)}{` › ${note.title}`}</p>}
      {shown.map(([name, l]) => (
        <div key={name}>
          <h3>{name}</h3>
          <ul className="fu-plainlist">{l.map((t, i) => <li key={i}><One t={t} /></li>)}</ul>
        </div>
      ))}
    </Section>
  );
}
