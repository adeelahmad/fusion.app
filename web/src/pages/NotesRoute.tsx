// /notes/:target - a page of notes at full size: x12 a note of your own (or any other file's page), n4 a folder of notes,
// m12 a recording, c3 a collection, v5 a person, e7 a name in the graph.
import {useApi} from '../api';
import {NotePage} from '../notes/NotePage';
import {NotesPage} from '../notes/NotesPage';
import {Btn, PageHead} from '../ui/fusion';
import {navigate} from '../router';

export default function NotesRoute({target}: {target: string}) {
  let own = useApi<{note?: boolean}>(target.startsWith('x') ? `/api/pages/${target}` : null);
  if (target.startsWith('n') || own.data?.note) {
    return <NotePage target={target} />;
  }
  return target.startsWith('x') && own.loading && !own.data ? null : <Beside target={target} />;
}

/** The notes on something else, on their own. */
function Beside({target}: {target: string}) {
  let ref = useApi<{refs: {ref: string; kind: string; name: string; href: string | null}[]}>(`/api/refs?ids=${target}`);
  let r = ref.data?.refs[0];
  let kind = {recording: 'Recording', file: 'File', collection: 'Collection', person: 'Person', entity: 'In the graph'}[r?.kind || ''] || '';
  return (
    <div className="fu-page" data-width="full">
      <PageHead title={r ? r.name : 'Notes'} sub={kind ? `Notes · ${kind}` : 'Notes'}
        actions={r?.href ? <Btn onPress={() => navigate(r!.href!)}>{`Open the ${kind.toLowerCase() || 'page'}`}</Btn> : undefined} />
      {(ref.data || ref.error) && <NotesPage key={target} target={target} title={r?.name || ''} height={Math.max(520, window.innerHeight - 240)} />}
    </div>
  );
}
