// The steps a flow can use (GET /api/flows/steps), by their role (unit RL), then their group: click one to put it on
// the canvas (beside the step that's selected), or drag it to where it should go.
import {useMemo, useState} from 'react';
import {groupWords, plainWords, roleOf, ROLES, StepSpec} from './model';

export function Palette({steps, onAdd}: {steps: StepSpec[]; onAdd: (kind: string) => void}) {
  let [q, setQ] = useState('');
  let needle = q.trim().toLowerCase();
  let groups = useMemo(() => {
    let found = steps.filter(s => !needle || [s.title, s.doc, s.kind, s.group, s.role, ...s.inputs.map(p => p.type), ...s.outputs.map(p => p.type)]
      .some(t => String(t || '').toLowerCase().includes(needle)));
    let byTop = new Map<string, Map<string, StepSpec[]>>(ROLES.map(([, words]) => [words, new Map<string, StepSpec[]>()]));
    for (let s of found) {
      let top = ROLES.find(([id]) => id === roleOf(s.role))?.[1] || 'Other';
      let sub = groupWords(s.group).filter(Boolean).join(' › ');
      let subs = byTop.get(top) || new Map<string, StepSpec[]>();
      subs.set(sub, [...(subs.get(sub) || []), s]);
      byTop.set(top, subs);
    }
    return [...byTop.entries()].filter(([, subs]) => subs.size);
  }, [steps, needle]);
  return (
    <aside className="fu-flowpal" aria-label="Steps you can add">
      <div className="fu-palhead">
        <input className="fu-input" type="search" placeholder="Find a step" aria-label="Find a step" value={q} onChange={e => setQ(e.target.value)} />
        <span className="fu-mono" style={{fontFamily: 'var(--fu-font)', fontWeight: 500}}>Click to add, or drag onto the canvas.</span>
      </div>
      <div className="fu-pallist">
        {groups.map(([top, subs]) => (
          <section key={top} className="fu-palgroup" aria-label={top}>
            <h3>{top}</h3>
            {[...subs.entries()].map(([sub, list]) => (
              <div key={sub || '-'} className="fu-palgroup">
                {sub && <h4>{sub}</h4>}
                {list.map(s => (
                  <button key={s.kind} type="button" className="fu-palitem" draggable aria-label={`Add ${plainWords(s.title)}`}
                    title={plainWords(s.doc)}
                    onClick={() => onAdd(s.kind)}
                    onDragStart={e => {
                      e.dataTransfer.setData('application/x-fusion-step', s.kind);
                      e.dataTransfer.effectAllowed = 'copy';
                    }}>
                    <b>{plainWords(s.title)}</b>
                    {s.doc && <span className="fu-paldoc">{plainWords(s.doc)}</span>}
                    <span className="fu-palports">
                      {`${s.inputs.length ? s.inputs.map(p => p.type).join(', ') : 'nothing'} → ${s.outputs.length ? s.outputs.map(p => p.type).join(', ') : 'nothing'}`}
                    </span>
                    {!s.ready && s.needs && <span className="fu-palneeds">{`Needs ${s.needs}`}</span>}
                  </button>
                ))}
              </div>
            ))}
          </section>
        ))}
        {!groups.length && <div className="fu-palempty">{needle ? `No step matches “${q.trim()}”.` : 'No steps here: the flow engine isn’t running.'}</div>}
      </div>
    </aside>
  );
}
