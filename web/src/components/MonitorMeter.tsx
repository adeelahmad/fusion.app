// The header's meter: processor, memory and graphics now, as three small bars; it opens the Monitor page. It turns
// to the warning colour while an alert is up (a limit set on the Monitor page).
import {navigate} from '../router';
import {pct, useMonitor} from '../monitor';

function Bar({label, value}: {label: string; value: number | null | undefined}) {
  let v = typeof value === 'number' ? Math.max(0, Math.min(100, value)) : 0;
  return (
    <span className="fu-mbar" aria-hidden="true" title={`${label} ${pct(value)}`}>
      <span style={{height: `${Math.max(v, 4)}%`}} data-high={v >= 90 || undefined} />
    </span>
  );
}

export function MonitorMeter({current}: {current?: string | null}) {
  let {view} = useMonitor();
  let s = view?.latest;
  if (!s) {
    return null;
  }
  let up = s.alerts_up || 0;
  let hasGpu = typeof s.gpu_pct === 'number';
  let said = `Processor ${pct(s.cpu_pct)}, memory ${pct(s.mem_pct)}${hasGpu ? `, graphics ${pct(s.gpu_pct)}` : ''}${up ? `, ${up === 1 ? '1 alert' : `${up} alerts`}` : ''}. Open Monitor`;
  return (
    <a href="/monitor" className="fu-iconbtn fu-sysmeter" aria-label={said} title={said} data-alert={up > 0 || undefined}
      aria-current={current === '/monitor' ? 'page' : undefined}
      onClick={e => {
        if (e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
          e.preventDefault();
          navigate('/monitor');
        }
      }}>
      <Bar label="Processor" value={s.cpu_pct} />
      <Bar label="Memory" value={s.mem_pct} />
      {hasGpu && <Bar label="Graphics" value={s.gpu_pct} />}
    </a>
  );
}
