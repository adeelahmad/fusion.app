// /clips: every clip you kept, the newest first. Play one, or all of them back to back.
import {useState} from 'react';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {useApi} from '../api';
import {AddTo} from '../collections/AddTo';
import {Clip, ClipForm, clipTrack, deleteClip, lengthOf} from '../collections/clips';
import {ErrorNote, Loading} from '../components/Page';
import {useEvents} from '../events';
import {clock, date, plural} from '../format';
import {Act, List, PlacePage, Row} from '../place/parts';
import {usePlayer} from '../player';

export function ClipsPage() {
  let res = useApi<{clips: Clip[]}>('/api/moments');
  let player = usePlayer();
  let [q, setQ] = useState('');
  let [dialog, setDialog] = useState<{edit: Clip; key: number} | {collect: Clip[]} | null>(null);
  useEvents((ev: any) => {
    if (ev?.type === 'moments') {
      res.reload();
    }
  });
  let words = q.toLowerCase().split(/\s+/).filter(Boolean);
  let all = res.data?.clips || [];
  let clips = all.filter(c => words.every(w => `${c.title} ${c.note} ${c.recording}`.toLowerCase().includes(w)));
  let tracks = clips.map(clipTrack);
  let on = player.track?.clip?.id;
  if (!res.data && !res.error) {
    return <Loading />;
  }
  return (
    <PlacePage title="Clips" lead="Moments of your recordings, kept under a name. Each plays from its recording: nothing is copied."
      actions={clips.length > 0 ? (
        <>
          <Act icon="play" main onPress={() => player.playAll(tracks)}>{words.length ? 'Play these' : 'Play all'}</Act>
          <Act icon="folder" onPress={() => setDialog({collect: clips})}>Add to a collection</Act>
        </>
      ) : undefined}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {all.length > 6 && <input type="search" className="fu-input" aria-label="Find a clip" placeholder="Find a clip" value={q} onChange={e => setQ(e.target.value)} />}
      <List title={plural(clips.length, 'clip')} empty={clips.length ? undefined : words.length ? 'No clip has those words.' : 'None yet. Open a recording, select what was said or press Keep a clip under its player.'}>
        {clips.map((c, i) => {
          let playing = on === c.id && player.playing;
          return (
            <Row key={c.id} title={c.title} href={`/file/${c.media_id}?t=${Math.floor(c.t0)}`} icon="clip"
              meta={[lengthOf(c), `${c.recording} at ${clock(c.t0)}`, date(c.created)].join(', ')} current={on === c.id}
              end={<>
                <Act icon={playing ? 'pause' : 'play'} label={`${playing ? 'Pause' : 'Play'} ${c.title}`} onPress={() => (on === c.id ? player.toggle() : player.playAll(tracks, i))}>{playing ? 'Pause' : 'Play'}</Act>
                <Act label={`Change ${c.title}`} onPress={() => setDialog({edit: c, key: Date.now()})}>Change</Act>
                <Act label={`Collect ${c.title}`} onPress={() => setDialog({collect: [c]})}>Collect</Act>
                <Act label={`Delete ${c.title}`} onPress={() => void deleteClip(c, res.reload)}>Delete</Act>
              </>}>
              {c.note && <p>{c.note}</p>}
            </Row>
          );
        })}
      </List>
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog && 'edit' in dialog && <ClipForm key={dialog.key} clip={dialog.edit} media={dialog.edit.media_id} t0={dialog.edit.t0} t1={dialog.edit.t1} onDone={res.reload} />}
        {dialog && 'collect' in dialog && <AddTo refs={async () => dialog.collect.map(c => c.ref)} title={dialog.collect.length === 1 ? dialog.collect[0].title : plural(dialog.collect.length, 'clip')} />}
      </DialogContainer>
    </PlacePage>
  );
}
