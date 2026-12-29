// /notes/:target - a thing's page of notes on its own, full size: m12 a recording, x12 any other file, c3 a collection, v5 a person, e7 a
// name in the graph.
import {useApi} from '../api';
import {NotesPage} from '../notes/NotesPage';
import {Btn, PageHead} from '../ui/fusion';
import {navigate} from '../router';

export default function NotesRoute({target}: {target: string}) {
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
