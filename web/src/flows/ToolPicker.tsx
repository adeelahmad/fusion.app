// The AI agent's tools, picked from a list: whole groups, or single tools inside one. Saved as before: `all`, group
// names and tool names; a name this Fusion doesn't know stays, and says so.
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {Switch} from '@react-spectrum/s2/Switch';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ToolGroup} from './model';

const rows = style({display: 'flex', flexDirection: 'column', gap: 8});

/** The names saved for a set of tools: a full group by its name, the rest one by one, unknown names kept. */
export function saved(groups: ToolGroup[], on: Set<string>, others: string[]): string[] {
  let out: string[] = [];
  for (let g of groups) {
    let names = g.tools.map(t => t.name);
    if (names.length && names.every(n => on.has(n))) {
      out.push(g.group);
    } else {
      out.push(...names.filter(n => on.has(n)));
    }
  }
  return [...out, ...others];
}

export function ToolPicker({label, description, groups, value, readOnly, onChange}: {
  label: string; description?: string; groups: ToolGroup[]; value: string[]; readOnly?: boolean; onChange: (v: string[]) => void;
}) {
  // (an empty list means every tool to the agent, as `all` does)
  let all = value.includes('all') || !value.length;
  let on = new Set<string>();
  let others: string[] = [];
  for (let v of value) {
    let g = groups.find(x => x.group === v);
    if (g) {
      g.tools.forEach(t => on.add(t.name));
    } else if (groups.some(x => x.tools.some(t => t.name === v))) {
      on.add(v);
    } else if (v !== 'all') {
      others.push(v);
    }
  }
  let put = (names: string[], yes: boolean) => {
    let next = new Set(on);
    names.forEach(n => (yes ? next.add(n) : next.delete(n)));
    let list = saved(groups, next, others);
    // (nothing left would mean everything: the last one stays)
    if (list.length) {
      onChange(list);
    }
  };
  return (
    <div role="group" aria-label={label} className={rows}>
      <span className={style({font: 'ui', color: 'neutral-subdued'})}>{label}</span>
      <Switch isSelected={all} isReadOnly={readOnly} onChange={v => onChange(v ? ['all'] : ['recordings', ...others])}>Every tool</Switch>
      {!all && groups.map(g => {
        let names = g.tools.map(t => t.name);
        let n = names.filter(x => on.has(x)).length;
        return (
          <div key={g.group} className="fu-toolgroup">
            <Checkbox isSelected={n === names.length} isIndeterminate={n > 0 && n < names.length} isReadOnly={readOnly} onChange={v => put(names, v)}>{g.title}</Checkbox>
            <span className="fu-sidedoc">{`${g.doc}.`}</span>
            {names.length > 1 && (
              <Disclosure isQuiet size="S">
                <DisclosureTitle>{`${n} of ${names.length} tools`}</DisclosureTitle>
                <DisclosurePanel>
                  <div className={rows}>
                    {g.tools.map(t => <Checkbox key={t.name} size="S" isSelected={on.has(t.name)} isReadOnly={readOnly} onChange={v => put([t.name], v)}>{t.doc || t.name}</Checkbox>)}
                  </div>
                </DisclosurePanel>
              </Disclosure>
            )}
          </div>
        );
      })}
      {others.length > 0 && <span className="fu-sidedoc">{`This Fusion doesn’t know: ${others.join(', ')}.`}</span>}
      {description && <span className="fu-sidedoc">{description}</span>}
    </div>
  );
}
