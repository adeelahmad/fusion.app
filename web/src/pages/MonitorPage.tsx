// Monitor: processor, memory and graphics, live. This machine's readings come from the event stream (a reading every
// 2 seconds, the last 10 minutes kept); each node's (the owner's other machines and rented ones) are asked over the
// node link every 4 seconds while this page is open. Graphics covers Apple Silicon (Metal, which PyTorch's MPS uses,
// sharing the machine's memory) and NVIDIA cards (CUDA, each card when there are several). Limits raise an alert
// when a reading stays over them.
import {useEffect, useMemo, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Content, Heading, InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, put} from '../api';
import {Lines} from '../components/Charts';
import {ErrorNote, Loading, Page, PageHeader, Section, Stat} from '../components/Page';
import {timeOfDay} from '../format';
import {Alert, Limits, Sample, gb, gpuName, pct, setLimits, useMonitor} from '../monitor';

interface NodeRow {id: string; name: string; rented: boolean; ok: boolean; error?: string; latest?: Sample | null; history?: Sample[]; alerts?: Alert[]}

const KEEP = 300;
const grid = style({display: 'grid', gridTemplateColumns: {default: '1fr', lg: 'repeat(2, minmax(0, 1fr))'}, gap: 24});
const muted = style({font: 'body-sm', color: 'neutral-subdued'});

function Chart({title, note, children}: {title: string; note?: string; children: React.ReactNode}) {
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0})}>
      <span className={style({font: 'heading-xs'})}>{title}</span>
      {note && <span className={muted}>{note}</span>}
      {children}
    </div>
  );
}

/** The other machines' readings, asked every 4 seconds while the page is open; each node's history kept here. */
function useNodes() {
  let [rows, setRows] = useState<NodeRow[] | null>(null);
  let kept = useRef<Record<string, Sample[]>>({});
  useEffect(() => {
    let stop = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let ask = async () => {
      let since = Object.entries(kept.current).map(([id, h]) => (h.length ? `since.${encodeURIComponent(id)}=${h[h.length - 1].t}` : '')).filter(Boolean).join('&');
      try {
        let got = await get<NodeRow[]>(`/api/monitor/nodes${since ? `?${since}` : ''}`);
        if (stop) {
          return;
        }
        for (let r of got) {
          let h = [...(kept.current[r.id] || []), ...(r.history || [])];
          kept.current[r.id] = h.slice(Math.max(0, h.length - KEEP));
          r.history = kept.current[r.id];
        }
        setRows(got);
      } catch {
        if (!stop) {
          setRows(r => r || []);
        }
      }
      if (!stop) {
        timer = setTimeout(ask, 4000);
      }
    };
    ask();
    return () => {
      stop = true;
      if (timer) {
        clearTimeout(timer);
      }
    };
  }, []);
  return rows;
}

function Cores({cores}: {cores: number[]}) {
  let busy = cores.reduce((a, c) => a + (c >= 50 ? 1 : 0), 0);
  return (
    <div role="img" aria-label={`${cores.length} cores, ${busy} of them over half busy`} className="fu-cores">
      {cores.map((c, i) => (
        <span key={i} title={`Core ${i + 1}: ${Math.round(c)}%`}><span style={{height: `${Math.max(2, Math.min(100, c))}%`}} /></span>
      ))}
    </div>
  );
}

/** One machine: what it reads now, its charts, its cores, its busiest programs and its cards. */
function Machine({latest, history, here}: {latest: Sample | null | undefined; history: Sample[]; here: boolean}) {
  let x = useMemo(() => history.map(s => timeOfDay(s.t)), [history]);
  if (!latest) {
    return <span className={muted}>No reading yet: the first one comes within a few seconds.</span>;
  }
  let col = (k: keyof Sample) => history.map(s => (typeof s[k] === 'number' ? (s[k] as number) : 0));
  let has = (k: keyof Sample) => history.some(s => typeof s[k] === 'number');
  let hasGpu = typeof latest.gpu_pct === 'number';
  let shares = [{name: 'Processor', values: col('cpu_pct')}];
  if (has('fusion_cpu_pct')) {
    shares.push({name: 'Fusion', values: col('fusion_cpu_pct')});
  }
  if (has('gpu_pct')) {
    shares.push({name: 'Graphics', values: col('gpu_pct')});
  }
  let mem = [{name: 'Memory in use', values: col('ram_used_gb')}];
  if (has('rss_gb')) {
    mem.push({name: 'Fusion', values: col('rss_gb')});
  }
  if (has('gpu_mem_gb')) {
    mem.push({name: latest.gpu_shared ? 'Graphics (shared)' : 'Graphics memory', values: col('gpu_mem_gb')});
  }
  if (has('swap_used_gb') && history.some(s => (s.swap_used_gb || 0) > 0)) {
    mem.push({name: 'Swap', values: col('swap_used_gb')});
  }
  let extra = [
    latest.cpu_temp_c ? `${Math.round(latest.cpu_temp_c)} °C` : '',
    typeof latest.load1 === 'number' ? `load ${latest.load1.toFixed(1)}` : '',
    latest.throttle ? `slowed by heat: ${latest.throttle}` : ''
  ].filter(Boolean).join(' · ');
  let gpuExtra = [
    latest.gpu_mhz ? `${(latest.gpu_mhz / 1000).toFixed(2)}${latest.gpu_max_mhz ? `/${(latest.gpu_max_mhz / 1000).toFixed(2)}` : ''} GHz` : '',
    latest.gpu_temp_c ? `${Math.round(latest.gpu_temp_c)} °C` : '',
    typeof latest.gpu_watts === 'number' ? `${latest.gpu_watts.toFixed(1)} W` : ''
  ].filter(Boolean).join(' · ');
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 24})}>
      <div className={style({display: 'flex', gap: 32, flexWrap: 'wrap'})}>
        <Stat label="Processor" value={pct(latest.cpu_pct)} detail={extra || (latest.cores ? `${latest.cores.length} cores` : undefined)} />
        <Stat label="Memory" value={pct(latest.mem_pct)} detail={`${gb(latest.ram_used_gb)} of ${gb(latest.ram_total_gb)}`} />
        <Stat label="Graphics" value={hasGpu ? pct(latest.gpu_pct) : '–'} detail={[gpuName(latest), gpuExtra].filter(Boolean).join(' · ')} />
        {typeof latest.gpu_mem_gb === 'number' && (
          <Stat label={latest.gpu_shared ? 'Graphics memory (shared)' : 'Graphics memory'} value={gb(latest.gpu_mem_gb)}
            detail={latest.gpu_mem_total_gb ? `${pct(latest.gpu_mem_pct)} of ${gb(latest.gpu_mem_total_gb)}` : undefined} />
        )}
        {typeof latest.fusion_cpu_pct === 'number' && (
          <Stat label="Fusion" value={pct(latest.fusion_cpu_pct)} detail={typeof latest.rss_gb === 'number' ? `${gb(latest.rss_gb)} of memory` : undefined} />
        )}
      </div>
      <div className={grid}>
        <Chart title="Processor and graphics (%)">
          <Lines x={x} series={shares} valueLabel="%" height={200} max={100} />
        </Chart>
        <Chart title="Memory (GB)" note={latest.gpu_shared ? 'Apple graphics shares the machine’s memory, so its use is part of “Memory in use”.' : undefined}>
          <Lines x={x} series={mem} valueLabel="GB" height={200} />
        </Chart>
      </div>
      {!!latest.gpus?.length && (
        <Chart title="Each graphics card">
          <table className="fu-table">
            <thead><tr><th scope="col">Card</th><th scope="col">Busy</th><th scope="col">Memory</th><th scope="col">Temperature</th><th scope="col">Power</th></tr></thead>
            <tbody>
              {latest.gpus.map(c => (
                <tr key={c.index}>
                  <td>{c.index}: {c.name}</td><td>{pct(c.pct)}</td><td>{gb(c.mem_gb)} of {gb(c.mem_total_gb)}</td>
                  <td>{typeof c.temp_c === 'number' ? `${Math.round(c.temp_c)} °C` : '–'}</td><td>{typeof c.watts === 'number' ? `${Math.round(c.watts)} W` : '–'}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </Chart>
      )}
      {!!latest.cores?.length && (
        <Chart title="Each core now">
          <Cores cores={latest.cores} />
        </Chart>
      )}
      {!!latest.top?.length && (
        <Chart title="Busiest programs now" note={here ? 'Share of the whole machine. Fusion’s own programs are marked.' : 'Share of the whole machine.'}>
          <table className="fu-table">
            <thead><tr><th scope="col">Program</th><th scope="col">Processor</th><th scope="col">Memory</th></tr></thead>
            <tbody>
              {latest.top.map(p => (
                <tr key={p.pid}>
                  <td>{p.name}{p.fusion ? ' (Fusion)' : ''}</td><td>{pct(p.cpu_pct)}</td><td>{gb(p.mem_gb)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </Chart>
      )}
    </div>
  );
}

function Alerts({alerts}: {alerts: Alert[]}) {
  if (!alerts.length) {
    return <span className={muted}>No alerts in the last while.</span>;
  }
  return (
    <ul className={style({margin: 0, padding: 0, listStyleType: 'none', display: 'flex', flexDirection: 'column', gap: 8})}>
      {alerts.slice(0, 20).map(a => (
        <li key={`${a.id}-${a.t}`}>
          <StatusLight variant={a.ended ? 'neutral' : 'negative'}>
            {`${timeOfDay(a.t)}: ${a.text}${a.ended ? ` Back under at ${timeOfDay(a.ended)}.` : ' Still over.'}`}
          </StatusLight>
        </li>
      ))}
    </ul>
  );
}

function LimitsForm({limits}: {limits: Limits}) {
  let [l, setL] = useState(limits);
  let [busy, setBusy] = useState(false);
  useEffect(() => setL(limits), [limits]);
  let field = (key: 'cpu' | 'memory' | 'gpu' | 'gpu_memory', label: string) => (
    <NumberField label={label} value={l[key]} minValue={0} maxValue={100} step={1} isDisabled={!l.on}
      description="0 is off" onChange={v => Number.isFinite(v) && setL({...l, [key]: v})} styles={style({width: 180})} />
  );
  let save = async () => {
    setBusy(true);
    try {
      let got = await put<Limits>('/api/monitor/limits', l);
      setLimits(got);
      ToastQueue.positive('Limits saved', {timeout: 2500});
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <Switch isSelected={l.on} onChange={on => setL({...l, on})}>Alerts</Switch>
      <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'start'})}>
        {field('cpu', 'Processor (%)')}
        {field('memory', 'Memory (%)')}
        {field('gpu', 'Graphics (%)')}
        {field('gpu_memory', 'Graphics memory (%)')}
        <NumberField label="For at least (seconds)" value={l.seconds} minValue={0} maxValue={3600} step={10} isDisabled={!l.on}
          onChange={v => Number.isFinite(v) && setL({...l, seconds: v})} styles={style({width: 180})} />
      </div>
      <div><Button variant="accent" onPress={save} isPending={busy}>Save limits</Button></div>
    </div>
  );
}

export default function MonitorPage() {
  let {view, error} = useMonitor();
  let nodes = useNodes();
  let [which, setWhich] = useState('here');
  if (!view) {
    return <Page width="wide"><PageHeader title="Monitor" />{error ? <ErrorNote error={error} /> : <Loading />}</Page>;
  }
  let node = which === 'here' ? null : nodes?.find(n => n.id === which);
  return (
    <Page width="wide">
      <PageHeader title="Monitor"
        description={`Processor, memory and graphics, live: a reading every ${view.every} seconds, the last ${Math.round((view.keep * view.every) / 60)} minutes kept.`} />
      {!!nodes?.length && (
        <Picker label="Machine" value={which} onChange={k => setWhich(String(k))} styles={style({width: 320})}>
          <PickerItem id="here" textValue={`This machine (${view.name})`}>{`This machine (${view.name})`}</PickerItem>
          {nodes.map(n => (
            <PickerItem key={n.id} id={n.id} textValue={n.name}>{`${n.name}${n.rented ? ' (rented)' : ''}${n.ok ? '' : ' (not answering)'}`}</PickerItem>
          ))}
        </Picker>
      )}
      <Section title={which === 'here' ? `This machine (${view.name})` : node?.name || 'Node'}>
        {which === 'here' ? (
          <Machine latest={view.latest} history={view.history} here />
        ) : !node ? (
          <Loading />
        ) : node.ok ? (
          <Machine latest={node.latest} history={node.history || []} here={false} />
        ) : (
          <InlineAlert variant="notice"><Heading>No readings from this node</Heading><Content>{node.error}</Content></InlineAlert>
        )}
      </Section>
      {!!nodes?.length && which === 'here' && (
        <Section title="Every machine" description="Now, on each of your nodes and rented machines. Pick one above for its charts.">
          <table className="fu-table">
            <thead><tr><th scope="col">Machine</th><th scope="col">Processor</th><th scope="col">Memory</th><th scope="col">Graphics</th></tr></thead>
            <tbody>
              {nodes.map(n => (
                <tr key={n.id}>
                  <td>{n.name}{n.rented ? ' (rented)' : ''}</td>
                  {n.ok && n.latest ? (
                    <><td>{pct(n.latest.cpu_pct)}</td><td>{pct(n.latest.mem_pct)}</td><td>{typeof n.latest.gpu_pct === 'number' ? `${pct(n.latest.gpu_pct)} (${gpuName(n.latest)})` : '–'}</td></>
                  ) : (
                    <td colSpan={3}>{n.error || 'No reading yet'}</td>
                  )}
                </tr>
              ))}
            </tbody>
          </table>
        </Section>
      )}
      <Section title="Alerts" description="An alert shows here and as a pop-up when a reading stays over its limit for the time set below.">
        <Alerts alerts={node ? node.alerts || [] : view.alerts} />
      </Section>
      <Section title="Limits" description="For this machine. Processor and graphics are busy on purpose while work runs, so their limits start off.">
        <LimitsForm limits={view.limits} />
      </Section>
    </Page>
  );
}
